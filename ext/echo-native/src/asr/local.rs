//! Local ASR model resolution, engine factory, and energy-VAD fallback engine.

use std::path::{Path, PathBuf};

use anyhow::Result;
use uuid::Uuid;

use crate::asr::paraformer::{ParaformerAssets, ParaformerStreamingEngine};
use crate::asr::sensevoice::{SenseVoiceAssets, SenseVoiceStreamingEngine};
use crate::asr::vad::{VadEvent, VoiceActivityDetector};
use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::resampler::TARGET_SAMPLE_RATE;
use crate::types::LocalModelDto;

const SENSEVOICE_NAME: &str = "SenseVoice Small";
const PARAFORMER_NAME: &str = "Paraformer Streaming";
const VAD_FALLBACK_NAME: &str = "VAD 回退（仅检测语音）";

fn model_search_roots(data_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(env_dir) = std::env::var("ECHO_ASR_MODELS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            roots.push(PathBuf::from(trimmed));
        }
    }
    roots.push(data_dir.join("models"));
    roots.push(PathBuf::from("third_party/asr-models"));
    roots
}

fn find_prefixed_dir(root: &Path, explicit_name: &str, prefix: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let explicit = root.join(explicit_name);
    if explicit.is_dir() {
        dirs.push(explicit);
    }
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(prefix))
            {
                dirs.push(p);
            }
        }
    }
    dirs
}

fn find_silero_vad(sv_dir: &Path, root: &Path) -> Option<PathBuf> {
    [
        sv_dir.join("silero_vad.onnx"),
        root.join("silero_vad.onnx"),
        sv_dir
            .parent()
            .map(|p| p.join("silero_vad.onnx"))
            .unwrap_or_default(),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Resolves local SenseVoice + Silero VAD assets from `ECHO_ASR_MODELS_DIR`,
/// `<data_dir>/models/`, or `./third_party/asr-models/`.
pub fn resolve_sensevoice_assets(data_dir: &Path) -> Option<SenseVoiceAssets> {
    for root in model_search_roots(data_dir) {
        for sv_dir in find_prefixed_dir(&root, "sensevoice-small", "sherpa-onnx-sense-voice") {
            let model = [sv_dir.join("model.int8.onnx"), sv_dir.join("model.onnx")]
                .into_iter()
                .find(|p| p.is_file());
            let tokens = sv_dir.join("tokens.txt");
            let vad = find_silero_vad(&sv_dir, &root);
            if let (Some(model), true, Some(silero_vad)) = (model, tokens.is_file(), vad) {
                return Some(SenseVoiceAssets {
                    model,
                    tokens,
                    silero_vad,
                });
            }
        }
    }
    None
}

/// Resolves local Paraformer streaming encoder/decoder/tokens assets.
pub fn resolve_paraformer_assets(data_dir: &Path) -> Option<ParaformerAssets> {
    for root in model_search_roots(data_dir) {
        for pf_dir in find_prefixed_dir(
            &root,
            "paraformer-streaming",
            "sherpa-onnx-streaming-paraformer",
        ) {
            let tokens = pf_dir.join("tokens.txt");
            if !tokens.is_file() {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&pf_dir) else {
                continue;
            };
            let mut encoder = None;
            let mut decoder = None;
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !name.ends_with(".onnx") {
                    continue;
                }
                if name.starts_with("encoder") {
                    if encoder.is_none() || name.contains("int8") {
                        encoder = Some(path);
                    }
                } else if name.starts_with("decoder")
                    && (decoder.is_none() || name.contains("int8"))
                {
                    decoder = Some(path);
                }
            }
            if let (Some(encoder), Some(decoder)) = (encoder, decoder) {
                return Some(ParaformerAssets {
                    encoder,
                    decoder,
                    tokens,
                });
            }
        }
    }
    None
}

/// Inspects `<data_dir>/models/` (and `ECHO_ASR_MODELS_DIR`) and returns status cards
/// for supported local models.
pub fn list_local_models(data_dir: &Path, active_model: &str) -> Vec<LocalModelDto> {
    let models_dir = data_dir.join("models");
    let sv_assets = resolve_sensevoice_assets(data_dir);
    let pf_assets = resolve_paraformer_assets(data_dir);

    let sv_path = sv_assets
        .as_ref()
        .and_then(|a| a.model.parent())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            models_dir
                .join("sensevoice-small")
                .to_string_lossy()
                .into_owned()
        });
    let pf_path = pf_assets
        .as_ref()
        .and_then(|a| a.encoder.parent())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            models_dir
                .join("paraformer-streaming")
                .to_string_lossy()
                .into_owned()
        });

    vec![
        LocalModelDto {
            id: "sensevoice".to_owned(),
            name: SENSEVOICE_NAME.to_owned(),
            description: "离线模型实时纠错 · 内置标点 (Silero VAD + SenseVoice)".to_owned(),
            size_label: "228 MB".to_owned(),
            downloaded: sv_assets.is_some(),
            active: active_model == "sensevoice",
            path: sv_path,
        },
        LocalModelDto {
            id: "paraformer".to_owned(),
            name: PARAFORMER_NAME.to_owned(),
            description: "原生流式连续转写 · 低延迟无额外标点模型".to_owned(),
            size_label: "195 MB".to_owned(),
            downloaded: pf_assets.is_some(),
            active: active_model == "paraformer",
            path: pf_path,
        },
    ]
}

