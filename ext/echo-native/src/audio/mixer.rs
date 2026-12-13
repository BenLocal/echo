//! 10 ms frames, after AEC and microphone denoising. Keep the playback
//! reference unscaled until both tracks are aligned.
use super::resampler::TARGET_SAMPLE_RATE;
use sonora::config::{AdaptiveDigital, GainController2};
use sonora::{AudioProcessing, Config, StreamConfig};

const FRAME: usize = TARGET_SAMPLE_RATE as usize / 100;
const PCM: f32 = 32768.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MixSettings {
    pub auto_gain: bool,
    pub mic: u16,
    pub system: u16,
}

impl MixSettings {
    fn gains(self) -> [f32; 2] {
        [self.mic, self.system].map(|v| v.min(200) as f32 / 100.0)
    }
}

fn mic_agc() -> AudioProcessing {
    let mono = StreamConfig::new(TARGET_SAMPLE_RATE, 1);
    AudioProcessing::builder()
        .capture_config(mono)
        .render_config(mono)
        .config(Config {
            gain_controller2: Some(GainController2 {
                adaptive_digital: Some(AdaptiveDigital {
                    initial_gain_db: 12.0,
                    max_gain_db: 24.0,
                    headroom_db: 3.0,
                    max_output_noise_level_dbfs: -45.0,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        })
        .build()
}

// Keep AGC on 10 ms frames, but look ahead only 2 ms for peak limiting.
const LOOKAHEAD: usize = TARGET_SAMPLE_RATE as usize / 500;

// Hold one block so a peak in the next block can lower the gain
// smoothly before it arrives. Both endpoints of each ramp are safe for
// the entire buffered block. Recover toward unity over roughly 150 ms.
struct Limiter {
    pending: [f32; LOOKAHEAD],
    len: usize,
    gain: f32,
    ceiling: f32,
}

impl Limiter {
    fn push(&mut self, next: &[f32], out: &mut Vec<f32>) {
        let peak = next.iter().fold(0.0_f32, |p, v| p.max(v.abs()));
        let ceiling = 0.94 / peak.max(0.94);
        let end = (self.gain + (1.0 - self.gain) / 75.0)
            .min(self.ceiling)
            .min(ceiling);
        for (i, s) in self.pending[..self.len].iter().enumerate() {
            let t = (i + 1) as f32 / self.len as f32;
            out.push(s * (self.gain + (end - self.gain) * t));
        }
        self.pending[..next.len()].copy_from_slice(next);
        self.len = next.len();
        self.gain = end;
        self.ceiling = ceiling;
    }
}

// Estimate active levels independently: pauses on one track must not
// change the other track. Manual trims come after this control loop.
#[derive(Default)]
struct Level {
    power: f32,
}

impl Level {
    fn target(&mut self, samples: &[f32], gain: f32, max: f32) -> f32 {
        let power = samples.iter().map(|v| v * v).sum::<f32>() / FRAME as f32;
        if power < 1e-5 {
            return gain;
        } // Freeze below -50 dBFS.
        self.power = if self.power == 0.0 {
            power
        } else {
            self.power + 0.04 * (power - self.power)
        };
        let desired = (0.125 / self.power.sqrt()).clamp(0.25, max);
        gain + (desired - gain) * if desired < gain { 0.12 } else { 0.02 }
    }
}

pub(crate) struct Mixer {
    agc: Option<AudioProcessing>,
    limiter: Limiter,
    gains: [f32; 2],
    target: [f32; 2],
    levels: [Level; 2],
    automatic: [f32; 2],
    mic: [f32; FRAME],
    system: [f32; FRAME],
    used: usize,
}

impl Mixer {
    pub(crate) fn new(settings: MixSettings) -> Self {
        Self {
            agc: settings.auto_gain.then(mic_agc),
            limiter: Limiter {
                pending: [0.0; LOOKAHEAD],
                len: 0,
                gain: 1.0,
                ceiling: 1.0,
            },
            gains: settings.gains(),
            target: settings.gains(),
            levels: Default::default(),
            automatic: [1.0; 2],
            mic: [0.0; FRAME],
            system: [0.0; FRAME],
            used: 0,
        }
    }

    pub(crate) fn configure(&mut self, settings: MixSettings) {
        if settings.auto_gain != self.agc.is_some() {
            self.agc = settings.auto_gain.then(mic_agc);
            self.levels = Default::default();
        }
        self.target = settings.gains();
    }

    pub(crate) fn process(
        &mut self,
        mic: &[f32],
        system: impl IntoIterator<Item = i16>,
    ) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.used + mic.len());
        let mut render = system.into_iter();
        for &sample in mic {
            self.mic[self.used] = sample;
            self.system[self.used] = f32::from(render.next().unwrap_or(0)) / PCM;
            self.used += 1;
            if self.used == FRAME {
                self.emit(&mut out);
            }
        }
        out
    }

    pub(crate) fn flush(&mut self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.used + self.limiter.len);
        if self.used > 0 {
            self.mic[self.used..].fill(0.0);
            self.system[self.used..].fill(0.0);
            self.emit(&mut out);
        }
        self.limiter.push(&[], &mut out);
        out
    }

    fn emit(&mut self, out: &mut Vec<f32>) {
        let mut voice = [0.0; FRAME];
        let mut automatic = [1.0; 2];
        if let Some(agc) = &mut self.agc {
            if let Err(err) = agc.process_capture_f32(&[&self.mic], &mut [&mut voice]) {
                log::warn!("AGC2: {err}");
                voice = self.mic;
            }
            // AGC2 already boosts speech. Limit any further mic lift to 6 dB.
            automatic[0] = self.levels[0].target(&voice, self.automatic[0], 2.0);
            automatic[1] = self.levels[1].target(&self.system, self.automatic[1], 12.0);
        } else {
            voice = self.mic;
        }
        // Ramp changes over one frame and leave the full sum for the limiter.
        for (i, sample) in voice.iter_mut().enumerate() {
            let t = (i + 1) as f32 / FRAME as f32;
            let gain = |n: usize| {
                let start = self.gains[n] * self.automatic[n];
                start + (self.target[n] * automatic[n] - start) * t
            };
            *sample = *sample * gain(0) + self.system[i] * gain(1);
        }
        self.gains = self.target;
        self.automatic = automatic;
        for block in voice[..self.used].chunks(LOOKAHEAD) {
            self.limiter.push(block, out);
        }
        self.used = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNITY: MixSettings = MixSettings {
        auto_gain: false,
        mic: 100,
        system: 100,
    };

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|v| v * v).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn volume_changes_are_independent_and_keep_partial_frames() {
        let mut mixer = Mixer::new(MixSettings { system: 0, ..UNITY });
        let mic = [0.125; FRAME];
        let system = [8192; FRAME];
        assert_eq!(mixer.process(&mic, system), mic[..FRAME - LOOKAHEAD]);
        assert_eq!(mixer.process(&mic, system), mic);
        mixer.configure(MixSettings {
            mic: 0,
            system: 50,
            ..UNITY
        });
        assert_eq!(mixer.process(&mic, system), mic);
        mixer.process(&mic, system);
        mixer.configure(MixSettings {
            mic: 200,
            system: 0,
            ..UNITY
        });
        mixer.process(&mic, system);
        mixer.process(&mic, system);
        assert_eq!(mixer.process(&mic, system), [0.25; FRAME]);
        assert!(mixer.process(&mic[..47], []).is_empty());
        assert_eq!(mixer.flush(), vec![0.25; LOOKAHEAD + 47]);
        assert!(mixer.flush().is_empty());
    }

    #[test]
    fn sudden_peak_is_anticipated_even_in_a_partial_tail() {
        for peak in FRAME..=2 * FRAME {
            let mut mixer = Mixer::new(UNITY);
            let mut input = vec![0.5; peak];
            input.push(2.0);
            let mut out = mixer.process(&input, []);
            out.extend(mixer.flush());
            assert_eq!(out.len(), input.len());
            assert!(out[peak - 1] < 0.5);
            assert!((out[peak] - 0.94).abs() < 1e-6);
            assert!(mixer.flush().is_empty());
        }
    }

    #[test]
    fn hot_mix_is_compressed_instead_of_flattening_peaks() {
        let mic: Vec<f32> = (0..16000).map(|i| 0.88 * (i as f32 * 0.17).sin()).collect();
        let system = mic.iter().map(|v| (v * PCM) as i16);
        let mut mixer = Mixer::new(UNITY);
        let mut output = mixer.process(&mic, system);
        output.extend(mixer.flush());
        assert_eq!(output.len(), mic.len());
        assert!(output.iter().all(|s| s.abs() <= 1.0));
        let clips = output.iter().filter(|s| s.abs() >= 0.9999).count();
        eprintln!(
            "clipped samples before={} after={clips}",
            mic.iter().filter(|s| s.abs() >= 0.5).count()
        );
        assert_eq!(clips, 0);
        assert!(rms(&output) > 0.6);
    }

    #[test]
    fn auto_gain_preserves_silence_and_chunk_boundaries() {
        let settings = MixSettings {
            auto_gain: true,
            ..UNITY
        };
        assert_eq!(
            Mixer::new(settings).process(&[0.0; FRAME * 2], []),
            [0.0; FRAME * 2 - LOOKAHEAD]
        );
        let input: Vec<f32> = (0..16057).map(|i| 0.02 * (i as f32 * 0.13).sin()).collect();
        let process = |block| {
            let mut mixer = Mixer::new(settings);
            let mut out = Vec::new();
            for chunk in input.chunks(block) {
                out.extend(mixer.process(chunk, []));
            }
            out.extend(mixer.flush());
            out
        };
        let out = process(217);
        assert_eq!(out, process(160));
        assert_eq!(input.len(), out.len());
        eprintln!(
            "low tone gain {:.2} dB",
            20.0 * (rms(&out) / rms(&input)).log10()
        );
        assert!(rms(&out) > rms(&input) * 1.5);
    }

    #[test]
    #[ignore = "set ECHO_TEST_WAV to 16 kHz mono PCM16 speech"]
    fn speech_balance() {
        let samples = hound::WavReader::open(std::env::var("ECHO_TEST_WAV").unwrap())
            .unwrap()
            .samples::<i16>()
            .map(|v| f32::from(v.unwrap()) / PCM)
            .collect::<Vec<_>>();
        let db = |x: f32| 20.0 * x.log10();
        for (mic, system) in [(0.1, 1.0), (1.0, 0.1), (0.05, 2.0), (1.0, 1.0)] {
            let settings = MixSettings {
                auto_gain: true,
                ..UNITY
            };
            let mut a = Mixer::new(settings);
            let mut b = Mixer::new(settings);
            let mut left = Vec::new();
            let mut right = Vec::new();
            for _ in 0..3 {
                left = a.process(&samples.iter().map(|v| v * mic).collect::<Vec<_>>(), []);
                right = b.process(
                    &vec![0.0; samples.len()],
                    samples.iter().map(|v| (v * PCM * system) as i16),
                );
            }
            let gap = (db(rms(&left)) - db(rms(&right))).abs();
            assert!(gap < 6.0, "steady-state difference {gap:.1} dB");
            if mic < 0.2 {
                assert!(rms(&left) > rms(&samples) * mic * 2.0);
            }
            if system < 0.2 {
                assert!(rms(&right) > rms(&samples) * system * 2.0);
            }
            eprintln!(
                "speech mic {:.1} -> {:.1} system {:.1} -> {:.1}",
                db(rms(&samples) * mic),
                db(rms(&left)),
                db(rms(&samples) * system),
                db(rms(&right))
            );
        }
    }
}
