//! Packet-based decoding, waveform extraction and bounded, seekable playback.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use symphonia::core::audio::{AudioBufferRef, SampleBuffer, Signal};
use symphonia::core::codecs::Decoder;
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::{FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::probe::Hint;

use crate::audio::capture::{EventEmitter, emit};
use crate::audio::frames::{TARGET_SAMPLE_RATE, bar_end, frames_to_ms, seek_frame};
use crate::audio::preview;
use crate::db::Database;
use crate::types::PlaybackProgressEvent;

#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: usize,
    pub samples: Vec<f32>,
    pub duration_ms: i64,
}

struct AudioReader {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    channels: usize,
    frames: Option<u64>,
    target: u64,
    buffer: Option<SampleBuffer<f32>>,
}

impl AudioReader {
    fn open(path: &Path, start_ms: i64) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            hint.with_extension(ext);
        }
        let source = MediaSourceStream::new(Box::new(file), Default::default());
        let mut format = symphonia::default::get_probe()
            .format(&hint, source, &Default::default(), &Default::default())?
            .format;
        let track = format.default_track().context("missing audio track")?;
        let track_id = track.id;
        let params = &track.codec_params;
        let sample_rate = params.sample_rate.unwrap_or(TARGET_SAMPLE_RATE);
        ensure!(sample_rate > 0, "invalid sample rate");
        let channels = params.channels.map_or(1, |c| c.count()).max(1);
        let frames = params.n_frames.filter(|&n| n > 0);
        let decoder = symphonia::default::get_codecs().make(params, &Default::default())?;
        let target = seek_frame(start_ms, sample_rate);
        if target > 0 && frames.is_none_or(|len| target < len) {
            // Some containers have no seek index. In that case read sequentially
            // and discard every packet preceding the requested sample.
            if !matches!(format.seek(SeekMode::Accurate, SeekTo::TimeStamp { ts: target, track_id }),
                Ok(pos) if pos.actual_ts <= target)
            {
                let mut reader = Self::open(path, 0)?;
                reader.target = target;
                return Ok(reader);
            }
        }
        Ok(Self {
            format,
            decoder,
            track_id,
            sample_rate,
            channels,
            frames,
            target,
            buffer: None,
        })
    }

    fn duration_ms(&self) -> Option<i64> {
        self.frames.map(|n| frames_to_ms(n, self.sample_rate))
    }

    /// Append at most one decoded packet, preserving the exact in-packet seek offset.
    fn append(&mut self, samples: &mut Vec<f32>) -> Result<bool> {
        if self.frames.is_some_and(|n| self.target >= n) {
            return Ok(false);
        }
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(DecodeError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(DecodeError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(audio) => audio,
                Err(DecodeError::DecodeError(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            let skip = self.target.saturating_sub(packet.ts()) as usize;
            if skip >= decoded.frames() {
                continue;
            }
            push_decoded(&mut self.buffer, decoded, skip, samples);
            return Ok(true);
        }
    }
}

fn push_decoded(
    slot: &mut Option<SampleBuffer<f32>>,
    decoded: AudioBufferRef<'_>,
    skip: usize,
    samples: &mut Vec<f32>,
) {
    let spec = *decoded.spec();
    let channels = spec.channels.count().max(1);
    if slot
        .as_ref()
        .is_none_or(|buf| buf.capacity() < decoded.frames() * channels)
    {
        *slot = Some(SampleBuffer::new(decoded.capacity() as u64, spec));
    }
    let buffer = slot.as_mut().unwrap();
    buffer.copy_interleaved_ref(decoded);
    let data = &buffer.samples()[skip * channels..];
    if channels == 1 {
        samples.extend_from_slice(data);
    } else {
        samples.extend(
            data.chunks_exact(channels)
                .map(|f| f.iter().sum::<f32>() / channels as f32),
        );
    }
}

/// The file can reach its final name before SQLite records the last progress
/// update. Echo writes the frame count into either container on publication.
pub(crate) fn recording_info(path: &Path) -> Result<(i64, i64)> {
    let metadata = path.metadata()?;
    ensure!(metadata.is_file(), "not a recording");
    let reader = AudioReader::open(path, 0)?;
    Ok((
        metadata.len() as i64,
        reader.duration_ms().context("missing frame count")?,
    ))
}

pub fn decode_audio_from(path: &Path, start_ms: i64) -> Result<DecodedAudio> {
    let mut reader = AudioReader::open(path, start_ms)?;
    let mut samples = Vec::new();
    while reader.append(&mut samples)? {}
    let duration_ms = reader.duration_ms().unwrap_or_else(|| {
        start_ms
            .max(0)
            .saturating_add(frames_to_ms(samples.len() as u64, reader.sample_rate))
    });
    Ok(DecodedAudio {
        sample_rate: reader.sample_rate,
        channels: reader.channels,
        samples,
        duration_ms,
    })
}

/// Partition all samples, including a partial last bin. Never discard the tail peak.
pub fn compute_waveform(path: &Path, bins: usize) -> Result<Vec<f64>> {
    if bins == preview::BINS
        && let Some(bars) = preview::read(path)
    {
        return Ok(bars);
    }
    decode_waveform(path, bins)
}

fn push_bars<T>(
    bars: &mut [f64],
    total: usize,
    offset: &mut usize,
    bin: &mut usize,
    peak: &mut f64,
    mut slice: &[T],
    mut chunk_max: impl FnMut(&[T]) -> f64,
) {
    let bins = bars.len();
    while !slice.is_empty() && *offset < total {
        let end = bar_end(*bin, bins, total);
        let count = (end - *offset).min(slice.len());
        if count > 0 {
            *peak = peak.max(chunk_max(&slice[..count]));
        }
        *offset += count;
        slice = &slice[count..];
        bars[*bin] = 0.08 + peak.min(1.0) * 0.88;
        if *offset == end {
            *peak = 0.0;
            *bin += 1;
        }
    }
}

fn decode_waveform(path: &Path, bins: usize) -> Result<Vec<f64>> {
    let bins = bins.max(1);
    let mut reader = AudioReader::open(path, 0)?;
    let mut samples = Vec::new();
    let total = match reader.frames {
        Some(n) => usize::try_from(n)?,
        _ => {
            while reader.append(&mut samples)? {}
            samples.len()
        }
    };
    let mut bars = vec![0.10; bins];
    let (mut offset, mut bin, mut peak) = (0, 0, 0.0_f64);
    if reader.frames.is_none() {
        push_bars(
            &mut bars,
            total,
            &mut offset,
            &mut bin,
            &mut peak,
            &samples,
            |c| f64::from(c.iter().fold(0.0_f32, |m, &x| m.max(x.abs()))),
        );
    } else {
        while offset < total {
            let packet = match reader.format.next_packet() {
                Ok(packet) => packet,
                Err(DecodeError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    break;
                }
                Err(DecodeError::ResetRequired) => {
                    reader.decoder.reset();
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != reader.track_id {
                continue;
            }
            let decoded = match reader.decoder.decode(&packet) {
                Ok(audio) => audio,
                Err(DecodeError::DecodeError(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            let ch = decoded.spec().channels.count().max(1);
            match &decoded {
                AudioBufferRef::S32(buf) if ch == 1 => {
                    push_bars(
                        &mut bars,
                        total,
                        &mut offset,
                        &mut bin,
                        &mut peak,
                        buf.chan(0),
                        |c| {
                            f64::from(c.iter().fold(0u32, |m, &x| m.max(x.unsigned_abs())))
                                / 2_147_483_648.0
                        },
                    );
                }
                AudioBufferRef::S16(buf) if ch == 1 => {
                    push_bars(
                        &mut bars,
                        total,
                        &mut offset,
                        &mut bin,
                        &mut peak,
                        buf.chan(0),
                        |c| {
                            f64::from(c.iter().fold(0u16, |m, &x| m.max(x.unsigned_abs())))
                                / 32768.0
                        },
                    );
                }
                _ => {
                    samples.clear();
                    push_decoded(&mut reader.buffer, decoded, 0, &mut samples);
                    push_bars(
                        &mut bars,
                        total,
                        &mut offset,
                        &mut bin,
                        &mut peak,
                        &samples,
                        |c| f64::from(c.iter().fold(0.0_f32, |m, &x| m.max(x.abs()))),
                    );
                }
            }
        }
    }
    if offset == 0 {
        bars.fill(0.12);
    }
    Ok(bars)
}

#[derive(Default)]
struct Output {
    samples: VecDeque<f32>,
    // Fractional source frame within the unconsumed queue.
    cursor: f64,
    position: f64,
    speed: f64,
    paused: bool,
    first_buffer: bool,
    eof: bool,
}

impl Output {
    fn render(&mut self, step: f64, gain: f32) -> f32 {
        let index = self.cursor as usize;
        let Some(&a) = self.samples.get(index) else {
            return 0.0;
        };
        let b = self.samples.get(index + 1).copied().unwrap_or(a);
        let fraction = self.cursor.fract() as f32;
        self.cursor += step;
        self.position += step;
        ((a + (b - a) * fraction) * gain).clamp(-1.0, 1.0)
    }

    fn discard_consumed(&mut self) {
        let count = (self.cursor as usize).min(self.samples.len());
        self.samples.drain(..count);
        self.cursor -= count as f64;
    }
}

struct PlayOptions {
    speed: f64,
    paused: bool,
    request_id: Option<i64>,
}

struct Playback {
    request_id: Option<i64>,
    reader: AudioReader,
    output: Arc<Mutex<Output>>,
    scratch: Vec<f32>,
    total_ms: i64,
    last_tick: Instant,
    stopped: bool,
}

impl Playback {
    // Preload on the caller, then refill on the worker, always outside the device lock.
    fn refill(&mut self) -> Result<()> {
        let (ready, eof) = {
            let out = self.output.lock().unwrap();
            (out.samples.len(), out.eof)
        };
        let target = self.reader.sample_rate as usize / 4;
        if eof || ready > target {
            return Ok(());
        }
        self.scratch.clear();
        while ready + self.scratch.len() <= target && self.reader.append(&mut self.scratch)? {}
        let mut out = self.output.lock().unwrap();
        out.eof = ready + self.scratch.len() <= target;
        out.samples.extend(self.scratch.drain(..));
        Ok(())
    }

    fn progress(&self, session_id: &str, emitter: &EventEmitter, initial: bool) {
        let out = self.output.lock().unwrap();
        // The first event acknowledges the precise start, even if the device
        // has already requested a buffer by the time its stream starts.
        let frame = if initial && !self.stopped {
            self.reader.target as f64
        } else {
            out.position
        };
        let position = (frame * 1000.0 / self.reader.sample_rate as f64).round() as i64;
        let event = PlaybackProgressEvent {
            request_id: self.request_id,
            session_id: session_id.to_owned(),
            current_ms: position.clamp(0, self.total_ms),
            duration_ms: self.total_ms,
            is_playing: !out.paused && !self.stopped,
        };
        drop(out);
        emit(emitter, "playback_progress", event);
    }
}

struct ActivePlayback {
    session_id: String,
    path: PathBuf,
    state: Arc<Mutex<Playback>>,
    worker: Option<JoinHandle<()>>,
}

impl ActivePlayback {
    fn wake(&self) {
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }
}

impl Drop for ActivePlayback {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock().unwrap();
            state.stopped = true;
            state.output.lock().unwrap().paused = true;
        }
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

// A replacement may preserve both duration and mtime. Include file identity
// and change time where available. Version changes invalidate old bin rules.
fn waveform_stamp(meta: &std::fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!(
            "1:{}:{}:{}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec()
        )
    }
    #[cfg(not(unix))]
    {
        format!(
            "1:{}:{:?}:{:?}",
            meta.len(),
            meta.modified().ok(),
            meta.created().ok()
        )
    }
}

struct Waveform {
    stamp: String,
    bars: Vec<f64>,
}

pub struct PlayerController {
    emitter: EventEmitter,
    waveform_cache: Mutex<HashMap<PathBuf, Waveform>>,
    active: Mutex<Option<ActivePlayback>>,
    volume_bits: Arc<AtomicU64>,
}

impl PlayerController {
    pub fn new(emitter: EventEmitter) -> Self {
        Self {
            emitter,
            waveform_cache: Mutex::new(HashMap::new()),
            active: Mutex::new(None),
            volume_bits: Arc::new(AtomicU64::new(1.0_f64.to_bits())),
        }
    }

    pub fn waveform(&self, path: &Path, bins: usize) -> Result<Vec<f64>> {
        self.archive_waveform(path, bins, None)
    }

    pub fn archive_waveform(
        &self,
        path: &Path,
        bins: usize,
        session: Option<(&Database, &str)>,
    ) -> Result<Vec<f64>> {
        let meta = path.metadata()?;
        let stamp = waveform_stamp(&meta);
        if let Some(cached) = self
            .waveform_cache
            .lock()
            .unwrap()
            .get(path)
            .filter(|w| w.stamp == stamp && w.bars.len() == bins)
        {
            return Ok(cached.bars.clone());
        }
        let bars = if let Some((db, id)) = session
            && bins == preview::BINS
        {
            match preview::read(path) {
                Some(bars) => bars,
                None => db.cached_peaks(id, &stamp, bins, || decode_waveform(path, bins))?,
            }
        } else {
            compute_waveform(path, bins)?
        };
        let mut cache = self.waveform_cache.lock().unwrap();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(
            path.to_owned(),
            Waveform {
                stamp,
                bars: bars.clone(),
            },
        );
        Ok(bars)
    }

    pub fn play(
        &self,
        session_id: String,
        path: PathBuf,
        start_ms: i64,
        hint_ms: i64,
        rate: f64,
    ) -> Result<()> {
        self.play_with_request(session_id, path, start_ms, hint_ms, rate, None)
    }

    pub(crate) fn play_with_request(
        &self,
        session_id: String,
        path: PathBuf,
        start_ms: i64,
        hint_ms: i64,
        rate: f64,
        request_id: Option<i64>,
    ) -> Result<()> {
        self.start(
            &mut self.active.lock().unwrap(),
            session_id,
            path,
            start_ms,
            hint_ms,
            PlayOptions {
                speed: speed(rate),
                paused: false,
                request_id,
            },
        )
    }

    fn start(
        &self,
        active: &mut Option<ActivePlayback>,
        session_id: String,
        path: PathBuf,
        start_ms: i64,
        hint_ms: i64,
        PlayOptions {
            speed,
            paused,
            request_id,
        }: PlayOptions,
    ) -> Result<()> {
        let reader = AudioReader::open(&path, start_ms)?;
        let total_ms = reader.duration_ms().unwrap_or_else(|| hint_ms.max(1000));
        let mut next = Playback {
            request_id,
            output: Arc::new(Mutex::new(Output {
                position: reader.target as f64,
                speed,
                paused,
                first_buffer: true,
                ..Default::default()
            })),
            reader,
            scratch: Vec::new(),
            total_ms,
            last_tick: Instant::now(),
            stopped: false,
        };
        next.refill()?;
        if let Some(old) = active.as_ref()
            && old.session_id == session_id
            && old.path == path
        {
            let mut state = old.state.lock().unwrap();
            if !state.stopped && state.reader.sample_rate == next.reader.sample_rate {
                // Replace the queue in one operation, retaining the live device stream.
                std::mem::swap(
                    &mut *state.output.lock().unwrap(),
                    &mut *next.output.lock().unwrap(),
                );
                let was_paused = next.output.lock().unwrap().paused;
                next.output = state.output.clone();
                *state = next;
                state.progress(&session_id, &self.emitter, true);
                if was_paused {
                    old.wake();
                }
                return Ok(());
            }
        }
        drop(active.take());
        let state = Arc::new(Mutex::new(next));
        let playback = state.clone();
        let volume = self.volume_bits.clone();
        let id = session_id.clone();
        let emitter = self.emitter.clone();
        let worker = thread::Builder::new()
            .name("echo-player".to_owned())
            .spawn(move || {
                let (output, rate) = {
                    let p = playback.lock().unwrap();
                    (p.output.clone(), p.reader.sample_rate)
                };
                let stream = open_output(output, rate, volume);
                let mut first = true;
                loop {
                    let paused = {
                        let mut p = playback.lock().unwrap();
                        if p.stopped {
                            break;
                        }
                        if let Err(error) = p.refill() {
                            log::warn!("playback decode failed: {error}");
                            p.stopped = true;
                        }
                        let now = Instant::now();
                        let (paused, ended) = {
                            let mut out = p.output.lock().unwrap();
                            if !first && stream.is_none() && !out.paused {
                                let elapsed = now.duration_since(p.last_tick).as_secs_f64();
                                let advance = elapsed * rate as f64 * out.speed;
                                out.position += advance;
                                out.cursor += advance;
                                out.discard_consumed();
                            }
                            (out.paused, out.eof && out.samples.is_empty())
                        };
                        p.last_tick = now;
                        if ended {
                            p.stopped = true;
                            p.output.lock().unwrap().position =
                                p.total_ms as f64 * rate as f64 / 1000.0;
                        }
                        if first || !paused || p.stopped {
                            p.progress(&id, &emitter, first);
                        }
                        if p.stopped {
                            break;
                        }
                        first = false;
                        paused
                    };
                    if paused {
                        // Resume, replacement and Drop all signal this thread.
                        thread::park();
                    } else {
                        thread::park_timeout(Duration::from_millis(40));
                    }
                }
            })?;
        *active = Some(ActivePlayback {
            session_id,
            path,
            state,
            worker: Some(worker),
        });
        Ok(())
    }

    fn set_paused(&self, paused: bool) {
        if let Some(active) = self.active.lock().unwrap().as_ref() {
            let mut state = active.state.lock().unwrap();
            state.output.lock().unwrap().paused = paused;
            state.last_tick = Instant::now();
            state.progress(&active.session_id, &self.emitter, false);
            active.wake();
        }
    }

    pub fn pause(&self) {
        self.set_paused(true);
    }
    pub fn resume(&self) {
        self.set_paused(false);
    }

    pub fn seek(&self, target_ms: i64) -> Result<()> {
        let mut guard = self.active.lock().unwrap();
        if let Some(active) = guard.as_ref() {
            let (duration, options) = {
                let state = active.state.lock().unwrap();
                let output = state.output.lock().unwrap();
                (
                    state.total_ms,
                    PlayOptions {
                        speed: output.speed,
                        paused: output.paused,
                        request_id: state.request_id,
                    },
                )
            };
            let id = active.session_id.clone();
            let path = active.path.clone();
            self.start(&mut guard, id, path, target_ms, duration, options)?;
        }
        Ok(())
    }

    pub fn set_rate(&self, rate: f64) {
        if let Some(active) = self.active.lock().unwrap().as_ref() {
            active.state.lock().unwrap().output.lock().unwrap().speed = speed(rate);
        }
    }

    pub fn set_volume(&self, volume: f64) {
        let volume = if volume.is_nan() {
            0.0
        } else {
            volume.clamp(0.0, 1.5)
        };
        self.volume_bits.store(volume.to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f64 {
        f64::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn stop(&self) {
        let mut guard = self.active.lock().unwrap();
        if let Some(active) = guard.take() {
            {
                let mut state = active.state.lock().unwrap();
                state.stopped = true;
                state.progress(&active.session_id, &self.emitter, false);
            }
            drop(active);
        }
    }
}

fn speed(rate: f64) -> f64 {
    if rate.is_nan() {
        1.0
    } else {
        rate.clamp(0.5, 3.0)
    }
}

fn open_output(
    output: Arc<Mutex<Output>>,
    rate: u32,
    volume: Arc<AtomicU64>,
) -> Option<cpal::Stream> {
    let device = cpal::default_host().default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let config = supported.config();
    let channels = usize::from(config.channels);
    let ratio = f64::from(rate) / f64::from(config.sample_rate);
    let make = |format| match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, config, output, volume, ratio, channels),
        cpal::SampleFormat::I16 => build::<i16>(&device, config, output, volume, ratio, channels),
        cpal::SampleFormat::U16 => build::<u16>(&device, config, output, volume, ratio, channels),
        _ => None,
    };
    let stream = make(supported.sample_format())?;
    stream.play().ok()?;
    Some(stream)
}

fn build<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    output: Arc<Mutex<Output>>,
    volume: Arc<AtomicU64>,
    ratio: f64,
    channels: usize,
) -> Option<cpal::Stream> {
    let worker = thread::current();
    device
        .build_output_stream(
            config,
            move |dst: &mut [T], _| {
                let Ok(mut out) = output.try_lock() else {
                    return dst.fill(T::EQUILIBRIUM);
                };
                if out.paused {
                    return dst.fill(T::EQUILIBRIUM);
                }
                let step = ratio * out.speed;
                let gain = f64::from_bits(volume.load(Ordering::Relaxed)) as f32;
                for frame in dst.chunks_mut(channels) {
                    frame.fill(T::from_sample(out.render(step, gain)));
                }
                out.discard_consumed();
                // Publish the first real cursor advance without waiting for the
                // 40 ms UI timer. Keep serialization and events off the callback.
                if std::mem::take(&mut out.first_buffer) {
                    drop(out);
                    worker.unpark();
                }
            },
            |err| log::warn!("cpal output stream error: {err}"),
            None,
        )
        .ok()
}

#[cfg(test)]
mod properties;
