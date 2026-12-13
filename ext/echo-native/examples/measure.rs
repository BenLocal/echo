//! Repeatable local benchmark. Uses a temporary database and muted playback.
use std::hint::black_box;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use anyhow::Result;
use echo_native::audio::resampler::{self, MonoResampler};

// Keep the benchmark portable to the original revision without changing the
// visibility of internal DSP modules or opening a real microphone.
#[path = "../src/audio/denoise.rs"]
mod denoise;
#[path = "../src/audio/echo_cancel.rs"]
mod echo_cancel;
#[path = "../src/audio/mixer.rs"]
#[allow(dead_code)]
mod mixer;
use echo_native::audio::writer::write_flac_i16;
use echo_native::db::Database;
use echo_native::player::PlayerController;
use rusqlite::Connection;

fn measure(name: &str, mut run: impl FnMut(usize) -> Result<()>) -> Result<()> {
    run(0)?;
    let mut times = Vec::new();
    for i in 1..=21 {
        let start = Instant::now();
        run(i)?;
        times.push(start.elapsed().as_secs_f64() * 1e6);
    }
    report(name, times);
    Ok(())
}

fn report(name: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    println!(
        "{name:<30} median {:>10.2} µs   p95 {:>10.2} µs",
        times[10], times[19]
    );
}

// Include draining real audio, disposing of the previous filter and
// preparing its replacement. The new handle alone is below clock precision.
fn measure_switch() -> Result<()> {
    let mut session = denoise::DenoiseSession::default();
    let mut enable = || -> Result<_> { Ok(session.prepare(true)?.unwrap()) };
    let mut filter = enable()?;
    let mut switches = Vec::new();
    let input: Vec<f32> = (0..1617).map(|i| (i as f32 * 0.031).sin() * 0.1).collect();
    for i in 0..=21 {
        let (pcm, _) = filter.process(&input, Vec::new());
        let start = Instant::now();
        let (tail, _) = filter.flush();
        drop(filter);
        filter = enable()?;
        let end = Instant::now();
        assert_eq!(pcm.len() + tail.len(), input.len());
        if i > 0 {
            switches.push((end - start).as_secs_f64() * 1e6);
        }
    }
    report("GTCRN bypass + enable", switches);
    Ok(())
}

fn measure_dsp(denoise: bool, aec: bool) -> Result<()> {
    let model_start = Instant::now();
    let mut filter = denoise.then(denoise::MicDenoiser::new).transpose()?;
    let mut echo = aec.then(echo_cancel::EchoCanceller::new);
    let mut mixer = mixer::Mixer::new(mixer::MixSettings {
        auto_gain: true,
        mic: 100,
        system: 100,
    });
    let setup = model_start.elapsed().as_secs_f64() * 1000.0;
    let mut resampler = MonoResampler::new(48000, 2);
    let mut timings = Vec::new();
    let mut count = 0;
    let mut blocks = (0..1100)
        .map(|n| {
            let mic = (0..960)
                .map(|i| (0.021 * (960 * n + i) as f32).sin() * 0.12)
                .collect::<Vec<_>>();
            let system = (0..160)
                .map(|i| (3200.0 * (0.17 * (160 * n + i) as f32).sin()) as i16)
                .collect::<Vec<_>>();
            (mic, system)
        })
        .collect::<Vec<_>>();
    for (i, (input, render)) in blocks.drain(..).enumerate() {
        let start = Instant::now();
        let mut pcm = Vec::with_capacity(160);
        resampler.push_interleaved(&input, &mut pcm);
        let (pcm, render) = match echo.as_mut() {
            Some(aec) => aec.process(&pcm, &render),
            None => (pcm, render),
        };
        let (pcm, render) = match filter.as_mut() {
            Some(gtcrn) if !pcm.is_empty() => gtcrn.process(&pcm, render),
            _ => (pcm, render),
        };
        count += black_box(mixer.process(&pcm, render)).len();
        if i >= 100 {
            timings.push(start.elapsed().as_secs_f64() * 1e6);
        }
    }
    if let Some(mut echo) = echo {
        let (tail, render) = echo.flush();
        let (pcm, render) = match filter.as_mut() {
            Some(gtcrn) => gtcrn.process(&tail, render),
            None => (tail, render),
        };
        count += mixer.process(&pcm, render).len();
    }
    if let Some(mut filter) = filter {
        let (pcm, render) = filter.flush();
        count += mixer.process(&pcm, render).len();
    }
    count += mixer.flush().len();
    assert_eq!(count, 1100 * 160);
    timings.sort_by(f64::total_cmp);
    println!(
        "GTCRN={denoise:<5} AEC={aec:<5} setup {setup:>6.2} ms   10 s work {:>8.2} ms   10 ms frame p95 {:>7.2} µs",
        timings.iter().sum::<f64>() / 1000.0,
        timings[949]
    );
    Ok(())
}

fn preview(player: &PlayerController, db: &Database, path: &std::path::Path) -> Result<Vec<f64>> {
    player.archive_waveform(path, 136, Some((db, "s5")))
}

