//! Stateful audio downmixer and linear resampler targeting 16kHz mono PCM.

/// Target sample rate for Echo's single-file archive and ASR pipeline.
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Converts interleaved multi-channel audio at an arbitrary hardware sample rate
/// into 16kHz mono `f32` samples.
pub struct MonoResampler {
    in_rate: u32,
    channels: usize,
    pos: f64,
    prev_sample: f32,
    has_prev: bool,
}

impl MonoResampler {
    /// Creates a new resampler for `in_rate` Hz and `channels` interleaved channels.
    pub fn new(in_rate: u32, channels: usize) -> Self {
        Self {
            in_rate: in_rate.max(1),
            channels: channels.max(1),
            pos: 0.0,
            prev_sample: 0.0,
            has_prev: false,
        }
    }

    /// Pushes interleaved `f32` input frames and appends 16kHz mono `f32` samples to `out`.
    pub fn push_interleaved(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        let frames = input.len() / self.channels;
        if frames == 0 {
            return;
        }

        // Fast path when hardware already runs at 16kHz mono.
        if self.in_rate == TARGET_SAMPLE_RATE && self.channels == 1 {
            out.extend_from_slice(input);
            return;
        }

        let mut mono = Vec::with_capacity(frames);
        let inv_ch = 1.0 / (self.channels as f32);
        for frame in input.chunks_exact(self.channels) {
            let sum: f32 = frame.iter().copied().sum();
            mono.push(sum * inv_ch);
        }

        if self.in_rate == TARGET_SAMPLE_RATE {
            out.extend_from_slice(&mono);
            return;
        }

        let step = (self.in_rate as f64) / (TARGET_SAMPLE_RATE as f64);
        if !self.has_prev {
            self.prev_sample = mono[0];
            self.has_prev = true;
        }

        // Prepend previous boundary sample conceptually at index -1 so fractional
        // positions < 0 interpolate smoothly across callbacks.
        let total = mono.len() as f64;
        while self.pos < total {
            let idx = self.pos.floor() as isize;
            let frac = (self.pos - (idx as f64)) as f32;
            let s0 = if idx < 0 {
                self.prev_sample
            } else {
                mono[idx as usize]
            };
            let next_idx = idx + 1;
            let s1 = if (next_idx as usize) < mono.len() {
                mono[next_idx as usize]
            } else {
                break;
            };
            out.push(s0 + (s1 - s0) * frac);
            self.pos += step;
        }

        self.pos -= total;
        if let Some(&last) = mono.last() {
            self.prev_sample = last;
        }
    }
}

/// Converts normalized `f32` samples `[-1.0, 1.0]` into clamped `i16` PCM samples.
pub fn f32_to_i16(samples: &[f32], out: &mut Vec<i16>) {
    out.reserve(samples.len());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        out.push((clamped * 32767.0).round() as i16);
    }
}

/// Computes root-mean-square energy `[0.0, 1.0]` of an `f32` audio buffer.
pub fn rms_level(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / (samples.len() as f64)).sqrt().clamp(0.0, 1.0)
}
