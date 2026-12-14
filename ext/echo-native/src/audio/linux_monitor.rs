use alsa::pcm::{Access, Format, HwParams, PCM, State};
use alsa::{Direction, ValueOr};

use super::{playback_reference::reference_window, resampler::TARGET_SAMPLE_RATE};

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
        let frames = pcm.hw_params_current()?.get_buffer_size()? as usize;
        pcm.prepare()?;
        pcm.start()?;
        Ok(Self {
            pcm,
            samples: Vec::with_capacity(frames),
        })
    }

    pub(super) fn read(&mut self, limit: Option<usize>) -> alsa::Result<&[i16]> {
        if self.pcm.state() == State::XRun {
            self.pcm.prepare()?;
            self.pcm.start()?;
        }
        let available = self.pcm.avail_update()?.max(0) as usize;
        let window = reference_window(available, limit);
        let frames = window.end;
        if frames == 0 {
            return Ok(&[]);
        }

        self.samples.resize(frames, 0);
        let count = self.pcm.io_i16()?.readi(&mut self.samples)?;
        Ok(&self.samples[window.start.min(count)..count])
    }
}
