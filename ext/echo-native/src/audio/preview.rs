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

/// Retain the maximum magnitude of every 1024 samples (about 110 KiB/hour).
#[derive(Default)]
pub(super) struct Peaks {
    blocks: Vec<u16>,
    pub samples: usize,
}

impl Peaks {
    pub fn push(&mut self, mut bytes: &[u8]) {
        assert!(bytes.len().is_multiple_of(2));
        while !bytes.is_empty() {
            let offset = self.samples % BLOCK;
            let n = (BLOCK - offset).min(bytes.len() / 2);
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
            let first = pos.div_ceil(BLOCK);
            let last = end / BLOCK;
            let mut value = self.blocks[first.min(last)..last]
                .iter()
                .copied()
                .max()
                .unwrap_or(0);
            // A partial block cannot exceed its own maximum. For a long bin
            // most edges therefore need no disk access at all.
            let split = end.min(first * BLOCK);
            for (start, stop) in [(pos, split), (split.max(last * BLOCK), end)] {
                if start < stop && self.blocks[start / BLOCK] > value {
                    raw.seek(SeekFrom::Start(base as u64 + start as u64 * 2))?;
                    let slice = &mut buf[..2 * (stop - start)];
                    raw.read_exact(slice)?;
                    value = value.max(peak(slice));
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
