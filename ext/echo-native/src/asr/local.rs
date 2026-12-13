//! Local ASR model resolution, engine factory, and energy-VAD fallback engine.

use std::path::{Path, PathBuf};

use anyhow::Result;
use directories::ProjectDirs;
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

fn push_unique(roots: &mut Vec<PathBuf>, path: PathBuf) {
    if !roots.iter().any(|existing| existing == &path) {
        roots.push(path);
    }
}

fn model_search_roots_with(
    data_dir: &Path,
    env_models_dir: Option<&str>,
    env_data_dir: Option<&str>,
    host_data_dir: Option<&Path>,
    legacy_data_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(trimmed) = env_models_dir.map(str::trim).filter(|s| !s.is_empty()) {
        push_unique(&mut roots, PathBuf::from(trimmed));
    }
    push_unique(&mut roots, data_dir.join("models"));
    let isolated =
        env_data_dir.is_some_and(|s| !s.trim().is_empty()) || host_data_dir != Some(data_dir);
    if !isolated {
        if let Some(parent) = data_dir.parent() {
            push_unique(&mut roots, parent.join("dev.echo.app").join("models"));
        }
        if let Some(legacy) = legacy_data_dir {
            push_unique(&mut roots, legacy.join("models"));
        }
    }
    push_unique(&mut roots, PathBuf::from("third_party/asr-models"));
    roots
}

fn model_search_roots(data_dir: &Path) -> Vec<PathBuf> {
    let env_models = std::env::var("ECHO_ASR_MODELS_DIR").ok();
    let env_data = std::env::var("ECHO_DATA_DIR").ok();
    let legacy_data = ProjectDirs::from("dev", "echo", "Echo").map(|p| p.data_dir().to_path_buf());
    model_search_roots_with(
        data_dir,
        env_models.as_deref(),
        env_data.as_deref(),
        crate::config::default_data_dir(),
        legacy_data.as_deref(),
    )
}

const SV_DIR: &str = "sensevoice-small";
const PF_DIR: &str = "paraformer-streaming";

/// An explicit installation wins over an unpacked release in the same root.
/// Keep incomplete installations out of the UI and try the next directory.
fn model_dirs_in(roots: Vec<PathBuf>, folder: &str, prefix: &str) -> impl Iterator<Item = PathBuf> {
    let prefix = prefix.to_owned();
    let folder = folder.to_owned();
    roots
        .into_iter()
        .flat_map(move |root| {
            let prefix_ref = prefix.clone();
            let releases = std::fs::read_dir(&root)
                .into_iter()
                .flatten()
                .flatten()
                .filter(move |e| e.file_name().to_string_lossy().starts_with(&prefix_ref))
                .map(|e| e.path());
            std::iter::once(root.join(&folder)).chain(releases)
        })
        .filter(|dir| dir.join("tokens.txt").is_file())
}

fn resolve_sensevoice_in(roots: Vec<PathBuf>) -> Option<SenseVoiceAssets> {
    model_dirs_in(roots, SV_DIR, "sherpa-onnx-sense-voice").find_map(|dir| {
        let first = |paths: [PathBuf; 2]| paths.into_iter().find(|p| p.is_file());
        Some(SenseVoiceAssets {
            model: first([dir.join("model.int8.onnx"), dir.join("model.onnx")])?,
            tokens: dir.join("tokens.txt"),
            silero_vad: first([
                dir.join("silero_vad.onnx"),
                dir.parent()?.join("silero_vad.onnx"),
            ])?,
        })
    })
}

pub fn resolve_sensevoice_assets(data: &Path) -> Option<SenseVoiceAssets> {
    resolve_sensevoice_in(model_search_roots(data))
}

pub fn resolve_paraformer_assets(data: &Path) -> Option<ParaformerAssets> {
    model_dirs_in(
        model_search_roots(data),
        PF_DIR,
        "sherpa-onnx-streaming-paraformer",
    )
    .find_map(|dir| {
        let mut models: Vec<_> = std::fs::read_dir(&dir)
            .ok()?
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| n.to_string_lossy().ends_with(".onnx") && dir.join(n).is_file())
            .collect();
        models.sort_by_key(|name| !name.to_string_lossy().contains("int8"));
        let pick = |prefix: &str| {
            models
                .iter()
                .find(|n| n.to_string_lossy().starts_with(prefix))
                .map(|n| dir.join(n))
        };
        Some(ParaformerAssets {
            encoder: pick("encoder")?,
            decoder: pick("decoder")?,
            tokens: dir.join("tokens.txt"),
        })
    })
}

