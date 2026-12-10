//! Native streaming Paraformer ASR engine via sherpa-onnx `OnlineRecognizer`.
//!
//! Paraformer Streaming natively decodes audio incrementally without offline
//! sliding-window re-decoding or an external CT-Transformer punctuation model.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use sherpa_onnx::{OnlineRecognizer, OnlineRecognizerConfig, OnlineStream};
use uuid::Uuid;

use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::resampler::TARGET_SAMPLE_RATE;

/// Resolved local files required for streaming Paraformer inference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParaformerAssets {
    pub encoder: PathBuf,
    pub decoder: PathBuf,
    pub tokens: PathBuf,
}

fn online_cache() -> &'static Mutex<HashMap<ParaformerAssets, Arc<OnlineRecognizer>>> {
    static CACHE: OnceLock<Mutex<HashMap<ParaformerAssets, Arc<OnlineRecognizer>>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_cached_online_recognizer(
    assets: &ParaformerAssets,
    vad_silence_ms: u32,
) -> Result<Arc<OnlineRecognizer>> {
    {
        let cache = online_cache().lock().unwrap();
        if let Some(existing) = cache.get(assets) {
            return Ok(existing.clone());
        }
    }

    let mut cfg = OnlineRecognizerConfig::default();
    cfg.model_config.paraformer.encoder = Some(assets.encoder.to_string_lossy().into_owned());
    cfg.model_config.paraformer.decoder = Some(assets.decoder.to_string_lossy().into_owned());
    cfg.model_config.tokens = Some(assets.tokens.to_string_lossy().into_owned());
    cfg.model_config.num_threads = 2;
    cfg.model_config.provider = Some("cpu".to_owned());
    cfg.model_config.debug = false;
    cfg.decoding_method = Some("greedy_search".to_owned());
    cfg.enable_endpoint = true;
    cfg.rule1_min_trailing_silence = 2.4;
    cfg.rule2_min_trailing_silence = (vad_silence_ms as f32 / 1000.0).clamp(0.4, 2.0);
    cfg.rule3_min_utterance_length = 20.0;

    let created = Arc::new(OnlineRecognizer::create(&cfg).with_context(|| {
        format!(
            "failed to create Paraformer OnlineRecognizer from {}",
            assets.encoder.display()
        )
    })?);

    let mut cache = online_cache().lock().unwrap();
    let entry = cache.entry(assets.clone()).or_insert_with(|| created);
    Ok(entry.clone())
}

/// Native online streaming Paraformer ASR engine.
pub struct ParaformerStreamingEngine {
    recognizer: Arc<OnlineRecognizer>,
    stream: OnlineStream,
    sink: AsrSink,
    current_utterance_id: String,
    utterance_start_ms: Option<i64>,
    last_text: String,
    total_samples: u64,
}

impl ParaformerStreamingEngine {
    /// Creates a new native streaming Paraformer engine.
    pub fn new(assets: ParaformerAssets, vad_silence_ms: u32, sink: AsrSink) -> Result<Self> {
        let recognizer = load_cached_online_recognizer(&assets, vad_silence_ms)?;
        let stream = recognizer.create_stream();
        Ok(Self {
            recognizer,
            stream,
            sink,
            current_utterance_id: Uuid::new_v4().to_string(),
            utterance_start_ms: None,
            last_text: String::new(),
            total_samples: 0,
        })
    }

    fn current_ms(&self) -> i64 {
        ((self.total_samples * 1000) / (TARGET_SAMPLE_RATE as u64)) as i64
    }

    fn decode_available(&mut self) {
        while self.recognizer.is_ready(&self.stream) {
            self.recognizer.decode(&self.stream);
        }

        if let Some(res) = self.recognizer.get_result(&self.stream) {
            let trimmed = res.text.trim();
            if !trimmed.is_empty() && trimmed != self.last_text {
                let now_ms = self.current_ms();
                let start_ms = *self.utterance_start_ms.get_or_insert(now_ms);
                self.last_text = trimmed.to_owned();
                (self.sink)(AsrOutput::Interim {
                    utterance_id: self.current_utterance_id.clone(),
                    text: self.last_text.clone(),
                    start_ms,
                    end_ms: now_ms.max(start_ms + 50),
                });
            }
        }

        if self.recognizer.is_endpoint(&self.stream) {
            let text = std::mem::take(&mut self.last_text);
            let start_ms = self
                .utterance_start_ms
                .take()
                .unwrap_or_else(|| self.current_ms());
            let end_ms = self.current_ms().max(start_ms + 50);
            let uid = std::mem::replace(&mut self.current_utterance_id, Uuid::new_v4().to_string());
            if !text.is_empty() {
                (self.sink)(AsrOutput::Final {
                    utterance_id: uid,
                    text,
                    start_ms,
                    end_ms,
                });
            }
            self.recognizer.reset(&self.stream);
        }
    }
}

impl AsrEngine for ParaformerStreamingEngine {
    fn start(&mut self, _sample_rate: u32) -> Result<()> {
        Ok(())
    }

    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        if pcm_16k_mono.is_empty() {
            return Ok(());
        }
        self.stream
            .accept_waveform(TARGET_SAMPLE_RATE as i32, pcm_16k_mono);
        self.total_samples += pcm_16k_mono.len() as u64;
        self.decode_available();
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        // Feed brief trailing silence so streaming endpoint / final frame can flush cleanly.
        let tail_silence = vec![0.0_f32; (TARGET_SAMPLE_RATE as usize) / 2];
        self.stream
            .accept_waveform(TARGET_SAMPLE_RATE as i32, &tail_silence);
        self.total_samples += tail_silence.len() as u64;
        self.stream.input_finished();
        self.decode_available();

        let text = std::mem::take(&mut self.last_text);
        if !text.is_empty() {
            let start_ms = self
                .utterance_start_ms
                .take()
                .unwrap_or_else(|| self.current_ms());
            let end_ms = self.current_ms().max(start_ms + 50);
            let uid = std::mem::replace(&mut self.current_utterance_id, Uuid::new_v4().to_string());
            (self.sink)(AsrOutput::Final {
                utterance_id: uid,
                text,
                start_ms,
                end_ms,
            });
        }
        Ok(())
    }
}
