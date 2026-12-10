//! `symphonia`-based millisecond-seek audio decoder, `cpal` playback engine, and waveform generator.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::audio::capture::EventEmitter;
use crate::audio::resampler::TARGET_SAMPLE_RATE;
use crate::audio::writer::write_flac_i16;
use crate::types::{NativeEvent, PlaybackProgressEvent};

/// Decoded mono audio clip ready for playback or waveform extraction.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: usize,
    pub samples: Vec<f32>,
    pub duration_ms: i64,
}

/// Probes and decodes an audio file from `start_ms` onwards using `symphonia`.
pub fn decode_audio_from(path: &Path, start_ms: i64) -> Result<DecodedAudio> {
    let file = File::open(path)
        .with_context(|| format!("failed to open audio file {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .with_context(|| format!("symphonia failed to probe {}", path.display()))?;

    let mut format = probed.format;
    let track = format
        .default_track()
        .context("audio file contains no default audio track")?
        .clone();

    let track_id = track.id;
    let sample_rate = track.codec_params.sample_rate.unwrap_or(TARGET_SAMPLE_RATE);
    let channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .unwrap_or(1)
        .max(1);

    let total_duration_ms = track
        .codec_params
        .n_frames
        .map(|n| ((n as u128 * 1000) / (sample_rate as u128)) as i64)
        .unwrap_or(0);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("symphonia failed to create decoder")?;

    let mut actual_start_ts: u64 = 0;
    let target_ts = ((start_ms.max(0) as u128) * (sample_rate as u128) / 1000) as u64;

    if start_ms > 0 {
        let seek_time = Time::from(Duration::from_millis(start_ms as u64));
        if let Ok(seeked) = format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time: seek_time,
                track_id: Some(track_id),
            },
        ) {
            actual_start_ts = seeked.actual_ts;
            decoder.reset();
        }
    }

    let mut out_samples = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut skipped_initial = false;

    loop {
        let packet = match format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };

        if packet.track_id() != track_id {
            continue;
        }

        let pkt_ts = packet.ts();
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                let frames = decoded.frames();
                let ch = spec.channels.count().max(1);
                let buf = sample_buf.get_or_insert_with(|| {
                    SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
                });
                buf.copy_interleaved_ref(decoded);
                let slice = buf.samples();

                // Trim leading samples inside the packet if seek landed slightly before target_ts.
                let skip_frames = if !skipped_initial && target_ts > pkt_ts {
                    skipped_initial = true;
                    ((target_ts - pkt_ts) as usize).min(frames)
                } else {
                    skipped_initial = true;
                    0
                };

                let _ = actual_start_ts;
                for frame in slice[skip_frames * ch..].chunks_exact(ch) {
                    let sum: f32 = frame.iter().copied().sum();
                    out_samples.push(sum / (ch as f32));
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }

    let computed_ms = if total_duration_ms > 0 {
        total_duration_ms
    } else {
        start_ms + (((out_samples.len() as u128 * 1000) / (sample_rate as u128)) as i64)
    };

    Ok(DecodedAudio {
        sample_rate,
        channels,
        samples: out_samples,
        duration_ms: computed_ms,
    })
}

/// Computes `bins` normalized amplitude bars `[0.08, 0.96]` from an audio file using `symphonia`.
pub fn compute_waveform(path: &Path, bins: usize) -> Result<Vec<f64>> {
    let bins = bins.max(1);
    let decoded = decode_audio_from(path, 0)?;
    if decoded.samples.is_empty() {
        return Ok(vec![0.12; bins]);
    }
    let chunk_size = (decoded.samples.len() / bins).max(1);
    let mut bars = Vec::with_capacity(bins);
    for i in 0..bins {
        let start = i * chunk_size;
        if start >= decoded.samples.len() {
            bars.push(0.10);
            continue;
        }
        let end = ((i + 1) * chunk_size).min(decoded.samples.len());
        let slice = &decoded.samples[start..end];
        let peak = slice.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
        let amp = (0.08 + (peak as f64) * 0.88).clamp(0.08, 0.96);
        bars.push(amp);
    }
    Ok(bars)
}

