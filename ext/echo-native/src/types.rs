//! Data transfer objects and event payloads shared between Rust and TSX.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

/// Persistent user configuration stored in `<app_data_dir>/config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    /// UI color theme (`"dark"` or `"light"`).
    pub theme: String,
    /// Floating HUD font size (`"sm"`, `"md"`, or `"lg"`).
    pub hud_size: String,
    /// Whether the floating HUD uses a solid background instead of translucent material.
    pub hud_solid: bool,
    /// Custom background opacity for the translucent HUD, as a percentage.
    pub hud_translucent_opacity: Option<u16>,
    /// Optional custom hex color for finalized captions (`is_final = true`).
    pub final_caption_color: Option<String>,
    /// Optional custom hex color for unfinalized captions (`is_final = false`).
    pub pending_caption_color: Option<String>,
    /// Keep running in the system tray when closing the main window.
    pub keep_in_background: bool,
    /// Launch automatically when logging in.
    pub auto_launch: bool,
    /// Default capture source (`"mic"` or `"mixed"`).
    pub input_source: String,
    /// Preferred microphone device ID (`"default"` or hardware name).
    pub mic_device: String,
    /// Enable GTCRN noise suppression on the microphone.
    pub mic_noise_suppression: bool,
    /// Automatically level microphone speech and playback before manual trims.
    pub auto_gain: bool,
    /// Recording gain percentages. Zero mutes a track, 100 is unity.
    pub mic_volume: u16,
    pub system_volume: u16,
    /// Echo cancellation preference. None enables it automatically for mixed recordings.
    pub echo_cancellation: Option<bool>,
    /// Single-session audio codec (`"FLAC 16kHz"`, `"OGG Vorbis"`, or `"WAV 16kHz"`).
    pub audio_codec: String,
    /// ASR engine mode (`"local"` or `"cloud"`).
    pub asr_mode: String,
    /// Active local ASR model identifier (`"sensevoice"` or `"paraformer"`).
    pub local_model: String,
    /// VAD silence duration in milliseconds before finalizing a segment (400..1500).
    pub vad_silence_ms: u32,
    /// Cloud streaming ASR provider selected in Settings.
    pub cloud_provider: String,
    /// Cloud streaming WebSocket endpoint URL.
    pub cloud_endpoint: String,
    /// Cloud streaming API key or token.
    pub cloud_api_key: String,
    /// NVR-APP IST WebSocket endpoint, kept separate from the other providers.
    pub iflytek_endpoint: Option<String>,
    /// Optional legacy IST V2 API key.
    pub iflytek_api_key: Option<String>,
    /// Optional legacy IST V2 signing secret.
    pub iflytek_api_secret: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: "dark".to_owned(),
            hud_size: "md".to_owned(),
            hud_solid: false,
            hud_translucent_opacity: None,
            final_caption_color: None,
            pending_caption_color: None,
            keep_in_background: true,
            auto_launch: false,
            input_source: "mic".to_owned(),
            mic_device: "default".to_owned(),
            mic_noise_suppression: false,
            auto_gain: true,
            mic_volume: 100,
            system_volume: 100,
            echo_cancellation: None,
            audio_codec: "FLAC 16kHz".to_owned(),
            asr_mode: "local".to_owned(),
            local_model: "sensevoice".to_owned(),
            vad_silence_ms: 800,
            cloud_provider: "FunASR WS".to_owned(),
            cloud_endpoint: "wss://dashscope.aliyuncs.com/api-ws/v1/inference".to_owned(),
            cloud_api_key: String::new(),
            iflytek_endpoint: None,
            iflytek_api_key: None,
            iflytek_api_secret: None,
        }
    }
}

