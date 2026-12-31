//! One serialized writer per part. A checkpoint snapshots completed writes,
//! not scheduled writes, then releases the writer before the slow barriers.
//! An async FIFO admits one write per part to the blocking pool; no
//! synchronous lock crosses an await.
use super::*;
use std::{fs::File, io};

pub(super) const INTERVAL: Duration = Duration::from_secs(3);
const STRIDE: u64 = 128 << 20;
// Prefer one final barrier over two adjacent commits near EOF. The timer
// still protects a slow last range.
const FINAL_WINDOW: u64 = 8 << 20;

#[cfg(test)]
mod tests;

struct Writer {
    #[cfg(windows)]
    alternate: bool,
    segments: Vec<Segment>,
    downloaded: u64,
    next_checkpoint: u64,
    closed: bool,
    failed: bool,
}

struct Checkpoint {
    durable: Option<u64>,
    pending: Option<PendingMeta>,
    failed: bool,
}

pub(super) struct Shared {
    part: PathBuf,
    file: File,
    #[cfg(windows)]
    alternate: Option<File>,
    identity: PartIdentity,
    legacy: bool,
    // FIFO admission: waiting lanes must not occupy blocking threads.
    turn: tokio::sync::Mutex<()>,
    writer: Mutex<Writer>,
    gate: Mutex<Checkpoint>,
    pub(super) due: tokio::sync::Notify,
    pub(super) tail: tokio::sync::Notify,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Commit {
    Periodic,
    Prepare,
    Bytes,
    Finish,
    Discard,
}

/// Windows can otherwise zero-fill everything up to the first high-offset
/// Range write. Only use documented sparse allocation on our newly created
/// part, never SetFileValidData (which can expose previous disk contents).
#[cfg(windows)]
pub(super) fn set_sparse(file: &File, enabled: bool) -> bool {
    use std::{ffi::c_void, os::windows::io::AsRawHandle, ptr};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            handle: *mut c_void,
            code: u32,
            input: *mut c_void,
            input_size: u32,
            output: *mut c_void,
            output_size: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }
    const FSCTL_SET_SPARSE: u32 = 0x0009_00c4;
    let mut flag = u8::from(enabled);
    let mut returned = 0;
    // SAFETY: synchronous file handle, one-byte FILE_SET_SPARSE_BUFFER
    // (BOOLEAN), no output, live pointers until DeviceIoControl returns.
    unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            ptr::from_mut(&mut flag).cast(),
            1,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        ) != 0
    }
}

// Flush on a synchronous Windows handle serializes writes on that handle.
// ReOpenFile targets the original object, not a second path lookup or a
// duplicated handle sharing the same file position. Failure is harmless:
// fall back to serial writes and flushes on the original handle.
#[cfg(windows)]
fn reopen(file: &File) -> Option<File> {
    use std::{
        ffi::c_void,
        os::windows::io::{AsRawHandle, FromRawHandle},
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReOpenFile(original: *mut c_void, access: u32, share: u32, flags: u32) -> *mut c_void;
    }
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const SHARE_READ_WRITE_DELETE: u32 = 1 | 2 | 4;
    // SAFETY: borrow a live file; requesting ordinary synchronous I/O and
    // the same sharing policy as OpenOptions. Success transfers a new handle.
    let handle = unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            GENERIC_WRITE,
            SHARE_READ_WRITE_DELETE,
            0,
        )
    };
    if handle.is_null() || handle as isize == -1 {
        return None;
    }
    // SAFETY: checked above; exactly one File takes ownership.
    Some(unsafe { File::from_raw_handle(handle) })
}

#[cfg(unix)]
fn write_at(file: &File, bytes: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(bytes, offset)
}

#[cfg(not(unix))]
fn write_at(mut file: &File, bytes: &[u8], offset: u64) -> io::Result<()> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(bytes)
}

