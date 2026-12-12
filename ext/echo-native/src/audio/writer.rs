//! Incremental mono PCM staging, bounded-memory FLAC/WAV encoding and crash recovery.
use std::fs::{self, File};
use std::io::{BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, Stream};
use flacenc::config::Encoder;
use flacenc::error::{Verified, Verify};
use flacenc::source::{Context as FlacContext, Fill, FrameBuf};
use tempfile::TempPath;

use super::{
    frames::{TARGET_SAMPLE_RATE, samples_to_ms},
    preview,
};
use crate::db::{Database, now_unix_ms};

// Keep an empty capture decodable without adding even 1 ms to its duration.
// Recovery may have only the container header after a successful rename.
const SILENT_SAMPLE: &[u8] = &0_i16.to_le_bytes();

/// Keep the raw samples for crash recovery until the replacement file is sealed.
pub struct SessionAudioWriter {
    part_path: PathBuf,
    writer: BufWriter<File>,
    peaks: preview::Peaks,
    flac: Option<FlacWriter>,
}

impl SessionAudioWriter {
    pub fn create(data_dir: &Path, id: &str) -> Result<Self> {
        Self::for_codec(data_dir, id, "FLAC")
    }

    pub fn for_codec(data_dir: &Path, id: &str, codec: &str) -> Result<Self> {
        fs::create_dir_all(data_dir.join("audio"))?;
        let path = data_dir.join(audio_path(id, codec));
        let wav = is_wav(codec);
        let part_path = path.with_extension(if wav { "wav.part" } else { "pcm.part" });
        let mut writer = create_file(&part_path)?;
        let flac = if wav {
            writer.seek(SeekFrom::Start(preview::WAV_HEADER as u64))?;
            None
        } else {
            Some(FlacWriter::new(&path, TARGET_SAMPLE_RATE)?)
        };
        Ok(Self {
            part_path,
            writer,
            peaks: preview::Peaks::default(),
            flac,
        })
    }

    pub fn write_i16(&mut self, samples: &[i16]) -> Result<()> {
        let bytes = pcm_bytes(samples);
        self.writer.write_all(&bytes)?;
        let previous = self.peaks.samples;
        self.peaks.push(&bytes);
        let interval = TARGET_SAMPLE_RATE as usize * 2;
        if previous / interval != self.peaks.samples / interval {
            self.flush()?;
        }
        // If speculative encoding fails, keep recording raw audio and retry at stop.
        if let Some(flac) = &mut self.flac
            && let Err(err) = flac.push(&bytes)
        {
            log::warn!("live FLAC encode: {err}");
            self.flac = None;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        Ok(self.writer.flush()?)
    }

    pub fn duration_ms(&self) -> i64 {
        samples_to_ms(self.peaks.samples as u64)
    }

    pub fn finalize(self, data_dir: &Path, id: &str, codec: &str) -> Result<(String, i64, i64)> {
        let part = self.part_path.as_path();
        let rel = audio_path(id, codec);
        let path = data_dir.join(&rel);
        let staged_wav = part == path.with_extension("wav.part");
        ensure!(!staged_wav || is_wav(codec), "recording codec changed");
        let mut input = self.writer.into_inner()?;
        let mut peaks = self.peaks;
        let base = if staged_wav {
            preview::WAV_HEADER as u64
        } else {
            0
        };
        // An interrupted write may leave half a sample at EOF.
        let count = usize::try_from(input.metadata()?.len().saturating_sub(base) / 2)?;
        input.seek(SeekFrom::Start(base))?;
        if staged_wav && count > 0 {
            if peaks.samples == 0 {
                read_blocks(&mut input, count, |bytes| {
                    peaks.push(bytes);
                    Ok(())
                })?;
            }
            ensure!(peaks.samples == count, "staging length mismatch");
            peaks.seal_wav(input, TARGET_SAMPLE_RATE)?;
            fs::rename(part, &path)?;
        } else {
            if is_wav(codec) {
                // Previous versions left headerless PCM regardless of the codec.
                write_wav(&path, &mut input, count, TARGET_SAMPLE_RATE)?;
            } else {
                let flac = if let Some(writer) = self.flac {
                    writer
                } else {
                    // Crash recovery or a failed speculative encoder.
                    let mut writer = FlacWriter::new(&path, TARGET_SAMPLE_RATE)?;
                    peaks = preview::Peaks::default();
                    read_blocks(&mut input, count, |bytes| {
                        peaks.push(bytes);
                        writer.push(bytes)
                    })?;
                    writer
                };
                flac.finish(&path, &mut input, &peaks)?;
            }
            drop(input);
            fs::remove_file(part)?;
        }
        Ok((
            rel,
            path.metadata()?.len() as i64,
            samples_to_ms(count as u64),
        ))
    }
}

pub(crate) fn pcm_bytes(samples: &[i16]) -> std::borrow::Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        std::borrow::Cow::Borrowed(bytemuck::cast_slice(samples))
    }
    #[cfg(target_endian = "big")]
    {
        std::borrow::Cow::Owned(samples.iter().flat_map(|s| s.to_le_bytes()).collect())
    }
}

