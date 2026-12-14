//! Optional waveform metadata in FLAC APPLICATION and RIFF EcHo chunks.
//! Unknown versions and other bin counts always fall back to the decoder.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{Result, ensure};
use flacenc::component::MetadataBlockData;

pub(crate) const BINS: usize = 136;
const BLOCK: usize = 1024;
const VERSION: &[u8] = b"EcHo\x01";
const PEAK_BYTES: usize = BINS * 2;
pub(super) const STREAMINFO_END: usize = 4 + 4 + 34;
pub(super) const HEADER_LEN: usize = STREAMINFO_END + 4 + VERSION.len() + PEAK_BYTES;
const RIFF_PAYLOAD: usize = 2 + PEAK_BYTES; // u16 version, then peaks
pub(super) const WAV_HEADER: usize = 36 + 8 + RIFF_PAYLOAD + 8;

fn peak(pcm: &[u8]) -> u16 {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|s| i16::from_le_bytes(*s).unsigned_abs())
        .max()
        .unwrap_or(0)
}

/// Keep at most 128 KiB of peaks. Coarser blocks cost a few extra reads
/// at seal time, never accuracy: partial edges are read from the PCM file.
pub(super) struct Peaks {
    blocks: Vec<u16>,
    width: usize,
    pub samples: usize,
}

impl Default for Peaks {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            width: BLOCK,
            samples: 0,
        }
    }
}

impl Peaks {
    pub fn push(&mut self, bytes: &[u8]) {
        self.push_capped(bytes, 65536);
    }

    fn push_capped(&mut self, mut bytes: &[u8], limit: usize) {
        assert!(bytes.len().is_multiple_of(2));
        while !bytes.is_empty() {
            let offset = self.samples % self.width;
            if offset == 0 && self.blocks.len() == limit {
                // Only merge complete pairs; the new sample starts a fresh block.
                for i in 0..limit / 2 {
                    self.blocks[i] = self.blocks[2 * i].max(self.blocks[2 * i + 1]);
                }
                self.blocks.truncate(limit / 2);
                self.width *= 2;
            }
            let n = (self.width - offset).min(bytes.len() / 2);
            let value = peak(&bytes[..2 * n]);
            if offset == 0 {
                self.blocks.push(value);
            } else {
                let current = self.blocks.last_mut().unwrap();
                *current = (*current).max(value);
            }
            self.samples += n;
            bytes = &bytes[2 * n..];
        }
    }

