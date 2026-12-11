//! Live audio capture via `cpal` (and deterministic simulation mode for tests).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use uuid::Uuid;

use crate::asr::cloud::CloudWsAsrEngine;
use crate::asr::local::create_local_asr_engine;
use crate::asr::worker::AsyncAsrWorker;
use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::denoise::{MicDenoiser, mix_system_audio};
use crate::audio::devices::device_name;
use crate::audio::echo_cancel::EchoCanceller;
use crate::audio::macos_perm::{
    MicPermission, diagnose_silent_input, ensure_mic_permission, inspect_input_hardware,
};
use crate::audio::playback_reference::{PlaybackBuffer, PlaybackReference};
use crate::audio::resampler::{MonoResampler, TARGET_SAMPLE_RATE, f32_to_i16, rms_level};
use crate::audio::writer::SessionAudioWriter;
use crate::db::{Database, now_unix_ms};
use crate::types::{
    AudioLevelEvent, AudioTestLevelEvent, AudioTestStatusDto, NativeEvent, SessionStateEvent,
    SessionSummary, StartSessionRequest, TranscriptFinalEvent, TranscriptInterimEvent,
};

/// Event emitter callback used inside background capture/playback threads.
pub type EventEmitter = Arc<dyn Fn(NativeEvent) + Send + Sync>;

enum WorkerCmd {
    Mic { samples: Vec<f32>, system: Vec<i16> },
    Pcm(Vec<f32>),
    SetMicDenoiser(Option<MicDenoiser>),
    EnableEchoCancellation,
    DisableEchoCancellation,
    Stop(mpsc::Sender<Result<(String, i64, i64)>>),
}

#[derive(Clone, Copy)]
struct CaptureOptions {
    mix_playback: bool,
    cancel_echo: bool,
}

struct MicPipeline {
    denoiser: Option<MicDenoiser>,
    echo_canceller: Option<EchoCanceller>,
    mix_playback: bool,
}

impl MicPipeline {
    fn process(&mut self, mut mic: Vec<f32>, mut render: Vec<i16>) -> Vec<f32> {
        if let Some(aec) = &mut self.echo_canceller {
            (mic, render) = aec.process(&mic, &render);
        }
        self.denoise_and_mix(mic, render)
    }

    fn denoise_and_mix(&mut self, mut mic: Vec<f32>, mut render: Vec<i16>) -> Vec<f32> {
        if !self.mix_playback {
            render.clear();
        }
        if mic.is_empty() {
            return mic;
        }
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.process(&mic, render)
        } else {
            mix_system_audio(&mut mic, render);
            mic
        }
    }

    fn set_denoiser(&mut self, next: Option<MicDenoiser>) -> Vec<f32> {
        let tail = self
            .denoiser
            .as_mut()
            .map_or_else(Vec::new, MicDenoiser::flush);
        self.denoiser = next;
        tail
    }

    fn flush_echo(&mut self) -> Vec<f32> {
        self.echo_canceller.take().map_or_else(Vec::new, |mut aec| {
            let (mic, render) = aec.flush();
            self.denoise_and_mix(mic, render)
        })
    }

    fn flush(&mut self) -> Vec<f32> {
        let mut tail = self.flush_echo();
        tail.extend(self.set_denoiser(None));
        tail
    }
}

struct StreamThread {
    stop_tx: mpsc::Sender<()>,
    join: Option<JoinHandle<()>>,
}