/// Summary metadata for a recorded session row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    /// Unique session ID.
    pub id: String,
    /// Display title (editable by the user).
    pub title: String,
    /// Audio source type (`"mic"`, `"system"`, or `"mixed"`).
    pub source_type: String,
    /// Session lifecycle status (`"recording"`, `"paused"`, `"completed"`, or `"recovered"`).
    pub status: String,
    /// Audio encoding label (`"FLAC 16kHz"`, `"WAV 16kHz"`, `"OGG Vorbis"`).
    pub codec: String,
    /// ASR provider used during capture.
    pub asr_provider: String,
    /// Audio file path relative to `<app_data_dir>`.
    pub audio_path: String,
    /// Audio file size in bytes.
    pub audio_byte_size: i64,
    /// Unix timestamp in milliseconds when the session started.
    pub started_at: i64,
    /// Unix timestamp in milliseconds when the session ended, if finished.
    pub ended_at: Option<i64>,
    /// Total effective audio duration in milliseconds.
    pub duration_ms: i64,
    /// Total finalized transcript segments in this session.
    pub segment_count: u32,
    /// Number of bookmarked segments in this session.
    pub bookmark_count: u32,
}

/// A single transcript segment stored in SQLite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct SegmentDto {
    /// Auto-incrementing segment ID.
    pub id: i64,
    /// Parent session ID.
    pub session_id: String,
    /// Offset from session start in milliseconds.
    pub start_ms: i64,
    /// Offset of segment end in milliseconds.
    pub end_ms: i64,
    /// Recognized transcript text.
    pub text: String,
    /// Optional source tag (`"mic"` or `"system"`).
    pub speaker: Option<String>,
    /// Whether this segment is finalized (`true`) or interim (`false`).
    pub is_final: bool,
    /// Whether the user bookmarked this segment.
    pub is_bookmarked: bool,
    /// Unix timestamp in milliseconds when persisted.
    pub created_at: i64,
}

/// A full-text search hit across historical transcript segments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct SearchHitDto {
    /// Session ID containing the match.
    pub session_id: String,
    /// Session title containing the match.
    pub session_title: String,
    /// Matched segment ID.
    pub segment_id: i64,
    /// Segment start offset in milliseconds.
    pub start_ms: i64,
    /// Segment end offset in milliseconds.
    pub end_ms: i64,
    /// Matched segment text.
    pub text: String,
    /// Whether the matched segment is bookmarked.
    pub is_bookmarked: bool,
}

/// Sidebar and transcript results from the same SQLite read transaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ArchivePage {
    pub sessions: Vec<SessionSummary>,
    pub hits: Vec<SearchHitDto>,
}

/// Available audio capture device reported by `cpal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceDto {
    /// Device identifier used when opening a stream.
    pub id: String,
    /// Human-readable device name.
    pub name: String,
    /// Whether this is the system's default input device.
    pub is_default: bool,
    /// Whether this device is a loopback / monitor source for system audio.
    pub is_monitor: bool,
}

/// Active hardware metadata & permission status returned when starting a live audio input test.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct AudioTestStatusDto {
    /// Resolved input device name.
    pub device_name: String,
    /// Hardware sample rate in Hz.
    pub sample_rate: u32,
    /// Hardware channel count.
    pub channels: u16,
    /// Permission status (`"authorized"`, `"no_usage_description"`).
    pub permission: String,
    /// Short badge label for any active hardware/permission issue (e.g. `"合盖已断麦"`).
    pub warning_badge: Option<String>,
    /// Detailed actionable diagnostic message when an issue is detected.
    pub warning_message: Option<String>,
}

/// Real-time input meter event emitted (~20Hz) while running an audio input test.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTestLevelEvent {
    /// Normalized RMS meter level `[0.0, 1.0]`.
    pub level: f64,
    /// Normalized peak amplitude `[0.0, 1.0]` inside the window.
    pub peak: f64,
    /// Signal level in decibels (`[-96.0, 0.0]`).
    pub db: f64,
    /// Whether any non-zero audio sample was observed in this window.
    pub has_signal: bool,
    /// Elapsed test duration in milliseconds.
    pub elapsed_ms: i64,
    /// Short badge label for any active hardware/permission issue, if present.
    pub warning_badge: Option<String>,
    /// Detailed actionable diagnostic message, if present.
    pub warning_message: Option<String>,
}

