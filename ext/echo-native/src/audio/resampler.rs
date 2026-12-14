//! Stateful audio downmixer and linear resampler targeting 16kHz mono PCM.

/// Target sample rate for Echo's single-file archive and ASR pipeline.
pub use super::frames::TARGET_SAMPLE_RATE;

/// Converts interleaved multi-channel audio at an arbitrary hardware sample rate
/// into 16kHz mono `f32` samples.
pub struct MonoResampler {
    in_rate: u32,
    channels: usize,
    // Distance from the previous input frame to the next output instant,
    // in units of 1/TARGET_SAMPLE_RATE input frames. No accumulated FP drift.
    phase: u64,
    previous: f32,
}

impl MonoResampler {
    /// Creates a new resampler for `in_rate` Hz and `channels` interleaved channels.
    pub fn new(in_rate: u32, channels: usize) -> Self {
        Self {
            in_rate: in_rate.max(1),
            channels: channels.max(1),
            phase: TARGET_SAMPLE_RATE as u64,
            previous: 0.0,
        }
    }

    /// CPAL supplies whole interleaved frames. Only interpolate once both
    /// endpoints are available, including across successive callbacks.
    pub fn push_interleaved(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.push_device_samples(input, out);
    }

    /// Convert only the channels and frames needed by the output.
    pub(crate) fn push_device_samples<T: cpal::Sample>(&mut self, input: &[T], out: &mut Vec<f32>)
    where
        f32: cpal::FromSample<T>,
    {
        const UNIT: u64 = TARGET_SAMPLE_RATE as u64;
        let channels = self.channels;
        let rate = self.in_rate as u64;
        if rate == UNIT && channels == 1 {
            out.extend(input.iter().map(|s| s.to_sample::<f32>()));
            return;
        }
        let frames = input.chunks_exact(channels);
        let mean = |f: &[T]| f.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
        if rate.is_multiple_of(UNIT) {
            // Integer decimation: skipped frames need no downmix or interpolation.
            let step = (rate / UNIT) as usize;
            let skip = (self.phase / UNIT) as usize - 1;
            self.phase = (1 + (skip + step - frames.len() % step) % step) as u64 * UNIT;
            if step == 3 && channels == 2 && skip == 0 && input.len().is_multiple_of(6) {
                out.extend(
                    input
                        .as_chunks::<6>()
                        .0
                        .iter()
                        .map(|f| (f[0].to_sample::<f32>() + f[1].to_sample::<f32>()) * 0.5),
                );
            } else {
                out.extend(frames.skip(skip).step_by(step).map(mean));
            }
            return;
        }
        for current in frames.map(mean) {
            while self.phase <= UNIT {
                let sample = if self.phase == UNIT {
                    current
                } else {
                    let t = self.phase as f32 / UNIT as f32;
                    self.previous + (current - self.previous) * t
                };
                out.push(sample);
                self.phase += rate;
            }
            self.phase -= UNIT;
            self.previous = current;
        }
    }
}

/// Converts normalized `f32` samples `[-1.0, 1.0]` into clamped `i16` PCM samples.
pub fn f32_to_i16(samples: &[f32], out: &mut Vec<i16>) {
    out.extend(samples.iter().map(|&v| {
        let x = v.clamp(-1.0, 1.0) * 32767.0;
        // Round ties away from zero without a scalar roundf call. Explicitly
        // handle the float just below 0.5: adding 0.5 can round it up to 1.
        if x.abs() < 0.5 {
            0
        } else {
            (x + 0.5_f32.copysign(x)) as i16
        }
    }));
}

/// Computes root-mean-square energy `[0.0, 1.0]` of an `f32` audio buffer.
pub fn rms_level(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / (samples.len() as f64)).sqrt().clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn pcm_matches_round_at_every_quantization_boundary() {
        let mut input = vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.0, 0.0];
        for n in -32768..32768 {
            let v = (n as f32 + 0.5) / 32767.0;
            input.extend([v.next_down(), v, v.next_up()]);
        }
        let mut out = vec![17];
        f32_to_i16(&input, &mut out);
        assert_eq!(out[0], 17);
        assert_eq!(out.len(), input.len() + 1);
        for (v, &got) in input.into_iter().zip(&out[1..]) {
            assert_eq!(got, (v.clamp(-1.0, 1.0) * 32767.0).round() as i16, "{v}");
        }
    }

    proptest! {
        #[test]
        fn integer_inputs_match_float_conversion(
            input in prop::collection::vec(any::<i16>(), 1..1600),
            rate in prop::sample::select(vec![8000,16000,44100,48000,96000]),
            channels in 1usize..4, batch in 1usize..55,
        ) {
            let mut a = MonoResampler::new(rate, channels);
            let mut b = MonoResampler::new(rate, channels);
            let mut signed = Vec::new();
            let mut unsigned = Vec::new();
            for chunk in input.chunks(channels * batch) {
                a.push_device_samples(chunk, &mut signed);
                let encoded = chunk
                    .iter()
                    .map(|&s| (i32::from(s) + 32768) as u16)
                    .collect::<Vec<_>>();
                b.push_device_samples(&encoded, &mut unsigned);
            }
            let float = input
                .iter()
                .map(|&s| f32::from(s) / 32768.0)
                .collect::<Vec<_>>();
            let mut want = Vec::new();
            MonoResampler::new(rate, channels).push_interleaved(&float, &mut want);
            prop_assert_eq!(&signed, &want);
            prop_assert_eq!(&unsigned, &want);
        }
    }
}
