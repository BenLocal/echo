//! Live audio capture via `cpal` (and deterministic simulation mode for tests).

use super::input_queue;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use uuid::Uuid;

use crate::asr::cloud::CloudWsAsrEngine;
use crate::asr::local::create_local_asr_engine;
use crate::asr::worker::AsyncAsrWorker;
use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::denoise::{DenoiseSession, MicDenoiser};
use crate::audio::devices::device_name;
use crate::audio::echo_cancel::EchoCanceller;
use crate::audio::macos_perm::{
    MicPermission, diagnose_silent_input, ensure_mic_permission, inspect_input_hardware,
};
use crate::audio::mixer::{MixSettings, Mixer};
use crate::audio::playback_reference::PlaybackReference;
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
    SetMicDenoiser(Option<MicDenoiser>),
    SetMix(MixSettings),
    EnableEchoCancellation,
    DisableEchoCancellation,
    Stop,
    SaveBeforeCloudDrain,
}

#[derive(Clone, Copy)]
struct CaptureOptions {
    mix_playback: bool,
    cancel_echo: bool,
}

impl CaptureOptions {
    fn new(source: &str, cancellation: Option<bool>) -> Self {
        let mix_playback = source == "mixed";
        Self {
            mix_playback,
            cancel_echo: cancellation.unwrap_or(mix_playback),
        }
    }
}

struct MicPipeline {
    mixer: Mixer,
    denoiser: Option<MicDenoiser>,
    echo_canceller: Option<EchoCanceller>,
    mix_playback: bool,
}

impl MicPipeline {
    fn process(&mut self, mic: &[f32], render: &[i16]) -> Vec<f32> {
        if let Some(aec) = &mut self.echo_canceller {
            let (mic, render) = aec.process(mic, render);
            return self.denoise_and_mix(&mic, &render);
        }
        self.denoise_and_mix(mic, render)
    }

    fn denoise_and_mix(&mut self, mic: &[f32], render: &[i16]) -> Vec<f32> {
        let render = if self.mix_playback { render } else { &[] };
        super::denoise::denoise_and_mix(self.denoiser.as_mut(), &mut self.mixer, mic, render)
    }

    fn set_denoiser(&mut self, next: Option<MicDenoiser>) -> Vec<f32> {
        let Some(mut previous) = std::mem::replace(&mut self.denoiser, next) else {
            return Vec::new();
        };
        let (mic, render) = previous.flush();
        self.mixer.process(&mic, render)
    }

    fn flush_echo(&mut self) -> Vec<f32> {
        self.echo_canceller.take().map_or_else(Vec::new, |mut aec| {
            let (mic, render) = aec.flush();
            self.denoise_and_mix(&mic, &render)
        })
    }

    fn flush(&mut self) -> Vec<f32> {
        let mut tail = self.flush_echo();
        tail.extend(self.set_denoiser(None));
        tail.extend(self.mixer.flush());
        tail
    }
}

// CPAL streams own their callbacks. Drop them before draining the writer or
// joining the meter, so no new samples can race the last flush.
struct Inputs {
    stopped: Arc<AtomicBool>,
    streams: Vec<cpal::Stream>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Inputs {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.streams.clear();
        if let Some(join) = self.thread.take() {
            let _ = join.join();
        }
    }
}

type Recording = (String, i64, i64);

pub struct RecordingController {
    pub session_id: String,
    pub codec: String,
    pub asr_engine: String,
    pub(crate) cloud: bool,
    pub(crate) denoising: DenoiseSession,
    paused: Arc<AtomicBool>,
    inputs: Inputs,
    cmd_tx: input_queue::Sender<WorkerCmd>,
    worker: JoinHandle<Result<Recording>>,
}

fn microphone_permission() -> Result<(&'static str, bool)> {
    match ensure_mic_permission() {
        MicPermission::Authorized => Ok(("authorized", false)),
        MicPermission::NoUsageDescription => Ok(("no_usage_description", true)),
        MicPermission::Denied => anyhow::bail!(
            "麦克风权限未授权：请在「系统设置 → 隐私与安全性 → 麦克风」中允许 Echo（或当前终端）访问麦克风"
        ),
    }
}

pub(crate) fn emit(emitter: &EventEmitter, topic: &'static str, event: impl serde::Serialize) {
    if let Ok(json) = serde_json::to_string(&event) {
        emitter(NativeEvent { topic, json });
    }
}

