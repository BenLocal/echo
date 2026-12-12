//! Deterministic slow-recognizer benchmark: hold one inference open during input.
use anyhow::{Result, ensure};
use echo_native::asr::{AsrEngine, worker::AsyncAsrWorker};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

struct SlowRecognizer {
    started: SyncSender<()>,
    release: std::sync::Mutex<mpsc::Receiver<()>>,
    checked: usize,
    done: mpsc::Sender<usize>,
}

impl AsrEngine for SlowRecognizer {
    fn start(&mut self, _: u32) -> Result<()> {
        Ok(())
    }
    fn push_pcm(&mut self, data: &[f32]) -> Result<()> {
        if self.checked == 0 {
            self.started.send(())?;
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(60))?;
        }
        for &sample in data {
            ensure!(
                sample.to_bits() == value(self.checked).to_bits(),
                "reordered PCM"
            );
            self.checked += 1;
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        Ok(self.done.send(self.checked)?)
    }
}

fn value(i: usize) -> f32 {
    ((i % 65_521) as f32 - 32_760.) / 32_761.
}

fn main() -> Result<()> {
    let minutes = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "30".into())
        .parse::<usize>()?;
    ensure!(
        minutes <= (usize::MAX - 1) / 960_000,
        "sample count overflow"
    );
    let (start, entered) = mpsc::sync_channel(0);
    let (resume, gate) = mpsc::sync_channel(0);
    let (done, total) = mpsc::channel();
    let mut worker = AsyncAsrWorker::spawn(Box::new(SlowRecognizer {
        started: start,
        release: gate.into(),
        checked: 0,
        done,
    }))?;
    worker.push_pcm(&[value(0)])?;
    entered.recv_timeout(Duration::from_secs(10))?;
    let mut block = [0_f32; 160];
    let start = Instant::now();
    for i in 0..minutes * 6000 {
        for (j, item) in block.iter_mut().enumerate() {
            *item = value(1 + 160 * i + j);
        }
        worker.push_pcm(&block)?;
    }
    let queued = start.elapsed();
    let tail = Instant::now();
    resume.send(())?;
    worker.finish()?;
    let samples = total.recv()?;
    ensure!(samples == 1 + minutes * 960_000);
    println!(
        "{minutes} min, {samples} samples, queued {queued:?}, verified and drained {:?}",
        tail.elapsed()
    );
    Ok(())
}