impl Shared {
    pub(super) fn new(part: PathBuf, file: File, meta: &SegmentMeta, resumed: bool) -> Self {
        let downloaded = meta.segments.iter().map(|s| s.written).sum();
        Self {
            part,
            #[cfg(windows)]
            alternate: reopen(&file),
            file,
            identity: meta.part.clone(),
            legacy: meta.legacy,
            turn: tokio::sync::Mutex::new(()),
            writer: Mutex::new(Writer {
                #[cfg(windows)]
                alternate: false,
                segments: meta.segments.clone(),
                downloaded,
                next_checkpoint: downloaded.saturating_add(STRIDE),
                closed: false,
                failed: false,
            }),
            gate: Mutex::new(Checkpoint {
                durable: resumed.then_some(downloaded),
                pending: None,
                failed: false,
            }),
            due: tokio::sync::Notify::new(),
            tail: tokio::sync::Notify::new(),
        }
    }

    fn data_file(&self, _writer: &Writer) -> &File {
        #[cfg(windows)]
        if _writer.alternate
            && let Some(file) = &self.alternate
        {
            return file;
        }
        &self.file
    }

    // The mutex fences even previously queued spawn_blocking jobs after abort.
    // Only return the reusable buffer / report progress after write_all succeeds.
    fn append(&self, index: usize, bytes: &[u8]) -> io::Result<u64> {
        #[cfg(test)]
        if self.part.ends_with("ordered-short-write.part") {
            return self.append_with(index, bytes, |file, data, offset| {
                write_at(file, &data[..data.len() / 2], offset)?;
                Err(io::Error::from_raw_os_error(if cfg!(windows) {
                    112
                } else {
                    28
                }))
            });
        }
        self.append_with(index, bytes, write_at)
    }

    fn append_with(
        &self,
        index: usize,
        bytes: &[u8],
        write: impl FnOnce(&File, &[u8], u64) -> io::Result<()>,
    ) -> io::Result<u64> {
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if w.closed || w.failed {
            return Err(io::Error::other("segment writer closed"));
        }
        let file = self.data_file(&w);
        let segment = &mut w.segments[index];
        let n = bytes.len() as u64;
        if n > segment.length() - segment.written {
            return Err(io::Error::other("segment overflow"));
        }
        if let Err(error) = write(file, bytes, segment.start + segment.written) {
            // A delayed I/O error can also refer to a previous write. Keep
            // the last known safe checkpoint, not the in-memory watermark.
            w.failed = true;
            return Err(error);
        }
        #[cfg(test)]
        super::super::d76_tests::probe_write(
            &self.part,
            segment.start + segment.written,
            bytes.len(),
        );
        segment.written += n;
        w.downloaded += n;
        let remaining = self.identity.len - w.downloaded;
        if self.identity.len >= 32 << 20
            && remaining <= FINAL_WINDOW
            && remaining + n > FINAL_WINDOW
        {
            self.tail.notify_one();
        }
        if w.downloaded >= w.next_checkpoint && remaining > FINAL_WINDOW {
            w.next_checkpoint = u64::MAX;
            self.due.notify_one();
        }
        Ok(w.downloaded)
    }

