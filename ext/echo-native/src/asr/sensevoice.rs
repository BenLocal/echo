//! Real-time SenseVoice streaming-with-correction ASR engine.
//!
//! Pairs Silero VAD with offline SenseVoice (`OfflineRecognizer`, `use_itn = true`,
//! built-in punctuation enabled without extra CT-Transformer punctuation model).
//! Periodically re-decodes the growing active speech buffer (300–600 ms) so Echo's
//! blue interim caption updates in place, commits stable multi-sentence prefixes
//! early via token timestamps (`early_commit` + `0.5s` left context overlap),
//! and splits finalized segments into clean timestamped sentences.

use super::{ModelCache, cached};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, VadModelConfig, VoiceActivityDetector,
};
use uuid::Uuid;

use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::frames::{TARGET_SAMPLE_RATE, samples_to_ms};

/// Canonical 16 kHz sample rate expected by SenseVoice and Silero VAD.
pub const SAMPLE_RATE: i32 = TARGET_SAMPLE_RATE as i32;

const VAD_THRESHOLD: f32 = 0.5;
const MIN_SPEECH_DURATION_SECS: f32 = 0.25;
const MAX_SPEECH_DURATION_SECS: f32 = 10.0;
const VAD_WINDOW_SIZE: usize = 512;
const VAD_BUFFER_SECONDS: f32 = 60.0;

const PARTIAL_INTERVAL_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize * 300) / 1000; // 300ms
const PREROLL_SAMPLES: usize = ((MIN_SPEECH_DURATION_SECS + 0.3) * 16_000.0) as usize; // 0.55s
const FINAL_PAD: usize = TARGET_SAMPLE_RATE as usize / 4; // 250 ms, buffered audio only
const COMMIT_OVERLAP_SAMPLES: usize = 8_000; // 0.5s
const MAX_DECODE_SECS: f32 = 15.0;
const MAX_DECODE_SAMPLES: usize = (MAX_DECODE_SECS * 16_000.0) as usize;
const FORCE_SAFETY_SECS: f32 = 0.25;
const CUT_MARGIN_SECS: f32 = 0.12;
const CONTEXT_TOL_SECS: f32 = 0.02;

/// Resolved local files required for SenseVoice + Silero VAD inference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SenseVoiceAssets {
    pub model: PathBuf,
    pub tokens: PathBuf,
    pub silero_vad: PathBuf,
}

fn load_cached_recognizer(assets: &SenseVoiceAssets) -> Result<Arc<OfflineRecognizer>> {
    static CACHE: ModelCache<SenseVoiceAssets, OfflineRecognizer> = Mutex::new(None);
    cached(&CACHE, assets.clone(), || {
        let mut cfg = OfflineRecognizerConfig::default();
        cfg.model_config.sense_voice.model = Some(assets.model.to_string_lossy().into_owned());
        cfg.model_config.sense_voice.language = Some("auto".to_owned());
        cfg.model_config.sense_voice.use_itn = true;
        cfg.model_config.tokens = Some(assets.tokens.to_string_lossy().into_owned());
        // Four threads reduce revision lag on Apple Silicon. Going beyond
        // four slowed the same input down and roughly doubled CPU time.
        cfg.model_config.num_threads = if cfg!(all(target_os = "macos", target_arch = "aarch64"))
            && std::thread::available_parallelism().is_ok_and(|n| n.get() >= 8)
        {
            4
        } else {
            2
        };
        cfg.model_config.provider = Some("cpu".to_owned());
        cfg.model_config.debug = false;

        OfflineRecognizer::create(&cfg).with_context(|| {
            format!(
                "failed to create SenseVoice OfflineRecognizer from {}",
                assets.model.display()
            )
        })
    })
}