/// Generates a real 16kHz mono FLAC file with gentle harmonic speech-like bursts for demo sessions.
pub fn generate_demo_flac(
    out_path: &Path,
    duration_ms: i64,
    speech_ranges: &[(i64, i64)],
) -> Result<()> {
    let total_samples =
        (((duration_ms.max(1000) as u64) * (TARGET_SAMPLE_RATE as u64)) / 1000) as usize;
    let mut pcm = vec![0i16; total_samples];
    for &(start_ms, end_ms) in speech_ranges {
        let s0 = (((start_ms.max(0) as u64) * (TARGET_SAMPLE_RATE as u64)) / 1000) as usize;
        let s1 = ((((end_ms.max(start_ms) as u64) * (TARGET_SAMPLE_RATE as u64)) / 1000) as usize)
            .min(total_samples);
        for (idx, sample) in pcm[s0..s1].iter_mut().enumerate() {
            let t = ((s0 + idx) as f32) / (TARGET_SAMPLE_RATE as f32);
            let env = 0.55 + 0.45 * (t * 5.2).sin();
            let tone = (2.0 * std::f32::consts::PI * 220.0 * t).sin() * 0.14
                + (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.06;
            *sample = ((tone * env).clamp(-1.0, 1.0) * 32767.0) as i16;
        }
    }
    write_flac_i16(out_path, &pcm, TARGET_SAMPLE_RATE)
}

/// Playback controller managing `symphonia` decoding + `cpal` audio output with millisecond seek and speed control.
pub struct PlayerController {
    emitter: EventEmitter,
    waveform_cache: Mutex<HashMap<PathBuf, Vec<f64>>>,
    active: Mutex<Option<ActivePlayback>>,
    play_gen: AtomicU64,
}

struct ActivePlayback {
    session_id: String,
    audio_path: PathBuf,
    duration_ms: i64,
    rate_bits: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    current_ms_atomic: Arc<AtomicU64>,
    join: Option<JoinHandle<()>>,
}

impl ActivePlayback {
    fn stop_and_join(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for ActivePlayback {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

impl PlayerController {
    /// Creates a new playback controller.
    pub fn new(emitter: EventEmitter) -> Self {
        Self {
            emitter,
            waveform_cache: Mutex::new(HashMap::new()),
            active: Mutex::new(None),
            play_gen: AtomicU64::new(0),
        }
    }

    /// Returns cached or freshly computed waveform amplitude bars for `audio_path`.
    pub fn waveform(&self, audio_path: &Path, bins: usize) -> Result<Vec<f64>> {
        {
            let cache = self.waveform_cache.lock().unwrap();
            if let Some(bars) = cache.get(audio_path)
                && bars.len() == bins
            {
                return Ok(bars.clone());
            }
        }
        let bars = compute_waveform(audio_path, bins)?;
        self.waveform_cache
            .lock()
            .unwrap()
            .insert(audio_path.to_path_buf(), bars.clone());
        Ok(bars)
    }

    /// Starts (or restarts) playback for `session_id` at `start_ms` and `rate`.
    pub fn play(
        &self,
        session_id: String,
        audio_path: PathBuf,
        start_ms: i64,
        duration_hint_ms: i64,
        rate: f64,
    ) -> Result<()> {
        let play_id = self.play_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.stop_active_only(false);

        let decoded = decode_audio_from(&audio_path, start_ms)?;
        if self.play_gen.load(Ordering::SeqCst) != play_id {
            return Ok(());
        }

        let total_ms = decoded.duration_ms.max(duration_hint_ms).max(1000);
        let safe_start = start_ms.clamp(0, total_ms);

        let mut guard = self.active.lock().unwrap();
        if self.play_gen.load(Ordering::SeqCst) != play_id {
            return Ok(());
        }
        if let Some(mut old) = guard.take() {
            old.stop_and_join();
        }

        let rate_bits = Arc::new(AtomicU64::new(rate.clamp(0.5, 3.0).to_bits()));
        let paused = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let current_ms_atomic = Arc::new(AtomicU64::new(safe_start as u64));

        let emitter = self.emitter.clone();
        let sid = session_id.clone();
        let path_clone = audio_path.clone();
        let paused_c = paused.clone();
        let stopped_c = stopped.clone();
        let rate_c = rate_bits.clone();
        let cur_c = current_ms_atomic.clone();

        let join = thread::Builder::new()
            .name("echo-player".to_owned())
            .spawn(move || {
                run_playback_loop(
                    sid, decoded, safe_start, total_ms, rate_c, paused_c, stopped_c, cur_c, emitter,
                );
            })?;

        *guard = Some(ActivePlayback {
            session_id,
            audio_path: path_clone,
            duration_ms: total_ms,
            rate_bits,
            paused,
            stopped,
            current_ms_atomic,
            join: Some(join),
        });

        Ok(())
    }

    /// Pauses active playback.
    pub fn pause(&self) {
        let guard = self.active.lock().unwrap();
        if let Some(active) = guard.as_ref() {
            active.paused.store(true, Ordering::SeqCst);
            let cur = active.current_ms_atomic.load(Ordering::Relaxed) as i64;
            emit_playback_progress(
                &self.emitter,
                &active.session_id,
                cur,
                active.duration_ms,
                false,
            );
        }
    }

    /// Resumes paused playback.
    pub fn resume(&self) {
        let guard = self.active.lock().unwrap();
        if let Some(active) = guard.as_ref() {
            active.paused.store(false, Ordering::SeqCst);
            let cur = active.current_ms_atomic.load(Ordering::Relaxed) as i64;
            emit_playback_progress(
                &self.emitter,
                &active.session_id,
                cur,
                active.duration_ms,
                true,
            );
        }
    }

    /// Seeks the active playback session to `target_ms`.
    pub fn seek(&self, target_ms: i64) -> Result<()> {
        let snapshot = {
            let guard = self.active.lock().unwrap();
            guard.as_ref().map(|a| {
                (
                    a.session_id.clone(),
                    a.audio_path.clone(),
                    a.duration_ms,
                    f64::from_bits(a.rate_bits.load(Ordering::Relaxed)),
                    a.paused.load(Ordering::Relaxed),
                )
            })
        };
        if let Some((sid, path, dur, rate, was_paused)) = snapshot {
            self.play(sid, path, target_ms, dur, rate)?;
            if was_paused {
                self.pause();
            }
        }
        Ok(())
    }

    /// Updates playback speed (`0.75x..2.0x`).
    pub fn set_rate(&self, rate: f64) {
        let clamped = rate.clamp(0.5, 3.0);
        let guard = self.active.lock().unwrap();
        if let Some(active) = guard.as_ref() {
            active.rate_bits.store(clamped.to_bits(), Ordering::SeqCst);
        }
    }

    /// Stops playback immediately.
    pub fn stop(&self) {
        self.play_gen.fetch_add(1, Ordering::SeqCst);
        self.stop_active_only(true);
    }

    fn stop_active_only(&self, emit_stopped: bool) {
        let mut guard = self.active.lock().unwrap();
        if let Some(mut active) = guard.take() {
            let cur = active.current_ms_atomic.load(Ordering::Relaxed) as i64;
            let sid = active.session_id.clone();
            let dur = active.duration_ms;
            active.stop_and_join();
            if emit_stopped {
                emit_playback_progress(&self.emitter, &sid, cur, dur, false);
            }
        }
    }
}

fn emit_playback_progress(
    emitter: &EventEmitter,
    session_id: &str,
    current_ms: i64,
    duration_ms: i64,
    is_playing: bool,
) {
    let ev = PlaybackProgressEvent {
        session_id: session_id.to_owned(),
        current_ms,
        duration_ms,
        is_playing,
    };
    if let Ok(json) = serde_json::to_string(&ev) {
        emitter(NativeEvent {
            topic: "playback_progress",
            json,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn run_playback_loop(
    session_id: String,
    decoded: DecodedAudio,
    start_ms: i64,
    total_ms: i64,
    rate_bits: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    current_ms_atomic: Arc<AtomicU64>,
    emitter: EventEmitter,
) {
    let samples = Arc::new(decoded.samples);
    let src_rate = decoded.sample_rate.max(1) as f64;
    let finished = Arc::new(AtomicBool::new(false));

    let pos_cursor = Arc::new(Mutex::new(0.0_f64));

    let cpal_stream = try_open_cpal_output(
        samples.clone(),
        src_rate,
        rate_bits.clone(),
        paused.clone(),
        stopped.clone(),
        finished.clone(),
        pos_cursor.clone(),
    );

    let has_hardware_audio = cpal_stream.is_some();
    emit_playback_progress(&emitter, &session_id, start_ms, total_ms, true);

    let mut virtual_elapsed_ms = start_ms as f64;
    let mut last_tick = Instant::now();

    loop {
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(Duration::from_millis(40));

        let dt_ms = last_tick.elapsed().as_secs_f64() * 1000.0;
        last_tick = Instant::now();
        let is_paused = paused.load(Ordering::Relaxed);

        let cur_ms = if has_hardware_audio {
            let pos = *pos_cursor.lock().unwrap();
            let offset_ms = (pos / src_rate) * 1000.0;
            ((start_ms as f64) + offset_ms).round() as i64
        } else {
            if !is_paused {
                let rate = f64::from_bits(rate_bits.load(Ordering::Relaxed));
                virtual_elapsed_ms += dt_ms * rate;
            }
            virtual_elapsed_ms.round() as i64
        };

        let clamped_ms = cur_ms.clamp(0, total_ms);
        current_ms_atomic.store(clamped_ms as u64, Ordering::Relaxed);

        if finished.load(Ordering::Relaxed) || clamped_ms >= total_ms {
            if stopped.load(Ordering::Relaxed) {
                break;
            }
            current_ms_atomic.store(total_ms as u64, Ordering::Relaxed);
            emit_playback_progress(&emitter, &session_id, total_ms, total_ms, false);
            break;
        }

        if !is_paused && !stopped.load(Ordering::Relaxed) {
            emit_playback_progress(&emitter, &session_id, clamped_ms, total_ms, true);
        }
    }

    drop(cpal_stream);
}

fn try_open_cpal_output(
    samples: Arc<Vec<f32>>,
    src_rate: f64,
    rate_bits: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    pos_cursor: Arc<Mutex<f64>>,
) -> Option<cpal::Stream> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let out_rate = supported.sample_rate().0 as f64;
    let out_channels = supported.channels() as usize;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let fill_buffer = move |out_len: usize, write_sample: &mut dyn FnMut(usize, f32)| {
        if stopped.load(Ordering::Relaxed) || paused.load(Ordering::Relaxed) || samples.is_empty() {
            for i in 0..out_len {
                write_sample(i, 0.0);
            }
            if samples.is_empty() {
                finished.store(true, Ordering::Relaxed);
            }
            return;
        }

        let speed = f64::from_bits(rate_bits.load(Ordering::Relaxed)).clamp(0.5, 3.0);
        let step = (src_rate * speed) / out_rate;
        let mut pos = pos_cursor.lock().unwrap();
        let frames = out_len / out_channels.max(1);
        for f in 0..frames {
            let idx = pos.floor() as usize;
            let sample = if idx >= samples.len() {
                finished.store(true, Ordering::Relaxed);
                0.0
            } else {
                let s0 = samples[idx];
                let s1 = samples.get(idx + 1).copied().unwrap_or(s0);
                let frac = (*pos - (idx as f64)) as f32;
                *pos += step;
                s0 + (s1 - s0) * frac
            };
            for ch in 0..out_channels {
                write_sample(f * out_channels + ch, sample);
            }
        }
    };

    let err_fn = |err| log::warn!("cpal output stream error: {err}");
    let stream = match sample_format {
        cpal::SampleFormat::F32 => {
            let f = fill_buffer;
            device
                .build_output_stream(
                    &config,
                    move |data: &mut [f32], _| {
                        f(data.len(), &mut |i, s| data[i] = s);
                    },
                    err_fn,
                    None,
                )
                .ok()?
        }
        cpal::SampleFormat::I16 => {
            let f = fill_buffer;
            device
                .build_output_stream(
                    &config,
                    move |data: &mut [i16], _| {
                        f(data.len(), &mut |i, s| {
                            data[i] = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
                        });
                    },
                    err_fn,
                    None,
                )
                .ok()?
        }
        cpal::SampleFormat::U16 => {
            let f = fill_buffer;
            device
                .build_output_stream(
                    &config,
                    move |data: &mut [u16], _| {
                        f(data.len(), &mut |i, s| {
                            data[i] = ((s.clamp(-1.0, 1.0) * 32767.0) + 32768.0) as u16;
                        });
                    },
                    err_fn,
                    None,
                )
                .ok()?
        }
        _ => return None,
    };

    if stream.play().is_ok() {
        Some(stream)
    } else {
        None
    }
}
