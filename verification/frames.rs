//! Bit-precise checks of Echo's production code. Run with `make prove-rust`.
#[path = "../ext/echo-native/src/audio/frames.rs"]
mod frames;
use frames::*;

#[kani::proof]
fn fifo_read_bounds_and_order() {
    let unread: usize = kani::any();
    let tail: usize = kani::any();
    let limit: usize = kani::any();
    let (from_file, range) = split_read(unread, tail, limit);
    let disk = unread.saturating_sub(tail);
    let count = unread.min(limit);
    assert!(from_file <= disk);
    assert!(range.start <= range.end && range.end <= tail);
    assert_eq!(from_file + range.len(), count);
    assert_eq!((unread - count).saturating_sub(tail), disk - from_file);
    // An arbitrary element in the copied tail is the next unread item after
    // the disk prefix, including when the previous call ended inside the tail.
    let i: usize = kani::any();
    if i < range.len() {
        assert_eq!(from_file, disk);
        assert_eq!(tail - (range.start + i), unread - (from_file + i));
    }
}

#[kani::proof]
fn archive_clock_never_wraps() {
    let samples: u64 = kani::any();
    assert_eq!(samples_to_ms(samples), (samples >> 4) as i64);
}

#[kani::proof]
fn seek_at_archive_rate_saturates_only_at_the_final_frame() {
    let ms: i64 = kani::any();
    assert_eq!(
        seek_frame(ms, TARGET_SAMPLE_RATE),
        (ms.max(0) as u64).saturating_mul(16)
    );
}

#[kani::proof]
fn arbitrary_rate_conversion_cannot_produce_a_negative_duration() {
    let rate: u32 = kani::any();
    let frames: u64 = kani::any();
    assert!(frames_to_ms(frames, rate) >= 0);
}

// Z3 proves the quotient/remainder partition for arbitrary long clips.
// Here we check machine overflow and the separate short-clip branch.
#[kani::proof]
fn waveform_offsets_are_safe_for_every_valid_index() {
    let len: usize = kani::any();
    let bins: usize = kani::any();
    let i: usize = kani::any();
    kani::assume(i < bins && i < len);
    let end = bar_end(i, bins, len);
    if len < bins {
        assert_eq!(end, i + 1);
        assert!(end <= len);
    }
    if bins == 1 {
        assert_eq!(end, len);
    }
}
