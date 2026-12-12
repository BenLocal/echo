//! Single producer, single recognizer. The recording thread owns the pending
//! spool. The recognizer takes it in one swap and drains it outside the lock.
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::sync::{Arc, Condvar, Mutex};

use bytemuck::Pod;

const MEMORY_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct Spool<T> {
    file: Option<File>,
    tail: Vec<T>,
    // Number of committed items still unread. Never use the file length here:
    // an interrupted write can leave a partial packet beyond the valid prefix.
    remaining: usize,
}

impl<T: Pod> Spool<T> {
    fn append(&mut self, data: &[T]) -> io::Result<()> {
        let len = self
            .remaining
            .checked_add(data.len())
            .ok_or(io::ErrorKind::FileTooLarge)?;
        let max = MEMORY_BYTES / size_of::<T>();
        if data.len() > max - self.tail.len() {
            if self.file.is_none() {
                self.file = Some(tempfile::tempfile()?);
            }
            let file = self.file.as_mut().unwrap();
            file.write_all(bytemuck::cast_slice(&self.tail))?;
            self.tail.clear();
            if data.len() > max {
                file.write_all(bytemuck::cast_slice(data))?;
            }
        }
        if data.len() <= max {
            self.tail.extend_from_slice(data);
        }
        self.remaining = len;
        Ok(())
    }

    fn take(&mut self, dest: &mut Vec<T>, limit: usize) -> io::Result<()> {
        let (disk, memory) =
            crate::audio::frames::split_read(self.remaining, self.tail.len(), limit);
        dest.resize(disk, T::zeroed());
        if disk > 0 {
            self.file
                .as_mut()
                .unwrap()
                .read_exact(bytemuck::cast_slice_mut(dest))?;
        }
        dest.extend_from_slice(&self.tail[memory]);
        self.remaining -= dest.len();
        if self.remaining == 0 {
            self.file = None;
            self.tail.clear();
        }
        Ok(())
    }
}

#[derive(Default)]
struct State<T> {
    pending: Spool<T>,
    closed: bool,
}

#[derive(Default)]
struct Shared<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
}

pub(super) struct Sender<T>(Arc<Shared<T>>);
pub(super) struct Receiver<T> {
    shared: Arc<Shared<T>>,
    current: Spool<T>,
}

pub(super) fn channel<T: Pod + Default>() -> (Sender<T>, Receiver<T>) {
    let shared = Arc::<Shared<T>>::default();
    (
        Sender(shared.clone()),
        Receiver {
            shared,
            current: Spool::default(),
        },
    )
}

impl<T: Pod> Sender<T> {
    pub fn send(&self, data: &[T]) -> io::Result<()> {
        let mut state = self.0.state.lock().unwrap();
        if state.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let wake = state.pending.remaining == 0;
        if let Err(err) = state.pending.append(data) {
            state.closed = true;
            self.0.ready.notify_one();
            return Err(err);
        }
        if wake && !data.is_empty() {
            self.0.ready.notify_one();
        }
        Ok(())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().closed = true;
        self.0.ready.notify_one();
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        // Release a failed recognizer's backlog even if the recording continues.
        let mut state = self.shared.state.lock().unwrap();
        state.closed = true;
        state.pending.file = None;
        state.pending.tail = Vec::new();
        state.pending.remaining = 0;
    }
}