/// Disk usage breakdown inside `<app_data_dir>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct StorageStatsDto {
    /// Resolved application data directory path.
    pub data_dir: String,
    /// Total bytes used by audio recordings.
    pub audio_bytes: i64,
    /// Total bytes used by SQLite database + WAL/SHM files.
    pub db_bytes: i64,
    /// Total bytes used by local ASR models.
    pub model_bytes: i64,
    /// Sum of audio, database, and model bytes.
    pub total_bytes: i64,
    /// Number of stored sessions.
    pub session_count: u32,
    /// Number of stored transcript segments.
    pub segment_count: u32,
}

/// Rendered export preview payload for MD / SRT / TXT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ExportPreviewDto {
    /// Formatted export string.
    pub content: String,
    /// Number of segments exported.
    pub segment_count: u32,
    /// Character count of the exported output.
    pub char_count: u32,
}

/// Local offline ASR model status entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelDto {
    /// Model identifier (`"sensevoice"` or `"paraformer"`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Short capability description.
    pub description: String,
    /// Estimated footprint label.
    pub size_label: String,
    /// Whether model weights exist on disk under `<app_data_dir>/models/`.
    pub downloaded: bool,
    /// Whether this model is currently selected.
    pub active: bool,
    /// Directory path where model weights are looked up.
    pub path: String,
}

/// Result of testing a cloud WebSocket ASR endpoint handshake.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct CloudTestResultDto {
    /// Whether the WebSocket handshake succeeded.
    pub ok: bool,
    /// Round-trip connection latency in milliseconds.
    pub latency_ms: u32,
    /// Diagnostic message.
    pub message: String,
}

/// Initialization bundle returned when the TSX layer boots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct InitResultDto {
    /// Loaded user configuration.
    pub config: AppConfig,
    /// IDs of crashed sessions that were automatically recovered on startup.
    pub recovered_sessions: Vec<String>,
    /// Current disk usage statistics.
    pub storage: StorageStatsDto,
    /// Available input audio devices.
    pub devices: Vec<AudioDeviceDto>,
    /// Human-readable status of system audio loopback support on this OS.
    pub system_audio_status: String,
    /// Name supplied by the optional cloud provider when it is available.
    pub optional_cloud_provider: Option<String>,
}

/// Parameters for starting a new recording session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct StartSessionRequest {
    /// Optional custom session title; auto-generated from current time when omitted.
    pub title: Option<String>,
    /// Source type (`"mic"` or `"mixed"`).
    pub source_type: Option<String>,
    /// Optional specific microphone device ID.
    pub mic_device: Option<String>,
    /// Override the configured microphone noise suppression.
    pub mic_noise_suppression: Option<bool>,
    /// Override the saved automatic gain and recording levels for this session.
    pub auto_gain: Option<bool>,
    pub mic_volume: Option<u16>,
    pub system_volume: Option<u16>,
    /// Override the configured echo cancellation preference for this session.
    pub echo_cancellation: Option<bool>,
    /// Optional codec override (`"FLAC 16kHz"`, `"WAV 16kHz"`, `"OGG Vorbis"`).
    pub codec: Option<String>,
    /// Optional ASR mode override (`"local"` or `"cloud"`).
    pub asr_mode: Option<String>,
    /// Optional local model override.
    pub local_model: Option<String>,
    /// Optional VAD silence threshold override in milliseconds.
    pub vad_silence_ms: Option<u32>,
    /// Optional cloud provider override.
    pub cloud_provider: Option<String>,
    /// Optional cloud endpoint override.
    pub cloud_endpoint: Option<String>,
    /// Optional cloud API key override.
    pub cloud_api_key: Option<String>,
    /// Optional legacy IST V2 signing secret override.
    pub cloud_api_secret: Option<String>,
    /// When `true`, synthesize deterministic simulated test audio/ASR input instead of opening hardware mic (used in headless tests).
    pub simulate_input: Option<bool>,
}

