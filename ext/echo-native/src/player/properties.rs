use super::*;
use crate::audio::writer::{write_flac_i16, write_wav_i16};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10))]

    #[test]
    fn scrubs_keep_one_worker_and_preserve_exact_pcm(
        targets in prop::collection::vec((0i64..2000,0.1..5.0f64), 2..25),
        concurrent in prop::collection::vec(0i64..1900, 2..9)
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.flac");
        let pcm: Vec<_> = (0..64_000).map(|i| (i * 7919) as i16).collect();
        write_flac_i16(&path, &pcm, 16_000).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let player = PlayerController::new(Arc::new(move |ev| {
            let _ = tx.send(serde_json::from_str::<serde_json::Value>(&ev.json).unwrap());
        }));
        player.set_volume(0.0);
        player.play("s".into(), path.clone(), 0, 4000, 1.0).unwrap();
        let worker = || {
            player
                .active
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .worker
                .as_ref()
                .unwrap()
                .thread()
                .id()
        };
        let id = worker();
        std::thread::scope(|scope| {
            for ms in concurrent {
                let (p, file) = (&player, path.clone());
                scope.spawn(move || p.play("s".into(), file, ms, 4000, 1.0).unwrap());
            }
        });
        player.pause();
        for (target, rate) in targets {
            player.set_rate(rate);
            player.seek(target).unwrap();
            prop_assert_eq!(worker(), id);
            let active = player.active.lock().unwrap();
            let state = active.as_ref().unwrap().state.lock().unwrap();
            let out = state.output.lock().unwrap();
            prop_assert!(out.paused);
            prop_assert_eq!(out.speed, rate.clamp(0.5, 3.0));
            prop_assert_eq!(out.position, (target * 16) as f64);
            prop_assert_eq!(
                out.samples.front().copied(),
                Some(f32::from(pcm[target as usize * 16]) / 32768.0)
            );
            prop_assert!(out.samples.len() < 16_000);
            prop_assert_eq!(player.volume(), 0.0);
        }
        player.resume();
        player.stop();
        prop_assert!(player.active.lock().unwrap().is_none());
        let events: Vec<_> = rx.try_iter().collect();
        prop_assert_eq!(events.last().unwrap()["isPlaying"].as_bool(), Some(false));
        for ev in events {
            let current = ev["currentMs"].as_i64().unwrap();
            prop_assert!((0..=4000).contains(&current));
            prop_assert_eq!(ev["sessionId"].as_str(), Some("s"));
        }
        player.stop();
        player.seek(0).unwrap();
        prop_assert!(rx.try_recv().is_err());
    }

    #[test]
    fn output_callback_partitions_preserve_position_and_never_emit_out_of_range(
        periods in prop::collection::vec(1..170usize,1..32),
        gain in 0.0f32..=1.5, step in 0.1f64..=6.0
    ) {
        let mut out = Output {
            samples: (0..3000).map(|i| (i as f32 * 0.04).sin()).collect(),
            ..Default::default()
        };
        let mut played = 0.0;
        for len in periods {
            for _ in 0..len {
                let sample = out.render(step, gain);
                prop_assert!(sample.is_finite() && sample.abs() <= 1.0);
                if played < 3000.0 {
                    played += step;
                } else {
                    prop_assert_eq!(sample, 0.0);
                }
            }
            out.discard_consumed();
            prop_assert!((out.position - played).abs() < 1e-6);
            prop_assert!(
                (out.position - ((3000 - out.samples.len()) as f64 + out.cursor)).abs() < 1e-6
            );
        }
    }
}

#[test]
fn paused_playback_can_resume_replace_buffers_or_stop_without_a_polling_timer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.wav");
    crate::audio::writer::write_wav_i16(&path, &[71; 64_000], 16_000).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let player = PlayerController::new(Arc::new(move |ev| {
        let _ = tx.send(serde_json::from_str::<serde_json::Value>(&ev.json).unwrap());
    }));
    player.set_volume(0.0);
    let play = |start| {
        player
            .play_with_request("s".into(), path.clone(), start, 4000, 1.0, Some(start + 11))
            .unwrap()
    };
    let wait_for_advance = |start, token| {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let event = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if event["isPlaying"] == true && event["currentMs"].as_i64().unwrap() > start {
                assert_eq!(event["requestId"], token);
                break;
            }
        }
    };
    play(0);
    wait_for_advance(0, 11);
    for position in [1000, 2000, 3000] {
        player.pause();
        player.seek(position).unwrap();
        let cursor = || {
            let guard = player.active.lock().unwrap();
            let state = guard.as_ref().unwrap().state.lock().unwrap();
            state.output.lock().unwrap().position
        };
        let paused = cursor();
        thread::sleep(Duration::from_millis(120));
        assert_eq!(paused, cursor());
        if position == 3000 {
            player.stop();
            assert!(player.active.lock().unwrap().is_none());
            return;
        }
        if position == 1000 {
            player.resume();
        } else {
            play(position);
        }
        wait_for_advance(position, if position == 1000 { 11 } else { position + 11 });
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn legacy_waveform_matches_decoded_reference_peaks(
        pcm in prop::collection::vec(any::<i16>(), 0..=20_000),
        bins in 1usize..=200,
        use_flac in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(if use_flac { "clip.flac" } else { "clip.wav" });
        if use_flac {
            write_flac_i16(&path, &pcm, 16_000).unwrap();
            // Strip the EcHo metadata block just like older recordings before v1.1.
            let mut bytes = std::fs::read(&path).unwrap();
            if bytes.get(46..51) == Some(b"EcHo\x01") {
                bytes.drain(42..323);
                bytes[4] |= 0x80;
                std::fs::write(&path, bytes).unwrap();
            }
        } else {
            write_wav_i16(&path, &pcm, 16_000).unwrap();
        }

        let got = decode_waveform(&path, bins).unwrap();
        let decoded = decode_audio_from(&path, 0).unwrap();
        let total = decoded.samples.len();
        prop_assert_eq!(got.len(), bins);

        for (b, &actual) in got.iter().enumerate() {
            let expected = if total == 0 {
                0.12
            } else if total < bins && b >= total {
                0.10
            } else {
                let start = if b == 0 { 0 } else { bar_end(b - 1, bins, total) };
                let end = bar_end(b, bins, total);
                let peak = decoded.samples[start..end]
                    .iter()
                    .fold(0.0_f64, |m, &s| m.max(f64::from(s.abs())));
                0.08 + peak.min(1.0) * 0.88
            };
            prop_assert!(
                (actual - expected).abs() < 1e-5,
                "bin {b}/{bins} (len {total}, flac={use_flac}): got {actual}, expected {expected}"
            );
        }
    }
}
