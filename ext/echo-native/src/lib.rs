//! Native audio capture, ASR pipeline, SQLite WAL + FTS5 storage, and Symphonia playback engine for Echo.

pub mod asr;
pub mod audio;
pub mod config;
pub mod db;
pub mod export;
pub mod player;
pub mod types;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use nsh_core::file_dialog::{FileFilter, SaveDialog};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::asr::cloud::test_cloud_connection;
use crate::asr::local::list_local_models;
use crate::audio::capture::{AudioTestController, EventEmitter, RecordingController};
use crate::audio::devices::{list_input_devices, system_audio_status};
use crate::audio::writer::recover_unfinished_sessions;
use crate::config::{load_config, resolve_data_dir, save_config};
use crate::db::{Database, now_unix_ms};
use crate::export::{format_export, write_export_file};
use crate::player::{PlayerController, generate_demo_flac};
use crate::types::{
    AppConfig, AudioDeviceDto, AudioTestStatusDto, CloudTestResultDto, ExportPreviewDto,
    InitResultDto, LocalModelDto, NativeEvent, SearchHitDto, SegmentDto, SessionSummary,
    StartSessionRequest, StorageStatsDto,
};

type SubscriberMap = Arc<Mutex<HashMap<u64, (String, async_channel::Sender<String>)>>>;

struct EchoRuntime {
    data_dir: PathBuf,
    db: Arc<Database>,
    config: Mutex<AppConfig>,
    recording: Mutex<Option<RecordingController>>,
    audio_test: Mutex<Option<AudioTestController>>,
    player: PlayerController,
    subscribers: SubscriberMap,
    next_sub_id: AtomicU64,
    recovered_sessions: Mutex<Vec<String>>,
}

static RUNTIME: OnceLock<Arc<EchoRuntime>> = OnceLock::new();

fn runtime() -> Result<Arc<EchoRuntime>, String> {
    if let Some(rt) = RUNTIME.get() {
        return Ok(rt.clone());
    }

    let data_dir = resolve_data_dir().map_err(|e| e.to_string())?;
    let db = Arc::new(Database::open(&data_dir).map_err(|e| e.to_string())?);
    let config = load_config(&data_dir);
    let recovered = recover_unfinished_sessions(&data_dir, &db).unwrap_or_default();

    let subscribers: SubscriberMap = Arc::new(Mutex::new(HashMap::new()));
    let subs_clone = subscribers.clone();
    let emitter: EventEmitter = Arc::new(move |ev: NativeEvent| {
        let mut stale = Vec::new();
        let guard = subs_clone.lock().unwrap();
        for (&id, (topic, tx)) in guard.iter() {
            if topic == ev.topic && tx.try_send(ev.json.clone()).is_err() {
                stale.push(id);
            }
        }
        drop(guard);
        if !stale.is_empty() {
            let mut guard = subs_clone.lock().unwrap();
            for id in stale {
                guard.remove(&id);
            }
        }
    });

    let player = PlayerController::new(emitter);
    let rt = Arc::new(EchoRuntime {
        data_dir,
        db,
        config: Mutex::new(config),
        recording: Mutex::new(None),
        audio_test: Mutex::new(None),
        player,
        subscribers,
        next_sub_id: AtomicU64::new(1),
        recovered_sessions: Mutex::new(recovered),
    });

    let _ = RUNTIME.set(rt.clone());
    Ok(RUNTIME.get().cloned().unwrap_or(rt))
}

impl EchoRuntime {
    fn emitter(&self) -> EventEmitter {
        let subs = self.subscribers.clone();
        Arc::new(move |ev: NativeEvent| {
            let guard = subs.lock().unwrap();
            for (topic, tx) in guard.values() {
                if topic == ev.topic {
                    let _ = tx.try_send(ev.json.clone());
                }
            }
        })
    }

    fn subscribe(&self, topic: String, tx: async_channel::Sender<String>) -> u64 {
        let id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        self.subscribers.lock().unwrap().insert(id, (topic, tx));
        id
    }

    fn unsubscribe(&self, id: u64) {
        self.subscribers.lock().unwrap().remove(&id);
    }
}

/// Echo's native audio, ASR, SQLite FTS5, and playback module.
#[module]
pub struct EchoNative;