fn is_wav(codec: &str) -> bool {
    codec.to_ascii_lowercase().contains("wav")
}

/// Echo decodes Vorbis but falls back to FLAC when recording. Persist
/// the actual container, leaving the user's requested preference unchanged.
pub(crate) fn recording_codec(requested: Option<&str>) -> &'static str {
    if requested.is_some_and(is_wav) {
        "WAV 16kHz"
    } else {
        "FLAC 16kHz"
    }
}

pub(crate) fn audio_path(id: &str, codec: &str) -> String {
    let extension = if is_wav(codec) { "wav" } else { "flac" };
    format!("audio/{id}.{extension}")
}

pub fn encode_part_file(
    data_dir: &Path,
    part: &Path,
    id: &str,
    codec: &str,
) -> Result<(String, i64, i64)> {
    let staged_wav = part == data_dir.join(format!("audio/{id}.wav.part"));
    let file = File::options().read(true).write(staged_wav).open(part)?;
    SessionAudioWriter {
        part_path: part.to_owned(),
        writer: BufWriter::new(file),
        peaks: preview::Peaks::default(),
        flac: None,
    }
    .finalize(data_dir, id, codec)
}

fn read_blocks(
    mut input: impl Read,
    count: usize,
    mut consume: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut buf = [0; 16384];
    let mut left = count * 2;
    while left > 0 {
        let n = left.min(buf.len());
        input.read_exact(&mut buf[..n])?;
        consume(&buf[..n])?;
        left -= n;
    }
    Ok(())
}

/// The archive writer uses bounded blocks. Keep this whole-file helper available
/// for callers that explicitly request a PCM buffer.
pub fn read_pcm_i16(path: &Path) -> Result<Vec<i16>> {
    let mut raw = File::open(path)?;
    let mut pcm = vec![0_i16; usize::try_from(raw.metadata()?.len() / 2)?];
    raw.read_exact(bytemuck::cast_slice_mut(&mut pcm))?;
    #[cfg(target_endian = "big")]
    for s in &mut pcm {
        *s = i16::from_le(*s);
    }
    Ok(pcm)
}

fn create_file(path: &Path) -> std::io::Result<BufWriter<File>> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map(BufWriter::new)
}

fn temporary(path: &Path, extension: &str) -> Result<(BufWriter<File>, TempPath)> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(extension);
    let writer = create_file(&tmp)?;
    Ok((writer, TempPath::try_from_path(tmp)?))
}

/// Encode on the existing writer thread, never on a CPAL callback. Keep only
/// one incomplete block, a running MD5 and the header.
struct FlacWriter {
    file: BufWriter<File>,
    tmp: TempPath,
    config: Verified<Encoder>,
    header: Stream,
    frame: (FrameBuf, FlacContext),
    pending: Vec<u8>,
    sink: ByteSink,
}

impl FlacWriter {
    fn new(out: &Path, rate: u32) -> Result<Self> {
        // A 128 ms block keeps the encoder's CPU bursts short. Use the
        // adaptive predictor, constant or verbatim subframes without also
        // evaluating every fixed predictor on the recording thread.
        let mut config = Encoder::default();
        config.block_size = 2048;
        config.subframe_coding.use_fixed = false;
        let config = config.into_verified().map_err(|(_, e)| e)?;
        let (mut file, tmp) = temporary(out, "flac.tmp")?;
        file.seek(SeekFrom::Start(preview::HEADER_LEN as u64))?;
        let frame = (
            FrameBuf::with_size(1, config.block_size)?,
            FlacContext::new(16, 1),
        );
        Ok(Self {
            file,
            tmp,
            header: Stream::new(rate as usize, 1, 16)?,
            frame,
            pending: Vec::with_capacity(config.block_size * 2),
            config,
            sink: ByteSink::new(),
        })
    }

    fn push(&mut self, mut bytes: &[u8]) -> Result<()> {
        let block = self.config.block_size * 2;
        while !bytes.is_empty() {
            let n = bytes.len().min(block - self.pending.len());
            self.pending.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            if self.pending.len() == block {
                self.emit()?;
            }
        }
        Ok(())
    }

