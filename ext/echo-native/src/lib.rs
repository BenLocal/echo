//! Native audio capture, ASR pipeline, SQLite WAL + FTS5 storage, and Symphonia playback engine for Echo.

pub mod asr;
pub mod audio;
pub mod config;
pub mod db;
pub mod export;
pub mod player;
pub mod types;

use anyhow::{Context as _, ensure};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nsh_core::file_dialog::{FileFilter, SaveDialog};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::asr::cloud::{legacy_settings, test_cloud_connection};
use crate::asr::local::list_local_models;
use crate::audio::capture::{AudioTestController, EventEmitter, RecordingController};
use crate::audio::devices::{list_input_devices, system_audio_status};
use crate::audio::writer::recover_unfinished_sessions;
use crate::config::{load_config, resolve_data_dir, save_config};
use crate::db::{Database, now_unix_ms};
use crate::export::{format_export, write_export_file};
use crate::player::PlayerController;
use crate::types::{
    AppConfig, ArchivePage, AudioDeviceDto, AudioTestStatusDto, CloudPluginDto,
    CloudSettingFieldDto, CloudTestResultDto, ExportPreviewDto, InitResultDto, LocalModelDto,
    NativeEvent, SearchHitDto, SegmentDto, SessionSummary, SettingsMap, StartSessionRequest,
    StorageStatsDto,
};

type SubscriberMap = Arc<Mutex<HashMap<u64, (String, async_channel::Sender<String>)>>>;

struct EchoRuntime {
    data_dir: PathBuf,
    db: Arc<Database>,
    config: Mutex<AppConfig>,
    recording: Mutex<Option<RecordingController>>,
    draining: Mutex<HashSet<String>>,
    audio_test: Mutex<Option<AudioTestController>>,
    player: PlayerController,
    emitter: EventEmitter,
    subscribers: SubscriberMap,
    next_sub_id: AtomicU64,
    recovered_sessions: Mutex<Vec<String>>,
}

fn runtime() -> anyhow::Result<Arc<EchoRuntime>> {
    static RUNTIME: Mutex<Option<Arc<EchoRuntime>>> = Mutex::new(None);
    let mut slot = RUNTIME.lock().unwrap();
    if let Some(rt) = &*slot {
        return Ok(rt.clone());
    }
    let rt = Arc::new(EchoRuntime::open(resolve_data_dir()?)?);
    *slot = Some(rt.clone());
    Ok(rt)
}

// All blocking work and error conversion for the NSH boundary lives here.
async fn with_runtime<T: Send + 'static>(
    run: impl FnOnce(&EchoRuntime) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    blocking(move || run(runtime()?.as_ref()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

impl From<&AppConfig> for audio::mixer::MixSettings {
    fn from(config: &AppConfig) -> Self {
        Self {
            auto_gain: config.auto_gain,
            mic: config.mic_volume,
            system: config.system_volume,
        }
    }
}

struct DrainGuard<'a> {
    draining: &'a Mutex<HashSet<String>>,
    id: String,
}

impl Drop for DrainGuard<'_> {
    fn drop(&mut self) {
        self.draining.lock().unwrap().remove(&self.id);
    }
}

impl EchoRuntime {
    fn open(data_dir: PathBuf) -> anyhow::Result<Self> {
        asr::init_cloud_plugins().map_err(anyhow::Error::msg)?;
        let db = Arc::new(Database::open(&data_dir)?);
        let config = Mutex::new(load_config(&data_dir)?);
        let recovered = recover_unfinished_sessions(&data_dir, &db).unwrap_or_default();
        let subscribers: SubscriberMap = Arc::default();
        let listeners = subscribers.clone();
        let emitter: EventEmitter = Arc::new(move |ev: NativeEvent| {
            listeners
                .lock()
                .unwrap()
                .retain(|_, (topic, tx)| topic != ev.topic || tx.try_send(ev.json.clone()).is_ok());
        });
        Ok(Self {
            data_dir,
            db,
            config,
            recording: Mutex::new(None),
            draining: Mutex::default(),
            audio_test: Mutex::new(None),
            player: PlayerController::new(emitter.clone()),
            emitter,
            subscribers,
            next_sub_id: AtomicU64::new(1),
            recovered_sessions: Mutex::new(recovered),
        })
    }

    fn session(&self, id: &str) -> anyhow::Result<SessionSummary> {
        self.db.get_session(id)?.context("session not found")
    }

    fn start(&self, request: StartSessionRequest) -> anyhow::Result<SessionSummary> {
        let mut current = self.recording.lock().unwrap();
        self.audio_test.lock().unwrap().take();
        if let Some(prev) = current.take() {
            prev.stop(&self.db, &self.emitter)?;
        }
        self.player.stop();
        let req = request.with_defaults(self.config.lock().unwrap().clone(), |name| {
            echo_asr_provider::provider(name).is_some()
        });
        let id = format!("sess_{}", Uuid::new_v4().simple());
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("实时录音");
        let codec = audio::writer::recording_codec(req.codec.as_deref());
        self.db.create_session(
            &id,
            title,
            req.source_type.as_deref().unwrap_or("mic"),
            "recording",
            codec,
            req.provider_name(),
            &audio::writer::audio_path(&id, codec),
            now_unix_ms(),
        )?;
        match RecordingController::start(
            &self.data_dir,
            self.db.clone(),
            self.emitter.clone(),
            &req,
            id.clone(),
        ) {
            Ok(ctrl) => {
                *current = Some(ctrl);
                self.session(&id)
            }
            Err(err) => {
                self.db.delete_session(&id)?;
                audio::writer::discard_parts(&self.data_dir, id.as_str());
                Err(err)
            }
        }
    }

