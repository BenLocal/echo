//! Real-time SenseVoice streaming-with-correction ASR engine.
//!
//! Pairs Silero VAD with offline SenseVoice (`OfflineRecognizer`, `use_itn = true`,
//! built-in punctuation enabled without extra CT-Transformer punctuation model).
//! Periodically re-decodes the growing active speech buffer (~300ms) so Echo's
//! blue interim caption updates in place, commits stable multi-sentence prefixes
//! early via token timestamps (`early_commit` + `0.5s` left context overlap),
//! and splits finalized segments into clean timestamped sentences.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, VadModelConfig, VoiceActivityDetector,
};
use uuid::Uuid;

use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::resampler::TARGET_SAMPLE_RATE;

/// Canonical 16 kHz sample rate expected by SenseVoice and Silero VAD.
pub const SAMPLE_RATE: i32 = TARGET_SAMPLE_RATE as i32;

const VAD_THRESHOLD: f32 = 0.5;
const MIN_SPEECH_DURATION_SECS: f32 = 0.25;
const MAX_SPEECH_DURATION_SECS: f32 = 10.0;
const VAD_WINDOW_SIZE: usize = 512;
const VAD_BUFFER_SECONDS: f32 = 60.0;

const PARTIAL_INTERVAL_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize * 300) / 1000; // 300ms
const PREROLL_SAMPLES: usize = ((MIN_SPEECH_DURATION_SECS + 0.3) * 16_000.0) as usize; // 0.55s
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

