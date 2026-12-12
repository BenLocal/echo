//! Drain each local or cloud recognizer on a single owned thread.
use std::thread::{self, JoinHandle};

use anyhow::{Result, anyhow, ensure};
use bytemuck::Pod;

use super::{AsrEngine, queue};

#[derive(Default)]
pub(super) struct Worker<T> {
    pub(super) input: Option<queue::Sender<T>>,
    thread: Option<JoinHandle<Result<()>>>,
}

impl<T: Pod + Default + Send> Worker<T> {
    pub fn start(
        &mut self,
        name: &str,
        run: impl FnOnce(queue::Receiver<T>) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        ensure!(self.thread.is_none(), "ASR worker already active");
        let (tx, rx) = queue::channel();
        self.thread = Some(
            thread::Builder::new()
                .name(name.into())
                .spawn(move || run(rx))?,
        );
        self.input = Some(tx);
        Ok(())
    }

    pub fn send(&mut self, data: &[T]) -> std::io::Result<()> {
        if let Some(tx) = &self.input
            && let Err(error) = tx.send(data)
        {
            self.input.take();
            return Err(error);
        }
        Ok(())
    }
}

impl<T> Worker<T> {
    pub fn finish(&mut self) -> Result<()> {
        // Signal end of input before joining the recognizer.
        self.input.take();
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| anyhow!("ASR worker panicked"))??;
        }
        Ok(())
    }
}

impl<T> Drop for Worker<T> {
    fn drop(&mut self) {
        if let Err(err) = self.finish() {
            log::warn!("ASR shutdown failed: {err}");
        }
    }
}

pub struct AsyncAsrWorker(Worker<f32>);

impl AsyncAsrWorker {
    pub fn spawn(mut inner: Box<dyn AsrEngine>) -> Result<Self> {
        let mut worker = Worker::default();
        worker.start("echo-asr-worker", move |mut rx| {
            let mut samples = Vec::new();
            let drain = (|| -> Result<()> {
                let mut result = Ok(());
                while rx.read(&mut samples, 16_384, true)? {
                    result = result.and(inner.push_pcm(&samples));
                }
                result
            })();
            drain.and(inner.finish())
        })?;
        Ok(Self(worker))
    }
}

impl AsrEngine for AsyncAsrWorker {
    fn push_pcm(&mut self, samples: &[f32]) -> Result<()> {
        Ok(self.0.send(samples)?)
    }

    fn finish(&mut self) -> Result<()> {
        self.0.finish()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub(crate) struct Observed {
        pub samples: Vec<f32>,
        largest: usize,
        pub finishes: usize,
    }
    struct Recognizer(Arc<Mutex<Observed>>);

    impl AsrEngine for Recognizer {
        fn push_pcm(&mut self, samples: &[f32]) -> Result<()> {
            let mut seen = self.0.lock().unwrap();
            seen.largest = seen.largest.max(samples.len());
            seen.samples.extend_from_slice(samples);
            Ok(())
        }
        fn finish(&mut self) -> Result<()> {
            self.0.lock().unwrap().finishes += 1;
            Ok(())
        }
    }

    pub(crate) fn tracked_worker() -> (AsyncAsrWorker, Arc<Mutex<Observed>>) {
        let seen = Arc::new(Mutex::new(Observed::default()));
        let worker = AsyncAsrWorker::spawn(Box::new(Recognizer(seen.clone()))).unwrap();
        (worker, seen)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(12))]
        #[test]
        fn async_asr_drains_exactly_once(
            batches in prop::collection::vec(prop::collection::vec(-32767i16..32767,0..1024),0..40),
            finish_count in 0usize..4
        ) {
            let (mut worker, seen) = tracked_worker();
            let mut expected = Vec::new();
            for batch in batches {
                prop_assert!(worker.0.start("duplicate", |_| Ok(())).is_err());
                let samples: Vec<_> = batch.iter().map(|&n| f32::from(n) / 32768.0).collect();
                worker.push_pcm(&samples).unwrap();
                expected.extend(samples);
            }
            for _ in 0..finish_count {
                worker.finish().unwrap();
            }
            drop(worker);
            let seen = seen.lock().unwrap();
            prop_assert_eq!(&seen.samples, &expected);
            prop_assert_eq!(seen.finishes, 1);
        }

        #[test]
        fn large_input_is_batched_without_loss_or_reordering(
            count in 16_385usize..91_000, chunk in 1usize..80_000, seed in any::<u32>(),
        ) {
            let data: Vec<_> = (0..count as u32).map(|n|
                f32::from_bits(seed.wrapping_add(n.wrapping_mul(998244353)))).collect();
            let (mut worker, seen) = tracked_worker();
            for piece in data.chunks(chunk) {
                worker.push_pcm(piece).unwrap();
            }
            worker.finish().unwrap();
            drop(worker);
            let seen = seen.lock().unwrap();
            prop_assert_eq!(seen.finishes, 1);
            prop_assert!(seen.samples.iter().map(|x| x.to_bits()).eq(data.iter().map(|x| x.to_bits())));
            prop_assert!(seen.largest <= 16_384, "batch reached {}", seen.largest);
        }
    }
}
