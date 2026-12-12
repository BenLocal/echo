//! Energy-based Voice Activity Detector (VAD) with configurable silence boundary.

use crate::audio::resampler::rms_level;

/// Events emitted by [`VoiceActivityDetector`] as 16kHz mono PCM arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VadEvent {
    /// Speech just started at `start_ms`.
    SpeechStart { start_ms: i64 },
    /// Speech is continuing through `current_ms`.
    SpeechContinue { start_ms: i64, current_ms: i64 },
    /// Speech ended after trailing silence (or max utterance cap) covering `[start_ms, end_ms]`.
    SpeechEnd { start_ms: i64, end_ms: i64 },
}

/// Configurable VAD state machine over 16kHz mono PCM.
pub struct VoiceActivityDetector {
    sample_rate: u32,
    silence_threshold_ms: i64,
    total: u64,
    frame: Vec<f32>,
    speech: Option<(i64, i64)>, // first and last voiced timestamps
}

impl VoiceActivityDetector {
    pub fn new(sample_rate: u32, vad_silence_ms: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            silence_threshold_ms: i64::from(vad_silence_ms.clamp(200, 5000)),
            total: 0,
            frame: Vec::new(),
            speech: None,
        }
    }

    fn now(&self) -> i64 {
        crate::audio::frames::frames_to_ms(self.total, self.sample_rate)
    }

    /// Keep incomplete 20 ms frames across callbacks. A packet boundary is
    /// not a speech boundary, even if the worker coalesces several packets.
    pub fn push_pcm(&mut self, mut samples: &[f32]) -> Vec<VadEvent> {
        let mut events = Vec::new();
        let size = (self.sample_rate as usize / 50).max(1);
        while !samples.is_empty() {
            let n = samples.len().min(size - self.frame.len());
            self.frame.extend_from_slice(&samples[..n]);
            samples = &samples[n..];
            if self.frame.len() < size {
                break;
            }
            let voiced = rms_level(&self.frame) >= 0.008;
            let before = self.now();
            self.total += size as u64;
            self.frame.clear();
            let now = self.now();
            match self.speech {
                None if voiced => {
                    self.speech = Some((before, now));
                    events.push(VadEvent::SpeechStart { start_ms: before });
                }
                None => {}
                Some((start_ms, _)) if voiced && now - start_ms >= 25_000 => {
                    events.push(VadEvent::SpeechEnd {
                        start_ms,
                        end_ms: now,
                    });
                    self.speech = None;
                }
                Some((start_ms, last)) if !voiced && now - last >= self.silence_threshold_ms => {
                    self.speech = None;
                    if last - start_ms >= 240 {
                        events.push(VadEvent::SpeechEnd {
                            start_ms,
                            end_ms: last,
                        });
                    }
                }
                Some((start_ms, last)) => {
                    self.speech = Some((start_ms, if voiced { now } else { last }));
                    events.push(VadEvent::SpeechContinue {
                        start_ms,
                        current_ms: now,
                    });
                }
            }
        }
        events
    }

    pub fn finish(&mut self) -> Option<VadEvent> {
        let before = self.now();
        self.total += self.frame.len() as u64;
        let tail_voice = rms_level(&self.frame) >= 0.008;
        self.frame.clear();
        let start_ms = self
            .speech
            .take()
            .map(|s| s.0)
            .or(tail_voice.then_some(before))?;
        let end_ms = self.now();
        (end_ms > start_ms).then_some(VadEvent::SpeechEnd { start_ms, end_ms })
    }
}
