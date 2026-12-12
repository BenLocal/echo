use std::collections::VecDeque;

use sonora::config::EchoCanceller as EchoConfig;
use sonora::{AudioProcessing, Config, StreamConfig};

use super::resampler::TARGET_SAMPLE_RATE;

const FRAME: usize = TARGET_SAMPLE_RATE as usize / 100;
// Let the render callback lead capture analysis even when playback and mic
// callbacks arrive in the opposite order. Keep the original pair for mixing.
const LOOKAHEAD_FRAMES: usize = 3;

struct Frame {
    mic: [f32; FRAME],
    render: [i16; FRAME],
    len: usize,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            mic: [0.0; FRAME],
            render: [0; FRAME],
            len: 0,
        }
    }
}

pub(super) struct EchoCanceller {
    processor: AudioProcessing,
    input: Frame,
    pending: VecDeque<Frame>,
}

impl EchoCanceller {
    pub(super) fn new() -> Self {
        let mono = StreamConfig::new(TARGET_SAMPLE_RATE, 1);
        let mut processor = AudioProcessing::builder()
            .capture_config(mono)
            .render_config(mono)
            .config(Config {
                echo_canceller: Some(EchoConfig::default()),
                ..Config::default()
            })
            .build();
        let _ = processor.set_stream_delay_ms((LOOKAHEAD_FRAMES * 10) as i32);
        Self {
            processor,
            input: Frame::default(),
            pending: VecDeque::with_capacity(LOOKAHEAD_FRAMES + 1),
        }
    }

    pub(super) fn process(&mut self, mic: &[f32], render: &[i16]) -> (Vec<f32>, Vec<i16>) {
        let mut out = (Vec::with_capacity(mic.len()), Vec::with_capacity(mic.len()));
        for (i, &sample) in mic.iter().enumerate() {
            let next = self.input.len;
            self.input.mic[next] = sample;
            self.input.render[next] = render.get(i).copied().unwrap_or(0);
            self.input.len += 1;
            if self.input.len == FRAME {
                self.enqueue(&mut out);
            }
        }
        out
    }

    pub(super) fn flush(&mut self) -> (Vec<f32>, Vec<i16>) {
        let mut out = (Vec::new(), Vec::new());
        if self.input.len != 0 {
            self.enqueue(&mut out);
        }
        while !self.pending.is_empty() {
            self.analyze_render(&[0; FRAME]);
            self.emit(&mut out);
        }
        out
    }

    fn enqueue(&mut self, out: &mut (Vec<f32>, Vec<i16>)) {
        let frame = std::mem::take(&mut self.input);
        self.analyze_render(&frame.render);
        self.pending.push_back(frame);
        if self.pending.len() > LOOKAHEAD_FRAMES {
            self.emit(out);
        }
    }

    fn analyze_render(&mut self, render: &[i16; FRAME]) {
        let mut unused = [0; FRAME];
        if let Err(err) = self.processor.process_render_i16(render, &mut unused) {
            log::warn!("AEC3 render: {err}");
        }
    }

    fn emit(&mut self, out: &mut (Vec<f32>, Vec<i16>)) {
        if let Some(frame) = self.pending.pop_front() {
            let mut filtered = [0.0; FRAME];
            let samples = match self
                .processor
                .process_capture_f32(&[&frame.mic], &mut [&mut filtered])
            {
                Ok(()) => &filtered,
                Err(err) => {
                    log::warn!("AEC3 capture: {err}");
                    &frame.mic
                }
            };
            out.0.extend_from_slice(&samples[..frame.len]);
            out.1.extend_from_slice(&frame.render[..frame.len]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn aec_preserves_render_order_even_at_partial_frame_boundaries(
            blocks in prop::collection::vec((1usize..640,0usize..600, any::<i16>()),1..16)
        ) {
            let mut aec = EchoCanceller::new();
            let mut expected = Vec::new();
            let mut output = Vec::new();
            for (n, r, x) in blocks {
                let (mic, sys) = aec.process(&vec![0.0; n], &vec![x; r]);
                expected.extend((0..n).map(|i| if i < r { x } else { 0 }));
                prop_assert_eq!(mic.len(), sys.len());
                output.extend(sys);
                prop_assert!(expected.len() - output.len() < FRAME * (LOOKAHEAD_FRAMES + 1));
            }
            let (mic, sys) = aec.flush();
            prop_assert_eq!(mic.len(), sys.len());
            output.extend(sys);
            prop_assert_eq!(output, expected);
            prop_assert_eq!(aec.flush(), (Vec::new(), Vec::new()));
        }
    }

    #[test]
    fn reduces_a_delayed_playback_copy_and_keeps_the_mix_track_aligned() {
        let sample_count = TARGET_SAMPLE_RATE as usize * 6 + 73;
        let mut random = 1u32;
        let mut low = 0.0;
        let playback: Vec<i16> = (0..sample_count)
            .map(|i| {
                random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                low = 0.55 * low + ((random >> 16) as f32 / 32768.0 - 1.0) * 0.45;
                let envelope = 0.65 + 0.34 * (i as f32 * 0.0013).sin();
                (low * envelope * 14000.0) as i16
            })
            .collect();
        let mic: Vec<f32> = (0..sample_count)
            .map(|i| {
                let direct = i.checked_sub(376).map_or(0, |i| playback[i]);
                let reflection = i.checked_sub(691).map_or(0, |i| playback[i]);
                (f32::from(direct) * 0.55 + f32::from(reflection) * 0.15) / 32768.0
            })
            .collect();
        let mut aec = EchoCanceller::new();
        let mut filtered = Vec::new();
        let mut preserved_playback = Vec::new();
        for (mic, render) in mic.chunks(317).zip(playback.chunks(317)) {
            let (out, system) = aec.process(mic, render);
            filtered.extend(out);
            preserved_playback.extend(system);
        }
        let (tail, system) = aec.flush();
        filtered.extend(tail);
        preserved_playback.extend(system);
        assert_eq!(filtered.len(), mic.len());
        assert_eq!(preserved_playback, playback);
        let region = (TARGET_SAMPLE_RATE as usize * 4)..(TARGET_SAMPLE_RATE as usize * 5);
        let input = super::super::resampler::rms_level(&mic[region.clone()]);
        let output = super::super::resampler::rms_level(&filtered[region]);
        let reduction_db = 20.0 * (input / output).log10();
        assert!(reduction_db > 8.0, "echo reduction: {reduction_db:.1} dB");
    }
}