impl StartSessionRequest {
    pub(crate) fn with_defaults(mut self, cfg: AppConfig, optional: Option<&str>) -> Self {
        self.source_type.get_or_insert(cfg.input_source);
        self.mic_device.get_or_insert(cfg.mic_device);
        self.mic_noise_suppression
            .get_or_insert(cfg.mic_noise_suppression);
        self.auto_gain.get_or_insert(cfg.auto_gain);
        self.mic_volume.get_or_insert(cfg.mic_volume);
        self.system_volume.get_or_insert(cfg.system_volume);
        self.echo_cancellation = self.echo_cancellation.or(cfg.echo_cancellation);
        self.codec.get_or_insert(cfg.audio_codec);
        self.asr_mode.get_or_insert(cfg.asr_mode);
        self.local_model.get_or_insert(cfg.local_model);
        self.vad_silence_ms.get_or_insert(cfg.vad_silence_ms);
        let provider = self.cloud_provider.get_or_insert(cfg.cloud_provider);
        if optional == Some(provider.as_str()) {
            self.cloud_endpoint = self.cloud_endpoint.or(cfg.iflytek_endpoint);
            self.cloud_api_key = self.cloud_api_key.or(cfg.iflytek_api_key);
            self.cloud_api_secret = self.cloud_api_secret.or(cfg.iflytek_api_secret);
        } else {
            self.cloud_endpoint.get_or_insert(cfg.cloud_endpoint);
            self.cloud_api_key.get_or_insert(cfg.cloud_api_key);
        }
        self
    }

    pub(crate) fn provider_name(&self) -> &str {
        if self.asr_mode.as_deref() == Some("cloud") {
            self.cloud_provider.as_deref().unwrap_or("FunASR WS")
        } else if self.local_model.as_deref() == Some("paraformer") {
            "sherpa-onnx (Paraformer)"
        } else {
            "sherpa-onnx (SenseVoice)"
        }
    }
}

/// Envelope delivered to `EchoNative.on(event, listener)`.
#[derive(Debug, Clone)]
pub struct NativeEvent {
    /// Topic name (`"audio_level"`, `"transcript_interim"`, `"transcript_final"`, `"session_state"`, `"playback_progress"`).
    pub topic: &'static str,
    /// JSON-serialized payload with camelCase fields.
    pub json: String,
}

/// Audio levels delivered to the recording meters.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioLevelEvent {
    pub session_id: String,
    /// Normalized RMS level `[0.0, 1.0]`.
    pub level: f64,
    /// Elapsed recording duration in milliseconds.
    pub elapsed_ms: i64,
}

/// Interim transcript event serialized with camelCase keys.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptInterimEvent {
    /// Stable utterance ID for in-place correction.
    pub utterance_id: String,
    /// Session ID.
    pub session_id: String,
    /// Interim transcript text.
    pub text: String,
    /// Start offset in milliseconds.
    pub start_ms: i64,
    /// End offset in milliseconds.
    pub end_ms: i64,
    /// Always `false`.
    pub is_final: bool,
}

/// Final transcript event serialized with camelCase keys.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptFinalEvent {
    /// Utterance ID.
    pub utterance_id: String,
    /// Persisted segment.
    pub segment: SegmentDto,
}

/// Session state event serialized with camelCase keys.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStateEvent {
    /// Session ID.
    pub session_id: String,
    /// State (`"recording"`, `"paused"`, `"stopped"`, or `"error"`).
    pub state: String,
    /// Optional message.
    pub message: Option<String>,
}

/// Playback progress event serialized with camelCase keys.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackProgressEvent {
    /// Echoes the caller's request token, including after a stream is reused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<i64>,
    /// Session ID.
    pub session_id: String,
    /// Current playhead position in milliseconds.
    pub current_ms: i64,
    /// Total duration in milliseconds.
    pub duration_ms: i64,
    /// Whether playback is currently active.
    pub is_playing: bool,
}