impl StreamThread {
    fn drop_streams(&mut self) {
        let _ = self.stop_tx.send(());
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Wrapper owning a live recording session and its input stream thread.
pub struct RecordingController {
    pub session_id: String,
    pub codec: String,
    pub asr_engine: String,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<WorkerCmd>,
    worker_join: Option<JoinHandle<()>>,
    stream_thread: Mutex<Option<StreamThread>>,
}

impl RecordingController {
    pub(crate) fn set_mic_denoiser(&self, denoiser: Option<MicDenoiser>) -> Result<()> {
        self.cmd_tx
            .send(WorkerCmd::SetMicDenoiser(denoiser))
            .map_err(|_| anyhow::anyhow!("录音处理线程已结束"))?;
        Ok(())
    }

    /// Starts a live or simulated recording session and returns its controller.
    pub fn start(
        data_dir: &Path,
        db: Arc<Database>,
        emitter: EventEmitter,
        req: &StartSessionRequest,
        session_id: String,
    ) -> Result<Self> {
        let codec = req.codec.clone().unwrap_or_else(|| "FLAC 16kHz".to_owned());
        let asr_mode = req.asr_mode.clone().unwrap_or_else(|| "local".to_owned());
        let local_model = req
            .local_model
            .clone()
            .unwrap_or_else(|| "sensevoice".to_owned());
        let vad_silence_ms = req.vad_silence_ms.unwrap_or(800);
        let cloud_provider = req
            .cloud_provider
            .clone()
            .unwrap_or_else(|| "FunASR WS".to_owned());
        let cloud_endpoint = req.cloud_endpoint.clone().unwrap_or_default();
        let cloud_api_key = req.cloud_api_key.clone().unwrap_or_default();
        let cloud_api_secret = req.cloud_api_secret.clone().unwrap_or_default();
        let source_type = req.source_type.clone().unwrap_or_else(|| "mic".to_owned());
        let mix_playback = source_type == "mixed";
        let capture = CaptureOptions {
            mix_playback,
            cancel_echo: req.echo_cancellation.unwrap_or(mix_playback),
        };
        let mic_device = req
            .mic_device
            .clone()
            .unwrap_or_else(|| "default".to_owned());
        let simulate = req.simulate_input.unwrap_or(false);
        let denoiser = if req.mic_noise_suppression.unwrap_or(false) {
            Some(MicDenoiser::new().context("无法启动麦克风降噪")?)
        } else {
            None
        };

        let (bare_dev_host, active_dev_name) = if !simulate {
            let bare = match ensure_mic_permission() {
                MicPermission::Authorized => false,
                MicPermission::NoUsageDescription => true,
                MicPermission::Denied => {
                    anyhow::bail!(
                        "麦克风权限未授权：请在「系统设置 → 隐私与安全性 → 麦克风」中允许 Echo（或当前终端）访问麦克风"
                    );
                }
            };
            let resolved_name = resolve_input_device(&cpal::default_host(), &mic_device)
                .ok()
                .as_ref()
                .and_then(device_name)
                .unwrap_or_else(|| mic_device.clone());
            (bare, resolved_name)
        } else {
            (false, mic_device.clone())
        };

        let paused = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));

        let sid_for_sink = session_id.clone();
        let db_for_sink = db.clone();
        let emitter_for_sink = emitter.clone();
        let speaker_tag = if source_type == "mixed" {
            "mixed".to_owned()
        } else {
            "mic".to_owned()
        };

        let asr_sink: AsrSink = Arc::new(move |out: AsrOutput| match out {
            AsrOutput::Interim {
                utterance_id,
                text,
                start_ms,
                end_ms,
            } => {
                let ev = TranscriptInterimEvent {
                    utterance_id,
                    session_id: sid_for_sink.clone(),
                    text,
                    start_ms,
                    end_ms,
                    is_final: false,
                };
                if let Ok(json) = serde_json::to_string(&ev) {
                    emitter_for_sink(NativeEvent {
                        topic: "transcript_interim",
                        json,
                    });
                }
            }
            AsrOutput::Final {
                utterance_id,
                text,
                start_ms,
                end_ms,
            } => {
                match db_for_sink.insert_segment(
                    &sid_for_sink,
                    start_ms,
                    end_ms,
                    &text,
                    Some(&speaker_tag),
                    true,
                    false,
                ) {
                    Ok(segment) => {
                        let ev = TranscriptFinalEvent {
                            utterance_id,
                            segment,
                        };
                        if let Ok(json) = serde_json::to_string(&ev) {
                            emitter_for_sink(NativeEvent {
                                topic: "transcript_final",
                                json,
                            });
                        }
                    }
                    Err(e) => {
                        log::error!("failed to persist finalized segment: {e}");
                    }
                }
            }
        });

        let (mut inner_asr, asr_engine): (Box<dyn AsrEngine>, String) = if asr_mode == "cloud" {
            let warning_emitter = emitter.clone();
            let warning_session = session_id.clone();
            let engine = CloudWsAsrEngine::new(
                cloud_provider.clone(),
                cloud_endpoint,
                cloud_api_key,
                cloud_api_secret,
                asr_sink.clone(),
                Arc::new(move |message| {
                    emit_session_state(
                        &warning_emitter,
                        &warning_session,
                        "warning",
                        Some(message),
                    );
                }),
            );
            (Box::new(engine), cloud_provider)
        } else {
            let (engine, name) =
                create_local_asr_engine(data_dir, &local_model, vad_silence_ms, asr_sink.clone());
            (engine, name.to_owned())
        };
        inner_asr.start(TARGET_SAMPLE_RATE)?;
        let writer = SessionAudioWriter::create(data_dir, &session_id)?;
        let asr: Box<dyn AsrEngine> = Box::new(AsyncAsrWorker::spawn(inner_asr)?);

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let worker_join = spawn_processing_worker(
            data_dir.to_path_buf(),
            db.clone(),
            emitter.clone(),
            session_id.clone(),
            codec.clone(),
            active_dev_name.clone(),
            bare_dev_host,
            writer,
            asr,
            MicPipeline {
                denoiser,
                echo_canceller: None,
                mix_playback,
            },
            cmd_rx,
        )?;

        let stream_thread = if simulate {
            spawn_simulated_input_thread(paused.clone(), stopped.clone(), cmd_tx.clone(), asr_sink)?
        } else {
            let warning_emitter = emitter.clone();
            let warning_session = session_id.clone();
            spawn_cpal_input_thread(
                mic_device,
                capture,
                paused.clone(),
                stopped.clone(),
                cmd_tx.clone(),
                move |message| {
                    emit_session_state(&warning_emitter, &warning_session, "warning", Some(message))
                },
            )?
        };

        emit_session_state(&emitter, &session_id, "recording", None);
        if !simulate && let Some(issue) = inspect_input_hardware(&active_dev_name) {
            emit_session_state(&emitter, &session_id, "warning", Some(issue.message));
        }

        Ok(Self {
            session_id,
            codec,
            asr_engine,
            paused,
            stopped,
            cmd_tx,
            worker_join: Some(worker_join),
            stream_thread: Mutex::new(Some(stream_thread)),
        })
    }

