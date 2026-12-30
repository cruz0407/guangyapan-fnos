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
    segments: Vec<Segment>,
    downloaded: u64,
    next_checkpoint: u64,
    closed: bool,
    failed: bool,
}

struct Checkpoint {
    durable: Option<u64>,
    failed: bool,
}

pub(super) struct Shared {
    part: PathBuf,
    file: File,
    identity: PartIdentity,
    legacy: bool,
    // FIFO admission: waiting lanes must not occupy blocking threads.
    turn: tokio::sync::Mutex<()>,
    writer: Mutex<Writer>,
    gate: Mutex<Checkpoint>,
    pub(super) due: tokio::sync::Notify,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Commit {
    Periodic,
    Bytes,
    Finish,
    Discard,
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
            file,
            identity: meta.part.clone(),
            legacy: meta.legacy,
            turn: tokio::sync::Mutex::new(()),
            writer: Mutex::new(Writer {
                segments: meta.segments.clone(),
                downloaded,
                next_checkpoint: downloaded.saturating_add(STRIDE),
                closed: false,
                failed: false,
            }),
            gate: Mutex::new(Checkpoint {
                durable: resumed.then_some(downloaded),
                failed: false,
            }),
            due: tokio::sync::Notify::new(),
        }
    }

    // The mutex fences even previously queued spawn_blocking jobs after abort.
    // Only return the reusable buffer / report progress after write_all succeeds.
    fn append(&self, index: usize, bytes: &[u8]) -> io::Result<u64> {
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
        let segment = &mut w.segments[index];
        let n = bytes.len() as u64;
        if n > segment.length() - segment.written {
            return Err(io::Error::other("segment overflow"));
        }
        if let Err(error) = write(&self.file, bytes, segment.start + segment.written) {
            // A delayed I/O error can also refer to a previous write. Keep
            // the last known safe checkpoint, not the in-memory watermark.
            w.failed = true;
            return Err(error);
        }
        #[cfg(test)]
        super::super::d76_tests::probe_write(&self.part, bytes.len());
        segment.written += n;
        w.downloaded += n;
        if w.downloaded >= w.next_checkpoint && self.identity.len - w.downloaded > FINAL_WINDOW {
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
    ) -> Result<(Vec<u8>, u64), DownloadError> {
        // Abandon a queued prefix on cancellation, but always await an
        // already submitted write before releasing its turn.
        let _turn = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(DownloadError::Cancelled),
            turn = self.turn.lock() => turn,
        };
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let done = this.append(index, &pending[range])?;
            Ok((pending, done))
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
        let (segments, done) = {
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
            w.next_checkpoint = w.downloaded.saturating_add(STRIDE);
            (w.segments.clone(), w.downloaded)
        };
        gate.failed = true;
        #[cfg(test)]
        let start = std::time::Instant::now();
        sync(&self.file)?;
        #[cfg(test)]
        super::super::d76_tests::probe_sync(&self.part, start);
        self.check_identity()?;
        save_meta(
            &self.part,
            &SegmentMeta {
                total: self.identity.len,
                part: self.identity.clone(),
                segments,
                legacy: self.legacy,
            },
            staged,
        )?;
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
