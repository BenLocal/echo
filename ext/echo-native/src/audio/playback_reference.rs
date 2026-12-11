use std::collections::VecDeque;

use anyhow::Result;
use rtrb::Consumer;

use super::resampler::TARGET_SAMPLE_RATE;

pub(super) enum PlaybackReference {
    #[cfg(target_os = "linux")]
    Monitor(super::linux_monitor::MonitorCapture),
    Buffered(PlaybackBuffer),
}

impl PlaybackReference {
    pub(super) fn read(&mut self, limit: Option<usize>) -> Result<Vec<i16>> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Monitor(monitor) => Ok(monitor.read(limit)?.to_vec()),
            Self::Buffered(buffer) => Ok(buffer.read(limit)),
        }
    }
}

pub(super) struct PlaybackBuffer {
    input: Consumer<f32>,
    pending: VecDeque<i16>,
}

impl PlaybackBuffer {
    pub(super) fn new(input: Consumer<f32>) -> Self {
        Self {
            input,
            pending: VecDeque::new(),
        }
    }

    fn read(&mut self, limit: Option<usize>) -> Vec<i16> {
        let available = self.input.slots();
        let Some(limit) = limit else {
            for _ in 0..available {
                let _ = self.input.pop();
            }
            self.pending.clear();
            return Vec::new();
        };

        self.pending.extend((0..available).map_while(|_| {
            self.input
                .pop()
                .ok()
                .map(|sample| (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16)
        }));
        // Independent hardware clocks can leave an old playback backlog.
        // Keep up to 20 ms of excess instead of accumulating reference delay.
        let max_backlog = limit + TARGET_SAMPLE_RATE as usize / 50;
        let excess = self.pending.len().saturating_sub(max_backlog);
        self.pending.drain(..excess);
        let count = limit.min(self.pending.len());
        self.pending.drain(..count).collect()
    }
}
