use alsa::pcm::{Access, Format, HwParams, PCM, State};
use alsa::{Direction, ValueOr};

use super::resampler::TARGET_SAMPLE_RATE;

// ALSA's PulseAudio plugin can open a named source when CPAL only lists `pulse`.
const DEFAULT_MONITOR: &str = "pulse:DEVICE=@DEFAULT_MONITOR@";

pub(super) fn available() -> bool {
    PCM::new(DEFAULT_MONITOR, Direction::Capture, true).is_ok()
}

pub(super) struct MonitorCapture {
    pcm: PCM,
    samples: Vec<i16>,
}

impl MonitorCapture {
    pub(super) fn open() -> alsa::Result<Self> {
        let pcm = PCM::new(DEFAULT_MONITOR, Direction::Capture, true)?;
        {
            let hw = HwParams::any(&pcm)?;
            hw.set_access(Access::RWInterleaved)?;
            hw.set_format(Format::s16())?;
            hw.set_channels(1)?;
            hw.set_rate(TARGET_SAMPLE_RATE, ValueOr::Nearest)?;
            hw.set_period_size_near((TARGET_SAMPLE_RATE / 100).into(), ValueOr::Nearest)?;
            hw.set_buffer_size_near((TARGET_SAMPLE_RATE / 10).into())?;
            pcm.hw_params(&hw)?;
        }
        pcm.prepare()?;
        pcm.start()?;
        Ok(Self {
            pcm,
            samples: Vec::new(),
        })
    }

    pub(super) fn mix(&mut self, mic: &mut [f32], paused: bool) -> alsa::Result<()> {
        if self.pcm.state() == State::XRun {
            self.pcm.prepare()?;
            self.pcm.start()?;
        }
        let available = self.pcm.avail_update()?.max(0) as usize;
        let frames = if paused {
            available
        } else {
            available.min(mic.len())
        };
        if frames == 0 {
            return Ok(());
        }

        self.samples.resize(frames, 0);
        let count = self.pcm.io_i16()?.readi(&mut self.samples)?;
        if !paused {
            for (mic, &system) in mic.iter_mut().zip(&self.samples[..count]) {
                *mic = (*mic + f32::from(system) / 32768.0).clamp(-1.0, 1.0);
            }
        }
        Ok(())
    }
}
