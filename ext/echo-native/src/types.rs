//! Data transfer objects and event payloads shared between Rust and TSX.

use std::collections::HashMap;

use echo_asr_provider::CloudSettingInput;
use nsh_core::element::{JsHost, JsIn, JsOwned, JsValue, PropEnum, PropError, TsTypes};
use nsh_core::prelude::JsObject;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A map sent across the native bridge as a JavaScript record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SettingsMap<T>(pub HashMap<String, T>);

impl<T: JsValue + Serialize + DeserializeOwned> JsValue for SettingsMap<T> {
    fn ts_type(types: &mut TsTypes) -> String {
        format!("Record<string, {}>", T::ts_type(types))
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let json = Value::from_js(value)?;
        serde_json::from_value(json).map_err(|err| PropError(err.to_string()))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let json = serde_json::to_value(self).map_err(|err| PropError(err.to_string()))?;
        json.to_js(host)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "camelCase")]
pub enum CloudSettingInputDto {
    Text,
    Password,
    Url,
    Number,
}

impl From<CloudSettingInput> for CloudSettingInputDto {
    fn from(input: CloudSettingInput) -> Self {
        match input {
            CloudSettingInput::Text => Self::Text,
            CloudSettingInput::Password => Self::Password,
            CloudSettingInput::Url => Self::Url,
            CloudSettingInput::Number => Self::Number,
        }
    }
}

macro_rules! dto {
    ($($(#[$meta:meta])* struct $name:ident $body:tt)*) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
            #[serde(rename_all = "camelCase")]
            pub struct $name $body
        )*
    };
}

macro_rules! event_dto {
    ($($name:ident $body:tt)*) => {
        $(
            #[derive(Debug, Clone, Serialize)]
            #[serde(rename_all = "camelCase")]
            pub struct $name $body
        )*
    };
}

dto! {
    struct AppConfig {
        pub theme: String,
        pub hud_size: String,
        pub hud_solid: bool,
        pub hud_translucent_opacity: Option<u16>,
        pub final_caption_color: Option<String>,
        pub pending_caption_color: Option<String>,
        pub keep_in_background: bool,
        pub auto_launch: bool,
        pub input_source: String,
        pub mic_device: String,
        pub mic_noise_suppression: bool,
        pub auto_gain: bool,
        pub mic_volume: u16,
        pub system_volume: u16,
        pub echo_cancellation: Option<bool>,
        pub audio_codec: String,
        pub asr_mode: String,
        pub local_model: String,
        pub vad_silence_ms: u32,
        pub cloud_provider: String,
        pub cloud_endpoint: String,
        pub cloud_api_key: String,
        pub cloud_plugin_settings: SettingsMap<SettingsMap<String>>,
    }

    struct SessionSummary {
        pub id: String,
        pub title: String,
        pub source_type: String,
        pub status: String,
        pub codec: String,
        pub asr_provider: String,
        pub audio_path: String,
        pub audio_byte_size: i64,
        pub started_at: i64,
        pub ended_at: Option<i64>,
        pub duration_ms: i64,
        pub segment_count: u32,
        pub bookmark_count: u32,
    }

    struct SegmentDto {
        pub id: i64,
        pub session_id: String,
        pub start_ms: i64,
        pub end_ms: i64,
        pub text: String,
        pub speaker: Option<String>,
        pub is_final: bool,
        pub is_bookmarked: bool,
        pub created_at: i64,
    }

    struct SearchHitDto {
        pub session_id: String,
        pub session_title: String,
        pub segment_id: i64,
        pub start_ms: i64,
        pub end_ms: i64,
        pub text: String,
        pub is_bookmarked: bool,
    }

    struct ArchivePage {
        pub sessions: Vec<SessionSummary>,
        pub hits: Vec<SearchHitDto>,
    }

    struct AudioDeviceDto {
        pub id: String,
        pub name: String,
        pub is_default: bool,
        pub is_monitor: bool,
    }

    struct AudioTestStatusDto {
        pub device_name: String,
        pub sample_rate: u32,
        pub channels: u16,
        pub permission: String,
        pub warning_badge: Option<String>,
        pub warning_message: Option<String>,
    }

    struct StorageStatsDto {
        pub data_dir: String,
        pub audio_bytes: i64,
        pub db_bytes: i64,
        pub model_bytes: i64,
        pub total_bytes: i64,
        pub session_count: u32,
        pub segment_count: u32,
    }

    struct ExportPreviewDto {
        pub content: String,
        pub segment_count: u32,
        pub char_count: u32,
    }

    struct LocalModelDto {
        pub id: String,
        pub name: String,
        pub description: String,
        pub size_label: String,
        pub downloaded: bool,
        pub active: bool,
        pub path: String,
    }

    struct CloudPluginDto {
        pub name: String,
        pub fields: Vec<CloudSettingFieldDto>,
    }

    struct CloudSettingFieldDto {
        pub key: String,
        pub label: String,
        pub placeholder: String,
        pub input_type: CloudSettingInputDto,
        pub required: bool,
    }

    struct CloudTestResultDto {
        pub ok: bool,
        pub latency_ms: u32,
        pub message: String,
    }

    struct InitResultDto {
        pub config: AppConfig,
        pub recovered_sessions: Vec<String>,
        pub storage: StorageStatsDto,
        pub devices: Vec<AudioDeviceDto>,
        pub system_audio_status: String,
        pub cloud_plugins: Vec<CloudPluginDto>,
    }

    #[derive(Default)]
    struct StartSessionRequest {
        pub title: Option<String>,
        pub source_type: Option<String>,
        pub mic_device: Option<String>,
        pub mic_noise_suppression: Option<bool>,
        pub auto_gain: Option<bool>,
        pub mic_volume: Option<u16>,
        pub system_volume: Option<u16>,
        pub echo_cancellation: Option<bool>,
        pub codec: Option<String>,
        pub asr_mode: Option<String>,
        pub local_model: Option<String>,
        pub vad_silence_ms: Option<u32>,
        pub cloud_provider: Option<String>,
        pub cloud_endpoint: Option<String>,
        pub cloud_api_key: Option<String>,
        pub cloud_api_secret: Option<String>,
        pub cloud_plugin_settings: Option<SettingsMap<String>>,
        pub simulate_input: Option<bool>,
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            hud_size: "md".into(),
            hud_solid: false,
            hud_translucent_opacity: None,
            final_caption_color: None,
            pending_caption_color: None,
            keep_in_background: true,
            auto_launch: false,
            input_source: "mic".into(),
            mic_device: "default".into(),
            mic_noise_suppression: false,
            auto_gain: true,
            mic_volume: 100,
            system_volume: 100,
            echo_cancellation: None,
            audio_codec: "FLAC 16kHz".into(),
            asr_mode: "local".into(),
            local_model: "sensevoice".into(),
            vad_silence_ms: 800,
            cloud_provider: "FunASR WS".into(),
            cloud_endpoint: "wss://dashscope.aliyuncs.com/api-ws/v1/inference".into(),
            cloud_api_key: String::new(),
            cloud_plugin_settings: SettingsMap(HashMap::new()),
        }
    }
}

