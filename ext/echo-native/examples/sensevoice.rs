//! Replay real speech through the synchronous production engine in 100 ms blocks.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use echo_native::asr::{
    AsrEngine, AsrOutput, local::resolve_sensevoice_assets, sensevoice::SenseVoiceStreamingEngine,
};

fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let assets = resolve_sensevoice_assets(dir.path()).context("set ECHO_ASR_MODELS_DIR")?;
    let path = std::env::var_os("ECHO_TEST_WAV")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| assets.model.with_file_name("test_wavs/zh.wav"));
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    ensure!(
        spec.sample_rate == 16000 && spec.channels == 1 && spec.bits_per_sample == 16,
        "expected 16 kHz mono PCM16"
    );
    let samples = wav
        .samples::<i16>()
        .map(|v| v.map(|n| f32::from(n) / 32768.0))
        .collect::<hound::Result<Vec<_>>>()?;
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    if std::env::var("ECHO_BENCH_PRELOAD").is_ok_and(|v| v == "1") {
        let preload = Instant::now();
        SenseVoiceStreamingEngine::preload(&assets)?;
        println!("Preload {:.3} ms", preload.elapsed().as_secs_f64() * 1000.0);
    }
    let begin = Instant::now();
    let vad_silence_ms = std::env::var("ECHO_BENCH_VAD_MS")
        .ok()
        .map(|s| s.parse::<u32>())
        .transpose()?
        .unwrap_or(250);
    let mut engine = SenseVoiceStreamingEngine::new(
        assets,
        vad_silence_ms,
        Arc::new(move |event| {
            let row = match event {
                AsrOutput::Interim {
                    text,
                    start_ms,
                    end_ms,
                    ..
                } => (false, start_ms, end_ms, text),
                AsrOutput::Final {
                    text,
                    start_ms,
                    end_ms,
                    ..
                } => (true, start_ms, end_ms, text),
            };
            sink.lock().unwrap().push(row);
        }),
    )?;
    engine.start(16000)?;
    let paced = std::env::var("ECHO_BENCH_PACED").is_ok_and(|v| v == "1");
    let mut lag = Vec::new();
    let mut frames = 0;
    let work = Instant::now();
    let mut first = None;
    for chunk in samples.chunks(1600) {
        frames += chunk.len() as u64;
        let due = work + Duration::from_micros(frames * 1000 / 16);
        if paced {
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        engine.push_pcm(chunk)?;
        if paced {
            lag.push(due.elapsed());
        }
        if first.is_none() && !events.lock().unwrap().is_empty() {
            first = Some(work.elapsed());
        }
    }
    let drain = Instant::now();
    engine.finish()?;
    let end = Instant::now();
    let ms = |t: Duration| t.as_secs_f64() * 1000.0;
    let events = events.lock().unwrap();
    let finals = events.iter().filter(|e| e.0).count();
    ensure!(finals > 0, "no final utterance");
    if paced {
        lag.sort_unstable();
        println!(
            "Lag p95 {:.3} ms, max {:.3} ms",
            ms(lag[(lag.len() * 95).div_ceil(100) - 1]),
            ms(lag[lag.len() - 1])
        );
    }
    println!(
        "SenseVoice {} samples, {} interim, {finals} final, setup {:.3} ms, first {:.3} ms, work {:.3} ms, finish {:.3} ms",
        samples.len(),
        events.len() - finals,
        ms(work - begin),
        ms(first.context("no streaming output")?),
        ms(end - work),
        ms(end - drain)
    );
    if std::env::var_os("ECHO_BENCH_EVENTS").is_some() {
        println!("{}", serde_json::to_string(&*events)?);
    }
    let hash = ring::digest::digest(&ring::digest::SHA256, &serde_json::to_vec(&*events)?);
    println!("Events {hash:?}");
    Ok(())
}
