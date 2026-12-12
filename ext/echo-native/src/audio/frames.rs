//! Integer sample/frame arithmetic shared by recording, recognition and playback.
//! Round down after scaling and saturate only the final result.

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

const PER_MS: u64 = (TARGET_SAMPLE_RATE / 1000) as u64;
const _: () = assert!(TARGET_SAMPLE_RATE.is_multiple_of(1000) && PER_MS > 1);

pub(crate) fn samples_to_ms(samples: u64) -> i64 {
    (samples / PER_MS) as i64
}

pub(crate) fn frames_to_ms(frames: u64, rate: u32) -> i64 {
    if rate == TARGET_SAMPLE_RATE {
        return samples_to_ms(frames);
    }
    let ms = u128::from(frames) * 1000 / u128::from(rate.max(1));
    ms.min(i64::MAX as u128) as i64
}

pub(crate) fn seek_frame(ms: i64, rate: u32) -> u64 {
    let ms = ms.max(0) as u64;
    if rate == TARGET_SAMPLE_RATE {
        return ms.saturating_mul(PER_MS);
    }
    let frame = u128::from(ms) * u128::from(rate) / 1000;
    frame.min(u64::MAX as u128) as u64
}

/// Exclusive end of a non-empty bar. Very short clips use one frame per bar.
pub(crate) fn bar_end(index: usize, bins: usize, frames: usize) -> usize {
    if frames < bins {
        index + 1
    } else {
        ((index + 1) as u128 * frames as u128 / bins as u128) as usize
    }
}

/// Split a FIFO audio read into a committed file prefix and a range in
/// the resident tail. Units can be samples (local ASR) or bytes (cloud).
pub(crate) fn split_read(
    unread: usize,
    tail: usize,
    max: usize,
) -> (usize, std::ops::Range<usize>) {
    let count = unread.min(max);
    let disk = count.min(unread.saturating_sub(tail));
    let start = tail.saturating_sub(unread);
    (disk, start..start + (count - disk))
}