impl RecordingController {
    pub(crate) fn set_mix(&self, mix: MixSettings) -> Result<()> {
        self.cmd_tx
            .send(WorkerCmd::SetMix(mix))
            .map_err(|_| anyhow::anyhow!("录音处理线程已结束"))
    }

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
        let codec = super::writer::recording_codec(req.codec.as_deref());
        let capture = CaptureOptions::new(
            req.source_type.as_deref().unwrap_or("mic"),
            req.echo_cancellation,
        );
        let mic_device = req
            .mic_device
            .clone()
            .unwrap_or_else(|| "default".to_owned());
        let simulate = req.simulate_input.unwrap_or(false);
        let mut denoising = DenoiseSession::default();
        let denoiser = denoising.prepare(req.mic_noise_suppression.unwrap_or(false))?;
        let (device, bare_dev_host, active_dev_name) = if simulate {
            (None, false, mic_device)
        } else {
            let (_, bare) = microphone_permission()?;
            let device = resolve_input_device(&cpal::default_host(), &mic_device)?;
            let name = device_name(&device).unwrap_or(mic_device);
            (Some(device), bare, name)
        };

        let paused = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));

        let sid_for_sink = session_id.clone();
        let db_for_sink = db.clone();
        let emitter_for_sink = emitter.clone();
        let speaker_tag = if capture.mix_playback { "mixed" } else { "mic" };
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
                emit(&emitter_for_sink, "transcript_interim", ev);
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
                    Some(speaker_tag),
                    true,
                    false,
                ) {
                    Ok(segment) => {
                        let ev = TranscriptFinalEvent {
                            utterance_id,
                            segment,
                        };
                        emit(&emitter_for_sink, "transcript_final", ev);
                    }
                    Err(e) => {
                        log::error!("failed to persist finalized segment: {e}");
                    }
                }
            }
        });

        let (asr, asr_engine): (Box<dyn AsrEngine>, String) =
            if req.asr_mode.as_deref() == Some("cloud") {
                let cloud_provider = req.provider_name().to_owned();
                let warning_emitter = emitter.clone();
                let warning_session = session_id.clone();
                let mut engine = CloudWsAsrEngine::new(
                    cloud_provider.clone(),
                    req.cloud_plugin_settings
                        .as_ref()
                        .map(|map| map.0.clone())
                        .unwrap_or_else(|| {
                            crate::asr::cloud::legacy_settings(
                                req.cloud_endpoint.clone(),
                                req.cloud_api_key.clone(),
                                req.cloud_api_secret.clone(),
                            )
                        }),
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
                engine.start(TARGET_SAMPLE_RATE)?;
                (Box::new(engine), cloud_provider)
            } else {
                let (mut engine, name) = create_local_asr_engine(
                    data_dir,
                    req.local_model.as_deref().unwrap_or("sensevoice"),
                    req.vad_silence_ms.unwrap_or(800),
                    asr_sink.clone(),
                );
                engine.start(TARGET_SAMPLE_RATE)?;
                (Box::new(AsyncAsrWorker::spawn(engine)?), name.to_owned())
            };
        let writer = SessionAudioWriter::for_codec(data_dir, &session_id, codec)?;

        let (cmd_tx, cmd_rx) = input_queue::channel(capture.mix_playback || capture.cancel_echo);
        let worker = spawn_processing_worker(
            data_dir.to_path_buf(),
            db.clone(),
            emitter.clone(),
            session_id.clone(),
            codec,
            active_dev_name.clone(),
            bare_dev_host,
            writer,
            asr,
            MicPipeline {
                mixer: Mixer::new(MixSettings {
                    auto_gain: req.auto_gain.unwrap_or(true),
                    mic: req.mic_volume.unwrap_or(100),
                    system: req.system_volume.unwrap_or(100),
                }),
                denoiser,
                echo_canceller: None,
                mix_playback: capture.mix_playback,
            },
            cmd_rx,
        )?;

        let mut inputs = Inputs {
            stopped: stopped.clone(),
            streams: Vec::new(),
            thread: None,
        };
        if let Some(device) = device {
            let warning_emitter = emitter.clone();
            let warning_session = session_id.clone();
            inputs.streams = open_cpal_streams(
                &device,
                capture,
                paused.clone(),
                stopped,
                cmd_tx.clone(),
                move |message| {
                    emit_session_state(&warning_emitter, &warning_session, "warning", Some(message))
                },
            )?;
        } else {
            inputs.thread = Some(spawn_simulated_input_thread(
                paused.clone(),
                stopped,
                cmd_tx.clone(),
                asr_sink,
            )?);
        }

        emit_session_state(&emitter, &session_id, "recording", None);
        if !simulate && let Some(issue) = inspect_input_hardware(&active_dev_name) {
            emit_session_state(&emitter, &session_id, "warning", Some(issue.message));
        }

        Ok(Self {
            session_id,
            codec: codec.into(),
            asr_engine,
            cloud: req.asr_mode.as_deref() == Some("cloud"),
            denoising,
            paused,
            inputs,
            cmd_tx,
            worker,
        })
    }

    pub(crate) fn set_paused(
        &self,
        paused: bool,
        db: &Database,
        emitter: &EventEmitter,
    ) -> Result<()> {
        let state = if paused { "paused" } else { "recording" };
        // Keep the previous capture mode when SQLite rejects the command.
        // In particular, a failed resume must never reopen a paused microphone.
        db.set_session_status(&self.session_id, state)?;
        self.paused.store(paused, Ordering::SeqCst);
        emit_session_state(emitter, &self.session_id, state, None);
        Ok(())
    }

    /// Release the device before allowing another session to start. The
    /// caller still waits for the last transcript before reporting completion.
    pub fn stop(self, db: &Database, emitter: &EventEmitter) -> Result<SessionSummary> {
        self.stop_with_release(db, emitter, || {})
    }

    pub(crate) fn stop_with_release(
        self,
        db: &Database,
        emitter: &EventEmitter,
        release: impl FnOnce(),
    ) -> Result<SessionSummary> {
        drop(self.inputs);
        let cmd = if self.cloud {
            WorkerCmd::SaveBeforeCloudDrain
        } else {
            WorkerCmd::Stop
        };
        let _ = self.cmd_tx.send(cmd);
        release();
        self.worker
            .join()
            .map_err(|_| anyhow::anyhow!("audio writer panicked"))??;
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
    emit(emitter, "session_state", ev);
}

