//! Streaming microphone noise suppression and alignment of the system audio.

use std::collections::VecDeque;
use std::io::Write;

use anyhow::{Context, Result, ensure};
use sherpa_onnx::{
    OfflineSpeechDenoiserGtcrnModelConfig, OfflineSpeechDenoiserModelConfig, OnlineSpeechDenoiser,
    OnlineSpeechDenoiserConfig,
};

use super::resampler::TARGET_SAMPLE_RATE;

const MODEL: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/gtcrn/gtcrn_simple.onnx"
));

pub(crate) struct MicDenoiser {
    model: OnlineSpeechDenoiser,
    system_samples: VecDeque<i16>,
}

impl MicDenoiser {
    pub(crate) fn new() -> Result<Self> {
        // The sherpa-onnx Rust API loads the ONNX model from a filesystem path.
        let mut file = tempfile::Builder::new()
            .prefix("echo-gtcrn-")
            .suffix(".onnx")
            .tempfile()?;
        file.write_all(MODEL)?;
        let path = file.into_temp_path();
        let model_path = path.to_str().context("GTCRN 模型路径无法转换为 UTF-8")?;
        let model = OnlineSpeechDenoiser::create(&OnlineSpeechDenoiserConfig {
            model: OfflineSpeechDenoiserModelConfig {
                gtcrn: OfflineSpeechDenoiserGtcrnModelConfig {
                    model: Some(model_path.to_owned()),
                },
                num_threads: 1,
                ..Default::default()
            },
        })
        .context("无法加载 GTCRN 降噪模型")?;
        ensure!(
            model.sample_rate() == TARGET_SAMPLE_RATE as i32,
            "GTCRN 采样率不匹配"
        );
        Ok(Self {
            model,
            system_samples: VecDeque::new(),
        })
    }

    pub(super) fn process(&mut self, mic: &[f32], system: Vec<i16>) -> Vec<f32> {
        let padding = mic.len().saturating_sub(system.len());
        self.system_samples
            .extend(system.into_iter().take(mic.len()));
        self.system_samples.extend(std::iter::repeat_n(0, padding));
        let samples = self.model.run(mic, TARGET_SAMPLE_RATE as i32).samples;
        self.mix_pending_system(samples)
    }

    pub(super) fn flush(&mut self) -> Vec<f32> {
        let tail = self.model.flush().samples;
        self.mix_pending_system(tail)
    }

    fn mix_pending_system(&mut self, mut mic: Vec<f32>) -> Vec<f32> {
        let frames = mic.len().min(self.system_samples.len());
        mix_system_audio(&mut mic, self.system_samples.drain(..frames));
        mic
    }
}

pub(super) fn mix_system_audio(mic: &mut [f32], system: impl IntoIterator<Item = i16>) {
    for (mic, system) in mic.iter_mut().zip(system) {
        *mic = (*mic + f32::from(system) / 32768.0).clamp(-1.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gtcrn_preserves_the_system_track_alignment_through_flush() {
        let mut denoiser = MicDenoiser::new().unwrap();
        let mut expected = Vec::new();
        let mut output = Vec::new();
        for (index, size) in [160, 320, 609, 240, 1, 512].into_iter().enumerate() {
            let system = vec![((index + 1) * 1000) as i16; size / 2];
            expected.extend(system.iter().map(|&v| f32::from(v) / 32768.0));
            expected.extend(std::iter::repeat_n(0.0, size - system.len()));
            output.extend(denoiser.process(&vec![0.0; size], system));
        }
        assert!(output.len() < expected.len());
        output.extend(denoiser.flush());
        assert_eq!(output, expected);
    }
}
