//! Overlap the two independent hashes of one block, never two reads.
use super::{Md5, PROGRESS_INTERVAL, Sha1};
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread;

pub(super) static ACTIVE: AtomicUsize = AtomicUsize::new(0);
// A serial prefix lets simultaneous uploads register before we spend a thread.
// This offset is a boundary for every GCID block size.
const WARMUP: u64 = 2 * 1024 * 1024;

struct Worker {
    blocks: SyncSender<(Arc<Vec<u8>>, usize)>,
    digests: Receiver<[u8; 20]>,
    handle: thread::JoinHandle<()>,
}

impl Worker {
    fn spawn() -> io::Result<Self> {
        let (blocks, input) = mpsc::sync_channel::<(Arc<Vec<u8>>, usize)>(1);
        let (output, digests) = mpsc::sync_channel(1);
        let handle = thread::Builder::new().spawn(move || {
            while let Ok((data, len)) = input.recv() {
                let digest = Sha1::digest(&data[..len]);
                // Receipt of the digest returns exclusive ownership to the reader.
                drop(data);
                if output.send(digest).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self {
            blocks,
            digests,
            handle,
        })
    }
}

pub(super) struct Overlap<'a> {
    active: &'a AtomicUsize,
    position: Option<usize>,
    worker: Option<Worker>,
    late: u8,
}

impl<'a> Overlap<'a> {
    pub(super) fn enter(size: u64, active: &'a AtomicUsize) -> Self {
        // Only the transition 0 -> 1 can start a helper. Release the registration
        // after join, so even racing calls cannot own two helpers.
        let position = (size >= PROGRESS_INTERVAL).then(|| active.fetch_add(1, Ordering::SeqCst));
        Self {
            active,
            position,
            worker: None,
            late: 0,
        }
    }

    fn maybe_start(
        &mut self,
        offset: u64,
        multicore: impl FnOnce() -> bool,
        spawn: impl FnOnce() -> io::Result<Worker>,
    ) {
        if offset == WARMUP
            && self.position == Some(0)
            && self.active.load(Ordering::SeqCst) == 1
            && self.worker.is_none()
            && multicore()
        {
            self.worker = spawn().ok();
        }
    }

    pub(super) fn update(
        &mut self,
        offset: u64,
        md5: &mut Md5,
        data: &Arc<Vec<u8>>,
        len: usize,
    ) -> [u8; 20] {
        self.maybe_start(
            offset,
            || thread::available_parallelism().is_ok_and(|n| n.get() > 1),
            Worker::spawn,
        );
        self.hash(md5, data, len)
    }

    fn hash(&mut self, md5: &mut Md5, data: &Arc<Vec<u8>>, len: usize) -> [u8; 20] {
        let chunk = &data[..len];
        if self.worker.is_some() && (self.active.load(Ordering::SeqCst) > 1 || self.late >= 3) {
            self.stop();
        }
        let Some(worker) = &self.worker else {
            md5.update(chunk);
            return Sha1::digest(chunk);
        };
        let sent = worker.blocks.send((Arc::clone(data), len)).is_ok();
        md5.update(chunk);
        if sent {
            match worker.digests.try_recv() {
                Ok(digest) => return digest,
                Err(TryRecvError::Empty) => {
                    // Under CPU pressure repeated waits cost more than overlapping.
                    self.late += 1;
                    if let Ok(digest) = worker.digests.recv() {
                        return digest;
                    }
                }
                Err(TryRecvError::Disconnected) => {}
            }
        }
        self.stop();
        Sha1::digest(chunk)
    }

    fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            drop(worker.blocks);
            drop(worker.digests);
            let _ = worker.handle.join();
        }
    }
}

