//! Shared interface for streaming cloud transcription providers.

use anyhow::Result;

/// The next available input from the recording.
pub enum AudioInput {
    /// Signed 16-bit little-endian mono PCM at the configured sample rate.
    Pcm(Vec<u8>),
    /// The recording is open and has no new samples yet.
    Pending,
    /// The recording ended. Flush any pending transcription before returning.
    Finish,
}

/// One intermediate or final subtitle on the recording timeline.
#[derive(Debug)]
pub struct Subtitle {
    pub utterance_id: String,
    pub text: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub is_final: bool,
}

/// A cloud engine configured for one recording or connection test.
pub trait CloudAsrProvider: Sized + Send + 'static {
    /// Name stored in the recording settings and shown to the user.
    const NAME: &'static str;

    /// Validates settings before any background work starts.
    fn configure(endpoint: &str, api_key: &str, api_secret: &str, sample_rate: u32)
    -> Result<Self>;

    /// Opens a test connection without sending audio.
    fn test(&self) -> Result<()>;

    /// Streams available audio and emits subtitles until the input finishes or the connection fails.
    fn run(
        self,
        next_audio: impl FnMut() -> AudioInput,
        on_subtitle: impl FnMut(Subtitle),
    ) -> Result<()>;
}
