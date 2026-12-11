//! Shared interface for streaming cloud transcription providers.

use std::{collections::HashMap, sync::Mutex};

use anyhow::{Result, ensure};

static PROVIDERS: Mutex<Vec<&'static dyn CloudAsrProvider>> = Mutex::new(Vec::new());

/// Returns the registered cloud engines in registration order.
pub fn providers() -> Vec<&'static dyn CloudAsrProvider> {
    PROVIDERS.lock().unwrap().clone()
}

/// Finds the engine with the name stored in the recording settings.
pub fn provider(name: &str) -> Option<&'static dyn CloudAsrProvider> {
    PROVIDERS
        .lock()
        .unwrap()
        .iter()
        .copied()
        .find(|entry| entry.name() == name)
}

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

/// Values entered for one cloud engine, keyed by its declared field names.
pub type CloudSettings = HashMap<String, String>;

/// Metadata for one field in the provider's settings form.
pub struct CloudSettingField {
    pub key: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub input_type: CloudSettingInput,
    pub required: bool,
}

/// The kind of input control for a cloud setting.
#[derive(Clone, Copy)]
pub enum CloudSettingInput {
    Text,
    Password,
    Url,
    Number,
}

/// An available cloud engine.
pub trait CloudAsrProvider: Sync {
    /// Name stored in the recording settings and shown to the user.
    fn name(&self) -> &'static str;

    /// Fields shown in the settings form, in display order.
    fn settings_fields(&self) -> &'static [CloudSettingField];

    /// Registers the engine during application initialization.
    fn init(&'static self) -> Result<()>
    where
        Self: Sized,
    {
        let name = self.name();
        let mut providers = PROVIDERS.lock().unwrap();
        ensure!(
            !providers.iter().any(|entry| entry.name() == name),
            "cloud ASR provider already registered: {name}"
        );
        providers.push(self);
        Ok(())
    }

    /// Validates settings before any background work starts.
    fn configure(
        &self,
        settings: &CloudSettings,
        sample_rate: u32,
    ) -> Result<Box<dyn CloudAsrSession>>;
}

/// The settings and state for one recording or connection test.
pub trait CloudAsrSession: Send {
    /// Opens a test connection without sending audio.
    fn test(&self) -> Result<()>;

    /// Streams available audio and emits subtitles until the input finishes or the connection fails.
    fn run(
        self: Box<Self>,
        next_audio: &mut dyn FnMut() -> AudioInput,
        on_subtitle: &mut dyn FnMut(Subtitle),
    ) -> Result<()>;
}