#[module]
impl EchoNative {
    /// Initializes the native runtime, recovers any interrupted recordings, and returns config & device state.
    pub async fn init() -> Result<InitResultDto, String> {
        blocking(|| {
            let rt = runtime()?;
            let config = rt.config.lock().unwrap().clone();
            let recovered_sessions = std::mem::take(&mut *rt.recovered_sessions.lock().unwrap());
            let storage = rt
                .db
                .storage_stats(&rt.data_dir)
                .map_err(|e| e.to_string())?;
            let devices = list_input_devices();
            let system_audio_status = system_audio_status(&devices);
            Ok(InitResultDto {
                config,
                recovered_sessions,
                storage,
                devices,
                system_audio_status,
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Reads the current persisted user configuration.
    pub async fn get_config() -> Result<AppConfig, String> {
        blocking(|| {
            let rt = runtime()?;
            Ok(rt.config.lock().unwrap().clone())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Persists updated user configuration atomically to `config.json`.
    pub async fn save_config(config: AppConfig) -> Result<(), String> {
        blocking(move || {
            let rt = runtime()?;
            save_config(&rt.data_dir, &config).map_err(|e| e.to_string())?;
            *rt.config.lock().unwrap() = config;
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Lists available audio input devices reported by `cpal`.
    pub async fn list_audio_devices() -> Result<Vec<AudioDeviceDto>, String> {
        blocking(|| Ok(list_input_devices()))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Starts a live microphone input meter test without writing any files or DB records.
    pub async fn start_audio_test(
        mic_device: Option<String>,
    ) -> Result<AudioTestStatusDto, String> {
        blocking(move || {
            let rt = runtime()?;
            if let Some(prev) = rt.audio_test.lock().unwrap().take() {
                prev.stop();
            }
            let dev = mic_device
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| rt.config.lock().unwrap().mic_device.clone());
            let (ctrl, status) =
                AudioTestController::start(&dev, rt.emitter()).map_err(|e| e.to_string())?;
            *rt.audio_test.lock().unwrap() = Some(ctrl);
            Ok(status)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Stops any running audio input meter test.
    pub async fn stop_audio_test() -> Result<(), String> {
        blocking(|| {
            let rt = runtime()?;
            if let Some(ctrl) = rt.audio_test.lock().unwrap().take() {
                ctrl.stop();
            }
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Starts a new audio recording and live ASR session.
    pub async fn start_session(request: StartSessionRequest) -> Result<SessionSummary, String> {
        blocking(move || {
            let rt = runtime()?;
            if let Some(test_ctrl) = rt.audio_test.lock().unwrap().take() {
                test_ctrl.stop();
            }
            {
                let mut rec_guard = rt.recording.lock().unwrap();
                if let Some(prev) = rec_guard.take() {
                    let _ = prev.stop(&rt.db, &rt.emitter());
                }
            }
            rt.player.stop();

            let cfg = rt.config.lock().unwrap().clone();
            let mut merged = request;
            if merged.source_type.is_none() {
                merged.source_type = Some(cfg.input_source.clone());
            }
            if merged.mic_device.is_none() {
                merged.mic_device = Some(cfg.mic_device.clone());
            }
            if merged.codec.is_none() {
                merged.codec = Some(cfg.audio_codec.clone());
            }
            if merged.asr_mode.is_none() {
                merged.asr_mode = Some(cfg.asr_mode.clone());
            }
            if merged.local_model.is_none() {
                merged.local_model = Some(cfg.local_model.clone());
            }
            if merged.vad_silence_ms.is_none() {
                merged.vad_silence_ms = Some(cfg.vad_silence_ms);
            }
            if merged.cloud_provider.is_none() {
                merged.cloud_provider = Some(cfg.cloud_provider.clone());
            }
            if merged.cloud_endpoint.is_none() {
                merged.cloud_endpoint = Some(cfg.cloud_endpoint.clone());
            }
            if merged.cloud_api_key.is_none() {
                merged.cloud_api_key = Some(cfg.cloud_api_key.clone());
            }

            let session_id = format!("sess_{}", Uuid::new_v4().simple());
            let started_at = now_unix_ms();
            let title = merged
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| "实时录音".to_owned());
            let source_type = merged
                .source_type
                .clone()
                .unwrap_or_else(|| "mic".to_owned());
            let codec = merged
                .codec
                .clone()
                .unwrap_or_else(|| "FLAC 16kHz".to_owned());
            let asr_mode = merged
                .asr_mode
                .clone()
                .unwrap_or_else(|| "local".to_owned());
            let asr_provider = if asr_mode == "cloud" {
                merged
                    .cloud_provider
                    .clone()
                    .unwrap_or_else(|| "FunASR WS".to_owned())
            } else if merged.local_model.as_deref() == Some("paraformer") {
                "sherpa-onnx (Paraformer)".to_owned()
            } else {
                "sherpa-onnx (SenseVoice)".to_owned()
            };
            let rel_audio_path = if codec.to_ascii_lowercase().contains("wav") {
                format!("audio/{session_id}.wav")
            } else {
                format!("audio/{session_id}.flac")
            };

            rt.db
                .create_session(
                    &session_id,
                    &title,
                    &source_type,
                    "recording",
                    &codec,
                    &asr_provider,
                    &rel_audio_path,
                    started_at,
                )
                .map_err(|e| e.to_string())?;

            let emitter = rt.emitter();
            match RecordingController::start(
                &rt.data_dir,
                rt.db.clone(),
                emitter,
                &merged,
                session_id.clone(),
            ) {
                Ok(ctrl) => {
                    *rt.recording.lock().unwrap() = Some(ctrl);
                    rt.db
                        .get_session(&session_id)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| "session disappeared after creation".to_owned())
                }
                Err(err) => {
                    let _ = rt.db.delete_session(&session_id);
                    Err(err.to_string())
                }
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Pauses the active recording session.
    pub async fn pause_session(session_id: String) -> Result<(), String> {
        blocking(move || {
            let rt = runtime()?;
            let guard = rt.recording.lock().unwrap();
            let rec = guard
                .as_ref()
                .filter(|r| r.session_id == session_id)
                .ok_or_else(|| "recording session not active".to_owned())?;
            rec.pause(&rt.db, &rt.emitter()).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Resumes a paused recording session.
    pub async fn resume_session(session_id: String) -> Result<(), String> {
        blocking(move || {
            let rt = runtime()?;
            let guard = rt.recording.lock().unwrap();
            let rec = guard
                .as_ref()
                .filter(|r| r.session_id == session_id)
                .ok_or_else(|| "recording session not active".to_owned())?;
            rec.resume(&rt.db, &rt.emitter()).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Stops recording, seals the session audio file, and returns the completed summary.
    pub async fn stop_session(session_id: String) -> Result<SessionSummary, String> {
        blocking(move || {
            let rt = runtime()?;
            let rec = {
                let mut guard = rt.recording.lock().unwrap();
                if guard.as_ref().is_some_and(|r| r.session_id == session_id) {
                    guard.take()
                } else {
                    None
                }
            };
            if let Some(ctrl) = rec {
                ctrl.stop(&rt.db, &rt.emitter()).map_err(|e| e.to_string())
            } else {
                rt.db
                    .get_session(&session_id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "session not found".to_owned())
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Toggles the bookmark status of `segment_id` and returns the new bookmark boolean.
    pub async fn toggle_bookmark(segment_id: i64) -> Result<bool, String> {
        blocking(move || {
            let rt = runtime()?;
            rt.db.toggle_bookmark(segment_id).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Marks the most recent finalized segment in `session_id` as bookmarked.
    pub async fn bookmark_latest(session_id: String) -> Result<Option<i64>, String> {
        blocking(move || {
            let rt = runtime()?;
            rt.db
                .bookmark_latest(&session_id)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Lists recorded sessions ordered newest-first, optionally filtered by `query`.
    pub async fn list_sessions(
        query: Option<String>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<Vec<SessionSummary>, String> {
        blocking(move || {
            let rt = runtime()?;
            rt.db
                .list_sessions(query.as_deref(), limit.unwrap_or(200), offset.unwrap_or(0))
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Renames a session title in SQLite.
    pub async fn rename_session(session_id: String, title: String) -> Result<bool, String> {
        blocking(move || {
            let rt = runtime()?;
            rt.db
                .rename_session(&session_id, &title)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Deletes a single transcript segment and its FTS5 index row.
    pub async fn delete_segment(segment_id: i64) -> Result<bool, String> {
        blocking(move || {
            let rt = runtime()?;
            let deleted = rt
                .db
                .delete_segment(segment_id)
                .map_err(|e| e.to_string())?;
            Ok(deleted.is_some())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Deletes a session, its transcript segments, and its local audio file.
    pub async fn delete_session(session_id: String) -> Result<bool, String> {
        blocking(move || {
            let rt = runtime()?;
            if rt
                .recording
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|r| r.session_id == session_id)
            {
                return Err("请先停止当前录音后再删除会话".to_owned());
            }
            rt.player.stop();
            let audio_rel = rt
                .db
                .delete_session(&session_id)
                .map_err(|e| e.to_string())?;
            if let Some(rel) = audio_rel {
                let _ = std::fs::remove_file(rt.data_dir.join(&rel));
                let _ =
                    std::fs::remove_file(rt.data_dir.join(format!("audio/{session_id}.pcm.part")));
                Ok(true)
            } else {
                Ok(false)
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Loads all persisted transcript segments for `session_id`.
    pub async fn get_session_segments(session_id: String) -> Result<Vec<SegmentDto>, String> {
        blocking(move || {
            let rt = runtime()?;
            rt.db
                .get_session_segments(&session_id)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Executes full-text FTS5 trigram search across transcript segments.
    pub async fn search_segments(
        query: String,
        session_id: Option<String>,
    ) -> Result<Vec<SearchHitDto>, String> {
        blocking(move || {
            let rt = runtime()?;
            rt.db
                .search_segments(&query, session_id.as_deref())
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Decodes normalized waveform bars `[0.08..0.96]` from the session's audio file via `symphonia`.
    pub async fn get_waveform(session_id: String, bins: Option<u32>) -> Result<Vec<f64>, String> {
        blocking(move || {
            let rt = runtime()?;
            let count = bins.unwrap_or(136).clamp(16, 512) as usize;
            let Some(sess) = rt.db.get_session(&session_id).map_err(|e| e.to_string())? else {
                return Ok(vec![0.12; count]);
            };
            let audio_path = rt.data_dir.join(&sess.audio_path);
            if !audio_path.exists() {
                return Ok(vec![0.12; count]);
            }
            rt.player
                .waveform(&audio_path, count)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Seeks to `start_ms` in `session_id`'s audio file via `symphonia` and begins playback via `cpal`.
    pub async fn play_segment(
        session_id: String,
        start_ms: i64,
        rate: Option<f64>,
    ) -> Result<(), String> {
        blocking(move || {
            let rt = runtime()?;
            let sess = rt
                .db
                .get_session(&session_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "session not found".to_owned())?;
            let audio_path = rt.data_dir.join(&sess.audio_path);
            if !audio_path.exists() {
                return Err(format!("音频文件不存在: {}", audio_path.display()));
            }
            rt.player
                .play(
                    session_id,
                    audio_path,
                    start_ms,
                    sess.duration_ms,
                    rate.unwrap_or(1.0),
                )
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Pauses current audio playback.
    pub async fn pause_playback() -> Result<(), String> {
        blocking(|| {
            let rt = runtime()?;
            rt.player.pause();
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Resumes paused audio playback.
    pub async fn resume_playback() -> Result<(), String> {
        blocking(|| {
            let rt = runtime()?;
            rt.player.resume();
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Seeks active playback to `position_ms`.
    pub async fn seek_playback(position_ms: i64) -> Result<(), String> {
        blocking(move || {
            let rt = runtime()?;
            rt.player.seek(position_ms).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Sets playback speed multiplier (`0.75..2.0`).
    pub async fn set_playback_rate(rate: f64) -> Result<(), String> {
        blocking(move || {
            let rt = runtime()?;
            rt.player.set_rate(rate);
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Renders export preview text and stats for `format` (`"md"`, `"srt"`, or `"txt"`).
    pub async fn preview_export(
        session_id: String,
        format: String,
    ) -> Result<ExportPreviewDto, String> {
        blocking(move || {
            let rt = runtime()?;
            let sess = rt
                .db
                .get_session(&session_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "session not found".to_owned())?;
            let segs = rt
                .db
                .get_session_segments(&session_id)
                .map_err(|e| e.to_string())?;
            format_export(&sess, &segs, &format).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Exports `session_id` in `format` (`"md"`, `"srt"`, or `"txt"`) to `target_path`.
    pub async fn export_session(
        session_id: String,
        format: String,
        target_path: String,
    ) -> Result<ExportPreviewDto, String> {
        blocking(move || {
            let rt = runtime()?;
            let sess = rt
                .db
                .get_session(&session_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "session not found".to_owned())?;
            let segs = rt
                .db
                .get_session_segments(&session_id)
                .map_err(|e| e.to_string())?;
            write_export_file(&sess, &segs, &format, PathBuf::from(&target_path).as_path())
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Opens the system Save dialog and exports `session_id` in `format`, returning the chosen path or `null` if cancelled.
    pub async fn export_session_dialog(
        session_id: String,
        format: String,
    ) -> Result<Option<String>, String> {
        let ext = match format.trim().to_ascii_lowercase().as_str() {
            "srt" => "srt",
            "txt" => "txt",
            _ => "md",
        }
        .to_owned();

        let sid_for_meta = session_id.clone();
        let suggested_name = blocking(move || {
            let rt = runtime()?;
            let sess = rt
                .db
                .get_session(&sid_for_meta)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "session not found".to_owned())?;
            let safe_title: String = sess
                .title
                .chars()
                .map(|c| {
                    if c == '/' || c == '\\' || c == ':' {
                        '_'
                    } else {
                        c
                    }
                })
                .collect();
            Ok::<String, String>(format!("{safe_title}.{ext}"))
        })
        .await
        .map_err(|e| e.to_string())??;

        let filter_name = match format.trim().to_ascii_lowercase().as_str() {
            "srt" => "SRT 字幕",
            "txt" => "纯文本",
            _ => "Markdown",
        };
        let ext_slice = match format.trim().to_ascii_lowercase().as_str() {
            "srt" => ["srt"],
            "txt" => ["txt"],
            _ => ["md"],
        };

        let chosen = pick_save_path(
            SaveDialog::new()
                .file_name(suggested_name)
                .filter(FileFilter::new(filter_name, ext_slice))
                .button_label("导出"),
        )
        .await?;

        let Some(target) = chosen else {
            return Ok(None);
        };

        let target_str = target.to_string_lossy().into_owned();
        let target_clone = target_str.clone();
        blocking(move || {
            let rt = runtime()?;
            let sess = rt
                .db
                .get_session(&session_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "session not found".to_owned())?;
            let segs = rt
                .db
                .get_session_segments(&session_id)
                .map_err(|e| e.to_string())?;
            write_export_file(
                &sess,
                &segs,
                &format,
                PathBuf::from(&target_clone).as_path(),
            )
            .map_err(|e| e.to_string())?;
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| e.to_string())??;

        Ok(Some(target_str))
    }

    /// Computes disk usage across audio recordings, SQLite WAL database, and local models.
    pub async fn get_storage_stats() -> Result<StorageStatsDto, String> {
        blocking(|| {
            let rt = runtime()?;
            rt.db.storage_stats(&rt.data_dir).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Rebuilds the SQLite FTS5 trigram full-text index.
    pub async fn rebuild_fts_index() -> Result<(), String> {
        blocking(|| {
            let rt = runtime()?;
            rt.db.rebuild_fts_index().map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Opens the Echo local data directory in the system file manager (Finder / Files).
    pub async fn open_data_dir() -> Result<(), String> {
        let dir = blocking(|| {
            let rt = runtime()?;
            Ok::<PathBuf, String>(rt.data_dir.clone())
        })
        .await
        .map_err(|e| e.to_string())??;
        reveal_path(dir).await
    }

    /// Tests WebSocket TLS/handshake connectivity for the given cloud ASR provider and endpoint.
    pub async fn test_cloud_connection(
        provider: String,
        endpoint: String,
        api_key: String,
    ) -> Result<CloudTestResultDto, String> {
        blocking(move || Ok(test_cloud_connection(&provider, &endpoint, &api_key)))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Returns local offline ASR model statuses under `<app_data_dir>/models/`.
    pub async fn list_local_models() -> Result<Vec<LocalModelDto>, String> {
        blocking(|| {
            let rt = runtime()?;
            let active = rt.config.lock().unwrap().local_model.clone();
            Ok(list_local_models(&rt.data_dir, &active))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Seeds realistic demo sessions with real playable FLAC audio files when the database is empty (or on user request).
    pub async fn create_demo_sessions() -> Result<Vec<SessionSummary>, String> {
        blocking(|| {
            let rt = runtime()?;
            seed_demo_sessions(&rt.data_dir, &rt.db).map_err(|e| e.to_string())?;
            rt.db.list_sessions(None, 200, 0).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Subscribes to native background events (`"audio_level"`, `"transcript_interim"`, `"transcript_final"`, `"session_state"`, `"playback_progress"`).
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

        Stop::new(move || {
            rt.unsubscribe(sub_id);
        })
    }
}

/// Inserts the 4 prototype sessions with real synthesized 16kHz FLAC recordings so playback & waveform work immediately.
pub fn seed_demo_sessions(data_dir: &std::path::Path, db: &Database) -> anyhow::Result<()> {
    let now = now_unix_ms();
    let hour = 3_600_000_i64;
    let day = 86_400_000_i64;

    struct SeedItem<'a> {
        id: &'a str,
        title: &'a str,
        source_type: &'a str,
        asr_provider: &'a str,
        started_at: i64,
        duration_ms: i64,
        segments: &'a [(i64, i64, &'a str, bool)],
    }

    let seeds = [
        SeedItem {
            id: "sess_echo_arch",
            title: "Echo 音频引擎与 Symphonia 回放评审",
            source_type: "mixed",
            asr_provider: "sherpa-onnx",
            started_at: now - 2 * hour,
            duration_ms: 42_000,
            segments: &[
                (
                    1_000,
                    7_500,
                    "这次我们把采集和解码统一定下来，采集与输出直接走 cpal，兼容 macOS CoreAudio 和 Linux PipeWire。",
                    false,
                ),
                (
                    8_200,
                    15_000,
                    "回放这边用 symphonia 做解封装和毫秒级 seek，这样用户点到哪一句字幕，播放器就能直接从那一毫秒起播。",
                    true,
                ),
                (
                    16_000,
                    23_500,
                    "需要留意的是 symphonia 默认不带纯 Rust Opus 解码器，如果首版想零 C 依赖，分片或者单文件优先用 FLAC 或 Ogg Vorbis。",
                    true,
                ),
                (
                    24_200,
                    31_000,
                    "单会话写一个音频文件确实最清爽，数据库里只存 sessions.audio_path 和每句字幕的 start_ms，不用维护复杂的跨片衔接。",
                    false,
                ),
                (
                    31_800,
                    37_500,
                    "检索方面用 SQLite WAL 模式加 FTS5 trigram 分词器，中英文混合子串检索基本在几毫秒内返回。",
                    true,
                ),
                (
                    38_000,
                    41_500,
                    "悬浮字幕条通过 NSH 的 panel 窗口和 floating 层级实现，未结束的识别结果用蓝色显示并允许纠正，定稿后再转为标准白色。",
                    false,
                ),
            ],
        },
        SeedItem {
            id: "sess_nsh_gtk",
            title: "NSH 桌面端 GTK 4 与 AppKit 适配对齐",
            source_type: "mic",
            asr_provider: "sherpa-onnx",
            started_at: now - 5 * hour,
            duration_ms: 28_000,
            segments: &[
                (
                    1_000,
                    7_500,
                    "今天主要核对 macOS AppKit 和 Linux GTK 4 在悬浮窗层级上的行为差异，特别是 Wayland 下置顶面板的权限边界。",
                    false,
                ),
                (
                    8_200,
                    15_000,
                    "托盘关闭主窗口后不能退出进程，通过设置 quitMode 为 explicit 并在 closePress 时隐藏窗口，Linux 和 macOS 都能常驻后台。",
                    true,
                ),
                (
                    15_800,
                    22_000,
                    "TSX 层的 Signals 只负责维护当前播放进度和字幕流，真正的音频线程和 SQLite 写入全部放在 Rust nshm 模块里避免阻塞 QuickJS。",
                    false,
                ),
                (
                    22_500,
                    27_500,
                    "视觉风格延续极简黑白灰和 1px 细边框，时间戳统一用等宽字体和 tabular-nums，保证播放滚动时数字不会左右抖动。",
                    false,
                ),
            ],
        },
        SeedItem {
            id: "sess_local_first",
            title: "Local-First 桌面工具技术播客摘录",
            source_type: "mixed",
            asr_provider: "FunASR WS",
            started_at: now - day - 2 * hour,
            duration_ms: 26_000,
            segments: &[
                (
                    1_000,
                    7_000,
                    "Many desktop utilities fail because they start with cloud sync before solving local latency and storage reliability.",
                    false,
                ),
                (
                    7_500,
                    14_000,
                    "把录音和字幕都留在本地磁盘有一个隐性好处：你不需要考虑敏感会议内容上传合规，而且搜索速度永远取决于本机 SSD。",
                    true,
                ),
                (
                    14_800,
                    20_500,
                    "如果以后确实要做统计分析或者导出报告，DuckDB 可以直接读取现成的 SQLite 数据库文件，不需要为了分析场景牺牲日常写入性能。",
                    false,
                ),
                (
                    21_000,
                    25_500,
                    "The best ambient recorder is the one you forget is running until you need to recall a specific sentence from three hours ago.",
                    true,
                ),
            ],
        },
        SeedItem {
            id: "sess_standup",
            title: "周三产品需求同步与交互细节确认",
            source_type: "mic",
            asr_provider: "sherpa-onnx",
            started_at: now - 3 * day,
            duration_ms: 22_000,
            segments: &[
                (
                    1_000,
                    7_500,
                    "历史工作区不要堆太多装饰卡片，左侧留给会话检索，右侧上方放波形时间轴，下方直接给到可点击的字幕阅读流。",
                    false,
                ),
                (
                    8_200,
                    14_500,
                    "导出格式首版支持 Markdown、SRT 和 TXT 就够用了，Markdown 里把带书签的句子自动加上标记方便整理。",
                    true,
                ),
                (
                    15_200,
                    21_500,
                    "快捷键先定三个高频操作：Command K 搜索、空格控制回放暂停、Command Shift B 给当前正在说的一句打书签。",
                    false,
                ),
            ],
        },
    ];

    for seed in seeds {
        if db.get_session(seed.id)?.is_some() {
            continue;
        }
        let rel_path = format!("audio/{}.flac", seed.id);
        let full_path = data_dir.join(&rel_path);
        let ranges: Vec<(i64, i64)> = seed.segments.iter().map(|s| (s.0, s.1)).collect();
        generate_demo_flac(&full_path, seed.duration_ms, &ranges)?;
        let byte_size = std::fs::metadata(&full_path)?.len() as i64;

        db.create_session(
            seed.id,
            seed.title,
            seed.source_type,
            "completed",
            "FLAC 16kHz",
            seed.asr_provider,
            &rel_path,
            seed.started_at,
        )?;
        db.finalize_session(
            seed.id,
            &rel_path,
            byte_size,
            seed.started_at + seed.duration_ms,
            seed.duration_ms,
            "completed",
        )?;

        for &(start_ms, end_ms, text, bookmarked) in seed.segments {
            db.insert_segment(
                seed.id,
                start_ms,
                end_ms,
                text,
                Some(seed.source_type),
                true,
                bookmarked,
            )?;
        }
    }

    Ok(())
}

/// Exposes the native Echo module to TSX under `"echo-native"`.
#[native_module("echo-native")]
fn native(registry: &mut Registry) {
    registry.module::<EchoNative>();
}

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
        let loaded = load_config(tmp.path());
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
        use crate::asr::worker::AsyncAsrWorker;
        use std::sync::{Arc, Mutex};

        struct MockEngine {
            seen_samples: Arc<Mutex<usize>>,
            finished: Arc<Mutex<bool>>,
        }

        impl AsrEngine for MockEngine {
            fn start(&mut self, _sample_rate: u32) -> anyhow::Result<()> {
                Ok(())
            }
            fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> anyhow::Result<()> {
                *self.seen_samples.lock().unwrap() += pcm_16k_mono.len();
                Ok(())
            }
            fn finish(&mut self) -> anyhow::Result<()> {
                *self.finished.lock().unwrap() = true;
                Ok(())
            }
        }

        let seen = Arc::new(Mutex::new(0usize));
        let finished = Arc::new(Mutex::new(false));
        let mut worker = AsyncAsrWorker::spawn(Box::new(MockEngine {
            seen_samples: seen.clone(),
            finished: finished.clone(),
        }))
        .unwrap();

        worker.push_pcm(&[0.1; 1600]).unwrap();
        worker.push_pcm(&[0.2; 3200]).unwrap();
        worker.finish().unwrap();

        assert_eq!(*seen.lock().unwrap(), 4800);
        assert!(*finished.lock().unwrap());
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
}