#[allow(clippy::too_many_arguments)]
fn spawn_processing_worker(
    data_dir: PathBuf,
    db: Arc<Database>,
    emitter: EventEmitter,
    session_id: String,
    codec: &'static str,
    device_name: String,
    bare_dev_host: bool,
    mut writer: SessionAudioWriter,
    mut asr: Box<dyn AsrEngine>,
    mut pipeline: MicPipeline,
    rx: input_queue::Receiver<WorkerCmd>,
) -> Result<JoinHandle<Result<Recording>>> {
    let handle = thread::Builder::new()
        .name("echo-audio-worker".to_owned())
        .spawn(move || {
            let mut i16_buf = Vec::with_capacity(4096);
            let mut last_level_emit = Instant::now() - Duration::from_millis(100);
            let mut last_db_progress = Instant::now();
            let mut seen_nonzero_audio = false;
            let mut warned_silence = false;
            let mut asr_open = true;

            loop {
                let cmd = rx.recv().context("audio input disconnected")?;
                let cloud = matches!(cmd, WorkerCmd::SaveBeforeCloudDrain);
                let stop = cloud || matches!(cmd, WorkerCmd::Stop);
                let pcm_16k = match cmd {
                    WorkerCmd::Mic { samples, system } => {
                        // Muting a track in the mixer is not a device failure.
                        if !seen_nonzero_audio {
                            seen_nonzero_audio = samples.iter().any(|s| s.abs() > 1e-6)
                                || (pipeline.mix_playback && system.iter().any(|&s| s != 0));
                        }
                        let out = pipeline.process(&samples, &system);
                        rx.recycle(samples, system);
                        out
                    }
                    WorkerCmd::SetMicDenoiser(next) => pipeline.set_denoiser(next),
                    WorkerCmd::SetMix(mix) => {
                        pipeline.mixer.configure(mix);
                        continue;
                    }
                    WorkerCmd::EnableEchoCancellation => {
                        pipeline
                            .echo_canceller
                            .get_or_insert_with(EchoCanceller::new);
                        continue;
                    }
                    WorkerCmd::DisableEchoCancellation => pipeline.flush_echo(),
                    WorkerCmd::Stop | WorkerCmd::SaveBeforeCloudDrain => pipeline.flush(),
                };

                if !pcm_16k.is_empty() {
                    i16_buf.clear();
                    f32_to_i16(&pcm_16k, &mut i16_buf);
                    writer.write_i16(&i16_buf)?;
                    let elapsed_ms = writer.duration_ms();
                    if !seen_nonzero_audio && !warned_silence && elapsed_ms >= 2000 {
                        warned_silence = true;
                        let issue = diagnose_silent_input(&device_name, bare_dev_host);
                        emit_session_state(&emitter, &session_id, "warning", Some(issue.message));
                    }
                    if last_level_emit.elapsed() >= Duration::from_millis(50) {
                        last_level_emit = Instant::now();
                        let level = (rms_level(&pcm_16k) * 4.2).clamp(0.0, 1.0);
                        let ev = AudioLevelEvent {
                            session_id: session_id.clone(),
                            level,
                            elapsed_ms,
                        };
                        emit(&emitter, "audio_level", ev);
                    }
                    if asr_open && let Err(e) = asr.push_recorded(pcm_16k, &i16_buf) {
                        asr_open = false;
                        log::warn!("ASR input failed: {e}");
                        emit_session_state(
                            &emitter,
                            &session_id,
                            "warning",
                            Some("实时转写输入已中断，录音仍在继续保存".into()),
                        );
                    }
                    if last_db_progress.elapsed() >= Duration::from_secs(2) {
                        last_db_progress = Instant::now();
                        let _ = db.update_session_progress(&session_id, elapsed_ms);
                    }
                }

                if stop {
                    let saved = writer.finalize(&data_dir, &session_id, codec).and_then(|recording| {
                        let (path, bytes, duration) = &recording;
                        db.finalize_session(&session_id, path, *bytes, now_unix_ms(), *duration, "completed")?;
                        if cloud {
                            let summary = db.get_session(&session_id)?.context("saved session missing")?;
                            emit(&emitter, "session_state", serde_json::json!({
                                "sessionId": session_id, "state": "audio_saved", "session": summary,
                            }));
                        }
                        Ok(recording)
                    });
                    // Drain accepted speech even when publishing the file failed.
                    if let Err(e) = asr.finish() {
                        log::warn!("ASR finish error: {e}");
                        if asr_open {
                            emit_session_state(
                                &emitter,
                                &session_id,
                                "warning",
                                Some("转写未完整结束，请检查最后一句".into()),
                            );
                        }
                    }
                    return saved;
                }
            }
        })?;
    Ok(handle)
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
pub struct AudioTestController(#[allow(dead_code)] Inputs);

impl AudioTestController {
    /// Opens the chosen input device via CPAL and emits level events at ~20Hz.
    pub fn start(mic_device: &str, emitter: EventEmitter) -> Result<(Self, AudioTestStatusDto)> {
        let (perm, bare_dev_host) = microphone_permission()?;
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
        let (tx, rx) = input_queue::channel(false);
        let stream = build_configured_input_stream(
            &device,
            supported,
            paused,
            stopped.clone(),
            move |pcm, _| {
                let _ = tx.send(std::mem::replace(pcm, tx.buffers().0));
            },
        )?;
        stream.play()?;
        let stopped_worker = stopped.clone();
        let diag_device_name = device_name.clone();
        let mut last_diag = Instant::now() - Duration::from_millis(600);
        let mut cached_issue = initial_issue.clone();
        let mut seen_signal = false;
        let meter = thread::Builder::new()
            .name("echo-test-meter".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let mut last_emit = Instant::now() - Duration::from_millis(60);
                let mut win_samples: Vec<f32> = Vec::with_capacity(1600);
                while let Ok(pcm_16k) = rx.recv() {
                    if stopped_worker.load(Ordering::Relaxed) {
                        break;
                    }

                    win_samples.extend_from_slice(&pcm_16k);
                    rx.recycle(pcm_16k, Vec::new());
                    if last_emit.elapsed() >= Duration::from_millis(50) && !win_samples.is_empty() {
                        last_emit = Instant::now();
                        let rms = rms_level(&win_samples);
                        let peak = win_samples
                            .iter()
                            .fold(0.0_f64, |acc, &s| acc.max((s as f64).abs()));
                        let has_signal = peak > 1e-5;
                        if has_signal {
                            seen_signal = true;
                            cached_issue = None;
                        } else if !seen_signal && last_diag.elapsed() >= Duration::from_millis(500)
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
                        emit(&emitter, "audio_test_level", ev);
                        win_samples.clear();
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
            Self(Inputs {
                stopped,
                streams: vec![stream],
                thread: Some(meter),
            }),
            status,
        ))
    }
}

fn open_cpal_streams(
    device: &cpal::Device,
    capture: CaptureOptions,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    cmd_tx: input_queue::Sender<WorkerCmd>,
    warn: impl Fn(String) + Send + 'static,
) -> Result<Vec<cpal::Stream>> {
    let host = cpal::default_host();
    let mut streams = Vec::new();
    let mut playback = if capture.mix_playback || capture.cancel_echo {
        match open_playback_reference(&host, device, &stopped, &mut streams) {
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

    let mic_stream = build_configured_input_stream(
        device,
        device
            .default_input_config()
            .context("无法读取音频输入设备默认配置")?,
        paused,
        stopped,
        move |samples, paused| {
            let (next, mut system) = if paused {
                Default::default()
            } else {
                cmd_tx.buffers()
            };
            if let Some(input) = &mut playback
                && let Err(err) = input.read_into((!paused).then_some(samples.len()), &mut system)
            {
                log::warn!("System audio capture stopped: {err:#}");
                warn("系统播放采集已中断，录音继续使用麦克风".to_owned());
                playback = None;
                let _ = cmd_tx.send(WorkerCmd::DisableEchoCancellation);
                system.clear();
            }
            if !paused {
                let samples = std::mem::replace(samples, next);
                let _ = cmd_tx.send(WorkerCmd::Mic { samples, system });
            }
        },
    )?;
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
        if !super::devices::eligible_monitor(&name, mic_name.as_deref()) {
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
            let _ = producer.push_partial_slice(samples);
        },
    )?;
    stream.play()?;
    streams.push(stream);
    Ok(PlaybackReference::Buffered(consumer))
}

fn build_configured_input_stream(
    device: &cpal::Device,
    supported: cpal::SupportedStreamConfig,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    mut on_pcm: impl FnMut(&mut Vec<f32>, bool) + Send + 'static,
) -> Result<cpal::Stream> {
    let sample_rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let err_fn = |err| log::error!("cpal input stream error: {err}");

    let mut resampler = MonoResampler::new(sample_rate, channels);
    let mut out = Vec::with_capacity(input_queue::SAMPLES);
    macro_rules! stream {
        ($sample:ty) => {
            device.build_input_stream(
                config,
                move |data: &[$sample], _| {
                    if stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    out.clear();
                    resampler.push_device_samples(data, &mut out);
                    if !out.is_empty() {
                        on_pcm(&mut out, paused.load(Ordering::Relaxed));
                    }
                },
                err_fn,
                None,
            )?
        };
    }
    Ok(match sample_format {
        cpal::SampleFormat::F32 => stream!(f32),
        cpal::SampleFormat::I16 => stream!(i16),
        cpal::SampleFormat::U16 => stream!(u16),
        other => anyhow::bail!("unsupported cpal input sample format: {other:?}"),
    })
}

fn spawn_simulated_input_thread(
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    cmd_tx: input_queue::Sender<WorkerCmd>,
    asr_sink: AsrSink,
) -> Result<JoinHandle<()>> {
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
                if stopped.load(Ordering::Relaxed) {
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

    Ok(join)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::worker::tests::tracked_worker;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]

        #[test]
        fn rejected_status_changes_leave_audio_and_database_in_sync(
            actions in prop::collection::vec((any::<bool>(),any::<bool>()), 1..12),
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let rt = crate::EchoRuntime::open(tmp.path().to_owned()).unwrap();
            let id = rt.start(StartSessionRequest {
                simulate_input: Some(true), ..Default::default()
            }).unwrap().id;
            let db = rusqlite::Connection::open(tmp.path().join("echo.db")).unwrap();
            let mut paused = false;
            for (target, reject) in actions {
                if reject {
                    db.execute_batch("CREATE TRIGGER reject_status BEFORE UPDATE OF status ON sessions
                        BEGIN SELECT RAISE(ABORT,'write failed'); END").unwrap();
                }
                let result = rt.pause_recording(&id, target);
                if reject {
                    db.execute_batch("DROP TRIGGER reject_status").unwrap();
                } else {
                    paused = target;
                }
                prop_assert_eq!(result.is_err(), reject);
                let ctrl = rt.recording.lock().unwrap();
                prop_assert_eq!(ctrl.as_ref().unwrap().paused.load(Ordering::SeqCst), paused);
                prop_assert_eq!(rt.session(&id).unwrap().status, if paused { "paused" } else { "recording" });
            }
            rt.stop(&id).unwrap();
        }

        #[test]
        fn switching_gtcrn_keeps_the_same_asr_session_and_flushes_pending_samples(
            chunks in prop::collection::vec((1usize..1250, -16000i16..16000), 3..8)
        ) {
            assert_switches(&chunks);
        }

        #[test]
        fn mixed_input_and_echo_override_are_independent(
            source in prop_oneof![Just("mic"), Just("mixed"), Just("other")],
            override_value in proptest::option::of(any::<bool>()),
            mic in prop::collection::vec(any::<i16>(),0..960),
            system in prop::collection::vec(any::<i16>(),0..960)
        ) {
            let options = CaptureOptions::new(source, override_value);
            prop_assert_eq!(options.mix_playback, source == "mixed");
            prop_assert_eq!(
                options.cancel_echo,
                override_value.unwrap_or(source == "mixed")
            );
            let mut pipeline = MicPipeline {
                mixer: Mixer::new(MixSettings { auto_gain: false, mic: 100, system: 100 }),
                denoiser: None,
                echo_canceller: None,
                mix_playback: options.mix_playback,
            };
            let samples: Vec<_> = mic.iter().map(|&v| f32::from(v) / 32768.0).collect();
            let mut output = pipeline.process(&samples, &system);
            output.extend(pipeline.flush());
            prop_assert_eq!(output.len(), mic.len());
            let sums: Vec<_> = mic.iter().enumerate().map(|(i, &v)| {
                let sys = if source == "mixed" { system.get(i).copied().unwrap_or(0) } else { 0 };
                (i32::from(v) + i32::from(sys)) as f32 / 32768.0
            }).collect();
            if sums.iter().all(|v| v.abs() <= 0.94) {
                prop_assert_eq!(output, sums);
            } else {
                for (sample, sum) in output.into_iter().zip(sums) {
                    prop_assert!(sample.abs() <= 0.940001);
                    prop_assert!(sample.abs() <= sum.abs() + 1e-6);
                    prop_assert!(sample * sum >= 0.0);
                }
            }
        }
    }

    #[test]
    fn gtcrn_switches_preserve_playback_with_active_mic() -> Result<()> {
        // Mute only at the mixer so GTCRN sees a nonzero microphone
        // signal while the output must match the playback track exactly.
        let mut pipeline = MicPipeline {
            mixer: Mixer::new(MixSettings {
                auto_gain: false,
                mic: 0,
                system: 100,
            }),
            denoiser: None,
            echo_canceller: None,
            mix_playback: true,
        };
        let mut output = Vec::new();
        let mut expected = Vec::new();
        let mut filters = DenoiseSession::default();
        for (enabled, n) in [(false, 321), (true, 1501), (false, 23), (true, 837)] {
            output.extend(pipeline.set_denoiser(filters.prepare(enabled)?));
            let playback: Vec<i16> = (0..n).map(|i| i as i16 * 17 - 12000).collect();
            expected.extend(playback.iter().map(|&s| f32::from(s) / 32768.0));
            output.extend(pipeline.process(&vec![0.125; n], &playback));
        }
        output.extend(pipeline.flush());
        assert_eq!(output, expected);
        Ok(())
    }

    #[test]
    fn mixed_pipeline_bounds_backlog_and_drains_partial_frames() -> Result<()> {
        let mut pipeline = MicPipeline {
            mixer: Mixer::new(MixSettings {
                auto_gain: true,
                mic: 100,
                system: 100,
            }),
            denoiser: Some(MicDenoiser::new()?),
            echo_canceller: Some(EchoCanceller::new()),
            mix_playback: true,
        };
        let frame = TARGET_SAMPLE_RATE as usize / 100;
        let mut written = 0;
        for i in 1..=100 {
            let block = pipeline.process(&vec![0.01; frame], &vec![12000; frame]);
            written += block.len();
            assert!(written <= i * frame);
            assert!(i * frame - written <= 62 * frame / 10);
        }
        written += pipeline.process(&[0.0; 17], &[0; 17]).len();
        written += pipeline.flush().len();
        assert_eq!(written, 100 * frame + 17);
        assert!(pipeline.flush().is_empty());
        Ok(())
    }

    #[test]
    fn denoiser_switch_boundaries() {
        assert_switches(&[(800, 4096), (800, 8192), (800, 16384)]);
        assert_switches(&[(1, 0), (1, 4096), (1, -8192)]);
    }

    #[test]
    fn broken_asr_input_warns_once_without_shortening_either_archive() {
        struct BrokenInput(usize);
        impl AsrEngine for BrokenInput {
            fn push_pcm(&mut self, _: &[f32]) -> Result<()> {
                self.0 += 1;
                anyhow::ensure!(self.0 < 2, "queue write failed");
                Ok(())
            }
            fn finish(&mut self) -> Result<()> {
                assert_eq!(self.0, 2);
                anyhow::bail!("worker stopped")
            }
        }

        for codec in ["FLAC", "WAV"] {
            let dir = tempfile::tempdir().unwrap();
            let (tx, rx) = input_queue::channel(false);
            let (events, seen) = std::sync::mpsc::channel();
            let worker = spawn_processing_worker(
                dir.path().into(),
                Arc::new(Database::open(dir.path()).unwrap()),
                Arc::new(move |event| {
                    events.send(event).unwrap();
                }),
                "record".into(),
                codec,
                "mic".into(),
                false,
                SessionAudioWriter::for_codec(dir.path(), "record", codec).unwrap(),
                Box::new(BrokenInput(0)),
                MicPipeline {
                    mixer: Mixer::new(MixSettings {
                        auto_gain: false,
                        mic: 100,
                        system: 100,
                    }),
                    denoiser: None,
                    echo_canceller: None,
                    mix_playback: false,
                },
                rx,
            )
            .unwrap();
            for _ in 0..100 {
                tx.send(WorkerCmd::Mic {
                    samples: vec![0.25; 160],
                    system: Vec::new(),
                })
                .unwrap();
            }
            tx.send(WorkerCmd::Stop).unwrap();
            let (file, _, duration) = worker.join().unwrap().unwrap();
            assert_eq!(duration, 1000);
            let pcm = crate::player::decode_audio_from(&dir.path().join(file), 0).unwrap();
            assert_eq!(pcm.samples, vec![0.25; 16_000]);
            let warnings = seen
                .try_iter()
                .filter(|e| e.topic == "session_state" && e.json.contains("warning"));
            assert_eq!(warnings.count(), 1);
        }
    }

    fn assert_switches(chunks: &[(usize, i16)]) {
        let data = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(data.path()).unwrap());
        let (asr, captured) = tracked_worker();
        let (tx, rx) = input_queue::channel(false);
        let worker = spawn_processing_worker(
            data.path().to_path_buf(),
            db,
            Arc::new(|_| {}),
            "switch-denoise".to_owned(),
            "WAV 16kHz",
            "test".to_owned(),
            false,
            SessionAudioWriter::create(data.path(), "switch-denoise").unwrap(),
            Box::new(asr),
            MicPipeline {
                mixer: Mixer::new(MixSettings {
                    auto_gain: false,
                    mic: 100,
                    system: 100,
                }),
                denoiser: None,
                echo_canceller: None,
                mix_playback: true,
            },
            rx,
        )
        .unwrap();
        let mut expected = Vec::new();
        let mut filters = DenoiseSession::default();
        for (i, &(size, value)) in chunks.iter().enumerate() {
            if i > 0 {
                let next = filters.prepare(i % 2 == 1).unwrap();
                assert!(tx.send(WorkerCmd::SetMicDenoiser(next)).is_ok());
            }
            assert!(
                tx.send(WorkerCmd::Mic {
                    samples: vec![0.0; size],
                    system: vec![value; size],
                })
                .is_ok()
            );
            expected.extend(std::iter::repeat_n(f32::from(value) / 32768.0, size));
        }
        assert!(tx.send(WorkerCmd::Stop).is_ok());
        let (path, _, duration) = worker.join().unwrap().unwrap();
        let captured = captured.lock().unwrap();
        assert_eq!(captured.samples.len(), expected.len());
        assert_eq!(captured.samples, expected);
        assert_eq!(captured.finishes, 1);
        assert_eq!(duration, expected.len() as i64 / 16);
        let wav = hound::WavReader::open(data.path().join(path)).unwrap();
        assert_eq!(wav.duration() as usize, expected.len());
    }
}