    fn pause_recording(&self, id: &str, paused: bool) -> anyhow::Result<()> {
        let recording = self.recording.lock().unwrap();
        let ctrl = recording
            .as_ref()
            .filter(|r| r.session_id == id)
            .context("recording session not active")?;
        ctrl.set_paused(paused, &self.db, &self.emitter)
    }

    fn stop(&self, id: &str) -> anyhow::Result<SessionSummary> {
        let mut recording = self.recording.lock().unwrap();
        if let Some(ctrl) = recording.take_if(|r| r.session_id == id) {
            if !ctrl.cloud {
                return ctrl.stop(&self.db, &self.emitter);
            }
            // Cloud connections are independent. Keep the old session protected
            // from deletion without holding the microphone lock during network I/O.
            self.draining.lock().unwrap().insert(id.to_owned());
            let _guard = DrainGuard {
                draining: &self.draining,
                id: id.to_owned(),
            };
            ctrl.stop_with_release(&self.db, &self.emitter, || drop(recording))
        } else {
            ensure!(!self.draining.lock().unwrap().contains(id), "转写尚未完成");
            self.session(id)
        }
    }

    fn delete(&self, id: &str) -> anyhow::Result<bool> {
        let recording = self.recording.lock().unwrap();
        ensure!(
            !recording.as_ref().is_some_and(|r| r.session_id == id),
            "请先停止当前录音后再删除会话"
        );
        ensure!(
            !self.draining.lock().unwrap().contains(id),
            "请等待最后一句转写完成"
        );
        self.player.stop();
        let Some(rel) = self.db.delete_session(id)? else {
            return Ok(false);
        };
        let _ = std::fs::remove_file(self.data_dir.join(rel));
        audio::writer::discard_parts(&self.data_dir, id);
        Ok(true)
    }

    fn subscribe(&self, topic: String, tx: async_channel::Sender<String>) -> u64 {
        let id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        self.subscribers.lock().unwrap().insert(id, (topic, tx));
        id
    }

    fn init_dto(&self) -> anyhow::Result<InitResultDto> {
        let config = self.config.lock().unwrap().clone();
        preload_sensevoice(&self.data_dir, &config);
        let devices = list_input_devices();
        Ok(InitResultDto {
            config,
            storage: self.db.storage_stats(&self.data_dir)?,
            system_audio_status: system_audio_status(&devices),
            devices,
            recovered_sessions: std::mem::take(&mut *self.recovered_sessions.lock().unwrap()),
            cloud_plugins: echo_asr_provider::providers()
                .into_iter()
                .map(|provider| CloudPluginDto {
                    name: provider.name().to_owned(),
                    fields: provider
                        .settings_fields()
                        .iter()
                        .map(|field| CloudSettingFieldDto {
                            key: field.key.to_owned(),
                            label: field.label.to_owned(),
                            placeholder: field.placeholder.to_owned(),
                            input_type: field.input_type.into(),
                            required: field.required,
                        })
                        .collect(),
                })
                .collect(),
        })
    }

    fn save_config(&self, config: AppConfig) -> anyhow::Result<()> {
        let mut recording = self.recording.lock().unwrap();
        let mut current = self.config.lock().unwrap();
        ensure!(
            config.mic_volume <= 200 && config.system_volume <= 200,
            "录音音量应在 0% 到 200% 之间"
        );
        let mix = audio::mixer::MixSettings::from(&config);
        let mix_changed = mix != (&*current).into();
        let mut change = recording
            .as_mut()
            .filter(|_| current.mic_noise_suppression != config.mic_noise_suppression);
        let next = match change {
            Some(ref mut active) => active.denoising.prepare(config.mic_noise_suppression)?,
            None => None,
        };
        save_config(&self.data_dir, &config)?;
        if current.asr_mode != config.asr_mode || current.local_model != config.local_model {
            preload_sensevoice(&self.data_dir, &config);
        }
        *current = config;
        if let Some(active) = change
            && let Err(err) = active.set_mic_denoiser(next)
        {
            log::warn!("live denoiser update skipped: {err}");
        }
        if mix_changed
            && let Some(active) = recording.as_ref()
            && let Err(err) = active.set_mix(mix)
        {
            log::warn!("live mix update skipped: {err}");
        }
        Ok(())
    }

    fn start_audio_test(&self, mic_device: Option<String>) -> anyhow::Result<AudioTestStatusDto> {
        let mut audio_test = self.audio_test.lock().unwrap();
        audio_test.take();
        let dev = mic_device
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.config.lock().unwrap().mic_device.clone());
        let (ctrl, status) = AudioTestController::start(&dev, self.emitter.clone())?;
        *audio_test = Some(ctrl);
        Ok(status)
    }

    fn waveform(&self, session_id: &str, bins: Option<u32>) -> anyhow::Result<Vec<f64>> {
        let count = bins.unwrap_or(audio::preview::BINS as u32).clamp(16, 512) as usize;
        if let Some(sess) = self.db.get_session(session_id)? {
            let path = self.data_dir.join(sess.audio_path);
            if path.is_file() {
                return self
                    .player
                    .archive_waveform(&path, count, Some((&self.db, session_id)));
            }
        }
        Ok(vec![0.12; count])
    }

    fn play_segment(
        &self,
        session_id: String,
        start_ms: i64,
        rate: Option<f64>,
        request_id: Option<i64>,
    ) -> anyhow::Result<()> {
        let sess = self.session(&session_id)?;
        let audio_path = self.data_dir.join(sess.audio_path);
        ensure!(
            audio_path.is_file(),
            "音频文件不存在: {}",
            audio_path.display()
        );
        self.player.play_with_request(
            session_id,
            audio_path,
            start_ms,
            sess.duration_ms,
            rate.unwrap_or(1.0),
            request_id,
        )
    }

    fn unsubscribe(&self, id: u64) {
        self.subscribers.lock().unwrap().remove(&id);
    }
}