fn recognizer_cache() -> &'static Mutex<HashMap<SenseVoiceAssets, Arc<OfflineRecognizer>>> {
    static CACHE: OnceLock<Mutex<HashMap<SenseVoiceAssets, Arc<OfflineRecognizer>>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_cached_recognizer(assets: &SenseVoiceAssets) -> Result<Arc<OfflineRecognizer>> {
    {
        let cache = recognizer_cache().lock().unwrap();
        if let Some(existing) = cache.get(assets) {
            return Ok(existing.clone());
        }
    }

    let mut cfg = OfflineRecognizerConfig::default();
    cfg.model_config.sense_voice.model = Some(assets.model.to_string_lossy().into_owned());
    cfg.model_config.sense_voice.language = Some("auto".to_owned());
    cfg.model_config.sense_voice.use_itn = true;
    cfg.model_config.tokens = Some(assets.tokens.to_string_lossy().into_owned());
    cfg.model_config.num_threads = 2;
    cfg.model_config.provider = Some("cpu".to_owned());
    cfg.model_config.debug = false;

    let created = Arc::new(OfflineRecognizer::create(&cfg).with_context(|| {
        format!(
            "failed to create SenseVoice OfflineRecognizer from {}",
            assets.model.display()
        )
    })?);

    let mut cache = recognizer_cache().lock().unwrap();
    let entry = cache.entry(assets.clone()).or_insert_with(|| created);
    Ok(entry.clone())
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
    preroll: Vec<f32>,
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
            preroll: Vec::new(),
            current_utterance_id: Uuid::new_v4().to_string(),
        })
    }

    fn emit_partial(&mut self, text: String, start_ms: i64, end_ms: i64) {
        (self.sink)(AsrOutput::Interim {
            utterance_id: self.current_utterance_id.clone(),
            text,
            start_ms,
            end_ms: end_ms.max(start_ms + 50),
        });
    }

    fn emit_final_sentence(
        &mut self,
        utterance_id: String,
        text: String,
        start_ms: i64,
        end_ms: i64,
    ) {
        (self.sink)(AsrOutput::Final {
            utterance_id,
            text,
            start_ms,
            end_ms: end_ms.max(start_ms + 50),
        });
    }

    fn partial(&mut self) {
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
                self.commit_early(commit);
                match self.decode_buf() {
                    Some(rest) => decoded = rest,
                    None => return,
                }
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
                });
            self.commit_early(commit);
            match self.decode_buf() {
                Some(rest) => decoded = rest,
                None => return,
            }
        }

        let start_sample = self.buf_start.max(self.committed_until);
        let end_sample = self.buf_start + self.speech_buf.len() as u64;
        let start_ms = samples_to_ms(start_sample);
        let end_ms = samples_to_ms(end_sample);
        self.emit_partial(decoded.text, start_ms, end_ms);
        self.partial_sent = true;
    }

    fn commit_early(&mut self, commit: Commit) {
        let sr = SAMPLE_RATE as f32;
        let cut = ((commit.cut_secs * sr) as usize).min(self.speech_buf.len());
        let start_sample = self.buf_start.max(self.committed_until);
        self.cut_buffer(cut);
        let start_ms = samples_to_ms(start_sample);
        let end_ms = samples_to_ms(self.committed_until).max(start_ms + 50);

        let sentences = split_sentences(&commit.text, start_ms, end_ms);
        if sentences.is_empty() {
            let uid = std::mem::replace(&mut self.current_utterance_id, Uuid::new_v4().to_string());
            self.emit_final_sentence(uid, commit.text, start_ms, end_ms);
        } else {
            for (idx, sent) in sentences.into_iter().enumerate() {
                let uid = if idx == 0 {
                    std::mem::replace(&mut self.current_utterance_id, Uuid::new_v4().to_string())
                } else {
                    Uuid::new_v4().to_string()
                };
                self.emit_final_sentence(uid, sent.text, sent.start_ms, sent.end_ms);
            }
        }

        self.last_candidate = None;
        self.partial_sent = false;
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
                let pieces = self.decode_bounded(&samples[from..], skip - from);

                let at_ms = |offset: usize| samples_to_ms(seg_start + (from + offset) as u64);
                let mut emitted = false;

                for piece in pieces {
                    let piece_start_ms = at_ms(piece.start);
                    let piece_end_ms = at_ms(piece.end).max(piece_start_ms + 50);
                    let sentences = split_sentences(&piece.text, piece_start_ms, piece_end_ms);
                    if sentences.is_empty() {
                        let uid = std::mem::replace(
                            &mut self.current_utterance_id,
                            Uuid::new_v4().to_string(),
                        );
                        self.emit_final_sentence(uid, piece.text, piece_start_ms, piece_end_ms);
                        emitted = true;
                    } else {
                        for sent in sentences {
                            let uid = std::mem::replace(
                                &mut self.current_utterance_id,
                                Uuid::new_v4().to_string(),
                            );
                            self.emit_final_sentence(uid, sent.text, sent.start_ms, sent.end_ms);
                            emitted = true;
                        }
                    }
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
                        end_ms: at_ms(samples.len() - from),
                    });
                }

                self.committed_until = self.committed_until.max(seg_end);
            }

            self.vad.pop();
            self.speech_buf.clear();
            self.since_partial = 0;
            self.last_candidate = None;
            self.partial_sent = false;
        }
    }

    fn decode_bounded(&self, samples: &[f32], mut context: usize) -> Vec<Piece> {
        let overlap = COMMIT_OVERLAP_SAMPLES.min(MAX_DECODE_SAMPLES / 4);
        let sr = SAMPLE_RATE as f32;
        let mut pieces = Vec::new();
        let mut pos = 0;
        loop {
            let rest = &samples[pos..];
            if rest.len() <= MAX_DECODE_SAMPLES {
                if let Some(d) = self.decode_after(rest, context) {
                    pieces.push(Piece {
                        text: d.text,
                        start: pos + context,
                        end: samples.len(),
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
            let (text, cut) = match (commit, decoded) {
                (Some(c), _) => (Some(c.text), (c.cut_secs * sr) as usize),
                (None, d) => (d.map(|d| d.text), window.len()),
            };
            let cut = cut.max(context + 1).min(window.len());
            if let Some(text) = text {
                pieces.push(Piece {
                    text,
                    start: pos + context,
                    end: pos + cut,
                });
            }
            context = overlap.min(cut);
            pos += cut - context;
        }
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
    fn start(&mut self, _sample_rate: u32) -> Result<()> {
        Ok(())
    }

    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        if pcm_16k_mono.is_empty() {
            return Ok(());
        }
        self.pending.extend_from_slice(pcm_16k_mono);
        let mut need_partial = false;

        while self.pending.len() >= VAD_WINDOW_SIZE {
            let window: Vec<f32> = self.pending.drain(..VAD_WINDOW_SIZE).collect();
            let window_start = self.vad_samples;
            self.vad.accept_waveform(&window);
            self.vad_samples += window.len() as u64;

            if self.vad.detected() {
                if self.speech_buf.is_empty() {
                    self.buf_start = window_start.saturating_sub(self.preroll.len() as u64);
                    self.speech_buf.extend_from_slice(&self.preroll);
                }
                self.speech_buf.extend_from_slice(&window);
                self.since_partial += window.len();
                if self.since_partial >= PARTIAL_INTERVAL_SAMPLES {
                    need_partial = true;
                }
            }

            self.preroll.extend_from_slice(&window);
            let excess = self.preroll.len().saturating_sub(PREROLL_SAMPLES);
            if excess > 0 {
                self.preroll.drain(..excess);
            }

            if !self.vad.is_empty() {
                need_partial = false;
                self.drain_segments();
            }
        }

        if need_partial && self.vad.detected() && !self.speech_buf.is_empty() {
            self.partial();
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if !self.pending.is_empty() {
            let tail = std::mem::take(&mut self.pending);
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

fn samples_to_ms(samples: u64) -> i64 {
    ((samples * 1000) / (TARGET_SAMPLE_RATE as u64)) as i64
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
    let text = join_tokens(&tokens[..=end]);
    if text.chars().all(|c| is_punct(c) || c.is_whitespace()) {
        return None;
    }
    let next = timestamps[end + 1];
    let cut_secs = (next - CUT_MARGIN_SECS).max(timestamps[end]).max(0.0);
    Some(Commit { text, cut_secs })
}

pub(crate) fn forced_cut(tokens: &[String], timestamps: &[f32], min_secs: f32) -> Option<Commit> {
    if tokens.len() < 2 || timestamps.len() != tokens.len() {
        return None;
    }
    let is_mark = |t: &str| t.trim().chars().all(is_punct);
    let boundaries: Vec<usize> = (0..tokens.len() - 1)
        .filter(|&i| timestamps[i + 1] >= min_secs && !is_mark(&tokens[i + 1]))
        .collect();
    let gap = |i: usize| timestamps[i + 1] - timestamps[i];
    let end = boundaries
        .iter()
        .rev()
        .copied()
        .find(|&i| is_sentence_end(&tokens[i]))
        .or_else(|| {
            boundaries
                .iter()
                .copied()
                .max_by(|&a, &b| gap(a).total_cmp(&gap(b)))
        })
        .or_else(|| {
            (0..tokens.len() - 1)
                .rev()
                .find(|&i| !is_mark(&tokens[i + 1]))
        })?;
    let text = join_tokens(&tokens[..=end]);
    if text.chars().all(|c| is_punct(c) || c.is_whitespace()) {
        return None;
    }
    let cut_secs = (timestamps[end + 1] - CUT_MARGIN_SECS)
        .max(timestamps[end])
        .max(0.0);
    Some(Commit { text, cut_secs })
}

pub(crate) fn drop_context(decoded: Decoded, context_secs: f32) -> Option<Decoded> {
    if decoded.timestamps.len() != decoded.tokens.len() {
        return Some(decoded);
    }
    let first = decoded
        .timestamps
        .iter()
        .position(|&t| t > context_secs + CONTEXT_TOL_SECS)?;
    let tokens = decoded.tokens[first..].to_vec();
    let text = join_tokens(&tokens);
    if text.chars().all(|c| is_punct(c) || c.is_whitespace()) {
        return None;
    }
    Some(Decoded {
        text,
        tokens,
        timestamps: decoded.timestamps[first..].to_vec(),
    })
}

/// Splits finalized SenseVoice output into sentence rows proportional to character counts.
pub fn split_sentences(text: &str, start_ms: i64, end_ms: i64) -> Vec<TimedSentence> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        cur.push(c);
        let ends = match c {
            '。' | '！' | '？' | '!' | '?' | '…' => true,
            '.' => chars.peek().is_none_or(|n| n.is_whitespace()),
            _ => false,
        };
        let next_ends = chars
            .peek()
            .is_some_and(|n| matches!(n, '。' | '！' | '？' | '!' | '?' | '…'));
        if ends && !next_ends {
            parts.push(std::mem::take(&mut cur));
        }
    }
    parts.push(cur);
    parts.retain(|p| !p.trim().is_empty());
    if parts.is_empty() {
        return Vec::new();
    }

    let duration_ms = (end_ms - start_ms).max(100) as f64;
    let weight = |p: &str| p.chars().filter(|c| !c.is_whitespace()).count().max(1) as f64;
    let total: f64 = parts.iter().map(|p| weight(p)).sum();

    let count = parts.len();
    let mut at = start_ms as f64;
    let mut out = Vec::with_capacity(count);
    for (idx, p) in parts.into_iter().enumerate() {
        let seg_start = at.round() as i64;
        let seg_end = if idx + 1 == count {
            end_ms.max(seg_start + 50)
        } else {
            at += duration_ms * weight(&p) / total;
            (at.round() as i64).max(seg_start + 50)
        };
        out.push(TimedSentence {
            text: p.trim().to_owned(),
            start_ms: seg_start,
            end_ms: seg_end,
        });
    }
    out
}

fn is_punct(c: char) -> bool {
    matches!(
        c,
        ',' | '.'
            | '!'
            | '?'
            | ';'
            | ':'
            | '，'
            | '。'
            | '！'
            | '？'
            | '、'
            | '；'
            | '：'
            | '…'
            | '—'
            | '～'
            | '·'
            | '「'
            | '」'
            | '『'
            | '』'
            | '（'
            | '）'
            | '《'
            | '》'
            | '【'
            | '】'
            | '〈'
            | '〉'
            | '\u{201C}'
            | '\u{201D}'
            | '\u{2018}'
            | '\u{2019}'
    )
}