/// Creates the best available local ASR engine for `model_id`:
/// - `sensevoice`: Silero VAD + offline SenseVoice re-decode streaming with revision + built-in ITN punctuation
/// - `paraformer`: native sherpa-onnx `OnlineRecognizer` streaming without CT-Transformer punctuation
/// - Fallback: lightweight energy-VAD placeholder when local ONNX assets are absent
pub fn create_local_asr_engine(
    data_dir: &Path,
    model_id: &str,
    vad_silence_ms: u32,
    sink: AsrSink,
) -> (Box<dyn AsrEngine>, &'static str) {
    if model_id == "paraformer" {
        if let Some(assets) = resolve_paraformer_assets(data_dir) {
            match ParaformerStreamingEngine::new(assets, vad_silence_ms, sink.clone()) {
                Ok(engine) => {
                    log::info!("ASR: using Paraformer native streaming engine");
                    return (Box::new(engine), PARAFORMER_NAME);
                }
                Err(e) => {
                    log::warn!("ASR: Paraformer init failed, falling back to VAD: {e:#}");
                }
            }
        }
    } else if let Some(assets) = resolve_sensevoice_assets(data_dir) {
        match SenseVoiceStreamingEngine::new(assets, vad_silence_ms, sink.clone()) {
            Ok(engine) => {
                log::info!("ASR: using SenseVoice real-time streaming-with-correction engine");
                return (Box::new(engine), SENSEVOICE_NAME);
            }
            Err(e) => {
                log::warn!("ASR: SenseVoice init failed, falling back to VAD: {e:#}");
            }
        }
    }

    log::info!("ASR: local models unavailable for {model_id}, using energy VAD fallback");
    (
        Box::new(LocalVadAsrEngine::new(
            data_dir,
            model_id,
            vad_silence_ms,
            sink,
        )),
        VAD_FALLBACK_NAME,
    )
}

/// Lightweight energy-VAD fallback engine used when local sherpa-onnx model weights are absent.
pub struct LocalVadAsrEngine {
    vad: VoiceActivityDetector,
    model_id: String,
    sink: AsrSink,
    current_utterance_id: Option<String>,
    last_interim_ms: i64,
}

impl LocalVadAsrEngine {
    /// Creates a new lightweight VAD fallback engine.
    pub fn new(_data_dir: &Path, model_id: &str, vad_silence_ms: u32, sink: AsrSink) -> Self {
        Self {
            vad: VoiceActivityDetector::new(TARGET_SAMPLE_RATE, vad_silence_ms),
            model_id: model_id.to_owned(),
            sink,
            current_utterance_id: None,
            last_interim_ms: 0,
        }
    }

    fn emit_final(&mut self, start_ms: i64, end_ms: i64) {
        let id = self
            .current_utterance_id
            .take()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let duration_s = ((end_ms - start_ms).max(100) as f64) / 1000.0;
        let text = format!("[语音片段 {duration_s:.1}s · {}]", self.model_id);

        (self.sink)(AsrOutput::Final {
            utterance_id: id,
            text,
            start_ms,
            end_ms,
        });
    }
}

impl AsrEngine for LocalVadAsrEngine {
    fn start(&mut self, _sample_rate: u32) -> Result<()> {
        Ok(())
    }

    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        for ev in self.vad.push_pcm(pcm_16k_mono) {
            match ev {
                VadEvent::SpeechStart { start_ms } => {
                    let id = Uuid::new_v4().to_string();
                    self.current_utterance_id = Some(id.clone());
                    self.last_interim_ms = start_ms;
                    (self.sink)(AsrOutput::Interim {
                        utterance_id: id,
                        text: "正在聆听语音...".to_owned(),
                        start_ms,
                        end_ms: start_ms + 100,
                    });
                }
                VadEvent::SpeechContinue {
                    start_ms,
                    current_ms,
                } => {
                    if current_ms - self.last_interim_ms >= 280 {
                        self.last_interim_ms = current_ms;
                        if let Some(id) = &self.current_utterance_id {
                            let elapsed_s = ((current_ms - start_ms).max(100) as f64) / 1000.0;
                            (self.sink)(AsrOutput::Interim {
                                utterance_id: id.clone(),
                                text: format!("正在识别语音片段 ({elapsed_s:.1}s)..."),
                                start_ms,
                                end_ms: current_ms,
                            });
                        }
                    }
                }
                VadEvent::SpeechEnd { start_ms, end_ms } => {
                    self.emit_final(start_ms, end_ms);
                }
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(VadEvent::SpeechEnd { start_ms, end_ms }) = self.vad.finish() {
            self.emit_final(start_ms, end_ms);
        }
        Ok(())
    }
}