impl Drop for Overlap<'_> {
    fn drop(&mut self) {
        self.stop();
        if self.position.is_some() {
            self.active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn admission_is_exclusive_and_released_after_join() {
        let active = AtomicUsize::new(0);
        let mut first = Overlap::enter(PROGRESS_INTERVAL, &active);
        first.maybe_start(WARMUP, || true, Worker::spawn);
        assert!(first.worker.is_some());
        let mut other = Overlap::enter(PROGRESS_INTERVAL, &active);
        other.maybe_start(WARMUP, || true, || panic!("competing spawn"));
        let data = Arc::new(vec![7; 65536]);
        let mut md5 = Md5::new();
        let digest = first.hash(&mut md5, &data, data.len());
        assert_eq!(digest, Sha1::digest(&data));
        assert!(first.worker.is_none());
        assert_eq!(Arc::strong_count(&data), 1);
        drop(first);
        other.maybe_start(WARMUP, || true, || panic!("late admission"));
        drop(other);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn racing_large_files_cannot_start_a_second_helper() {
        let active = AtomicUsize::new(0);
        let barrier = std::sync::Barrier::new(8);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let mut state = Overlap::enter(PROGRESS_INTERVAL, &active);
                    barrier.wait();
                    let mut attempted = false;
                    state.maybe_start(
                        WARMUP,
                        || true,
                        || {
                            attempted = true;
                            Err(io::Error::other("batch spawn"))
                        },
                    );
                    barrier.wait();
                    assert!(!attempted);
                    let data = Arc::new(vec![23; 65537]);
                    let digest = state.hash(&mut Md5::new(), &data, data.len());
                    assert_eq!(digest, Sha1::digest(&data));
                });
            }
        });
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn worker_disconnect_recomputes_sha1_without_repeating_md5() {
        let active = AtomicUsize::new(0);
        let mut state = Overlap::enter(PROGRESS_INTERVAL, &active);
        let (blocks, input) = mpsc::sync_channel(1);
        let (output, digests) = mpsc::sync_channel(1);
        let handle = thread::spawn(move || {
            let block = input.recv().unwrap();
            drop(output);
            drop(block);
        });
        state.worker = Some(Worker {
            blocks,
            digests,
            handle,
        });
        let mut data = Arc::new(vec![17; 4096]);
        let mut md5 = Md5::new();
        assert_eq!(state.hash(&mut md5, &data, data.len()), Sha1::digest(&data));
        assert!(state.worker.is_none());
        assert!(Arc::get_mut(&mut data).is_some());
        let mut reference = Md5::new();
        reference.update(&data);
        assert_eq!(md5.finalize(), reference.finalize());
    }

    #[test]
    fn serial_fallbacks_and_worker_have_identical_hashes() {
        for (size, multi, fail, started) in [
            (PROGRESS_INTERVAL - 1, true, false, false),
            (PROGRESS_INTERVAL, false, false, false),
            (PROGRESS_INTERVAL, true, true, false),
            (PROGRESS_INTERVAL, true, false, true),
        ] {
            let active = AtomicUsize::new(0);
            let mut state = Overlap::enter(size, &active);
            state.maybe_start(0, || true, || panic!("premature spawn"));
            state.maybe_start(
                WARMUP,
                || multi,
                || {
                    assert!(multi && size >= PROGRESS_INTERVAL);
                    if fail {
                        Err(std::io::Error::other("no thread"))
                    } else {
                        Worker::spawn()
                    }
                },
            );
            assert_eq!(state.worker.is_some(), started);
            let mut data = Arc::new(vec![0; 262144]);
            let mut md5 = Md5::new();
            let mut reference = Md5::new();
            for n in [262144, 262143, 63, 64, 65, 1] {
                Arc::get_mut(&mut data).unwrap()[..n].fill(n as u8);
                assert_eq!(state.hash(&mut md5, &data, n), Sha1::digest(&data[..n]));
                reference.update(&data[..n]);
            }
            assert_eq!(md5.finalize(), reference.finalize());
            drop(state);
            assert_eq!(active.load(Ordering::SeqCst), 0);
        }
    }
}
