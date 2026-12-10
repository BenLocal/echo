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
    energy_threshold: f64,
    max_segment_ms: i64,
    min_speech_ms: i64,

    total_samples: u64,
    in_speech: bool,
    speech_start_ms: i64,
    last_voice_ms: i64,
}

impl VoiceActivityDetector {
    /// Creates a new VAD instance using `vad_silence_ms` (clamped to 200..5000 ms).
    pub fn new(sample_rate: u32, vad_silence_ms: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            silence_threshold_ms: (vad_silence_ms as i64).clamp(200, 5000),
            energy_threshold: 0.008,
            max_segment_ms: 25_000,
            min_speech_ms: 240,
            total_samples: 0,
            in_speech: false,
            speech_start_ms: 0,
            last_voice_ms: 0,
        }
    }

    /// Processes a chunk of normalized `f32` PCM and returns zero or more [`VadEvent`]s.
    pub fn push_pcm(&mut self, samples: &[f32]) -> Vec<VadEvent> {
        if samples.is_empty() {
            return Vec::new();
        }
        let mut events = Vec::new();
        // Process in 20ms frames for predictable boundary resolution.
        let frame_len = ((self.sample_rate as usize) / 50).max(1);
        for chunk in samples.chunks(frame_len) {
            let start_sample = self.total_samples;
            self.total_samples += chunk.len() as u64;
            let now_ms = ((self.total_samples * 1000) / (self.sample_rate as u64)) as i64;
            let chunk_start_ms = ((start_sample * 1000) / (self.sample_rate as u64)) as i64;
            let level = rms_level(chunk);

            if level >= self.energy_threshold {
                if !self.in_speech {
                    self.in_speech = true;
                    self.speech_start_ms = chunk_start_ms;
                    self.last_voice_ms = now_ms;
                    events.push(VadEvent::SpeechStart {
                        start_ms: self.speech_start_ms,
                    });
                } else {
                    self.last_voice_ms = now_ms;
                    if now_ms - self.speech_start_ms >= self.max_segment_ms {
                        events.push(VadEvent::SpeechEnd {
                            start_ms: self.speech_start_ms,
                            end_ms: now_ms,
                        });
                        self.speech_start_ms = now_ms;
                        events.push(VadEvent::SpeechStart {
                            start_ms: self.speech_start_ms,
                        });
                    } else {
                        events.push(VadEvent::SpeechContinue {
                            start_ms: self.speech_start_ms,
                            current_ms: now_ms,
                        });
                    }
                }
            } else if self.in_speech {
                let silence_elapsed = now_ms - self.last_voice_ms;
                if silence_elapsed >= self.silence_threshold_ms {
                    self.in_speech = false;
                    let end_ms = self
                        .last_voice_ms
                        .max(self.speech_start_ms + self.min_speech_ms);
                    if self.last_voice_ms - self.speech_start_ms >= self.min_speech_ms {
                        events.push(VadEvent::SpeechEnd {
                            start_ms: self.speech_start_ms,
                            end_ms,
                        });
                    }
                } else {
                    events.push(VadEvent::SpeechContinue {
                        start_ms: self.speech_start_ms,
                        current_ms: now_ms,
                    });
                }
            }
        }
        events
    }

    /// Flushes any active speech segment on recording stop.
    pub fn finish(&mut self) -> Option<VadEvent> {
        if self.in_speech {
            self.in_speech = false;
            let now_ms = ((self.total_samples * 1000) / (self.sample_rate as u64)) as i64;
            if now_ms > self.speech_start_ms {
                return Some(VadEvent::SpeechEnd {
                    start_ms: self.speech_start_ms,
                    end_ms: now_ms,
                });
            }
        }
        None
    }
}