impl StartSessionRequest {
    pub(crate) fn with_defaults(
        mut self,
        mut cfg: AppConfig,
        is_plugin: impl FnOnce(&str) -> bool,
    ) -> Self {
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
        if is_plugin(provider) {
            let mut settings = cfg
                .cloud_plugin_settings
                .0
                .remove(provider)
                .map(|map| map.0)
                .unwrap_or_default();
            settings.extend(crate::asr::cloud::legacy_settings(
                self.cloud_endpoint.take(),
                self.cloud_api_key.take(),
                self.cloud_api_secret.take(),
            ));
            if let Some(overrides) = self.cloud_plugin_settings.take() {
                settings.extend(overrides.0);
            }
            self.cloud_plugin_settings = Some(SettingsMap(settings));
        } else if crate::asr::cloud::is_builtin_cloud_provider(provider) {
            self.cloud_plugin_settings = None;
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
    pub topic: &'static str,
    pub json: String,
}

event_dto! {
    AudioTestLevelEvent {
        pub level: f64,
        pub peak: f64,
        pub db: f64,
        pub has_signal: bool,
        pub elapsed_ms: i64,
        pub warning_badge: Option<String>,
        pub warning_message: Option<String>,
    }
    AudioLevelEvent { pub session_id: String, pub level: f64, pub elapsed_ms: i64 }
    TranscriptInterimEvent { pub utterance_id: String, pub session_id: String, pub text: String, pub start_ms: i64, pub end_ms: i64, pub is_final: bool }
    TranscriptFinalEvent { pub utterance_id: String, pub segment: SegmentDto }
    SessionStateEvent { pub session_id: String, pub state: String, pub message: Option<String> }
    PlaybackProgressEvent {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub request_id: Option<i64>,
        pub session_id: String,
        pub current_ms: i64,
        pub duration_ms: i64,
        pub is_playing: bool,
    }
}
