//! Unified `AsrEngine` trait and speech-to-text pipeline abstractions.

pub mod cloud;
// The optional crate formats its own source and may be absent from this checkout.
#[cfg(echo_iflytek)]
#[rustfmt::skip]
#[path = "../../../../crates/iflytek/src/echo_asr_plugin.rs"]
mod iflytek;
pub mod local;
pub mod paraformer;
pub mod sensevoice;
pub mod vad;
pub mod worker;

use std::sync::Arc;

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
    fn start(&mut self, sample_rate: u32) -> Result<()>;
    /// Feeds a chunk of 16kHz mono normalized `f32` PCM samples.
    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()>;
    /// Flushes any pending utterance and tears down the recognizer.
    fn finish(&mut self) -> Result<()>;
}
