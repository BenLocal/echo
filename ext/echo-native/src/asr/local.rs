//! Local offline VAD-driven ASR engine and local model inventory.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use uuid::Uuid;

use crate::asr::vad::{VadEvent, VoiceActivityDetector};
use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::resampler::TARGET_SAMPLE_RATE;
use crate::audio::writer::write_wav_i16;
use crate::types::LocalModelDto;

/// Inspects `<data_dir>/models/` and returns status cards for supported local offline models.
pub fn list_local_models(data_dir: &Path, active_model: &str) -> Vec<LocalModelDto> {
    let models_dir = data_dir.join("models");
    let sv_dir = models_dir.join("sensevoice-small");
    let pf_dir = models_dir.join("paraformer-streaming");

    let sv_ready = has_onnx_weights(&sv_dir);
    let pf_ready = has_onnx_weights(&pf_dir);

    vec![
        LocalModelDto {
            id: "sensevoice".to_owned(),
            name: "SenseVoice Small".to_owned(),
            description: "中英混合低延迟识别 / 228 MB".to_owned(),
            size_label: "228 MB".to_owned(),
            downloaded: sv_ready,
            active: active_model == "sensevoice",
            path: sv_dir.to_string_lossy().into_owned(),
        },
        LocalModelDto {
            id: "paraformer".to_owned(),
            name: "Paraformer Streaming".to_owned(),
            description: "中文流式连续转写 / 195 MB".to_owned(),
            size_label: "195 MB".to_owned(),
            downloaded: pf_ready,
            active: active_model == "paraformer",
            path: pf_dir.to_string_lossy().into_owned(),
        },
    ]
}

fn has_onnx_weights(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("onnx"))
}

/// Local VAD-segmented ASR engine.
///
/// When local sherpa-onnx weights + `sherpa-onnx-offline` binary are present in `<data_dir>/models/`,
/// dispatches each VAD-segmented utterance for offline transcription; otherwise performs real-time
/// VAD speech segmentation with interim/final state transitions so audio recording, HUD telemetry,
/// and timestamped segment indexing operate cleanly without external dependencies.
pub struct LocalVadAsrEngine {
    vad: VoiceActivityDetector,
    model_dir: PathBuf,
    model_id: String,
    sample_rate: u32,
    sink: AsrSink,
    current_utterance_id: Option<String>,
    utterance_pcm: Vec<f32>,
    utterance_start_ms: i64,
    last_interim_ms: i64,
}

impl LocalVadAsrEngine {
    /// Creates a new local VAD + optional sherpa-onnx ASR engine.
    pub fn new(data_dir: &Path, model_id: &str, vad_silence_ms: u32, sink: AsrSink) -> Self {
        let sub = if model_id == "paraformer" {
            "paraformer-streaming"
        } else {
            "sensevoice-small"
        };
        Self {
            vad: VoiceActivityDetector::new(TARGET_SAMPLE_RATE, vad_silence_ms),
            model_dir: data_dir.join("models").join(sub),
            model_id: model_id.to_owned(),
            sample_rate: TARGET_SAMPLE_RATE,
            sink,
            current_utterance_id: None,
            utterance_pcm: Vec::new(),
            utterance_start_ms: 0,
            last_interim_ms: 0,
        }
    }

    fn emit_final(&mut self, start_ms: i64, end_ms: i64) {
        let id = self
            .current_utterance_id
            .take()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let pcm = std::mem::take(&mut self.utterance_pcm);
        let duration_s = ((end_ms - start_ms).max(100) as f64) / 1000.0;
        let text = self
            .try_sherpa_cli(&pcm)
            .unwrap_or_else(|| format!("[语音片段 {duration_s:.1}s · {}]", self.model_id));

        (self.sink)(AsrOutput::Final {
            utterance_id: id,
            text,
            start_ms,
            end_ms,
        });
    }

    fn try_sherpa_cli(&self, samples: &[f32]) -> Option<String> {
        if !has_onnx_weights(&self.model_dir) || samples.is_empty() {
            return None;
        }
        let tokens = self.model_dir.join("tokens.txt");
        let model = std::fs::read_dir(&self.model_dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|s| s.to_str()) == Some("onnx"))?;
        if !tokens.exists() {
            return None;
        }

        let tmp_wav = std::env::temp_dir().join(format!("echo-asr-{}.wav", Uuid::new_v4()));
        let mut i16_buf = Vec::with_capacity(samples.len());
        crate::audio::resampler::f32_to_i16(samples, &mut i16_buf);
        write_wav_i16(&tmp_wav, &i16_buf, self.sample_rate).ok()?;

        let output = Command::new("sherpa-onnx-offline")
            .arg(format!("--tokens={}", tokens.display()))
            .arg(format!("--sense-voice-model={}", model.display()))
            .arg(&tmp_wav)
            .output()
            .ok();
        let _ = std::fs::remove_file(&tmp_wav);

        let out = output?;
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty() && !l.starts_with('/'))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }
}

impl AsrEngine for LocalVadAsrEngine {
    fn start(&mut self, sample_rate: u32) -> Result<()> {
        self.sample_rate = sample_rate.max(1);
        Ok(())
    }

    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        if self.current_utterance_id.is_some() {
            self.utterance_pcm.extend_from_slice(pcm_16k_mono);
        }

        for ev in self.vad.push_pcm(pcm_16k_mono) {
            match ev {
                VadEvent::SpeechStart { start_ms } => {
                    let id = Uuid::new_v4().to_string();
                    self.current_utterance_id = Some(id.clone());
                    self.utterance_start_ms = start_ms;
                    self.last_interim_ms = start_ms;
                    self.utterance_pcm.clear();
                    self.utterance_pcm.extend_from_slice(pcm_16k_mono);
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