    /// Pauses audio writing & ASR forwarding while keeping the session open.
    pub fn pause(&self, db: &Database, emitter: &EventEmitter) -> Result<()> {
        self.paused.store(true, Ordering::SeqCst);
        db.set_session_status(&self.session_id, "paused")?;
        emit_session_state(emitter, &self.session_id, "paused", None);
        Ok(())
    }

    /// Resumes audio writing & ASR forwarding.
    pub fn resume(&self, db: &Database, emitter: &EventEmitter) -> Result<()> {
        self.paused.store(false, Ordering::SeqCst);
        db.set_session_status(&self.session_id, "recording")?;
        emit_session_state(emitter, &self.session_id, "recording", None);
        Ok(())
    }

    /// Stops capture, flushes & encodes the single-session audio file, updates SQLite, and returns the finalized summary.
    pub fn stop(mut self, db: &Database, emitter: &EventEmitter) -> Result<SessionSummary> {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(mut st) = self.stream_thread.lock().unwrap().take() {
            st.drop_streams();
        }

        let (reply_tx, reply_rx) = mpsc::channel();
        let _ = self.cmd_tx.send(WorkerCmd::Stop(reply_tx));
        let res = reply_rx
            .recv_timeout(Duration::from_secs(10))
            .context("timed out waiting for audio writer to finalize")??;
        if let Some(j) = self.worker_join.take() {
            let _ = j.join();
        }

        let (rel_path, byte_size, duration_ms) = res;
        let ended_at = now_unix_ms();
        db.finalize_session(
            &self.session_id,
            &rel_path,
            byte_size,
            ended_at,
            duration_ms,
            "completed",
        )?;
        emit_session_state(emitter, &self.session_id, "stopped", None);

        db.get_session(&self.session_id)?
            .context("finalized session missing from SQLite")
    }
}

