//! Measure a full capture's staging and finalization without allocating the input.
//! Run the compiled binary under time -l (macOS) or time -v (Linux) for peak RSS.
use anyhow::Result;
use echo_native::audio::writer::SessionAudioWriter;
use echo_native::player::{compute_waveform, decode_audio_from};
use std::hint::black_box;
use std::time::Instant;

fn main() -> Result<()> {
    let minutes: usize = std::env::args().nth(1).as_deref().unwrap_or("10").parse()?;
    anyhow::ensure!(minutes > 0, "expected a positive duration in minutes");
    let codec = match std::env::args().nth(2).as_deref() {
        Some("wav") => "WAV 16kHz",
        Some("flac") | None => "FLAC 16kHz",
        _ => anyhow::bail!("expected flac or wav"),
    };
    let dir = tempfile::tempdir()?;
    let mut writer = SessionAudioWriter::for_codec(dir.path(), "meeting", codec)?;
    let mut input = [0_i16; 16000];
    for (i, s) in input.iter_mut().enumerate() {
        *s = ((i as f32 * 0.12).sin() * 6000.0) as i16;
    }
    let start = Instant::now();
    let mut chunks = Vec::new();
    for _ in 0..minutes * 60 {
        for block in input.chunks(160) {
            let now = Instant::now();
            writer.write_i16(black_box(block))?;
            chunks.push(now.elapsed().as_secs_f64() * 1e6);
        }
    }
    let staged = start.elapsed();
    let now = Instant::now();
    let (rel, size, duration) = writer.finalize(dir.path(), "meeting", codec)?;
    let stop = now.elapsed();
    assert_eq!(duration, minutes as i64 * 60_000);
    let path = dir.path().join(&rel);
    let preview = Instant::now();
    assert_eq!(compute_waveform(&path, 136)?.len(), 136);
    let preview = preview.elapsed();
    let tail = decode_audio_from(&path, duration - 1000)?;
    assert!(tail.samples.iter().map(|s| (s * 32768.0) as i16).eq(input));
    chunks.sort_by(f64::total_cmp);
    println!(
        "{codec} {minutes} min, {size} bytes, staging {staged:.2?} (10 ms block p99 {:.2} µs), stop {stop:.2?}, preview {preview:.2?}",
        chunks[chunks.len() * 99 / 100]
    );
    Ok(())
}