// Keep model I/O off startup and settings requests. If recording begins
// during preload, the shared cache serializes construction of the weights.
fn preload_sensevoice(data_dir: &std::path::Path, config: &AppConfig) {
    if config.asr_mode != "local" || config.local_model != "sensevoice" {
        return;
    }
    let data_dir = data_dir.to_owned();
    if let Err(err) = std::thread::Builder::new()
        .name("echo-sensevoice-preload".into())
        .spawn(move || {
            if let Some(assets) = asr::local::resolve_sensevoice_assets(&data_dir)
                && let Err(err) = asr::sensevoice::SenseVoiceStreamingEngine::preload(&assets)
            {
                log::warn!("SenseVoice preload failed, will retry on recording: {err:#}");
            }
        })
    {
        log::warn!("Cannot start SenseVoice preload: {err}");
    }
}

/// Echo's native audio, ASR, SQLite FTS5, and playback module.
#[module]
pub struct EchoNative;

#[module]
impl EchoNative {
    /// Initializes runtime state and returns startup metadata and config.
    pub async fn init() -> Result<InitResultDto, String> {
        with_runtime(|rt| rt.init_dto()).await
    }

    /// Returns the active application configuration.
    pub async fn get_config() -> Result<AppConfig, String> {
        with_runtime(|rt| Ok(rt.config.lock().unwrap().clone())).await
    }

    /// Persists updated application configuration and pushes live mixer/denoiser changes.
    pub async fn save_config(config: AppConfig) -> Result<(), String> {
        with_runtime(move |rt| rt.save_config(config)).await
    }

