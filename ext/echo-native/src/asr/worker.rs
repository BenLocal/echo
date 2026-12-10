//! Asynchronous dedicated ASR worker thread decoupling ONNX inference from audio capture.

use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use anyhow::Result;

use crate::asr::AsrEngine;

enum WorkerCmd {
    Pcm(Vec<f32>),
    Finish(mpsc::Sender<()>),
}

/// Wraps any [`AsrEngine`] on a dedicated background thread so PCM capture, disk recording,
/// and tray/audio level meters never stall while ONNX models run.
pub struct AsyncAsrWorker {
    tx: Option<mpsc::Sender<WorkerCmd>>,
    join: Option<JoinHandle<()>>,
}

impl AsyncAsrWorker {
    /// Spawns a dedicated `echo-asr-worker` thread owning `inner`.
    pub fn spawn(mut inner: Box<dyn AsrEngine>) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<WorkerCmd>();
        let join = thread::Builder::new()
            .name("echo-asr-worker".to_owned())
            .spawn(move || {
                let mut batch = Vec::with_capacity(16_384);
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        WorkerCmd::Pcm(first) => {
                            batch.clear();
                            batch.extend_from_slice(&first);
                            let mut finish_reply = None;
                            while let Ok(next) = rx.try_recv() {
                                match next {
                                    WorkerCmd::Pcm(more) => batch.extend_from_slice(&more),
                                    WorkerCmd::Finish(reply) => {
                                        finish_reply = Some(reply);
                                        break;
                                    }
                                }
                            }
                            if !batch.is_empty()
                                && let Err(e) = inner.push_pcm(&batch)
                            {
                                log::warn!("ASR worker push_pcm failed: {e}");
                            }
                            if let Some(reply) = finish_reply {
                                if let Err(e) = inner.finish() {
                                    log::warn!("ASR worker finish failed: {e}");
                                }
                                let _ = reply.send(());
                                break;
                            }
                        }
                        WorkerCmd::Finish(reply) => {
                            if let Err(e) = inner.finish() {
                                log::warn!("ASR worker finish failed: {e}");
                            }
                            let _ = reply.send(());
                            break;
                        }
                    }
                }
            })?;

        Ok(Self {
            tx: Some(tx),
            join: Some(join),
        })
    }
}

impl AsrEngine for AsyncAsrWorker {
    fn start(&mut self, _sample_rate: u32) -> Result<()> {
        Ok(())
    }

    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        if pcm_16k_mono.is_empty() {
            return Ok(());
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(WorkerCmd::Pcm(pcm_16k_mono.to_vec()));
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(tx) = self.tx.take() {
            let (reply_tx, reply_rx) = mpsc::channel();
            if tx.send(WorkerCmd::Finish(reply_tx)).is_ok() {
                let _ = reply_rx.recv();
            }
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        Ok(())
    }
}

impl Drop for AsyncAsrWorker {
    fn drop(&mut self) {
        if self.tx.is_some() || self.join.is_some() {
            let _ = self.finish();
        }
    }
}
