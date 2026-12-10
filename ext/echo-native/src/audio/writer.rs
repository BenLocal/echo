//! Single-session crash-safe PCM staging, FLAC/WAV encoding, and startup recovery.

use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flacenc::bitsink::ByteSink;
use flacenc::component::BitRepr;
use flacenc::error::Verify;

use crate::audio::resampler::TARGET_SAMPLE_RATE;
use crate::db::{Database, now_unix_ms};

/// Writes raw 16kHz mono `i16` PCM frames incrementally to `<data_dir>/audio/<session_id>.pcm.part`,
/// then encodes a clean finalized `.flac` (or `.wav`) file with proper headers and SeekTable on stop.
pub struct SessionAudioWriter {
    part_path: PathBuf,
    writer: BufWriter<File>,
    sample_count: u64,
    unsynced_samples: u64,
}

impl SessionAudioWriter {
    /// Opens a new staging `.pcm.part` file for `session_id`.
    pub fn create(data_dir: &Path, session_id: &str) -> Result<Self> {
        let audio_dir = data_dir.join("audio");
        fs::create_dir_all(&audio_dir)?;
        let part_path = audio_dir.join(format!("{session_id}.pcm.part"));
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&part_path)
            .with_context(|| format!("failed to open {}", part_path.display()))?;
        Ok(Self {
            part_path,
            writer: BufWriter::new(file),
            sample_count: 0,
            unsynced_samples: 0,
        })
    }

    /// Appends 16kHz mono `i16` PCM samples and periodically flushes every ~2 seconds.
    pub fn write_i16(&mut self, samples: &[i16]) -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let bytes: Vec<u8> = samples.iter().flat_map(|&s| s.to_le_bytes()).collect();
        self.writer.write_all(&bytes)?;
        self.sample_count += samples.len() as u64;
        self.unsynced_samples += samples.len() as u64;

        // Flush every ~2s (32000 samples at 16kHz) for crash resilience.
        if self.unsynced_samples >= (TARGET_SAMPLE_RATE as u64) * 2 {
            self.flush()?;
            self.unsynced_samples = 0;
        }
        Ok(())
    }

    /// Flushes buffered PCM frames to disk.
    pub fn flush(&mut self) -> Result<()> {
        self.writer.flush()?;
        Ok(())
    }

    /// Returns total recorded duration in milliseconds from written sample count.
    pub fn duration_ms(&self) -> i64 {
        ((self.sample_count * 1000) / (TARGET_SAMPLE_RATE as u64)) as i64
    }

    /// Flushes remaining PCM frames, encodes to the target single-session file format,
    /// removes `.pcm.part`, and returns `(relative_audio_path, byte_size, duration_ms)`.
    pub fn finalize(
        mut self,
        data_dir: &Path,
        session_id: &str,
        codec: &str,
    ) -> Result<(String, i64, i64)> {
        self.flush()?;
        drop(self.writer);

        encode_part_file(data_dir, &self.part_path, session_id, codec)
    }
}

/// Encodes a `.pcm.part` file into the final session container (`.flac` or `.wav`),
/// deletes `.pcm.part`, and returns `(relative_path, byte_size, duration_ms)`.
pub fn encode_part_file(
    data_dir: &Path,
    part_path: &Path,
    session_id: &str,
    codec: &str,
) -> Result<(String, i64, i64)> {
    let pcm = read_pcm_i16(part_path)?;
    let duration_ms = (((pcm.len() as u64) * 1000) / (TARGET_SAMPLE_RATE as u64)) as i64;

    let use_wav = codec.to_ascii_lowercase().contains("wav");
    let (rel_path, out_path) = if use_wav {
        let rel = format!("audio/{session_id}.wav");
        (rel.clone(), data_dir.join(rel))
    } else {
        // Pure-Rust FLAC is the default for both "FLAC 16kHz" and fallback when C Vorbis encoder is absent,
        // ensuring zero C dependencies and accurate symphonia millisecond seek.
        let rel = format!("audio/{session_id}.flac");
        (rel.clone(), data_dir.join(rel))
    };

    if use_wav {
        write_wav_i16(&out_path, &pcm, TARGET_SAMPLE_RATE)?;
    } else {
        write_flac_i16(&out_path, &pcm, TARGET_SAMPLE_RATE)?;
    }

    let byte_size = fs::metadata(&out_path).map(|m| m.len() as i64).unwrap_or(0);
    let _ = fs::remove_file(part_path);
    Ok((rel_path, byte_size, duration_ms))
}