fn emit_session_state(
    emitter: &EventEmitter,
    session_id: &str,
    state: &str,
    message: Option<String>,
) {
    let ev = SessionStateEvent {
        session_id: session_id.to_owned(),
        state: state.to_owned(),
        message,
    };
    if let Ok(json) = serde_json::to_string(&ev) {
        emitter(NativeEvent {
            topic: "session_state",
            json,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_processing_worker(
    data_dir: PathBuf,
    db: Arc<Database>,
    emitter: EventEmitter,
    session_id: String,
    codec: String,
    device_name: String,
    bare_dev_host: bool,
    mut writer: SessionAudioWriter,
    mut asr: Box<dyn AsrEngine>,
    mut pipeline: MicPipeline,
    rx: mpsc::Receiver<WorkerCmd>,
) -> Result<JoinHandle<()>> {
    let handle = thread::Builder::new()
        .name("echo-audio-worker".to_owned())
        .spawn(move || {
            let mut i16_buf = Vec::with_capacity(4096);
            let mut last_level_emit = Instant::now() - Duration::from_millis(100);
            let mut last_db_progress = Instant::now();
            let mut seen_nonzero_audio = false;
            let mut warned_silence = false;

            while let Ok(cmd) = rx.recv() {
                let (pcm_16k, stop) = match cmd {
                    WorkerCmd::Mic { samples, system } => (pipeline.process(samples, system), None),
                    WorkerCmd::Pcm(samples) => (samples, None),
                    WorkerCmd::SetMicDenoiser(next) => (pipeline.set_denoiser(next), None),
                    WorkerCmd::EnableEchoCancellation => {
                        pipeline.echo_canceller = Some(EchoCanceller::new());
                        continue;
                    }
                    WorkerCmd::DisableEchoCancellation => (pipeline.flush_echo(), None),
                    WorkerCmd::Stop(reply) => (pipeline.flush(), Some(reply)),
                };

                if !pcm_16k.is_empty() {
                    if !seen_nonzero_audio && pcm_16k.iter().any(|&s| s.abs() > 1e-6) {
                        seen_nonzero_audio = true;
                    }
                    i16_buf.clear();
                    f32_to_i16(&pcm_16k, &mut i16_buf);
                    if let Err(e) = writer.write_i16(&i16_buf) {
                        log::error!("audio writer error: {e}");
                    }
                    if let Err(e) = asr.push_pcm(&pcm_16k) {
                        log::warn!("ASR push_pcm error: {e}");
                    }

                    let elapsed_ms = writer.duration_ms();
                    if !seen_nonzero_audio && !warned_silence && elapsed_ms >= 2000 {
                        warned_silence = true;
                        let issue = diagnose_silent_input(&device_name, bare_dev_host);
                        emit_session_state(&emitter, &session_id, "warning", Some(issue.message));
                    }
                    if last_level_emit.elapsed() >= Duration::from_millis(50) {
                        last_level_emit = Instant::now();
                        let level = (rms_level(&pcm_16k) * 4.2).clamp(0.0, 1.0);
                        let ev = AudioLevelEvent { level, elapsed_ms };
                        if let Ok(json) = serde_json::to_string(&ev) {
                            emitter(NativeEvent {
                                topic: "audio_level",
                                json,
                            });
                        }
                    }
                    if last_db_progress.elapsed() >= Duration::from_secs(2) {
                        last_db_progress = Instant::now();
                        let _ = db.update_session_progress(&session_id, elapsed_ms);
                    }
                }

                if let Some(reply) = stop {
                    let _ = asr.finish();
                    let result = writer.finalize(&data_dir, &session_id, &codec);
                    let _ = reply.send(result);
                    break;
                }
            }
        })?;
    Ok(handle)
}

fn spawn_cpal_input_thread(
    mic_device: String,
    capture: CaptureOptions,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<WorkerCmd>,
    warn: impl Fn(String) + Send + 'static,
) -> Result<StreamThread> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();

    let join = thread::Builder::new()
        .name("echo-cpal-in".to_owned())
        .spawn(move || {
            let init = open_cpal_streams(&mic_device, capture, paused, stopped, cmd_tx, warn);
            match init {
                Ok(streams) => {
                    let _ = ready_tx.send(Ok(()));
                    let _ = stop_rx.recv();
                    drop(streams);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        })?;

    ready_rx
        .recv()
        .context("audio input thread terminated prematurely")??;

    Ok(StreamThread {
        stop_tx,
        join: Some(join),
    })
}

fn resolve_input_device(host: &cpal::Host, mic_device: &str) -> Result<cpal::Device> {
    if mic_device == "default" || mic_device.trim().is_empty() {
        host.default_input_device()
            .context("未找到可用的系统默认麦克风设备")
    } else {
        host.input_devices()?
            .find(|d| device_name(d).as_deref() == Some(mic_device))
            .or_else(|| host.default_input_device())
            .context("未找到指定的麦克风输入设备")
    }
}

/// Converts normalized RMS energy `[0.0, 1.0]` to decibels clamped to `[-96.0, 0.0]`.
pub fn rms_to_db(rms: f64) -> f64 {
    if rms <= 1e-6 {
        -96.0
    } else {
        (20.0 * rms.log10()).clamp(-96.0, 0.0)
    }
}

/// Ephemeral microphone test session streaming live input RMS/dB without writing files or DB rows.
pub struct AudioTestController {
    stopped: Arc<AtomicBool>,
    stream_thread: Mutex<Option<StreamThread>>,
}

impl AudioTestController {
    /// Opens the chosen input device via `cpal` and emits `"audio_test_level"` events at ~20Hz.
    pub fn start(mic_device: &str, emitter: EventEmitter) -> Result<(Self, AudioTestStatusDto)> {
        let (perm, bare_dev_host) = match ensure_mic_permission() {
            MicPermission::Authorized => ("authorized", false),
            MicPermission::NoUsageDescription => ("no_usage_description", true),
            MicPermission::Denied => {
                anyhow::bail!(
                    "麦克风权限未授权：请在「系统设置 → 隐私与安全性 → 麦克风」中允许 Echo（或当前终端）访问麦克风"
                );
            }
        };

        let host = cpal::default_host();
        let device = resolve_input_device(&host, mic_device)?;
        let device_name =
            device_name(&device).unwrap_or_else(|| "System Default Microphone".to_owned());
        let supported = device
            .default_input_config()
            .context("无法读取音频输入设备默认配置")?;
        let sample_rate = supported.sample_rate();
        let channels = supported.channels();
        let initial_issue = inspect_input_hardware(&device_name);

        let stopped = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();

        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();

        let stopped_stream = stopped.clone();
        let mic_name_owned = device_name.clone();
        let stream_join = thread::Builder::new()
            .name("echo-test-in".to_owned())
            .spawn(move || {
                let open_res = (|| -> Result<cpal::Stream> {
                    let host = cpal::default_host();
                    let dev = resolve_input_device(&host, &mic_name_owned)?;
                    let stream =
                        build_input_stream(&dev, paused, stopped_stream, move |pcm, _| {
                            let _ = cmd_tx.send(WorkerCmd::Pcm(pcm));
                        })?;
                    stream.play()?;
                    Ok(stream)
                })();
                match open_res {
                    Ok(stream) => {
                        let _ = ready_tx.send(Ok(()));
                        let _ = stop_rx.recv();
                        drop(stream);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })?;

        ready_rx
            .recv()
            .context("audio test input thread terminated prematurely")??;

        let stopped_worker = stopped.clone();
        let diag_device_name = device_name.clone();
        let mut last_diag = Instant::now() - Duration::from_millis(600);
        let mut cached_issue = initial_issue.clone();
        let mut seen_signal = false;
        thread::Builder::new()
            .name("echo-test-meter".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let mut last_emit = Instant::now() - Duration::from_millis(60);
                let mut win_samples: Vec<f32> = Vec::with_capacity(1600);
                while let Ok(cmd) = cmd_rx.recv() {
                    if stopped_worker.load(Ordering::Relaxed) {
                        break;
                    }
                    if let WorkerCmd::Pcm(pcm_16k) = cmd {
                        win_samples.extend_from_slice(&pcm_16k);
                        if last_emit.elapsed() >= Duration::from_millis(50)
                            && !win_samples.is_empty()
                        {
                            last_emit = Instant::now();
                            let rms = rms_level(&win_samples);
                            let peak = win_samples
                                .iter()
                                .fold(0.0_f64, |acc, &s| acc.max((s as f64).abs()));
                            let has_signal = peak > 1e-5;
                            if has_signal {
                                seen_signal = true;
                                cached_issue = None;
                            } else if !seen_signal
                                && last_diag.elapsed() >= Duration::from_millis(500)
                            {
                                last_diag = Instant::now();
                                let elapsed_ms = started.elapsed().as_millis() as i64;
                                cached_issue = if elapsed_ms >= 1500 {
                                    Some(diagnose_silent_input(&diag_device_name, bare_dev_host))
                                } else {
                                    inspect_input_hardware(&diag_device_name)
                                };
                            }
                            let level = (rms * 4.2).clamp(0.0, 1.0);
                            let db = rms_to_db(rms);
                            let ev = AudioTestLevelEvent {
                                level,
                                peak,
                                db,
                                has_signal,
                                elapsed_ms: started.elapsed().as_millis() as i64,
                                warning_badge: cached_issue.as_ref().map(|i| i.badge.to_owned()),
                                warning_message: cached_issue.as_ref().map(|i| i.message.clone()),
                            };
                            if let Ok(json) = serde_json::to_string(&ev) {
                                emitter(NativeEvent {
                                    topic: "audio_test_level",
                                    json,
                                });
                            }
                            win_samples.clear();
                        }
                    }
                }
            })?;

        let status = AudioTestStatusDto {
            device_name,
            sample_rate,
            channels,
            permission: perm.to_owned(),
            warning_badge: initial_issue.as_ref().map(|i| i.badge.to_owned()),
            warning_message: initial_issue.map(|i| i.message),
        };

        Ok((
            Self {
                stopped,
                stream_thread: Mutex::new(Some(StreamThread {
                    stop_tx,
                    join: Some(stream_join),
                })),
            },
            status,
        ))
    }

    /// Stops the live audio input test stream.
    pub fn stop(self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(mut st) = self.stream_thread.lock().unwrap().take() {
            st.drop_streams();
        }
    }
}

fn open_cpal_streams(
    mic_device: &str,
    capture: CaptureOptions,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<WorkerCmd>,
    warn: impl Fn(String) + Send + 'static,
) -> Result<Vec<cpal::Stream>> {
    let host = cpal::default_host();
    let device = resolve_input_device(&host, mic_device)?;
    let mut streams = Vec::new();
    let mut playback = if capture.mix_playback || capture.cancel_echo {
        match open_playback_reference(&host, &device, &stopped, &mut streams) {
            Ok(playback) => Some(playback),
            Err(err) => {
                log::warn!("Playback reference unavailable: {err:#}");
                warn(format!("未能采集系统播放，本次只录制麦克风：{err:#}"));
                None
            }
        }
    } else {
        None
    };
    if capture.cancel_echo && playback.is_some() {
        cmd_tx
            .send(WorkerCmd::EnableEchoCancellation)
            .map_err(|_| anyhow::anyhow!("录音处理线程已结束"))?;
    }

    let mic_stream = build_input_stream(&device, paused, stopped, move |samples, paused| {
        let system = match playback
            .as_mut()
            .map(|input| input.read((!paused).then_some(samples.len())))
        {
            Some(Ok(samples)) => samples,
            Some(Err(err)) => {
                log::warn!("System audio capture stopped: {err:#}");
                warn("系统播放采集已中断，录音继续使用麦克风".to_owned());
                playback = None;
                let _ = cmd_tx.send(WorkerCmd::DisableEchoCancellation);
                Vec::new()
            }
            None => Vec::new(),
        };
        if !paused {
            let _ = cmd_tx.send(WorkerCmd::Mic { samples, system });
        }
    })?;
    mic_stream.play()?;
    streams.push(mic_stream);
    Ok(streams)
}

fn open_playback_reference(
    host: &cpal::Host,
    mic: &cpal::Device,
    stopped: &Arc<AtomicBool>,
    streams: &mut Vec<cpal::Stream>,
) -> Result<PlaybackReference> {
    #[cfg(target_os = "linux")]
    let native_error = match super::linux_monitor::MonitorCapture::open() {
        Ok(monitor) => return Ok(PlaybackReference::Monitor(monitor)),
        Err(err) => anyhow::Error::new(err).context("无法打开 PipeWire / PulseAudio 播放监视流"),
    };
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let native_error = match (|| {
        #[cfg(target_os = "macos")]
        let device = super::devices::macos_loopback_device(host)?;
        #[cfg(target_os = "windows")]
        let device = host.default_output_device().context("没有默认播放设备")?;
        let config = device.default_output_config()?;
        open_loopback_stream(&device, config, stopped, streams)
    })() {
        Ok(playback) => return Ok(playback),
        Err(err) => err.context("无法打开系统音频回环"),
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let native_error = anyhow::anyhow!("未找到可用的 BlackHole / Loopback 虚拟输入");

    let mic_name = device_name(mic);
    for device in host.input_devices()? {
        let Some(name) = device_name(&device) else {
            continue;
        };
        if Some(&name) == mic_name.as_ref() || !super::devices::is_monitor_name(&name) {
            continue;
        }
        if let Ok(config) = device.default_input_config()
            && let Ok(playback) = open_loopback_stream(&device, config, stopped, streams)
        {
            return Ok(playback);
        }
    }
    Err(native_error)
}

fn open_loopback_stream(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    stopped: &Arc<AtomicBool>,
    streams: &mut Vec<cpal::Stream>,
) -> Result<PlaybackReference> {
    let (mut producer, consumer) = rtrb::RingBuffer::new(TARGET_SAMPLE_RATE as usize / 2);
    let stream = build_configured_input_stream(
        device,
        config,
        Arc::new(AtomicBool::new(false)),
        stopped.clone(),
        move |samples, _| {
            for sample in samples {
                if producer.push(sample).is_err() {
                    break;
                }
            }
        },
    )?;
    stream.play()?;
    streams.push(stream);
    Ok(PlaybackReference::Buffered(PlaybackBuffer::new(consumer)))
}

fn build_input_stream(
    device: &cpal::Device,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    on_pcm: impl FnMut(Vec<f32>, bool) + Send + 'static,
) -> Result<cpal::Stream> {
    let supported = device
        .default_input_config()
        .context("无法读取音频输入设备默认配置")?;
    build_configured_input_stream(device, supported, paused, stopped, on_pcm)
}

fn build_configured_input_stream(
    device: &cpal::Device,
    supported: cpal::SupportedStreamConfig,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    mut on_pcm: impl FnMut(Vec<f32>, bool) + Send + 'static,
) -> Result<cpal::Stream> {
    let sample_rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let err_fn = |err| log::error!("cpal input stream error: {err}");

    let mut resampler = MonoResampler::new(sample_rate, channels);
    let mut push = move |data: &[f32]| {
        if stopped.load(Ordering::Relaxed) {
            return;
        }
        let mut out = Vec::with_capacity(data.len() / channels.max(1));
        resampler.push_interleaved(data, &mut out);
        if !out.is_empty() {
            on_pcm(out, paused.load(Ordering::Relaxed));
        }
    };

    let stream = match sample_format {
        cpal::SampleFormat::F32 => {
            device.build_input_stream(config, move |data: &[f32], _| push(data), err_fn, None)?
        }
        cpal::SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _| {
                let floats: Vec<f32> = data.iter().map(|&s| f32::from(s) / 32768.0).collect();
                push(&floats);
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::U16 => device.build_input_stream(
            config,
            move |data: &[u16], _| {
                let floats: Vec<f32> = data
                    .iter()
                    .map(|&s| (f32::from(s) - 32768.0) / 32768.0)
                    .collect();
                push(&floats);
            },
            err_fn,
            None,
        )?,
        other => anyhow::bail!("unsupported cpal input sample format: {other:?}"),
    };

    Ok(stream)
}

fn spawn_simulated_input_thread(
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<WorkerCmd>,
    asr_sink: AsrSink,
) -> Result<StreamThread> {
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let script = [
        (
            "现在开始入字，音频流通过西帕尔实时采集",
            "现在开始录制，音频流正通过 cpal 以 16kHz 单声道实时送入转写管线。",
        ),
        (
            "未结束的句子会用蓝色显示，方便区分可能被就正的内容",
            "未结束的句子会用蓝色显示，方便区分可能被纠正的内容，断句结束后转为正常白色。",
        ),
        (
            "每一句定稿后的字幕都会写入本地数据库和全文索引",
            "每一句定稿后的字幕都会自动写入本地 SQLite，并同步更新 FTS5 检索索引。",
        ),
    ];

    let join = thread::Builder::new()
        .name("echo-sim-in".to_owned())
        .spawn(move || {
            let mut tick: u64 = 0;
            let mut line_idx: usize = 0;
            let mut step_in_line: usize = 0;
            let mut utterance_id = Uuid::new_v4().to_string();
            let mut utterance_start_ms: i64 = 0;
            let mut elapsed_ms: i64 = 0;
            let samples_per_tick = 800; // 50ms @ 16kHz

            loop {
                if stopped.load(Ordering::Relaxed) || stop_rx.try_recv().is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
                if paused.load(Ordering::Relaxed) || stopped.load(Ordering::Relaxed) {
                    continue;
                }

                // Synthesize soft audible harmonic wave (silent enough not to irritate, strong enough for waveform)
                let mut pcm = Vec::with_capacity(samples_per_tick);
                for i in 0..samples_per_tick {
                    let t = ((tick as usize * samples_per_tick + i) as f32)
                        / (TARGET_SAMPLE_RATE as f32);
                    let amp = 0.08 * (1.0 + 0.5 * (t * 3.0).sin());
                    let s = amp * (2.0 * std::f32::consts::PI * 330.0 * t).sin();
                    pcm.push(s);
                }
                let _ = cmd_tx.send(WorkerCmd::Mic {
                    samples: pcm,
                    system: Vec::new(),
                });
                tick += 1;
                elapsed_ms += 50;

                // Stream realistic interim -> correction -> final every ~2 ticks
                if tick.is_multiple_of(2) {
                    let (draft, final_text) = script[line_idx % script.len()];
                    let draft_chars: Vec<char> = draft.chars().collect();
                    step_in_line += 1;
                    if step_in_line <= draft_chars.len() {
                        let partial: String = draft_chars[..step_in_line].iter().collect();
                        asr_sink(AsrOutput::Interim {
                            utterance_id: utterance_id.clone(),
                            text: partial,
                            start_ms: utterance_start_ms,
                            end_ms: elapsed_ms,
                        });
                    } else if step_in_line <= draft_chars.len() + 3 {
                        asr_sink(AsrOutput::Interim {
                            utterance_id: utterance_id.clone(),
                            text: final_text.to_owned(),
                            start_ms: utterance_start_ms,
                            end_ms: elapsed_ms,
                        });
                    } else {
                        asr_sink(AsrOutput::Final {
                            utterance_id: utterance_id.clone(),
                            text: final_text.to_owned(),
                            start_ms: utterance_start_ms,
                            end_ms: elapsed_ms,
                        });
                        line_idx += 1;
                        step_in_line = 0;
                        utterance_id = Uuid::new_v4().to_string();
                        utterance_start_ms = elapsed_ms;
                    }
                }
            }
        })?;

    Ok(StreamThread {
        stop_tx,
        join: Some(join),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct CapturedAsr {
        samples: Vec<f32>,
        finishes: usize,
    }

    struct TrackingAsr(Arc<Mutex<CapturedAsr>>);

    impl AsrEngine for TrackingAsr {
        fn start(&mut self, _sample_rate: u32) -> Result<()> {
            Ok(())
        }

        fn push_pcm(&mut self, samples: &[f32]) -> Result<()> {
            self.0.lock().unwrap().samples.extend_from_slice(samples);
            Ok(())
        }

        fn finish(&mut self) -> Result<()> {
            self.0.lock().unwrap().finishes += 1;
            Ok(())
        }
    }

    #[test]
    fn switching_gtcrn_keeps_the_same_asr_session_and_flushes_pending_samples() {
        let data = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(data.path()).unwrap());
        let captured = Arc::new(Mutex::new(CapturedAsr::default()));
        let (tx, rx) = mpsc::channel();
        let worker = spawn_processing_worker(
            data.path().to_path_buf(),
            db,
            Arc::new(|_| {}),
            "switch-denoise".to_owned(),
            "WAV 16kHz".to_owned(),
            "test".to_owned(),
            false,
            SessionAudioWriter::create(data.path(), "switch-denoise").unwrap(),
            Box::new(TrackingAsr(captured.clone())),
            MicPipeline {
                denoiser: None,
                echo_canceller: None,
                mix_playback: true,
            },
            rx,
        )
        .unwrap();
        let send = |system_sample| {
            assert!(
                tx.send(WorkerCmd::Mic {
                    samples: vec![0.0; 800],
                    system: vec![system_sample; 800],
                })
                .is_ok()
            );
        };

        send(4096);
        assert!(
            tx.send(WorkerCmd::SetMicDenoiser(Some(MicDenoiser::new().unwrap())))
                .is_ok()
        );
        send(8192);
        assert!(tx.send(WorkerCmd::SetMicDenoiser(None)).is_ok());
        send(16384);

        let (reply, result) = mpsc::channel();
        assert!(tx.send(WorkerCmd::Stop(reply)).is_ok());
        let (path, _, duration) = result
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        worker.join().unwrap();
        let captured = captured.lock().unwrap();
        assert_eq!(
            captured.samples,
            [vec![0.125; 800], vec![0.25; 800], vec![0.5; 800]].concat()
        );
        assert_eq!(captured.finishes, 1);
        assert_eq!(duration, 150);
        assert_eq!(
            hound::WavReader::open(data.path().join(path))
                .unwrap()
                .duration(),
            2400
        );
    }
}