    /// Lists available audio input devices.
    pub async fn list_audio_devices() -> Result<Vec<AudioDeviceDto>, String> {
        blocking(|| Ok(list_input_devices()))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Starts the microphone input test meter.
    pub async fn start_audio_test(
        mic_device: Option<String>,
    ) -> Result<AudioTestStatusDto, String> {
        with_runtime(move |rt| rt.start_audio_test(mic_device)).await
    }

    /// Stops any active microphone test meter.
    pub async fn stop_audio_test() -> Result<(), String> {
        with_runtime(|rt| {
            rt.audio_test.lock().unwrap().take();
            Ok(())
        })
        .await
    }

    /// Starts a new recording session with the requested mode and title.
    pub async fn start_session(request: StartSessionRequest) -> Result<SessionSummary, String> {
        with_runtime(move |rt| rt.start(request)).await
    }

    /// Returns the active ASR engine name for a currently recording session.
    pub async fn get_recording_asr_engine(session_id: String) -> Result<Option<String>, String> {
        with_runtime(move |rt| {
            Ok(rt
                .recording
                .lock()
                .unwrap()
                .as_ref()
                .filter(|r| r.session_id == session_id)
                .map(|r| r.asr_engine.clone()))
        })
        .await
    }

    /// Pauses the active recording session.
    pub async fn pause_session(session_id: String) -> Result<(), String> {
        with_runtime(move |rt| rt.pause_recording(&session_id, true)).await
    }

    /// Resumes a paused recording session.
    pub async fn resume_session(session_id: String) -> Result<(), String> {
        with_runtime(move |rt| rt.pause_recording(&session_id, false)).await
    }

    /// Stops a recording session, finalizes audio and ASR tail, and updates storage.
    pub async fn stop_session(session_id: String) -> Result<SessionSummary, String> {
        with_runtime(move |rt| rt.stop(&session_id)).await
    }

    /// Toggles the bookmark state on a transcript segment.
    pub async fn toggle_bookmark(segment_id: i64) -> Result<bool, String> {
        with_runtime(move |rt| rt.db.toggle_bookmark(segment_id)).await
    }

    /// Bookmarks the latest transcript segment in a session.
    pub async fn bookmark_latest(session_id: String) -> Result<Option<i64>, String> {
        with_runtime(move |rt| rt.db.bookmark_latest(&session_id)).await
    }

    /// Lists recorded sessions matching an optional search query and page window.
    pub async fn list_sessions(
        query: Option<String>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<Vec<SessionSummary>, String> {
        with_runtime(move |rt| {
            rt.db
                .list_sessions(query.as_deref(), limit.unwrap_or(200), offset.unwrap_or(0))
        })
        .await
    }

    /// Renames an existing session.
    pub async fn rename_session(session_id: String, title: String) -> Result<bool, String> {
        with_runtime(move |rt| rt.db.rename_session(&session_id, &title)).await
    }

    /// Deletes a single transcript segment by ID.
    pub async fn delete_segment(segment_id: i64) -> Result<bool, String> {
        with_runtime(move |rt| Ok(rt.db.delete_segment(segment_id)?.is_some())).await
    }

    /// Deletes a session and its stored audio when idle and not draining.
    pub async fn delete_session(session_id: String) -> Result<bool, String> {
        with_runtime(move |rt| rt.delete(&session_id)).await
    }

    /// Returns all transcript segments for a session.
    pub async fn get_session_segments(session_id: String) -> Result<Vec<SegmentDto>, String> {
        with_runtime(move |rt| rt.db.get_session_segments(&session_id)).await
    }

    /// Searches sessions and matching snippets for the archive page.
    pub async fn search_archive(query: String) -> Result<ArchivePage, String> {
        with_runtime(move |rt| rt.db.search_archive(&query)).await
    }

    /// Searches transcript segments optionally scoped to one session.
    pub async fn search_segments(
        query: String,
        session_id: Option<String>,
    ) -> Result<Vec<SearchHitDto>, String> {
        with_runtime(move |rt| rt.db.search_segments(&query, session_id.as_deref())).await
    }

    /// Returns normalized waveform peak bins for a session's audio file.
    pub async fn get_waveform(session_id: String, bins: Option<u32>) -> Result<Vec<f64>, String> {
        with_runtime(move |rt| rt.waveform(&session_id, bins)).await
    }

    /// Starts or seeks session audio playback from the given timestamp and speed.
    pub async fn play_segment(
        session_id: String,
        start_ms: i64,
        rate: Option<f64>,
        request_id: Option<i64>,
    ) -> Result<(), String> {
        with_runtime(move |rt| rt.play_segment(session_id, start_ms, rate, request_id)).await
    }

    /// Pauses audio playback.
    pub async fn pause_playback() -> Result<(), String> {
        with_runtime(|rt| {
            rt.player.pause();
            Ok(())
        })
        .await
    }

    /// Resumes paused audio playback.
    pub async fn resume_playback() -> Result<(), String> {
        with_runtime(|rt| {
            rt.player.resume();
            Ok(())
        })
        .await
    }

    /// Seeks active audio playback to a position in milliseconds.
    pub async fn seek_playback(position_ms: i64) -> Result<(), String> {
        with_runtime(move |rt| rt.player.seek(position_ms)).await
    }

    /// Updates audio playback speed multiplier.
    pub async fn set_playback_rate(rate: f64) -> Result<(), String> {
        with_runtime(move |rt| {
            rt.player.set_rate(rate);
            Ok(())
        })
        .await
    }

    /// Updates audio playback output volume.
    pub async fn set_playback_volume(volume: f64) -> Result<(), String> {
        with_runtime(move |rt| {
            rt.player.set_volume(volume);
            Ok(())
        })
        .await
    }

    /// Renders a formatted transcript export preview in memory.
    pub async fn preview_export(
        session_id: String,
        format: String,
    ) -> Result<ExportPreviewDto, String> {
        with_runtime(move |rt| {
            format_export(
                &rt.session(&session_id)?,
                &rt.db.get_session_segments(&session_id)?,
                &format,
            )
        })
        .await
    }

    /// Exports a formatted transcript to the specified file path.
    pub async fn export_session(
        session_id: String,
        format: String,
        target_path: String,
    ) -> Result<ExportPreviewDto, String> {
        with_runtime(move |rt| {
            write_export_file(
                &rt.session(&session_id)?,
                &rt.db.get_session_segments(&session_id)?,
                &format,
                std::path::Path::new(&target_path),
            )
        })
        .await
    }

    /// Prompts for a save location and exports a session transcript there.
    pub async fn export_session_dialog(
        session_id: String,
        format: String,
    ) -> Result<Option<String>, String> {
        let (ext, label) = match format.trim().to_ascii_lowercase().as_str() {
            "srt" => ("srt", "SRT 字幕"),
            "txt" => ("txt", "纯文本"),
            _ => ("md", "Markdown"),
        };
        let id = session_id.clone();
        let title =
            with_runtime(move |rt| Ok(rt.session(&id)?.title.replace(['/', '\\', ':'], "_")))
                .await?;
        let chosen = pick_save_path(
            SaveDialog::new()
                .file_name(format!("{title}.{ext}"))
                .filter(FileFilter::new(label, [ext]))
                .button_label("导出"),
        )
        .await?;
        let Some(target) = chosen else {
            return Ok(None);
        };
        let path = target.to_string_lossy().into_owned();
        Self::export_session(session_id, format, path.clone()).await?;
        Ok(Some(path))
    }

    /// Computes database and recording disk usage statistics.
    pub async fn get_storage_stats() -> Result<StorageStatsDto, String> {
        with_runtime(|rt| rt.db.storage_stats(&rt.data_dir)).await
    }

    /// Rebuilds the full-text search index across all stored segments.
    pub async fn rebuild_fts_index() -> Result<(), String> {
        with_runtime(|rt| rt.db.rebuild_fts_index()).await
    }

    /// Opens the Echo data directory in the OS file browser.
    pub async fn open_data_dir() -> Result<(), String> {
        reveal_path(with_runtime(|rt| Ok(rt.data_dir.clone())).await?).await
    }

    /// Tests cloud ASR provider credentials and endpoint reachability.
    pub async fn test_cloud_connection(
        provider: String,
        endpoint: String,
        api_key: String,
        api_secret: Option<String>,
        plugin_settings: Option<SettingsMap<String>>,
    ) -> Result<CloudTestResultDto, String> {
        blocking(move || {
            asr::init_cloud_plugins()?;
            let settings = match plugin_settings {
                Some(settings) if echo_asr_provider::provider(&provider).is_some() => settings.0,
                _ => legacy_settings(Some(endpoint), Some(api_key), api_secret),
            };
            Ok(test_cloud_connection(&provider, &settings))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Lists available local ASR models and their download/install status.
    pub async fn list_local_models() -> Result<Vec<LocalModelDto>, String> {
        with_runtime(|rt| {
            let active = rt.config.lock().unwrap().local_model.clone();
            Ok(list_local_models(&rt.data_dir, &active))
        })
        .await
    }

    /// Install a verified model for subsequent recording sessions.
    pub async fn download_local_model(id: String) -> Result<(), String> {
        with_runtime(move |rt| {
            static DOWNLOAD: Mutex<()> = Mutex::new(());
            let _guard = DOWNLOAD
                .try_lock()
                .map_err(|_| anyhow::anyhow!("已有模型正在下载"))?;
            asr::local::download::download(&rt.data_dir, &id, |received, total| {
                (rt.emitter)(NativeEvent {
                    topic: "model_download_progress",
                    json: serde_json::json!({ "id": id, "received": received, "total": total })
                        .to_string(),
                });
            })?;
            if id == "sensevoice" {
                preload_sensevoice(&rt.data_dir, &rt.config.lock().unwrap());
            }
            Ok(())
        })
        .await
    }

    /// Subscribes a frontend listener callback to native runtime events.
    pub fn on(
        event: String,
        #[args(payload)] listener: Callback<String>,
        _cx: &mut ModuleCx,
    ) -> Stop {
        let Ok(rt) = runtime() else {
            return Stop::default();
        };
        let (tx, rx) = async_channel::unbounded::<String>();
        let sub_id = rt.subscribe(event, tx);
        spawn(async move {
            while let Ok(payload) = rx.recv().await {
                listener.post(payload);
            }
        });
        Stop::new(move || rt.unsubscribe(sub_id))
    }
}

/// Exposes the native Echo module to TSX under `"echo-native"`.
#[native_module("echo-native")]
fn native(registry: &mut Registry) {
    registry.module::<EchoNative>();
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::vad::{VadEvent, VoiceActivityDetector};
    use crate::audio::resampler::{MonoResampler, TARGET_SAMPLE_RATE, f32_to_i16};
    use crate::audio::writer::{SessionAudioWriter, write_flac_i16};
    use crate::player::{compute_waveform, decode_audio_from};
    use tempfile::TempDir;

    #[test]
    fn db_wal_fts5_search_and_cascade_work() {
        let tmp = TempDir::new().unwrap();
        let db = Database::open(tmp.path()).unwrap();

        db.create_session(
            "s1",
            "测试会议",
            "mic",
            "completed",
            "FLAC 16kHz",
            "sherpa-onnx",
            "audio/s1.flac",
            1_700_000_000_000,
        )
        .unwrap();

        let seg1 = db
            .insert_segment(
                "s1",
                1000,
                5000,
                "我们使用 symphonia 做毫秒级定位回放。",
                Some("mic"),
                true,
                false,
            )
            .unwrap();
        let seg2 = db
            .insert_segment(
                "s1",
                6000,
                9000,
                "中文两字测试：书签功能已经就绪。",
                Some("mic"),
                true,
                false,
            )
            .unwrap();

        // >= 3 chars uses FTS5 trigram
        let hits_fts = db.search_segments("symphonia", None).unwrap();
        assert_eq!(hits_fts.len(), 1);
        assert_eq!(hits_fts[0].segment_id, seg1.id);

        // CJK >= 3 chars uses FTS5 trigram
        let hits_cjk3 = db.search_segments("毫秒级", None).unwrap();
        assert_eq!(hits_cjk3.len(), 1);
        assert_eq!(hits_cjk3[0].segment_id, seg1.id);

        // < 3 chars falls back to LIKE
        let hits_short = db.search_segments("书签", None).unwrap();
        assert_eq!(hits_short.len(), 1);
        assert_eq!(hits_short[0].segment_id, seg2.id);

        // Quotes and special punctuation should never crash FTS5
        let hits_quote = db.search_segments("foo\"bar", None).unwrap();
        assert!(hits_quote.is_empty());

        // Toggle bookmark & bookmark_latest
        assert!(db.toggle_bookmark(seg1.id).unwrap());
        assert!(!db.toggle_bookmark(seg1.id).unwrap());
        assert_eq!(db.bookmark_latest("s1").unwrap(), Some(seg2.id));

        let segs = db.get_session_segments("s1").unwrap();
        assert!(!segs[0].is_bookmarked);
        assert!(segs[1].is_bookmarked);

        db.rebuild_fts_index().unwrap();
        assert_eq!(
            db.search_segments("symphonia", Some("s1")).unwrap().len(),
            1
        );

        // Delete cascades to segments & FTS
        let deleted_path = db.delete_session("s1").unwrap();
        assert_eq!(deleted_path.as_deref(), Some("audio/s1.flac"));
        assert!(db.search_segments("symphonia", None).unwrap().is_empty());
    }

    #[test]
    fn delete_segment_removes_row_and_fts_entry() {
        let tmp = TempDir::new().unwrap();
        let db = Database::open(tmp.path()).unwrap();

        db.create_session(
            "s_seg_del",
            "片段删除测试",
            "mic",
            "completed",
            "FLAC 16kHz",
            "sherpa-onnx",
            "audio/s_seg_del.flac",
            1_700_000_000_000,
        )
        .unwrap();

        let seg1 = db
            .insert_segment(
                "s_seg_del",
                0,
                2000,
                "独立删除片段验证内容",
                Some("mic"),
                true,
                true,
            )
            .unwrap();
        let seg2 = db
            .insert_segment(
                "s_seg_del",
                2500,
                5000,
                "保留下来的第二句字幕",
                Some("mic"),
                true,
                false,
            )
            .unwrap();

        assert_eq!(
            db.search_segments("独立删除片段验证", Some("s_seg_del"))
                .unwrap()
                .len(),
            1
        );

        let deleted_sid = db.delete_segment(seg1.id).unwrap();
        assert_eq!(deleted_sid.as_deref(), Some("s_seg_del"));
        assert!(db.delete_segment(seg1.id).unwrap().is_none());

        let remaining = db.get_session_segments("s_seg_del").unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, seg2.id);

        assert!(
            db.search_segments("独立删除片段验证", Some("s_seg_del"))
                .unwrap()
                .is_empty()
        );

        let summary = db.get_session("s_seg_del").unwrap().unwrap();
        assert_eq!(summary.segment_count, 1);
        assert_eq!(summary.bookmark_count, 0);
    }

    #[test]
    fn resampler_converts_48k_stereo_to_16k_mono() {
        let mut r = MonoResampler::new(48_000, 2);
        // 1 second of 48kHz stereo sine wave (96,000 f32 samples)
        let mut input = Vec::with_capacity(48_000 * 2);
        for i in 0..48_000 {
            let s = (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48_000.0).sin() * 0.5;
            input.push(s);
            input.push(s);
        }
        let mut out = Vec::new();
        r.push_interleaved(&input, &mut out);
        assert!(
            (out.len() as isize - 16_000).abs() <= 4,
            "got {}",
            out.len()
        );
    }

    #[test]
    fn vad_segments_speech_after_silence_threshold() {
        let mut vad = VoiceActivityDetector::new(TARGET_SAMPLE_RATE, 400);
        // 500ms of speech (440Hz tone at amplitude 0.25)
        let speech: Vec<f32> = (0..8000)
            .map(|i| 0.25 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 16000.0).sin())
            .collect();
        let silence = vec![0.0_f32; 9600]; // 600ms silence (> 400ms threshold)

        let ev1 = vad.push_pcm(&speech);
        assert!(
            ev1.iter()
                .any(|e| matches!(e, VadEvent::SpeechStart { .. }))
        );

        let ev2 = vad.push_pcm(&silence);
        assert!(
            ev2.iter().any(
                |e| matches!(e, VadEvent::SpeechEnd { start_ms, end_ms } if *end_ms > *start_ms)
            )
        );
    }

    #[test]
    fn flac_encode_and_symphonia_accurate_seek_work() {
        let tmp = TempDir::new().unwrap();
        let flac_path = tmp.path().join("test.flac");

        // 3 seconds: first 1.5s silent, second 1.5s 440Hz tone (amp ~0.5)
        let total_samples = 16_000 * 3;
        let mut pcm = vec![0i16; total_samples];
        for (i, sample) in pcm[24_000..].iter_mut().enumerate() {
            let t = (i as f32) / 16_000.0;
            *sample = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 16000.0) as i16;
        }
        write_flac_i16(&flac_path, &pcm, 16_000).unwrap();

        // Seek right into the 440Hz tone at 2000ms
        let decoded = decode_audio_from(&flac_path, 2_000).unwrap();
        assert_eq!(decoded.sample_rate, 16_000);
        assert!(decoded.duration_ms >= 2950 && decoded.duration_ms <= 3050);
        // Remaining audio from 2000ms..3000ms is ~16,000 samples and non-silent
        assert!(decoded.samples.len() >= 15_000 && decoded.samples.len() <= 16_500);
        let peak = decoded.samples.iter().fold(0.0_f32, |a, &b| a.max(b.abs()));
        assert!(
            peak > 0.35,
            "expected audible tone after seek, got peak={peak}"
        );

        let bars = compute_waveform(&flac_path, 60).unwrap();
        assert_eq!(bars.len(), 60);
        assert!(bars[5] < 0.15);
        assert!(bars[50] > 0.40);
    }

    #[test]
    fn crash_recovery_seals_pcm_part_into_playable_flac() {
        let tmp = TempDir::new().unwrap();
        config::ensure_layout(tmp.path()).unwrap();
        let db = Database::open(tmp.path()).unwrap();

        let sid = "sess_crashed";
        db.create_session(
            sid,
            "崩溃恢复测试",
            "mic",
            "recording",
            "FLAC 16kHz",
            "sherpa-onnx",
            "audio/sess_crashed.flac",
            1_700_000_000_000,
        )
        .unwrap();

        // Write 1.5 seconds of PCM frames without calling finalize()
        let mut writer = SessionAudioWriter::create(tmp.path(), sid).unwrap();
        let floats: Vec<f32> = (0..24_000)
            .map(|i| 0.2 * (2.0 * std::f32::consts::PI * 330.0 * (i as f32) / 16000.0).sin())
            .collect();
        let mut i16_buf = Vec::new();
        f32_to_i16(&floats, &mut i16_buf);
        writer.write_i16(&i16_buf).unwrap();
        writer.flush().unwrap();
        drop(writer);

        let recovered = recover_unfinished_sessions(tmp.path(), &db).unwrap();
        assert_eq!(recovered, vec![sid.to_owned()]);

        let sess = db.get_session(sid).unwrap().unwrap();
        assert_eq!(sess.status, "recovered");
        assert_eq!(sess.duration_ms, 1500);
        assert!(sess.audio_byte_size > 0);
        assert!(!tmp.path().join("audio/sess_crashed.pcm.part").exists());

        let flac_path = tmp.path().join(&sess.audio_path);
        assert!(flac_path.exists());
        let decoded = decode_audio_from(&flac_path, 500).unwrap();
        assert!(decoded.samples.len() > 14_000);
    }

    #[test]
    fn rms_to_db_maps_silence_and_unity() {
        use crate::audio::capture::rms_to_db;
        assert_eq!(rms_to_db(0.0), -96.0);
        assert!((rms_to_db(1.0) - 0.0).abs() < 1e-6);
        assert!((rms_to_db(0.1) - (-20.0)).abs() < 1e-3);
    }

    #[test]
    fn hardware_diagnostics_cover_clamshell_mute_volume_and_permission() {
        use crate::audio::macos_perm::{InputHardwareState, evaluate_hardware_state};

        let healthy = InputHardwareState {
            auth_status: 3,
            has_usage_desc: true,
            clamshell_closed: false,
            is_builtin: true,
            is_alive: true,
            is_muted: false,
            volume_zero: false,
        };
        assert_eq!(evaluate_hardware_state(healthy, "MacBook Pro麦克风"), None);

        // External mic works fine even with lid closed.
        let ext_closed = InputHardwareState {
            clamshell_closed: true,
            is_builtin: false,
            ..healthy
        };
        assert_eq!(evaluate_hardware_state(ext_closed, "USB Mic"), None);

        // Built-in mic disconnected physically when lid is closed.
        let builtin_closed = InputHardwareState {
            clamshell_closed: true,
            is_builtin: true,
            ..healthy
        };
        let issue = evaluate_hardware_state(builtin_closed, "MacBook Pro麦克风").unwrap();
        assert_eq!(issue.code, "clamshell_builtin_mic");
        assert_eq!(issue.badge, "合盖已断麦");

        let muted = InputHardwareState {
            is_muted: true,
            ..healthy
        };
        assert_eq!(
            evaluate_hardware_state(muted, "USB Mic").unwrap().code,
            "device_muted"
        );

        let vol0 = InputHardwareState {
            volume_zero: true,
            ..healthy
        };
        assert_eq!(
            evaluate_hardware_state(vol0, "USB Mic").unwrap().code,
            "volume_zero"
        );

        let offline = InputHardwareState {
            is_alive: false,
            ..healthy
        };
        assert_eq!(
            evaluate_hardware_state(offline, "USB Mic").unwrap().code,
            "device_offline"
        );

        let denied = InputHardwareState {
            auth_status: 2,
            ..healthy
        };
        assert_eq!(
            evaluate_hardware_state(denied, "USB Mic").unwrap().code,
            "permission_denied"
        );
    }

    #[test]
    fn export_formats_and_config_roundtrip_work() {
        let tmp = TempDir::new().unwrap();
        let cfg = AppConfig {
            theme: "light".to_owned(),
            vad_silence_ms: 1100,
            final_caption_color: Some("#4ade80".to_owned()),
            ..AppConfig::default()
        };
        save_config(tmp.path(), &cfg).unwrap();
        let loaded = load_config(tmp.path()).unwrap();
        assert_eq!(loaded, cfg);

        let sess = SessionSummary {
            id: "s1".to_owned(),
            title: "评审会议".to_owned(),
            source_type: "mixed".to_owned(),
            status: "completed".to_owned(),
            codec: "FLAC 16kHz".to_owned(),
            asr_provider: "sherpa-onnx".to_owned(),
            audio_path: "audio/s1.flac".to_owned(),
            audio_byte_size: 1024,
            started_at: 1_700_000_000_000,
            ended_at: Some(1_700_000_060_000),
            duration_ms: 60_000,
            segment_count: 1,
            bookmark_count: 1,
        };
        let segs = vec![SegmentDto {
            id: 1,
            session_id: "s1".to_owned(),
            start_ms: 12_345,
            end_ms: 15_678,
            text: "这是一条带书签的字幕。".to_owned(),
            speaker: Some("mixed".to_owned()),
            is_final: true,
            is_bookmarked: true,
            created_at: 1_700_000_015_678,
        }];

        let md = format_export(&sess, &segs, "md").unwrap();
        assert!(md.content.contains("# 评审会议"));
        assert!(
            md.content
                .contains("**[00:00:12]** [书签] 这是一条带书签的字幕。")
        );

        let srt = format_export(&sess, &segs, "srt").unwrap();
        assert!(srt.content.contains("00:00:12,345 --> 00:00:15,678"));

        let txt = format_export(&sess, &segs, "txt").unwrap();
        assert_eq!(txt.content, "[00:00:12] 这是一条带书签的字幕。");
    }

    #[test]
    fn sensevoice_streaming_helpers_commit_overlap_and_split_sentences() {
        use crate::asr::sensevoice::{
            Decoded, drop_context, forced_cut, join_tokens, split_sentences, stable_prefix,
        };

        let tokens: Vec<String> = ["今", "天", "。", "下", "一", "句", "。"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let timestamps = vec![0.10, 0.28, 0.42, 0.70, 0.88, 1.05, 1.20];

        let commit = stable_prefix(&tokens, &timestamps).expect("expected stable leading prefix");
        assert_eq!(commit.text, "今天。");
        // Cut happens before "下" (0.70 - 0.12 = 0.58).
        assert!((commit.cut_secs - 0.58).abs() < 1e-4);

        // Forced cut keeps remainder punctuation-free at start.
        let forced = forced_cut(&tokens, &timestamps, 0.65).expect("expected forced cut");
        assert_eq!(forced.text, "今天。");

        // Left-context trimming drops tokens that fell inside the committed overlap.
        let trimmed = drop_context(
            Decoded {
                text: join_tokens(&tokens),
                tokens,
                timestamps,
            },
            0.50,
        )
        .expect("expected remaining suffix tokens");
        assert_eq!(trimmed.text, "下一句。");

        let sentences = split_sentences("今天讨论3.5版本！下一句在这里。", 1000, 5000);
        assert_eq!(sentences.len(), 2);
        assert_eq!(sentences[0].text, "今天讨论3.5版本！");
        assert_eq!(sentences[1].text, "下一句在这里。");
        assert!(sentences[0].start_ms == 1000 && sentences[0].end_ms > sentences[0].start_ms);
        assert!(sentences[1].start_ms == sentences[0].end_ms && sentences[1].end_ms == 5000);
    }

    #[test]
    fn async_asr_worker_coalesces_and_flushes_on_finish() {
        use crate::asr::AsrEngine;
        let (mut worker, seen) = crate::asr::worker::tests::tracked_worker();
        worker.push_pcm(&[0.1; 1600]).unwrap();
        worker.push_pcm(&[0.2; 3200]).unwrap();
        worker.finish().unwrap();

        let state = seen.lock().unwrap();
        assert_eq!(state.samples.len(), 4800);
        assert_eq!(state.finishes, 1);
    }

    #[test]
    fn player_concurrent_play_calls_never_overlap_or_leak() {
        use crate::player::PlayerController;
        use std::sync::{Arc, Mutex};

        let tmp = TempDir::new().unwrap();
        let flac_path = tmp.path().join("concurrent.flac");
        let pcm = vec![0i16; 16_000 * 2];
        write_flac_i16(&flac_path, &pcm, 16_000).unwrap();

        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let ev_clone = events.clone();
        let emitter: crate::audio::capture::EventEmitter = Arc::new(move |ev| {
            ev_clone.lock().unwrap().push(ev.json);
        });

        let player = Arc::new(PlayerController::new(emitter));
        let mut handles = Vec::new();
        for i in 0..6 {
            let p = player.clone();
            let path = flac_path.clone();
            handles.push(std::thread::spawn(move || {
                p.play("s_conc".to_owned(), path, i * 250, 2000, 1.0)
            }));
        }
        for h in handles {
            assert!(h.join().unwrap().is_ok());
        }

        player.stop();
        std::thread::sleep(std::time::Duration::from_millis(60));
        events.lock().unwrap().clear();
        std::thread::sleep(std::time::Duration::from_millis(120));
        assert!(
            events.lock().unwrap().is_empty(),
            "expected zero playback_progress events after stop()"
        );
    }

    #[test]
    #[ignore]
    fn sensevoice_real_model_streams_interim_corrections_and_punctuated_final() {
        use crate::asr::local::resolve_sensevoice_assets;
        use crate::asr::sensevoice::SenseVoiceStreamingEngine;
        use crate::asr::{AsrEngine, AsrOutput, AsrSink};
        use std::path::Path;
        use std::sync::{Arc, Mutex};

        let tmp = TempDir::new().unwrap();
        let assets = resolve_sensevoice_assets(tmp.path())
            .expect("set ECHO_ASR_MODELS_DIR or install models under <data_dir>/models");

        let wav_path = std::env::var("ECHO_TEST_WAV")
            .map(std::path::PathBuf::from)
            .ok()
            .filter(|p| p.is_file())
            .or_else(|| {
                let candidate = assets.model.parent()?.join("test_wavs/zh.wav");
                candidate.is_file().then_some(candidate)
            })
            .expect("expected test_wavs/zh.wav next to SenseVoice model or ECHO_TEST_WAV");

        let mut reader = hound::WavReader::open(Path::new(&wav_path)).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.sample_rate, 16_000);
        let samples: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Int => reader
                .samples::<i16>()
                .map(|s| s.unwrap() as f32 / 32768.0)
                .collect(),
            hound::SampleFormat::Float => reader.samples::<f32>().map(|s| s.unwrap()).collect(),
        };

        let outputs = Arc::new(Mutex::new(Vec::<AsrOutput>::new()));
        let out_clone = outputs.clone();
        let sink: AsrSink = Arc::new(move |ev| {
            out_clone.lock().unwrap().push(ev);
        });

        let mut engine = SenseVoiceStreamingEngine::new(assets, 250, sink).unwrap();
        engine.start(16_000).unwrap();
        // Feed 100ms chunks to simulate real-time microphone/system capture.
        for chunk in samples.chunks(1600) {
            engine.push_pcm(chunk).unwrap();
        }
        engine.finish().unwrap();

        let collected = outputs.lock().unwrap();
        let interim_count = collected
            .iter()
            .filter(|o| matches!(o, AsrOutput::Interim { text, .. } if !text.is_empty()))
            .count();
        let finals: Vec<_> = collected
            .iter()
            .filter_map(|o| match o {
                AsrOutput::Final {
                    text,
                    start_ms,
                    end_ms,
                    ..
                } => Some((text.as_str(), *start_ms, *end_ms)),
                _ => None,
            })
            .collect();

        assert!(
            interim_count >= 2,
            "expected multiple interim revisions, got {interim_count}"
        );
        assert!(!finals.is_empty(), "expected at least one final segment");
        let full_text: String = finals.iter().map(|f| f.0).collect::<Vec<_>>().join("");
        assert!(!full_text.is_empty());
        assert!(
            full_text
                .chars()
                .any(|c| matches!(c, '。' | '，' | '！' | '？' | ',' | '.' | '!' | '?')),
            "expected SenseVoice built-in punctuation in {full_text:?}"
        );
        for (_, start_ms, end_ms) in &finals {
            assert!(end_ms > start_ms, "invalid range {start_ms}..{end_ms}");
        }
    }

    #[test]
    fn player_volume_clamps_and_persists() {
        use crate::player::PlayerController;
        use std::sync::Arc;

        let emitter: crate::audio::capture::EventEmitter = Arc::new(|_| {});
        let player = PlayerController::new(emitter);
        assert!((player.volume() - 1.0).abs() < 1e-6);

        player.set_volume(0.35);
        assert!((player.volume() - 0.35).abs() < 1e-6);

        player.set_volume(-0.5);
        assert!((player.volume() - 0.0).abs() < 1e-6);

        player.set_volume(2.8);
        assert!((player.volume() - 1.5).abs() < 1e-6);
    }
}
