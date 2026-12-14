//! Streaming microphone noise suppression and alignment of the system audio.

use std::collections::{VecDeque, vec_deque::Drain};
use std::io::Write;
use std::sync::Arc;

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

// One controller prepares handles for a single FIFO audio worker. Only that
// worker runs the shared model, flushing and resetting it before each change.
// Drop the cache with the recording so no model or audio crosses sessions.
#[derive(Default)]
pub(crate) struct DenoiseSession(Option<Arc<OnlineSpeechDenoiser>>);

impl DenoiseSession {
    pub(crate) fn prepare(&mut self, enabled: bool) -> Result<Option<MicDenoiser>> {
        if !enabled {
            return Ok(None);
        }
        let filter = match &self.0 {
            Some(model) => MicDenoiser {
                model: model.clone(),
                system_samples: VecDeque::new(),
            },
            None => {
                let filter = MicDenoiser::new().context("无法启动麦克风降噪")?;
                self.0 = Some(filter.model.clone());
                filter
            }
        };
        Ok(Some(filter))
    }
}

pub(crate) struct MicDenoiser {
    model: Arc<OnlineSpeechDenoiser>,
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
            model: Arc::new(model),
            system_samples: VecDeque::new(),
        })
    }

    pub(super) fn process(
        &mut self,
        mic: &[f32],
        system: impl AsRef<[i16]>,
    ) -> (Vec<f32>, Drain<'_, i16>) {
        let system = system.as_ref();
        let padding = mic.len().saturating_sub(system.len());
        self.system_samples
            .extend(system.iter().copied().take(mic.len()));
        self.system_samples.extend(std::iter::repeat_n(0, padding));
        let samples = self.model.run(mic, TARGET_SAMPLE_RATE as i32).samples;
        self.aligned(samples)
    }

    pub(super) fn flush(&mut self) -> (Vec<f32>, Drain<'_, i16>) {
        let tail = self.model.flush().samples;
        self.model.reset();
        self.aligned(tail)
    }

    // Dropping the drain also discards unread samples, keeping the next
    // frame aligned even when a caller only consumes the microphone.
    fn aligned(&mut self, mic: Vec<f32>) -> (Vec<f32>, Drain<'_, i16>) {
        let frames = mic.len().min(self.system_samples.len());
        (mic, self.system_samples.drain(..frames))
    }
}

pub(super) fn denoise_and_mix(
    filter: Option<&mut MicDenoiser>,
    mixer: &mut super::mixer::Mixer,
    mic: &[f32],
    render: &[i16],
) -> Vec<f32> {
    if mic.is_empty() {
        return Vec::new();
    }
    if let Some(filter) = filter {
        let (mic, render) = filter.process(mic, render);
        mixer.process(&mic, render)
    } else {
        mixer.process(mic, render.iter().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resetting_gtcrn_is_equivalent_to_a_fresh_stream() {
        fn run(d: &mut MicDenoiser, seed: usize, size: usize) -> Vec<f32> {
            let samples: Vec<f32> = (seed..seed + size)
                .map(|n| (n as f32 * 0.031).sin() * 0.12)
                .collect();
            let mut output: Vec<_> = samples
                .chunks(217)
                .flat_map(|chunk| d.process(chunk, vec![(seed % 8192) as i16; chunk.len()]).0)
                .collect();
            output.extend(d.flush().0);
            assert_eq!(output.len(), samples.len());
            assert!(d.system_samples.is_empty());
            output
        }
        let mut filters = DenoiseSession::default();
        for (i, size) in [0, 1, 159, 160, 161, 319, 320, 499, 1352, 8900, 77]
            .into_iter()
            .enumerate()
        {
            let seed = i * 1283;
            let mut cached = filters.prepare(true).unwrap().unwrap();
            let recycled = run(&mut cached, seed, size);
            let mut new = MicDenoiser::new().unwrap();
            let expected = run(&mut new, seed, size);
            assert_eq!(recycled, expected, "samples={size}");
            assert!(filters.prepare(false).unwrap().is_none());
            assert!(Arc::ptr_eq(filters.0.as_ref().unwrap(), &cached.model));
        }
    }

    #[test]
    fn unread_playback_is_not_replayed_in_the_next_frame() {
        let mut denoiser = MicDenoiser::new().unwrap();
        let (mic, mut playback) = denoiser.process(&[0.0; 1600], vec![7; 1600]);
        assert_eq!(playback.next(), Some(7));
        assert!(playback.len() > 0);
        drop(playback);

        let mut remaining: Vec<_> = denoiser.process(&[0.0; 1600], vec![9; 1600]).1.collect();
        remaining.extend(denoiser.flush().1);
        let delayed = 1600 - mic.len();
        assert_eq!(&remaining[..delayed], vec![7; delayed]);
        assert_eq!(&remaining[delayed..], &[9; 1600]);
    }

    #[test]
    fn gtcrn_preserves_the_system_track_alignment_through_flush() {
        let mut denoiser = MicDenoiser::new().unwrap();
        let mut expected = Vec::new();
        let mut output = Vec::new();
        for (index, size) in [160, 320, 609, 240, 1, 512].into_iter().enumerate() {
            let system = vec![((index + 1) * 1000) as i16; size / 2];
            expected.extend_from_slice(&system);
            expected.extend(std::iter::repeat_n(0, size - system.len()));
            output.extend(denoiser.process(&vec![0.0; size], system).1);
        }
        assert!(output.len() < expected.len());
        output.extend(denoiser.flush().1);
        assert_eq!(output, expected);
    }
}