    /// Complete blocks contribute their stored maximum. Only partial blocks at
    /// boundaries need a read. A clip shorter than BINS uses the decoder.
    fn bars(&self, mut raw: impl Read + Seek, base: usize) -> Result<[u8; PEAK_BYTES]> {
        let mut data = [0; PEAK_BYTES];
        let mut buf = [0; BLOCK * 2];
        let mut pos = 0_usize;
        for (i, dst) in data.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let end = super::frames::bar_end(i, BINS, self.samples);
            let first = pos.div_ceil(self.width);
            let last = end / self.width;
            let mut value = self.blocks[first.min(last)..last]
                .iter()
                .copied()
                .max()
                .unwrap_or(0);
            // A partial block cannot exceed its own maximum. For a long bin
            // most edges therefore need no disk access at all.
            let split = end.min(first * self.width);
            for (start, stop) in [(pos, split), (split.max(last * self.width), end)] {
                if start < stop && self.blocks[start / self.width] > value {
                    raw.seek(SeekFrom::Start(base as u64 + start as u64 * 2))?;
                    for at in (start..stop).step_by(BLOCK) {
                        let slice = &mut buf[..2 * (stop - at).min(BLOCK)];
                        raw.read_exact(slice)?;
                        value = value.max(peak(slice));
                    }
                }
            }
            dst.copy_from_slice(&value.to_le_bytes());
            pos = end;
        }
        Ok(data)
    }

    pub fn flac(&self, raw: impl Read + Seek) -> Result<MetadataBlockData> {
        let mut data = VERSION.to_vec();
        data.extend_from_slice(&self.bars(raw, 0)?);
        Ok(MetadataBlockData::new_unknown(2, &data)?)
    }

    /// Write a PCM WAVE header in the space reserved at creation. No PCM is
    /// appended during publish, so an interrupted header update is retryable.
    pub fn seal_wav(&self, mut file: File, rate: u32) -> Result<()> {
        let bytes = u32::try_from(self.samples)?
            .checked_mul(2)
            .ok_or_else(|| anyhow::anyhow!("RIFF too large"))?;
        let size = bytes
            .checked_add((WAV_HEADER - 8) as u32)
            .ok_or_else(|| anyhow::anyhow!("RIFF too large"))?;
        ensure!(rate > 0 && rate <= u32::MAX / 2, "invalid WAV sample rate");
        let mut header = b"RIFF".to_vec();
        header.extend(size.to_le_bytes());
        header.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        header.extend(rate.to_le_bytes());
        header.extend((rate * 2).to_le_bytes());
        header.extend(b"\x02\0\x10\0EcHo");
        header.extend((RIFF_PAYLOAD as u32).to_le_bytes());
        if self.samples >= BINS {
            header.extend(1u16.to_le_bytes());
            header.extend(self.bars(&file, WAV_HEADER)?);
        } else {
            header.resize(WAV_HEADER - 8, 0);
        }
        header.extend(b"data");
        header.extend(bytes.to_le_bytes());
        ensure!(header.len() == WAV_HEADER, "invalid WAV header");
        file.rewind()?;
        file.write_all(&header)?;
        let len = u64::from(size) + 8;
        if file.metadata()?.len() != len {
            file.set_len(len)?;
        }
        Ok(())
    }
}

pub(crate) fn read(path: &Path) -> Option<Vec<f64>> {
    let mut header = [0; HEADER_LEN];
    File::open(path).ok()?.read_exact(&mut header).ok()?;
    let app = &header[STREAMINFO_END..];
    let data = if &header[..8] == b"fLaC\x00\x00\x00\x22"
        && app[..4] == (0x8200_0000 | (VERSION.len() + PEAK_BYTES) as u32).to_be_bytes()
        && app[4..].starts_with(VERSION)
    {
        &app[4 + VERSION.len()..]
    } else if &header[..4] == b"RIFF"
        && &header[8..16] == b"WAVEfmt "
        && &header[36..40] == b"EcHo"
        && header[40..44] == (RIFF_PAYLOAD as u32).to_le_bytes()
        && header[44..46] == 1u16.to_le_bytes()
        && &header[WAV_HEADER - 8..WAV_HEADER - 4] == b"data"
    {
        &header[46..WAV_HEADER - 8]
    } else {
        return None;
    };
    data.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let peak = u16::from_le_bytes(*pair);
            (peak <= 32768).then(|| 0.08 + f64::from(peak) * (0.88 / 32768.0))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::io::Cursor;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]
        #[test]
        fn compacted_peaks_are_exact_across_partial_edges(
            len in 8193usize..100_000, stride in 1usize..3000, seed in any::<u32>(),
        ) {
            let mut state = seed;
            let pcm: Vec<_> = (0..len).map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                (state>>16) as i16
            }).collect();
            let raw: Vec<_> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
            let mut peaks = Peaks::default();
            for chunk in raw.chunks(2 * stride) {
                peaks.push_capped(chunk, 8);
                prop_assert!(peaks.blocks.len() <= 8);
            }
            let bars = peaks.bars(Cursor::new(&raw),0).unwrap();
            for (i, pair) in bars.as_chunks::<2>().0.iter().enumerate() {
                let span = i*len/BINS..(i+1)*len/BINS;
                let want = pcm[span].iter().map(|s|s.unsigned_abs()).max().unwrap();
                prop_assert_eq!(u16::from_le_bytes(*pair),want);
            }
        }
    }
}