fn build_vad(assets: &SenseVoiceAssets, vad_silence_ms: u32) -> Result<VoiceActivityDetector> {
    let mut cfg = VadModelConfig::default();
    cfg.silero_vad.model = Some(assets.silero_vad.to_string_lossy().into_owned());
    cfg.silero_vad.threshold = VAD_THRESHOLD;
    cfg.silero_vad.min_silence_duration = (vad_silence_ms as f32 / 1000.0).clamp(0.25, 2.0);
    cfg.silero_vad.min_speech_duration = MIN_SPEECH_DURATION_SECS;
    cfg.silero_vad.max_speech_duration = MAX_SPEECH_DURATION_SECS;
    cfg.silero_vad.window_size = VAD_WINDOW_SIZE as i32;
    cfg.sample_rate = SAMPLE_RATE;
    cfg.debug = false;

    VoiceActivityDetector::create(&cfg, VAD_BUFFER_SECONDS).with_context(|| {
        format!(
            "failed to initialize Silero VAD from {}",
            assets.silero_vad.display()
        )
    })
}

/// Offline SenseVoice engine adapted for real-time streaming transcription with in-place revision.
pub struct SenseVoiceStreamingEngine {
    recognizer: Arc<OfflineRecognizer>,
    vad: VoiceActivityDetector,
    sink: AsrSink,
    pending: Vec<f32>,
    speech_buf: Vec<f32>,
    since_partial: usize,
    vad_samples: u64,
    buf_start: u64,
    committed_until: u64,
    last_candidate: Option<String>,
    partial_sent: bool,
    longest_preview: Vec<char>,
    preroll: std::collections::VecDeque<f32>,
    current_utterance_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Decoded {
    pub text: String,
    pub tokens: Vec<String>,
    pub timestamps: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Commit {
    pub text: String,
    pub cut_secs: f32,
    pub token_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
struct Piece {
    text: String,
    start: usize,
    end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedSentence {
    pub text: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

impl SenseVoiceStreamingEngine {
    /// Populate the same model cache used by recording, without creating
    /// per-session VAD state or emitting synthetic transcripts.
    pub fn preload(assets: &SenseVoiceAssets) -> Result<()> {
        load_cached_recognizer(assets).map(drop)
    }

    /// Creates a new streaming SenseVoice engine sharing cached model weights.
    pub fn new(assets: SenseVoiceAssets, vad_silence_ms: u32, sink: AsrSink) -> Result<Self> {
        let recognizer = load_cached_recognizer(&assets)?;
        let vad = build_vad(&assets, vad_silence_ms)?;
        Ok(Self {
            recognizer,
            vad,
            sink,
            pending: Vec::new(),
            speech_buf: Vec::new(),
            since_partial: 0,
            vad_samples: 0,
            buf_start: 0,
            committed_until: 0,
            last_candidate: None,
            partial_sent: false,
            longest_preview: Vec::new(),
            preroll: std::collections::VecDeque::with_capacity(PREROLL_SAMPLES + VAD_WINDOW_SIZE),
            current_utterance_id: Uuid::new_v4().to_string(),
        })
    }

    fn emit_partial(&mut self, text: String) {
        if !has_caption_content(&text) {
            return;
        }
        let start_ms = samples_to_ms(self.buf_start.max(self.committed_until));
        let end_ms = samples_to_ms(self.buf_start + self.speech_buf.len() as u64);
        let words = letters(&text);
        if words.len() > self.longest_preview.len() {
            self.longest_preview = words;
        }
        self.partial_sent = true;
        (self.sink)(AsrOutput::Interim {
            utterance_id: self.current_utterance_id.clone(),
            text,
            start_ms,
            end_ms: end_ms.max(start_ms + 50),
        });
    }

    fn emit_sentences(&mut self, text: &str, start: i64, end: i64) -> bool {
        let mut emitted = false;
        for TimedSentence {
            text,
            start_ms,
            end_ms,
        } in caption_sentences(text, start, end)
        {
            emitted = true;
            let utterance_id =
                std::mem::replace(&mut self.current_utterance_id, Uuid::new_v4().to_string());
            (self.sink)(AsrOutput::Final {
                utterance_id,
                text,
                start_ms,
                end_ms,
            });
        }
        emitted
    }

    fn partial(&mut self) {
        // Never delay the first preview, confirmation of a stable prefix
        // or a forced cut. Measure from the previous decode, not the moving end.
        if self.partial_sent && self.last_candidate.is_none() && !self.near_limit() {
            let previous = self
                .speech_buf
                .len()
                .saturating_sub(self.since_partial + self.context_samples());
            if self.since_partial < revision_interval(previous) {
                return;
            }
            // Silero keeps the segment open during its silence timeout.
            if quiet_extension(&self.speech_buf, self.since_partial) {
                self.since_partial = 0;
                return;
            }
        }
        self.since_partial = 0;
        let Some(mut decoded) = self.decode_buf() else {
            if self.near_limit() {
                self.cut_buffer(self.speech_buf.len());
            }
            return;
        };

        // Early commit: once two consecutive partial decodes agree on a leading sentence followed
        // by more words, finalize that sentence immediately and trim committed audio.
        let candidate = stable_prefix(&decoded.tokens, &decoded.timestamps);
        let agreed = candidate.as_ref().map(|c| &c.text) == self.last_candidate.as_ref();
        match candidate {
            Some(commit) if agreed => {
                // The same inference already contains the uncommitted words. Their
                // timestamps refer to the old buffer, so re-decode for forced cuts.
                let first = commit.token_count;
                self.commit_early(commit);
                if !self.near_limit() {
                    self.emit_partial(join_tokens(&decoded.tokens[first..]));
                    return;
                }
                let Some(rest) = self.decode_buf() else {
                    return;
                };
                decoded = rest;
            }
            other => self.last_candidate = other.map(|c| c.text),
        }

        // Bound decode latency if the user speaks continuously past MAX_DECODE_SECS.
        for _ in 0..4 {
            if !self.near_limit() {
                break;
            }
            let sr = SAMPLE_RATE as f32;
            let context = self.context_samples() as f32 / sr;
            let len = self.speech_buf.len() as f32 / sr;
            let min_cut = context + (len - context) / 2.0;
            let commit =
                forced_cut(&decoded.tokens, &decoded.timestamps, min_cut).unwrap_or(Commit {
                    text: decoded.text.clone(),
                    cut_secs: len,
                    token_count: decoded.tokens.len(),
                });
            self.commit_early(commit);
            match self.decode_buf() {
                Some(rest) => decoded = rest,
                None => return,
            }
        }

        self.emit_partial(decoded.text);
    }

    fn commit_early(&mut self, commit: Commit) {
        let sr = SAMPLE_RATE as f32;
        let cut = ((commit.cut_secs * sr) as usize).min(self.speech_buf.len());
        let start_sample = self.buf_start.max(self.committed_until);
        self.cut_buffer(cut);
        let start_ms = samples_to_ms(start_sample);
        self.emit_sentences(&commit.text, start_ms, samples_to_ms(self.committed_until));
        self.last_candidate = None;
        self.partial_sent = false;
        self.longest_preview.clear();
    }

    fn cut_buffer(&mut self, cut: usize) {
        self.committed_until = self.committed_until.max(self.buf_start + cut as u64);
        let drop = cut.saturating_sub(COMMIT_OVERLAP_SAMPLES);
        self.speech_buf.drain(..drop);
        self.buf_start += drop as u64;
    }

    fn context_samples(&self) -> usize {
        (self.committed_until.saturating_sub(self.buf_start) as usize).min(self.speech_buf.len())
    }

    fn near_limit(&self) -> bool {
        let safety = (FORCE_SAFETY_SECS * SAMPLE_RATE as f32) as usize;
        self.speech_buf.len() + PARTIAL_INTERVAL_SAMPLES + safety > MAX_DECODE_SAMPLES
    }

    fn decode_buf(&self) -> Option<Decoded> {
        self.decode_after(&self.speech_buf, self.context_samples())
    }

    fn drain_segments(&mut self) {
        while !self.vad.is_empty() {
            if let Some(segment) = self.vad.front() {
                let seg_start = segment.start().max(0) as u64;
                let samples = segment.samples();
                let seg_end = seg_start + samples.len() as u64;

                let skip =
                    (self.committed_until.saturating_sub(seg_start) as usize).min(samples.len());
                let from = skip.saturating_sub(COMMIT_OVERLAP_SAMPLES);
                // Index by the absolute sample clock: an early commit may have
                // removed the original onset from speech_buf.
                let start = seg_start + from as u64;
                let (audio, lead, tail) = if let Some(offset) = start.checked_sub(self.buf_start)
                    && let Some(body) = self.speech_buf.get(offset as usize..)
                    && body.len() >= samples.len() - from
                {
                    let offset = offset as usize;
                    // Keep a partially covered onset frame intact. The
                    // confirmation window is quantized to 32 ms VAD hops.
                    let lead = (FINAL_PAD + VAD_WINDOW_SIZE - 1)
                        .min(offset)
                        .min(start.saturating_sub(self.committed_until) as usize);
                    let lead = if audible_onset(&self.speech_buf[offset - lead..offset], samples) {
                        lead
                    } else {
                        0
                    };
                    let end = offset + samples.len() - from;
                    let tail = FINAL_PAD.min(self.speech_buf.len() - end);
                    (&self.speech_buf[offset - lead..end + tail], lead, tail)
                } else {
                    (&samples[from..], 0, 0)
                };
                let pieces = self.decode_bounded(audio, skip - from, tail);
                let at_ms = |offset: usize| {
                    samples_to_ms(seg_start + (from + offset.saturating_sub(lead)) as u64)
                };
                let mut emitted = false;

                for piece in pieces {
                    emitted |=
                        self.emit_sentences(&piece.text, at_ms(piece.start), at_ms(piece.end));
                }
                // Clear any lingering blue interim line if trailing audio produced no words.
                if !emitted && self.partial_sent {
                    let uid = std::mem::replace(
                        &mut self.current_utterance_id,
                        Uuid::new_v4().to_string(),
                    );
                    (self.sink)(AsrOutput::Interim {
                        utterance_id: uid,
                        text: String::new(),
                        start_ms: at_ms(skip - from),
                        end_ms: samples_to_ms(seg_end),
                    });
                }

                self.committed_until = self.committed_until.max(seg_end);
            }

            self.vad.pop();
            self.speech_buf.clear();
            self.since_partial = 0;
            self.last_candidate = None;
            self.partial_sent = false;
            self.longest_preview.clear();
        }
    }

    fn decode_bounded(&self, samples: &[f32], mut context: usize, tail: usize) -> Vec<Piece> {
        let overlap = COMMIT_OVERLAP_SAMPLES.min(MAX_DECODE_SAMPLES / 4);
        let sr = SAMPLE_RATE as f32;
        let mut pieces = Vec::new();
        let mut pos = 0;
        loop {
            let rest = &samples[pos..];
            let end = rest.len() - tail;
            if end <= MAX_DECODE_SAMPLES {
                let rest = &rest[..rest.len().min(MAX_DECODE_SAMPLES)];
                if let Some(d) = self.decode_final(rest, context, end) {
                    if let Some(mid) = retry_cut(&d, &self.longest_preview, context, end)
                        && let Some(first) = self.decode_full(&rest[context..mid])
                        && agrees_with_preview(&first.text, &self.longest_preview)
                    {
                        pieces.push(Piece {
                            text: first.text,
                            start: pos + context,
                            end: pos + mid,
                        });
                        // Keep only the original time-aligned suffix. Decoding
                        // isolated background audio tends to invent new words.
                        if let Some(last) = drop_context(d, mid as f32 / SAMPLE_RATE as f32) {
                            pieces.push(Piece {
                                text: last.text,
                                start: pos + mid,
                                end: pos + end,
                            });
                        }
                        return pieces;
                    }
                    pieces.push(Piece {
                        text: d.text,
                        start: pos + context,
                        end: pos + end,
                    });
                }
                return pieces;
            }
            let window = &rest[..MAX_DECODE_SAMPLES];
            let decoded = self.decode_after(window, context);
            let context_secs = context as f32 / sr;
            let min_cut = context_secs + (MAX_DECODE_SECS - context_secs) / 2.0;
            let commit = decoded
                .as_ref()
                .and_then(|d| forced_cut(&d.tokens, &d.timestamps, min_cut));
            let forced_samples = commit.as_ref().map(|c| (c.cut_secs * sr) as usize);
            let (cut, next_context, advance) =
                bounded_cut_step(window.len(), context, overlap, forced_samples);
            let text = match (commit, decoded) {
                (Some(c), _)
                    if cut < window.len() || (c.cut_secs * sr) as usize >= window.len() =>
                {
                    Some(c.text)
                }
                (_, d) => d.map(|d| d.text),
            };
            if let Some(text) = text {
                pieces.push(Piece {
                    text,
                    start: pos + context,
                    end: pos + cut,
                });
            }
            context = next_context;
            pos += advance;
        }
    }

    fn decode_final(&self, samples: &[f32], context: usize, end: usize) -> Option<Decoded> {
        if end == samples.len() {
            return self.decode_after(samples, context);
        }
        // Right context may already contain the next utterance. Never
        // publish its words, even if the model omitted token timestamps.
        self.decode_after(samples, context)
            .and_then(|d| trim_tail(d, end))
            .filter(|d| {
                // A short, unrelated result can indicate a language switch
                // caused by adjacent audio. Retry without right padding.
                let preview = &self.longest_preview;
                if preview.len() < 8 {
                    return true;
                }
                let words = letters(&d.text);
                words.len() * 2 >= preview.len()
                    || words.windows(2).any(|w| preview.windows(2).any(|p| p == w))
            })
            .or_else(|| self.decode_after(&samples[..end], context))
    }

    fn decode_after(&self, samples: &[f32], context: usize) -> Option<Decoded> {
        let decoded = self.decode_full(samples)?;
        if context == 0 {
            return Some(decoded);
        }
        drop_context(decoded, context as f32 / SAMPLE_RATE as f32)
    }

    fn decode_full(&self, samples: &[f32]) -> Option<Decoded> {
        if samples.is_empty() {
            return None;
        }
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE, samples);
        self.recognizer.decode(&stream);
        let result = stream.get_result()?;
        let text = result.text.trim();
        if text.is_empty() {
            return None;
        }
        Some(Decoded {
            text: text.to_owned(),
            tokens: result.tokens,
            timestamps: result.timestamps.unwrap_or_default(),
        })
    }
}

impl AsrEngine for SenseVoiceStreamingEngine {
    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        if pcm_16k_mono.is_empty() {
            return Ok(());
        }
        let mut pending = std::mem::take(&mut self.pending);
        pending.extend_from_slice(pcm_16k_mono);
        let (windows, tail) = pending.as_chunks::<VAD_WINDOW_SIZE>();

        for window in windows {
            let window_start = self.vad_samples;
            self.vad.accept_waveform(window);
            self.vad_samples += window.len() as u64;

            if self.vad.detected() {
                if self.speech_buf.is_empty() {
                    self.buf_start = window_start.saturating_sub(self.preroll.len() as u64);
                    self.speech_buf.extend(&self.preroll);
                    // Silero already confirmed 250 ms of speech in the pre-roll.
                    // Count up to one third of an interval towards the first preview.
                    self.since_partial = self.preroll.len().min(PARTIAL_INTERVAL_SAMPLES / 3);
                }
                self.speech_buf.extend_from_slice(window);
                self.since_partial += window.len();
            }

            if !self.vad.detected() && !self.vad.is_empty() && !self.speech_buf.is_empty() {
                self.speech_buf.extend_from_slice(window);
            }
            self.preroll.extend(window);
            let excess = self.preroll.len().saturating_sub(PREROLL_SAMPLES);
            if excess > 0 {
                self.preroll.drain(..excess);
            }

            if !self.vad.is_empty() {
                self.drain_segments();
            }
        }

        let consumed = pending.len() - tail.len();
        pending.drain(..consumed);
        self.pending = pending;

        if self.since_partial >= PARTIAL_INTERVAL_SAMPLES && self.vad.detected() {
            self.partial();
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if !self.pending.is_empty() {
            let tail = std::mem::take(&mut self.pending);
            if !self.speech_buf.is_empty() {
                self.speech_buf.extend_from_slice(&tail);
            }
            self.vad.accept_waveform(&tail);
            self.vad_samples += tail.len() as u64;
        }
        self.vad.flush();
        self.drain_segments();
        self.speech_buf.clear();
        self.since_partial = 0;
        Ok(())
    }
}

/// Each offline decode revisits the entire uncommitted phrase. After
/// 2.4 seconds wait for 1/8 new audio, capped at twice the usual interval.
pub(crate) fn revision_interval(previous: usize) -> usize {
    (previous / 8).clamp(PARTIAL_INTERVAL_SAMPLES, 2 * PARTIAL_INTERVAL_SAMPLES)
}

/// Advance strictly past `overlap` on every bounded decode window so long segments always finish.
pub(crate) fn bounded_cut_step(
    window_len: usize,
    context: usize,
    overlap: usize,
    forced_cut_samples: Option<usize>,
) -> (usize, usize, usize) {
    let min_cut = context.max(overlap) + 1;
    let cut = forced_cut_samples
        .filter(|&c| c >= min_cut)
        .unwrap_or(window_len)
        .clamp(min_cut.min(window_len), window_len);
    let next_context = overlap.min(cut);
    (cut, next_context, cut - next_context)
}

fn power(samples: &[f32]) -> f32 {
    samples.iter().map(|x| x * x).sum::<f32>() / samples.len().max(1) as f32
}

/// Skip only interim work. Keep every sample for the next revision and
/// the final decode. Check each 32 ms frame so a short sound isn't averaged
/// away. A low-level recording without a strong reference stays live.
pub(crate) fn quiet_extension(audio: &[f32], added: usize) -> bool {
    let (previous, recent) = audio.split_at(audio.len().saturating_sub(added));
    if recent.iter().all(|&x| x == 0.0) {
        return true;
    }
    // At most -60 dBFS per frame, no peak above roughly -50 dBFS,
    // and a prior frame at least 30 dB louder than the noise ceiling.
    recent.iter().all(|x| x.abs() <= 0.003)
        && recent.chunks(VAD_WINDOW_SIZE).all(|f| power(f) <= 1e-6)
        && previous.rchunks(VAD_WINDOW_SIZE).any(|f| power(f) >= 1e-3)
}

/// Restore the onset only if the last 32 ms before the VAD boundary
/// are within 20 dB of the first 64 ms. Relative power follows mic gain.
pub(crate) fn audible_onset(before: &[f32], speech: &[f32]) -> bool {
    let onset = power(&before[before.len().saturating_sub(VAD_WINDOW_SIZE)..]);
    let voice = power(&speech[..speech.len().min(VAD_WINDOW_SIZE * 2)]);
    voice > 0.0 && onset >= voice * 0.01
}

fn is_sentence_end(token: &str) -> bool {
    matches!(
        token.trim(),
        "。" | "！" | "？" | "!" | "?" | "." | "…" | "，" | "," | "；" | ";"
    )
}

pub(crate) fn join_tokens(tokens: &[String]) -> String {
    tokens.concat().replace('\u{2581}', " ").trim().to_owned()
}

pub(crate) fn stable_prefix(tokens: &[String], timestamps: &[f32]) -> Option<Commit> {
    if tokens.len() < 2 || timestamps.len() != tokens.len() {
        return None;
    }
    let end = (0..tokens.len() - 1)
        .rev()
        .find(|&i| is_sentence_end(&tokens[i]) && !is_sentence_end(&tokens[i + 1]))?;
    prefix_commit(tokens, timestamps, end)
}

fn prefix_commit(tokens: &[String], timestamps: &[f32], end: usize) -> Option<Commit> {
    let text = join_tokens(&tokens[..=end]);
    if !has_caption_content(&text) {
        return None;
    }
    let cut_secs = (timestamps[end + 1] - CUT_MARGIN_SECS)
        .max(timestamps[end])
        .max(0.0);
    // If the overlap filter would swallow the next word, wait for a
    // clearer boundary instead of irreversibly committing this prefix.
    if timestamps[end + 1] <= cut_secs + CONTEXT_TOL_SECS {
        return None;
    }
    Some(Commit {
        text,
        cut_secs,
        token_count: end + 1,
    })
}

pub(crate) fn forced_cut(tokens: &[String], timestamps: &[f32], min_secs: f32) -> Option<Commit> {
    if tokens.len() < 2 || timestamps.len() != tokens.len() {
        return None;
    }
    let is_mark = |t: &str| t.trim().chars().all(is_punct);
    let mut starts = (0..tokens.len() - 1).filter(|&i| !is_mark(&tokens[i + 1]));
    let eligible = starts.clone().filter(|&i| timestamps[i + 1] >= min_secs);
    let gap = |i: usize| timestamps[i + 1] - timestamps[i];
    let end = eligible
        .clone()
        .rfind(|&i| is_sentence_end(&tokens[i]))
        .or_else(|| eligible.max_by(|&a, &b| gap(a).total_cmp(&gap(b))))
        .or_else(|| starts.next_back())?;
    prefix_commit(tokens, timestamps, end)
}

pub(crate) fn drop_context(decoded: Decoded, context_secs: f32) -> Option<Decoded> {
    if decoded.timestamps.len() != decoded.tokens.len() {
        return Some(decoded);
    }
    let first = decoded
        .timestamps
        .iter()
        .position(|&t| t > context_secs + CONTEXT_TOL_SECS)?;
    // The overlap may move an already committed separator past the cut.
    let first = (first..decoded.tokens.len()).find(|&i| !is_sentence_end(&decoded.tokens[i]))?;
    let tokens = decoded.tokens[first..].to_vec();
    let text = join_tokens(&tokens);
    if !has_caption_content(&text) {
        return None;
    }
    Some(Decoded {
        text,
        tokens,
        timestamps: decoded.timestamps[first..].to_vec(),
    })
}

fn trim_tail(mut d: Decoded, end: usize) -> Option<Decoded> {
    if d.timestamps.len() != d.tokens.len() || d.timestamps.is_empty() {
        return None;
    }
    let until = end as f32 / SAMPLE_RATE as f32;
    let n = d.timestamps.iter().take_while(|&&t| t < until).count();
    // A closing separator often lands just inside the silence.
    let n = n + d.tokens[n..]
        .iter()
        .take_while(|t| is_sentence_end(t))
        .count();
    if n < d.tokens.len() {
        d.tokens.truncate(n);
        d.timestamps.truncate(n);
        d.text = join_tokens(&d.tokens);
    }
    has_caption_content(&d.text).then_some(d)
}

fn letters(text: &str) -> Vec<char> {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

// A growing window sometimes collapses to a couple of words. Retry
// once, only when the live preview also provides independent evidence.
fn retry_cut(d: &Decoded, preview: &[char], start: usize, end: usize) -> Option<usize> {
    let len = end - start;
    if len < 6 * SAMPLE_RATE as usize
        || preview.len() < 8
        || d.timestamps.is_empty()
        || d.timestamps.len() != d.tokens.len()
    {
        return None;
    }
    let count = letters(&d.text).len();
    if count == 0 || count * SAMPLE_RATE as usize > len || count * 2 >= preview.len() {
        return None;
    }
    let mid = start + (len / 2).min(5 * SAMPLE_RATE as usize);
    // Do not split a cluster of tokens straddling the cut. If the
    // original has a nearby pause, leave the whole cluster in the suffix.
    let sr = SAMPLE_RATE as usize;
    let cut = d.timestamps.windows(2).find_map(|t| {
        let next = (t[1] * SAMPLE_RATE as f32) as usize;
        (t[1] - t[0] >= 0.5 && next.abs_diff(mid) <= sr / 2).then(|| next.saturating_sub(sr / 10))
    });
    Some(cut.unwrap_or(mid))
}

fn agrees_with_preview(text: &str, preview: &[char]) -> bool {
    let words = letters(text);
    words.len() >= 6
        && words
            .windows(4)
            .any(|w| w.iter().any(|c| *c != w[0]) && preview.windows(4).any(|p| p == w))
}

fn has_caption_content(text: &str) -> bool {
    text.chars().any(|c| !c.is_whitespace() && !is_punct(c))
}

// A complete VAD segment can decode to just "。". Keep the splitter lossless,
// but never store a punctuation-only row or consume its utterance ID.
pub(crate) fn caption_sentences(
    text: &str,
    start: i64,
    end: i64,
) -> impl Iterator<Item = TimedSentence> {
    split_sentences(text, start, end)
        .into_iter()
        .filter(|row| has_caption_content(&row.text))
}

/// Splits finalized SenseVoice output into sentence rows proportional to character counts.
pub fn split_sentences(text: &str, start_ms: i64, end_ms: i64) -> Vec<TimedSentence> {
    let terminal = |c: char| "。！？!?…".contains(c);
    let mut parts = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((idx, c)) = chars.next() {
        let next = chars.peek().map(|&(_, c)| c);
        if (terminal(c) && !next.is_some_and(terminal))
            || (c == '.' && next.is_none_or(char::is_whitespace))
        {
            let end = idx + c.len_utf8();
            parts.push(text[start..end].trim());
            start = end;
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    if parts.is_empty() {
        return Vec::new();
    }

    // Clip the weighted endpoint to leave room for all remaining sentences.
    // For very short utterances, even 50ms per sentence may not fit.
    let weight = |p: &str| p.chars().filter(|c| !c.is_whitespace()).count() as i128;
    let total: i128 = parts.iter().map(|p| weight(p)).sum();
    let count = parts.len() as i128;
    let duration = (i128::from(end_ms) - i128::from(start_ms)).max(0);
    let minimum = 50.min(duration / count);
    let (mut prefix, mut at) = (0, 0);
    let mut out = Vec::with_capacity(parts.len());
    for (idx, p) in parts.into_iter().enumerate() {
        prefix += weight(p);
        let desired = (duration * prefix + total / 2) / total;
        let remaining = count - idx as i128 - 1;
        let end = desired.clamp(at + minimum, duration - remaining * minimum);
        out.push(TimedSentence {
            text: p.to_owned(),
            start_ms: (i128::from(start_ms) + at) as i64,
            end_ms: (i128::from(start_ms) + end) as i64,
        });
        at = end;
    }
    out
}

fn is_punct(c: char) -> bool {
    ",.!?;:，。！？、；：…—～·「」『』（）《》【】〈〉“”‘’".contains(c)
}

#[cfg(test)]
mod final_tests {
    use super::*;

    fn decoded(text: &str, times: &[f32]) -> Decoded {
        Decoded {
            text: text.into(),
            tokens: text.chars().map(|c| c.to_string()).collect(),
            timestamps: times.to_vec(),
        }
    }

    #[test]
    fn right_padding_keeps_closing_punctuation_but_not_next_words() {
        let d = decoded("好。下句", &[0.8, 1.01, 1.05, 1.15]);
        assert_eq!(
            trim_tail(d, SAMPLE_RATE as usize),
            Some(decoded("好。", &[0.8, 1.01]))
        );
        assert!(trim_tail(decoded("好", &[]), FINAL_PAD).is_none());
        assert!(trim_tail(decoded("下", &[0.25]), FINAL_PAD).is_none());
    }

    #[test]
    fn retry_keeps_a_close_token_cluster_together() {
        let sr = SAMPLE_RATE as usize;
        let d = decoded("走你好呀。", &[1.5, 3.6, 3.78, 3.96, 7.14]);
        let mid = retry_cut(&d, &letters("一直沿着大路往前走"), sr / 2, sr * 72 / 10).unwrap();
        assert_eq!(mid, sr * 7 / 2);
        assert_eq!(
            drop_context(d, mid as f32 / SAMPLE_RATE as f32)
                .unwrap()
                .text,
            "你好呀。"
        );
    }

    #[test]
    fn sparse_retry_requires_evidence_and_uncommitted_audio() {
        let sr = SAMPLE_RATE as usize;
        let preview = letters("下一步往上往下走，就到了");
        let d = decoded("头。", &[1.0, 1.5]);
        assert_eq!(retry_cut(&d, &preview, sr, 14 * sr), Some(6 * sr));
        assert_eq!(retry_cut(&d, &preview, sr, 7 * sr), Some(4 * sr));
        assert_eq!(retry_cut(&d, &preview, sr, 6 * sr), None);
        assert_eq!(retry_cut(&d, &[], 0, 10 * sr), None);
        assert_eq!(
            retry_cut(&decoded("。", &[1.0]), &preview, 0, 10 * sr),
            None
        );
        assert_eq!(retry_cut(&decoded("你好", &[]), &preview, 0, 10 * sr), None);
        assert_eq!(
            retry_cut(&decoded("这里没有漏字", &[0.5; 6]), &preview, 0, 10 * sr),
            None
        );
        assert!(agrees_with_preview("请往上往下走。", &preview));
        assert!(!agrees_with_preview("其他完全不同的内容", &preview));
        assert!(!agrees_with_preview(
            "啊啊啊啊啊啊",
            &letters("啊啊啊啊啊啊啊啊")
        ));
    }
}