    fn emit(&mut self) -> Result<()> {
        self.frame
            .fill_le_bytes(&self.pending, 2)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let index = self
            .frame
            .1
            .current_frame_number()
            .context("empty FLAC frame")?;
        let frame = flacenc::encode_fixed_size_frame(
            &self.config,
            &self.frame.0,
            index,
            self.header.stream_info(),
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.header.stream_info_mut().update_frame_info(&frame);
        self.sink.clear();
        frame.write(&mut self.sink)?;
        self.file.write_all(self.sink.as_slice())?;
        self.pending.clear();
        Ok(())
    }

    fn finish(mut self, out: &Path, pcm: impl Read + Seek, peaks: &preview::Peaks) -> Result<()> {
        let count = peaks.samples;
        ensure!(
            count == self.frame.1.total_samples() + self.pending.len() / 2,
            "staging length mismatch"
        );
        if count >= preview::BINS {
            self.header.add_metadata_block(peaks.flac(pcm)?);
        } else {
            // No full block has been emitted for such a short clip.
            self.file
                .seek(SeekFrom::Start(preview::STREAMINFO_END as u64))?;
            if count == 0 {
                self.pending.extend_from_slice(SILENT_SAMPLE);
            }
        }
        if !self.pending.is_empty() {
            self.emit()?;
        }
        let info = self.header.stream_info_mut();
        ensure!(
            count == 0 || info.total_samples() == count,
            "FLAC length mismatch"
        );
        info.set_md5_digest(&self.frame.1.md5_digest());
        // Keep fixed-block numbering when the trailing block is short.
        info.set_block_sizes(self.config.block_size, self.config.block_size)?;
        self.sink.clear();
        self.header.write(&mut self.sink)?;
        self.file.rewind()?;
        self.file.write_all(self.sink.as_slice())?;
        self.file.flush()?;
        drop(self.file);
        self.tmp.persist(out)?;
        Ok(())
    }
}

pub fn write_flac_i16(path: &Path, samples: &[i16], rate: u32) -> Result<()> {
    let raw = pcm_bytes(samples);
    let mut flac = FlacWriter::new(path, rate)?;
    flac.push(&raw)?;
    let mut peaks = preview::Peaks::default();
    peaks.push(&raw);
    flac.finish(path, Cursor::new(raw.as_ref()), &peaks)
}

pub fn write_wav_i16(path: &Path, samples: &[i16], rate: u32) -> Result<()> {
    write_wav(path, pcm_bytes(samples).as_ref(), samples.len(), rate)
}

fn write_wav(path: &Path, raw: impl Read, count: usize, rate: u32) -> Result<()> {
    let (mut file, tmp) = temporary(path, "wav.tmp")?;
    file.seek(SeekFrom::Start(preview::WAV_HEADER as u64))?;
    let mut peaks = preview::Peaks::default();
    let mut write = |bytes: &[u8]| {
        peaks.push(bytes);
        Ok(file.write_all(bytes)?)
    };
    if count == 0 {
        write(SILENT_SAMPLE)?;
    } else {
        read_blocks(raw, count, write)?;
    }
    peaks.seal_wav(file.into_inner()?, rate)?;
    tmp.persist(path)?;
    Ok(())
}

pub(crate) fn discard_parts(data: &Path, id: &str) {
    for suffix in ["pcm.part", "wav.part", "flac.tmp", "wav.tmp"] {
        let _ = fs::remove_file(data.join(format!("audio/{id}.{suffix}")));
    }
}

/// Keep failures eligible for recovery next time, e.g. after freeing disk space.
pub fn recover_unfinished_sessions(data_dir: &Path, db: &Database) -> Result<Vec<String>> {
    let mut recovered = Vec::new();
    for session in db.list_unfinished_sessions()? {
        let id = &session.id;
        let wav = data_dir.join(format!("audio/{id}.wav.part"));
        let part = if wav.exists() {
            wav
        } else {
            data_dir.join(format!("audio/{id}.pcm.part"))
        };
        let result = if part.try_exists().unwrap_or(true) {
            encode_part_file(data_dir, &part, id, &session.codec)
        } else {
            crate::player::recording_info(&data_dir.join(&session.audio_path))
                .map(|(size, ms)| (session.audio_path, size, ms))
        };
        let (path, size, ms) = match result {
            Ok(result) => result,
            Err(err) => {
                log::warn!("cannot recover {id}: {err}");
                continue;
            }
        };
        db.finalize_session(
            id,
            &path,
            size,
            now_unix_ms(),
            ms.max(session.duration_ms),
            "recovered",
        )?;
        recovered.push(session.id);
    }
    Ok(recovered)
}
