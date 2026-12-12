//! Unified `AsrEngine` trait and speech-to-text pipeline abstractions.

pub mod cloud;
// The optional crate formats its own source and may be absent from this checkout.
#[cfg(echo_iflytek)]
#[rustfmt::skip]
#[path = "../../../../crates/iflytek/src/echo_asr_plugin.rs"]
mod iflytek;
pub mod local;
pub mod paraformer;
mod queue;
pub mod sensevoice;
pub mod vad;
pub mod worker;

use std::sync::{Arc, Mutex};

use anyhow::Result;

pub(crate) fn init_cloud_plugins() -> Result<(), String> {
    #[cfg(echo_iflytek)]
    {
        static INIT: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
        INIT.get_or_init(|| iflytek::init().map_err(|err| err.to_string()))
            .clone()
    }
    #[cfg(not(echo_iflytek))]
    Ok(())
}

// Retain only the most recent model per engine. A new configuration must
// never silently reuse a recognizer with different endpoint thresholds.
type ModelCache<K, M> = Mutex<Option<(K, Arc<M>)>>;

fn cached<K: Eq, M>(
    cache: &ModelCache<K, M>,
    key: K,
    build: impl FnOnce() -> Result<M>,
) -> Result<Arc<M>> {
    let mut current = cache.lock().unwrap();
    if let Some((active, model)) = &*current
        && *active == key
    {
        return Ok(model.clone());
    }
    let model = Arc::new(build()?);
    *current = Some((key, model.clone()));
    Ok(model)
}

/// Streaming speech recognition output produced by an [`AsrEngine`].
#[derive(Debug, Clone)]
pub enum AsrOutput {
    /// Unfinalized in-progress hypothesis (`is_final = false`), keyed by `utterance_id`.
    Interim {
        utterance_id: String,
        text: String,
        start_ms: i64,
        end_ms: i64,
    },
    /// Finalized utterance ready to persist to SQLite (`is_final = true`).
    Final {
        utterance_id: String,
        text: String,
        start_ms: i64,
        end_ms: i64,
    },
}

/// Thread-safe event sink passed to [`AsrEngine`] implementations.
pub type AsrSink = Arc<dyn Fn(AsrOutput) + Send + Sync>;

/// Unified Speech Recognition Engine trait (SPEC §5.3).
pub trait AsrEngine: Send + Sync {
    /// Initializes the recognizer for `sample_rate` Hz mono audio.
    fn start(&mut self, _sample_rate: u32) -> Result<()> {
        Ok(())
    }
    /// Feeds a chunk of 16kHz mono normalized `f32` PCM samples.
    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()>;

    /// The recorder already owns the float block and has quantized it for disk.
    /// Local and cloud workers can take the appropriate representation directly.
    fn push_recorded(&mut self, samples: Vec<f32>, _pcm: &[i16]) -> Result<()> {
        self.push_pcm(&samples)
    }
    /// Flushes any pending utterance and tears down the recognizer.
    fn finish(&mut self) -> Result<()>;
}

#[cfg(test)]
mod properties;
