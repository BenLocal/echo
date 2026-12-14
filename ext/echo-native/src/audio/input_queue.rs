//! Capture callbacks cannot wait for the encoder. Preallocate for ordinary
//! bursts, but preserve every sample and the ordering of live control changes
//! when a stalled writer exhausts that budget.
use std::sync::mpsc;

const BLOCKS: usize = 32;
pub(super) const SAMPLES: usize = 2048;
type Buffers = (Vec<f32>, Vec<i16>);

pub(super) struct Sender<T> {
    ready: async_channel::Sender<T>,
    overflow: mpsc::Sender<T>,
    spare: async_channel::Receiver<Buffers>,
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self {
            ready: self.ready.clone(),
            overflow: self.overflow.clone(),
            spare: self.spare.clone(),
        }
    }
}

pub(super) struct Receiver<T> {
    ready: async_channel::Receiver<T>,
    overflow: mpsc::Receiver<T>,
    spare: async_channel::Sender<Buffers>,
}

pub(super) fn channel<T>(system: bool) -> (Sender<T>, Receiver<T>) {
    let (tx, rx) = async_channel::bounded(BLOCKS);
    let (overflow, backlog) = mpsc::channel();
    let (recycle, spare) = async_channel::bounded(BLOCKS);
    for _ in 0..BLOCKS {
        recycle
            .try_send((
                Vec::with_capacity(SAMPLES),
                Vec::with_capacity(if system { SAMPLES } else { 0 }),
            ))
            .unwrap();
    }
    (
        Sender {
            ready: tx,
            overflow,
            spare,
        },
        Receiver {
            ready: rx,
            overflow: backlog,
            spare: recycle,
        },
    )
}

impl<T> Sender<T> {
    pub fn buffers(&self) -> Buffers {
        self.spare.try_recv().unwrap_or_default()
    }

    pub fn send(&self, value: T) -> Result<(), mpsc::SendError<T>> {
        match self.ready.try_send(value) {
            Ok(()) => Ok(()),
            Err(error) => {
                // Close before switching all producers to the original unbounded
                // FIFO. Never switch back: Stop must not overtake queued audio.
                self.ready.close();
                self.overflow.send(error.into_inner())
            }
        }
    }
}

impl<T> Receiver<T> {
    pub fn recv(&self) -> Result<T, mpsc::RecvError> {
        self.ready.recv_blocking().or_else(|_| self.overflow.recv())
    }

    pub fn recycle(&self, mut mic: Vec<f32>, mut system: Vec<i16>) {
        mic.clear();
        system.clear();
        let _ = self.spare.try_send((mic, system));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_writer_drains_audio_and_controls_in_order() {
        let (tx, rx) = channel(true);
        let control = tx.clone();
        for n in 0..BLOCKS * 3 {
            if n % 7 == 0 {
                control.send(n).unwrap()
            } else {
                tx.send(n).unwrap()
            }
        }
        for n in 0..BLOCKS * 2 {
            assert_eq!(rx.recv().unwrap(), n);
        }
        control.send(BLOCKS * 3).unwrap();
        drop((tx, control));
        for n in BLOCKS * 2..=BLOCKS * 3 {
            assert_eq!(rx.recv().unwrap(), n);
        }
        assert!(rx.recv().is_err());
    }

    #[test]
    fn recycled_buffers_are_empty_and_keep_capacity() {
        let (tx, rx) = channel::<Buffers>(true);
        for _ in 0..BLOCKS * 4 {
            let (mut mic, mut system) = tx.buffers();
            assert!(mic.is_empty() && system.is_empty());
            assert!(mic.capacity() >= SAMPLES && system.capacity() >= SAMPLES);
            mic.push(0.25);
            system.push(7);
            tx.send((mic, system)).unwrap();
            let (mic, system) = rx.recv().unwrap();
            rx.recycle(mic, system);
        }
        drop(rx);
        assert!(tx.send(tx.buffers()).is_err());
    }
}