impl<T: Pod> Receiver<T> {
    /// False means EOF. A nonblocking poll with no data leaves the vector empty.
    pub fn read(&mut self, dest: &mut Vec<T>, limit: usize, wait: bool) -> io::Result<bool> {
        assert!(limit > 0);
        dest.clear();
        if self.current.remaining == 0 {
            let mut state = self.shared.state.lock().unwrap();
            while state.pending.remaining == 0 {
                if state.closed {
                    return Ok(false);
                }
                if !wait {
                    return Ok(true);
                }
                state = self.shared.ready.wait(state).unwrap();
            }
            std::mem::swap(&mut self.current, &mut state.pending);
            drop(state);
            if self.current.remaining > self.current.tail.len() {
                self.current.file.as_mut().unwrap().rewind()?;
            }
        }
        self.current.take(dest, limit)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::VecDeque;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]
        #[test]
        fn spill_swaps_preserve_the_unread_prefix(
            operations in prop::collection::vec((any::<bool>(), 1usize..=33_000), 3..30),
            seed in any::<u32>(),
            batch in prop_oneof![Just(3200usize), Just(16_384), 1..=4501usize]
        ) {
            let (tx, mut rx) = channel();
            let mut expected = VecDeque::new();
            let mut buf = Vec::new();
            let mut value = seed;
            for (write, size) in operations {
                if write {
                    let data: Vec<_> = (0..size).map(|_| {
                        value = value.wrapping_add(37);
                        value
                    }).collect();
                    tx.send(&data).unwrap();
                    expected.extend(data);
                } else {
                    prop_assert!(rx.read(&mut buf, size, false).unwrap());
                    prop_assert_eq!(buf.is_empty(), expected.is_empty());
                    prop_assert!(buf.len() <= size);
                    prop_assert!(buf.iter().copied().eq(expected.drain(..buf.len())));
                }
                let state = tx.0.state.lock().unwrap();
                prop_assert_eq!(state.pending.remaining + rx.current.remaining, expected.len());
                for spool in [&state.pending, &rx.current] {
                    prop_assert!(spool.tail.len() * size_of::<u32>() <= MEMORY_BYTES);
                }
            }
            let current = rx.current.remaining;
            let pending = expected.len() - current;
            let ideal = expected.len().div_ceil(batch);
            drop(tx);
            let mut reads = 0;
            while rx.read(&mut buf, batch, true).unwrap() {
                reads += 1;
                prop_assert!(!buf.is_empty());
                prop_assert!(buf.iter().copied().eq(expected.drain(..buf.len())));
            }
            prop_assert_eq!(reads, current.div_ceil(batch) + pending.div_ceil(batch));
            prop_assert!((ideal..=ideal + 1).contains(&reads));
            prop_assert!(expected.is_empty());
            prop_assert!(rx.current.file.is_none());
        }
    }

    #[test]
    fn failed_spill_drains_only_the_prefix_and_wakes_the_reader() {
        let (tx, mut rx) = channel::<u8>();
        let file = tempfile::NamedTempFile::new().unwrap();
        let accepted = vec![27; MEMORY_BYTES];
        tx.send(&accepted).unwrap();
        // Simulate a disk failure with a read-only descriptor. Junk at the end
        // represents a partial write and must never be forwarded as audio.
        std::fs::write(file.path(), [5, 6]).unwrap();
        tx.0.state.lock().unwrap().pending.file = Some(File::open(file.path()).unwrap());
        assert!(tx.send(&[1, 2]).is_err());
        assert!(tx.send(&[3, 4]).is_err());
        let mut out = Vec::new();
        assert!(rx.read(&mut out, MEMORY_BYTES, true).unwrap());
        assert_eq!(out, accepted);
        assert!(!rx.read(&mut out, 1, false).unwrap());
        assert!(out.is_empty());
    }

    #[test]
    fn a_short_read_is_not_a_successful_block_or_eof() {
        let (tx, mut rx) = channel::<u8>();
        tx.send(&vec![17; MEMORY_BYTES + 1]).unwrap();
        tx.0.state
            .lock()
            .unwrap()
            .pending
            .file
            .as_mut()
            .unwrap()
            .set_len(1)
            .unwrap();
        drop(tx);
        let err = rx.read(&mut Vec::new(), 2, true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn an_exited_reader_cannot_accumulate_more_audio() {
        let (tx, rx) = channel::<f32>();
        tx.send(&vec![0.25; MEMORY_BYTES]).unwrap();
        drop(rx);
        {
            let state = tx.0.state.lock().unwrap();
            assert!(state.pending.file.is_none());
            assert_eq!(state.pending.remaining, 0);
        }
        assert_eq!(
            tx.send(&[1.0]).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}
