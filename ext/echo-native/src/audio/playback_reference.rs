use anyhow::Result;
use rtrb::Consumer;

use super::resampler::{TARGET_SAMPLE_RATE, f32_to_i16};

pub(super) enum PlaybackReference {
    #[cfg(target_os = "linux")]
    Monitor(super::linux_monitor::MonitorCapture),
    Buffered(Consumer<f32>),
}

/// Discard a stale prefix, consume at most one mic callback, and keep at
/// most 20 ms of clock skew. A pause consumes and discards the entire queue.
pub(super) fn reference_window(available: usize, limit: Option<usize>) -> std::ops::Range<usize> {
    let retain = limit.map_or(0, |n| n.saturating_add(TARGET_SAMPLE_RATE as usize / 50));
    let skip = available.saturating_sub(retain);
    skip..skip + limit.unwrap_or(0).min(available - skip)
}

impl PlaybackReference {
    pub(super) fn read_into(&mut self, limit: Option<usize>, pcm: &mut Vec<i16>) -> Result<()> {
        pcm.clear();
        let input = match self {
            #[cfg(target_os = "linux")]
            Self::Monitor(monitor) => {
                pcm.extend_from_slice(monitor.read(limit)?);
                return Ok(());
            }
            Self::Buffered(input) => input,
        };
        let window = reference_window(input.slots(), limit);
        if window.start > 0 {
            input.read_chunk(window.start)?.commit_all();
        }
        let count = window.len();
        let chunk = input.read_chunk(count)?;
        let (head, tail) = chunk.as_slices();
        f32_to_i16(head, pcm);
        f32_to_i16(tail, pcm);
        chunk.commit_all();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::VecDeque;

    proptest! {
        #[test]
        fn callback_skew_wraps_and_pause_match_a_fifo(
            actions in prop::collection::vec((0..860usize,proptest::option::of(0..750usize)),1..34)
        ) {
            let (mut producer, consumer) = rtrb::RingBuffer::new(1200);
            let mut reference = PlaybackReference::Buffered(consumer);
            let mut expected = VecDeque::new();
            let mut seq = 0i16;
            let mut pcm = Vec::new();
            for (n, limit) in actions {
                let block = (0..n)
                    .map(|_| {
                        seq = seq.wrapping_add(1);
                        expected.push_back(seq);
                        f32::from(seq) / 32767.0
                    })
                    .collect::<Vec<_>>();
                producer.push_entire_slice(&block).unwrap();
                reference.read_into(limit, &mut pcm).unwrap();
                let Some(count) = limit else {
                    prop_assert!(pcm.is_empty());
                    expected.clear();
                    continue;
                };
                while expected.len() > count + 320 {
                    expected.pop_front();
                }
                let next = expected
                    .drain(..count.min(expected.len()))
                    .collect::<Vec<_>>();
                prop_assert_eq!(&pcm, &next);
                prop_assert!(expected.len() <= 320);
            }
        }
    }
}