fn main() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let db = Database::open(temp.path())?;
    let conn = Connection::open(temp.path().join("echo.db"))?;
    let start = Instant::now();
    conn.execute_batch(
        "BEGIN;
         WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<400)
         INSERT INTO sessions(id,title,source_type,status,asr_provider,audio_path,started_at)
         SELECT 's'||i,'Meeting '||i,'mixed','completed','local','',i FROM ids;
         WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<500)
         INSERT INTO segments(session_id,start_ms,end_ms,text,is_bookmarked,created_at)
         SELECT s.id,i*3000,i*3000+2500,
           CASE WHEN i=17 AND s.started_at%25=0 THEN 'milestone 项目里程碑'
                ELSE '会议记录 regular transcript '||i END,
           i%20=0, i FROM sessions s CROSS JOIN seq;
         COMMIT;",
    )?;
    let ingest = start.elapsed();
    let bytes: u64 = conn.query_row(
        "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
        [],
        |row| row.get(0),
    )?;
    println!(
        "200k inserts {:.2} ms   SQLite {bytes} bytes",
        ingest.as_secs_f64() * 1000.0
    );
    drop(conn);
    measure("history page (200 of 400)", |_| {
        let page = db.list_sessions(None, 200, 0)?;
        assert_eq!(page.len(), 200);
        assert!(
            page.iter()
                .all(|s| s.segment_count == 500 && s.bookmark_count == 25)
        );
        Ok(())
    })?;
    for (name, query, size) in [
        ("search rare (3)", "里程碑", 16),
        ("search rare (2)", "里程", 16),
        ("search end suffix (1)", "碑", 16),
        ("search sparse (0.2%)", "transcript 300", 200),
        ("search medium (2.2%)", "transcript 35", 200),
        ("search bursty (22%)", "transcript 1", 200),
        ("search common Latin", "regular", 200),
        ("search common (4)", "会议记录", 200),
        ("search common (1)", "会", 200),
    ] {
        measure(name, |_| {
            let page = db.search_archive(query)?;
            assert_eq!((page.sessions.len(), page.hits.len()), (size, size));
            Ok(())
        })?;
    }
    measure("one session summary", |_| {
        assert_eq!(db.get_session("s5")?.unwrap().segment_count, 500);
        Ok(())
    })?;
    let input: Vec<f32> = (0..960).map(|i| (i as f32 * 0.021).sin()).collect();
    measure("48 kHz stereo (10 s)", |_| {
        let mut resampler = MonoResampler::new(48_000, 2);
        let mut out = Vec::with_capacity(160_000);
        for _ in 0..1000 {
            resampler.push_interleaved(black_box(&input), &mut out);
        }
        assert_eq!(black_box(out).len(), 160_000);
        Ok(())
    })?;

    let path = temp.path().join("meeting.flac");
    let pcm: Vec<i16> = (0..16_000 * 600)
        .map(|i| (4000.0 * (i as f64 * 0.18).sin()) as i16)
        .collect();
    let encoded = Instant::now();
    write_flac_i16(&path, &pcm, 16_000)?;
    println!(
        "10 min FLAC encode {:>10.2} ms {:>10} bytes",
        encoded.elapsed().as_secs_f64() * 1000.0,
        path.metadata()?.len()
    );
    drop(pcm);
    let (tx, rx) = mpsc::channel();
    let player = PlayerController::new(Arc::new(move |event| {
        let _ = tx.send(event.json);
    }));
    player.set_volume(0.0);
    let start = Instant::now();
    assert_eq!(preview(&player, &db, &path)?.len(), 136);
    println!(
        "10 min FLAC first waveform     {:>10.2} µs",
        start.elapsed().as_secs_f64() * 1e6
    );
    // Strip only the Echo APPLICATION block to measure the fallback for older files.
    let mut legacy = std::fs::read(&path)?;
    if legacy.get(46..51) == Some(b"EcHo\x01") {
        legacy.drain(42..323);
        legacy[4] |= 0x80;
    }
    let old_path = temp.path().join("legacy.flac");
    std::fs::write(&old_path, legacy)?;
    let start = Instant::now();
    let legacy_peaks = preview(&player, &db, &old_path)?;
    assert_eq!(legacy_peaks.len(), 136);
    println!(
        "10 min FLAC legacy waveform    {:>10.2} µs",
        start.elapsed().as_secs_f64() * 1e6
    );
    // A fresh connection and player for each invocation, including open/drop.
    drop(db);
    measure("legacy with database reopen", |_| {
        let db = Database::open(temp.path())?;
        let fresh = PlayerController::new(Arc::new(|_| {}));
        assert_eq!(preview(&fresh, &db, &old_path)?, legacy_peaks);
        Ok(())
    })?;
    let mut acknowledged = Vec::new();
    let mut advanced = Vec::new();
    for i in 0..=21 {
        let target = ((i * 91_753) % 550_000) as i64;
        let start = Instant::now();
        player.play("meeting".into(), path.clone(), target, 600_000, 1.0)?;
        let deadline = start + Duration::from_secs(10);
        let mut ack = None;
        loop {
            let json = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
            let ev: serde_json::Value = serde_json::from_str(&json)?;
            if ev["isPlaying"] != true {
                continue;
            }
            let cursor = ev["currentMs"].as_i64().unwrap();
            if cursor == target {
                ack.get_or_insert(start.elapsed());
            } else if let Some(ready) = ack
                && cursor > target
            {
                if i > 0 {
                    acknowledged.push(ready.as_secs_f64() * 1e6);
                    advanced.push(start.elapsed().as_secs_f64() * 1e6);
                }
                break;
            }
        }
    }
    report("FLAC scrub to progress event", acknowledged);
    report("FLAC scrub to cursor advance", advanced);
    player.stop();
    measure_switch()?;
    for (denoise, aec) in [(false, false), (false, true), (true, false), (true, true)] {
        measure_dsp(denoise, aec)?;
    }
    Ok(())
}