/// Reads little-endian `i16` PCM samples from `path`.
pub fn read_pcm_i16(path: &Path) -> Result<Vec<i16>> {
    let mut file = File::open(path)
        .with_context(|| format!("failed to open PCM part file {}", path.display()))?;
    let len = file.seek(SeekFrom::End(0))? as usize;
    file.seek(SeekFrom::Start(0))?;
    // Trim any odd trailing byte if process crashed mid-write.
    let even_len = len & !1;
    let mut buf = vec![0u8; even_len];
    let mut reader = BufReader::new(file);
    reader.read_exact(&mut buf)?;
    let samples = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c))
        .collect();
    Ok(samples)
}

/// Encodes mono `i16` samples into a standard FLAC file using `flacenc`.
pub fn write_flac_i16(out_path: &Path, samples: &[i16], sample_rate: u32) -> Result<()> {
    // Ensure non-empty stream so symphonia can always probe and decode even tiny clips.
    let pcm_i32: Vec<i32> = if samples.is_empty() {
        vec![0; 1024]
    } else {
        samples.iter().map(|&s| s as i32).collect()
    };

    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| anyhow::anyhow!("invalid flacenc config: {e:?}"))?;
    let source = flacenc::source::MemSource::from_samples(&pcm_i32, 1, 16, sample_rate as usize);
    let mut flac_stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| anyhow::anyhow!("flacenc encode failed: {e:?}"))?;
    // Symphonia (per FLAC spec) identifies fixed-blocksize streams by min_block_size == max_block_size.
    // flacenc shrinks min_block_size when the trailing frame is shorter, so restore block_size here.
    let _ = flac_stream
        .stream_info_mut()
        .set_block_sizes(config.block_size, config.block_size);

    let mut sink = ByteSink::new();
    flac_stream
        .write(&mut sink)
        .map_err(|e| anyhow::anyhow!("flacenc write failed: {e:?}"))?;

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = out_path.with_extension("flac.tmp");
    fs::write(&tmp_path, sink.as_slice())?;
    fs::rename(&tmp_path, out_path)?;
    Ok(())
}

/// Encodes mono `i16` samples into a 16-bit PCM WAV file using `hound`.
pub fn write_wav_i16(out_path: &Path, samples: &[i16], sample_rate: u32) -> Result<()> {
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = out_path.with_extension("wav.tmp");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    {
        let mut writer = hound::WavWriter::create(&tmp_path, spec)?;
        if samples.is_empty() {
            for _ in 0..1024 {
                writer.write_sample(0i16)?;
            }
        } else {
            for &s in samples {
                writer.write_sample(s)?;
            }
        }
        writer.finalize()?;
    }
    fs::rename(&tmp_path, out_path)?;
    Ok(())
}

/// Scans SQLite for sessions left in `'recording'` or `'paused'` state after an unexpected exit,
/// seals any dangling `.pcm.part` files into playable `.flac` / `.wav` recordings, and marks them `'recovered'`.
pub fn recover_unfinished_sessions(data_dir: &Path, db: &Database) -> Result<Vec<String>> {
    let unfinished = db.list_unfinished_sessions()?;
    let mut recovered_ids = Vec::new();
    let now = now_unix_ms();

    for sess in unfinished {
        let part_path = data_dir.join(format!("audio/{}.pcm.part", sess.id));
        if part_path.exists() {
            match encode_part_file(data_dir, &part_path, &sess.id, &sess.codec) {
                Ok((rel_path, byte_size, duration_ms)) => {
                    db.finalize_session(
                        &sess.id,
                        &rel_path,
                        byte_size,
                        now,
                        duration_ms.max(sess.duration_ms),
                        "recovered",
                    )?;
                    recovered_ids.push(sess.id);
                    continue;
                }
                Err(err) => {
                    log::warn!("failed to recover PCM part for {}: {err}", sess.id);
                }
            }
        }

        // Fallback if the finalized audio file already exists or no PCM frames were flushed.
        let existing_audio = data_dir.join(&sess.audio_path);
        let byte_size = fs::metadata(&existing_audio)
            .map(|m| m.len() as i64)
            .unwrap_or(0);
        db.finalize_session(
            &sess.id,
            &sess.audio_path,
            byte_size,
            now,
            sess.duration_ms,
            "recovered",
        )?;
        recovered_ids.push(sess.id);
    }

    Ok(recovered_ids)
}