pub fn list_local_models(data: &Path, active: &str) -> Vec<LocalModelDto> {
    let card = |id: &str,
                name: &str,
                description: &str,
                size: &str,
                folder: &str,
                model: Option<PathBuf>| {
        let path = model
            .as_ref()
            .and_then(|m| m.parent())
            .map(Path::to_owned)
            .unwrap_or_else(|| data.join("models").join(folder));
        LocalModelDto {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            size_label: size.into(),
            downloaded: model.is_some(),
            active: active == id,
            path: path.to_string_lossy().into_owned(),
        }
    };
    vec![
        card(
            "sensevoice",
            SENSEVOICE_NAME,
            "离线模型实时纠错 · 内置标点 (Silero VAD + SenseVoice)",
            "228 MB",
            SV_DIR,
            resolve_sensevoice_assets(data).map(|a| a.model),
        ),
        card(
            "paraformer",
            PARAFORMER_NAME,
            "原生流式连续转写 · 低延迟无额外标点模型",
            "195 MB",
            PF_DIR,
            resolve_paraformer_assets(data).map(|a| a.encoder),
        ),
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
    let candidate = if model_id == "paraformer" {
        resolve_paraformer_assets(data_dir).map(|assets| {
            let model = ParaformerStreamingEngine::new(assets, vad_silence_ms, sink.clone());
            (
                PARAFORMER_NAME,
                model.map(|m| Box::new(m) as Box<dyn AsrEngine>),
            )
        })
    } else {
        resolve_sensevoice_assets(data_dir).map(|assets| {
            let model = SenseVoiceStreamingEngine::new(assets, vad_silence_ms, sink.clone());
            (
                SENSEVOICE_NAME,
                model.map(|m| Box::new(m) as Box<dyn AsrEngine>),
            )
        })
    };
    if let Some((name, model)) = candidate {
        match model {
            Ok(engine) => {
                log::info!("ASR: using {name}");
                return (engine, name);
            }
            Err(e) => log::warn!("ASR: {name} init failed: {e:#}"),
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
    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        for ev in self.vad.push_pcm(pcm_16k_mono) {
            let (start_ms, end_ms, text) = match ev {
                VadEvent::SpeechStart { start_ms } => {
                    self.current_utterance_id = Some(Uuid::new_v4().to_string());
                    self.last_interim_ms = start_ms;
                    (
                        start_ms,
                        start_ms.saturating_add(100),
                        "正在聆听语音...".to_owned(),
                    )
                }
                VadEvent::SpeechContinue {
                    start_ms,
                    current_ms,
                } => {
                    if current_ms - self.last_interim_ms < 280 {
                        continue;
                    }
                    self.last_interim_ms = current_ms;
                    let elapsed_s = (current_ms - start_ms) as f64 / 1000.0;
                    (
                        start_ms,
                        current_ms,
                        format!("正在识别语音片段 ({elapsed_s:.1}s)..."),
                    )
                }
                VadEvent::SpeechEnd { start_ms, end_ms } => {
                    self.emit_final(start_ms, end_ms);
                    continue;
                }
            };
            if let Some(utterance_id) = &self.current_utterance_id {
                (self.sink)(AsrOutput::Interim {
                    utterance_id: utterance_id.clone(),
                    text,
                    start_ms,
                    end_ms,
                });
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn write_fake_sensevoice(models_root: &Path) {
        let sv = models_root.join("sensevoice-small");
        fs::create_dir_all(&sv).unwrap();
        fs::write(sv.join("model.int8.onnx"), b"model").unwrap();
        fs::write(sv.join("tokens.txt"), b"tokens").unwrap();
        fs::write(models_root.join("silero_vad.onnx"), b"vad").unwrap();
    }

    #[test]
    fn host_data_dir_falls_back_to_release_and_legacy_model_dirs() {
        let tmp = TempDir::new().unwrap();
        let app_data = tmp.path().join("dev.echo.app");
        let dev_data = tmp.path().join("dev.echo.app.dev");
        let legacy_data = tmp.path().join("dev.echo.Echo");

        let roots_app =
            model_search_roots_with(&app_data, None, None, Some(&app_data), Some(&legacy_data));
        assert_eq!(
            roots_app,
            vec![
                app_data.join("models"),
                legacy_data.join("models"),
                PathBuf::from("third_party/asr-models"),
            ]
        );

        let roots_dev =
            model_search_roots_with(&dev_data, None, None, Some(&dev_data), Some(&legacy_data));
        assert_eq!(
            roots_dev,
            vec![
                dev_data.join("models"),
                app_data.join("models"),
                legacy_data.join("models"),
                PathBuf::from("third_party/asr-models"),
            ]
        );

        write_fake_sensevoice(&legacy_data.join("models"));
        let resolved_legacy = resolve_sensevoice_in(roots_dev.clone()).unwrap();
        assert!(
            resolved_legacy
                .model
                .starts_with(legacy_data.join("models"))
        );

        write_fake_sensevoice(&app_data.join("models"));
        let resolved_app = resolve_sensevoice_in(roots_dev).unwrap();
        assert!(resolved_app.model.starts_with(app_data.join("models")));
    }

    #[test]
    fn isolated_or_env_overridden_runs_do_not_pick_up_host_fallbacks() {
        let tmp = TempDir::new().unwrap();
        let custom = tmp.path().join("isolated");
        let host = tmp.path().join("dev.echo.app");
        let legacy = tmp.path().join("dev.echo.Echo");
        write_fake_sensevoice(&host.join("models"));
        write_fake_sensevoice(&legacy.join("models"));

        let roots_temp = model_search_roots_with(&custom, None, None, Some(&host), Some(&legacy));
        assert_eq!(
            roots_temp,
            vec![
                custom.join("models"),
                PathBuf::from("third_party/asr-models")
            ]
        );

        let roots_env =
            model_search_roots_with(&host, None, Some("/tmp/custom"), Some(&host), Some(&legacy));
        assert_eq!(
            roots_env,
            vec![host.join("models"), PathBuf::from("third_party/asr-models")]
        );

        let override_dir = tmp.path().join("override-models");
        write_fake_sensevoice(&override_dir);
        let roots_override = model_search_roots_with(
            &host,
            Some(override_dir.to_str().unwrap()),
            None,
            Some(&host),
            Some(&legacy),
        );
        let resolved = resolve_sensevoice_in(roots_override).unwrap();
        assert!(resolved.model.starts_with(&override_dir));
    }
}