    pub(super) async fn write(
        self: &Arc<Self>,
        index: usize,
        pending: Vec<u8>,
        range: std::ops::Range<usize>,
        token: &CancellationToken,
    ) -> Result<(Vec<u8>, u64, Duration), DownloadError> {
        // Abandon a queued prefix on cancellation, but always await an
        // already submitted write before releasing its turn.
        let _turn = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(DownloadError::Cancelled),
            turn = self.turn.lock() => turn,
        };
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            // Exclude GCRA, HTTP and FIFO waits from disk service time.
            let began = std::time::Instant::now();
            let done = this.append(index, &pending[range])?;
            Ok((pending, done, began.elapsed()))
        })
        .await
        .map_err(io::Error::other)?
    }

    fn check_identity(&self) -> io::Result<()> {
        if !self.owns_path() {
            return Err(io::Error::other("segment part replaced"));
        }
        Ok(())
    }

    fn commit(&self, mode: Commit) -> io::Result<u64> {
        self.commit_with(mode, File::sync_data)
    }

    fn commit_with(
        &self,
        mode: Commit,
        sync: impl FnOnce(&File) -> io::Result<()>,
    ) -> io::Result<u64> {
        self.commit_staged(mode, sync, || {})
    }

    fn commit_staged(
        &self,
        mode: Commit,
        sync: impl FnOnce(&File) -> io::Result<()>,
        staged: impl FnOnce(),
    ) -> io::Result<u64> {
        let mut gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        // A temporary file never authorizes a resume, including after a crash.
        // A pause, discard, error or intervening checkpoint drops this template.
        let pending = gate.pending.take();
        let (segments, done, file) = {
            let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            let closed = w.closed;
            if matches!(mode, Commit::Finish | Commit::Discard) {
                w.closed = true;
            }
            // A failed sync can consume a writeback error. Never retry it as
            // proof that the same data became durable (including from Drop).
            if gate.failed || w.failed {
                return Err(io::Error::other("segment checkpoint failed"));
            }
            // A timer may already have covered a pending byte notification.
            let stale = mode == Commit::Bytes
                && w.downloaded
                    .saturating_sub(gate.durable.unwrap_or_default())
                    < STRIDE;
            if closed || stale || mode == Commit::Discard || Some(w.downloaded) == gate.durable {
                if !closed && mode == Commit::Finish {
                    self.check_identity()?;
                }
                return Ok(gate.durable.unwrap_or_default());
            }
            // Snapshot and rotate atomically. This barrier always syncs the
            // handle which wrote this epoch. The gate prevents reuse until
            // its sync and metadata commit finish. A template is NOT a sync.
            let file = self.data_file(&w);
            if mode != Commit::Prepare {
                w.next_checkpoint = w.downloaded.saturating_add(STRIDE);
                #[cfg(windows)]
                if w.downloaded > 0 && w.downloaded < self.identity.len && !w.closed {
                    w.alternate = !w.alternate;
                }
            }
            (w.segments.clone(), w.downloaded, file)
        };
        gate.failed = true;
        let mut meta = SegmentMeta {
            total: self.identity.len,
            part: self.identity.clone(),
            segments,
            legacy: self.legacy,
        };
        if mode == Commit::Prepare {
            self.check_identity()?;
            for segment in &mut meta.segments {
                segment.written = segment.length();
            }
            gate.pending = Some(PendingMeta::prepare(&self.part, &meta, staged)?);
            gate.failed = false;
            return Ok(gate.durable.unwrap_or_default());
        }
        let complete = done == self.identity.len && meta.is_complete();
        #[cfg(windows)]
        if complete {
            set_sparse(file, false);
        }
        #[cfg(test)]
        let start = std::time::Instant::now();
        sync(file)?;
        #[cfg(test)]
        super::super::d76_tests::probe_sync(&self.part, start);
        self.check_identity()?;
        let prepared = match pending {
            Some(pending) if complete => {
                // Match the staged bytes against the real post-sync coverage.
                pending.validate(&meta)?;
                pending
            }
            other => {
                drop(other);
                PendingMeta::prepare(&self.part, &meta, staged)?
            }
        };
        self.check_identity()?;
        prepared.publish()?;
        gate.durable = Some(done);
        gate.failed = false;
        Ok(done)
    }

    /// The initial snapshot contains zero payload bytes. Once the full logical
    /// length is durable, identity is checked and the temporary map written,
    /// workers may write while the empty map is synced. A crash before rename
    /// leaves a full-length part without coverage, never a usable prefix.
    pub(super) async fn initialize(
        self: &Arc<Self>,
        lanes: Arc<tokio::sync::Semaphore>,
        workers: usize,
    ) -> io::Result<()> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            this.commit_staged(Commit::Periodic, File::sync_data, || {
                lanes.add_permits(workers)
            })
        })
        .await
        .map_err(io::Error::other)??;
        Ok(())
    }

    pub(super) fn owns_path(&self) -> bool {
        part_identity(&self.part).as_ref() == Some(&self.identity)
    }

    pub(super) async fn persist(self: &Arc<Self>, mode: Commit) -> io::Result<u64> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.commit(mode))
            .await
            .map_err(io::Error::other)?
    }
}

/// Abrupt future drop only. Ordinary pause/error/completion await `persist`.
/// Fences old blocking jobs before the host can reuse or delete the path.
pub(super) struct PersistGuard(pub(super) Option<Arc<Shared>>);
impl Drop for PersistGuard {
    fn drop(&mut self) {
        if let Some(shared) = self.0.take()
            && shared.commit(Commit::Finish).is_err()
        {
            eprintln!("WARN SEGMENT_SAVE_FAILED: 下载分段记录保存失败");
        }
    }
}
