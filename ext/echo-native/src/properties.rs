//! Native API state transitions on isolated, simulated sessions.
use super::*;
use proptest::prelude::*;
use tempfile::TempDir;

proptest! {
    #[test]
    fn audio_units_round_down_without_wrapping(count in any::<u64>(), ms in any::<i64>(), rate in any::<u32>()) {
        use audio::frames::*;
        prop_assert_eq!(samples_to_ms(count), (count / 16) as i64);
        // Decompose before multiplying, independently of the production code.
        let hz = u64::from(rate.max(1));
        let duration = (count / hz).saturating_mul(1000).saturating_add(count % hz * 1000 / hz);
        prop_assert_eq!(frames_to_ms(count, rate), i64::try_from(duration).unwrap_or(i64::MAX));
        let t = ms.max(0) as u64;
        let r = u64::from(rate);
        let target = (t / 1000).saturating_mul(r).saturating_add((t % 1000) * r / 1000);
        prop_assert_eq!(seek_frame(ms, rate), target);
    }
}

#[test]
fn scaling_past_the_old_multiply_limit_does_not_reset_the_clock() {
    use audio::frames::*;
    let frames = u64::MAX / 1000 + 1;
    assert_eq!(samples_to_ms(frames), 1_152_921_504_606_847);
    let time = (u64::MAX / 16_000 + 1) as i64;
    assert_eq!(seek_frame(time, TARGET_SAMPLE_RATE), 18_446_744_073_709_552);
    assert_eq!(seek_frame(i64::MAX, TARGET_SAMPLE_RATE), u64::MAX);
    assert_eq!(frames_to_ms(u64::MAX, 1), i64::MAX);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    #[test]
    fn active_or_paused_sessions_are_never_deleted(
        actions in prop::collection::vec(0..4u8, 1..12), stop_and_delete_together in any::<bool>(),
        codec in prop::sample::select(vec!["WAV 16kHz","FLAC 16kHz","OGG Vorbis"])
    ) {
        let tmp = TempDir::new().unwrap();
        let rt = EchoRuntime::open(tmp.path().to_owned()).unwrap();
        let session = rt
            .start(StartSessionRequest {
                simulate_input: Some(true),
                codec: Some(codec.into()),
                ..Default::default()
            })
            .unwrap();
        let wav = codec == "WAV 16kHz";
        prop_assert_eq!(&session.codec, if wav {"WAV 16kHz"} else {"FLAC 16kHz"});
        let id = &session.id;
        let mut paused = false;
        for op in actions {
            match op {
                0 | 1 => {
                    paused = op == 0;
                    rt.pause_recording(id, paused).unwrap();
                }
                2 => prop_assert!(rt.delete(id).is_err()),
                _ => prop_assert!(rt.stop("nonexistent").is_err()),
            }
            let row = rt.session(id).unwrap();
            prop_assert_eq!(row.status, if paused { "paused" } else { "recording" });
            prop_assert!(rt.delete(id).is_err());
        }
        let removed = if stop_and_delete_together {
            std::thread::scope(|scope| {
                let stop = scope.spawn(|| rt.stop(id));
                let removed = rt.delete(id).unwrap_or(false);
                assert_eq!(stop.join().unwrap().unwrap().status, "completed");
                removed
            })
        } else {
            prop_assert_eq!(rt.stop(id).unwrap().status, "completed");
            false
        };
        let audio = tmp.path().join(&session.audio_path);
        if !removed {
            prop_assert!(audio.is_file());
            let encoded=std::fs::read(&audio).unwrap();
            prop_assert_eq!(&encoded[..4], if wav { b"RIFF" } else { b"fLaC" });
            prop_assert_eq!(rt.stop(id).unwrap().status, "completed");
            prop_assert!(rt.delete(id).unwrap());
        }
        prop_assert!(!audio.exists());
        prop_assert!(!rt.delete(id).unwrap());
        prop_assert!(rt.db.get_session(id).unwrap().is_none());
    }

    #[test]
    fn one_event_per_matching_subscription(actions in prop::collection::vec(0..4u8, 1..50)) {
        let tmp = TempDir::new().unwrap();
        let rt = EchoRuntime::open(tmp.path().to_owned()).unwrap();
        let mut listeners = Vec::new();
        for op in actions {
            if op <= 1 {
                let (tx, rx) = async_channel::unbounded();
                let topic = if op == 0 { "foo" } else { "bar" };
                let id = rt.subscribe(topic.to_owned(), tx);
                listeners.push((id, topic, rx));
            } else if let Some((id, _, rx)) = listeners.pop() {
                if op == 2 {
                    rt.unsubscribe(id);
                }
                drop(rx);
            }
            for topic in ["foo", "bar"] {
                (rt.emitter)(NativeEvent {
                    topic,
                    json: "{}".to_owned(),
                });
                for (_, expected, rx) in &listeners {
                    prop_assert_eq!(rx.try_recv().is_ok(), *expected == topic);
                    prop_assert!(rx.is_empty());
                }
            }
            prop_assert_eq!(rt.subscribers.lock().unwrap().len(), listeners.len());
        }
    }
}

proptest! {
    #[test]
    fn request_overrides_win_and_provider_credentials_never_cross(
        plugin in any::<bool>(), override_key in proptest::option::of(".{0,20}"),
        override_endpoint in proptest::option::of(".{0,30}"),
        override_aec in proptest::option::of(any::<bool>()), default_aec in proptest::option::of(any::<bool>()),
        override_nr in proptest::option::of(any::<bool>()), default_nr in any::<bool>(),
        saved_plugin in any::<bool>()
    ) {
        let cfg = AppConfig {
            cloud_provider: if saved_plugin { "plugin" } else { "FunASR WS" }.into(),
            cloud_endpoint: "default.url".into(),
            cloud_api_key: "default.key".into(),
            cloud_plugin_settings: SettingsMap([("plugin".into(), SettingsMap([
                ("endpoint".into(), "separate.url".into()),
                ("apiKey".into(), "separate.key".into()),
                ("apiSecret".into(), "separate.secret".into()),
            ].into()))].into()),
            echo_cancellation: default_aec,
            mic_noise_suppression: default_nr,
            ..Default::default()
        };
        let req = StartSessionRequest {
            cloud_provider: (plugin != saved_plugin)
                .then(|| if plugin { "plugin" } else { "FunASR WS" }.into()),
            cloud_endpoint: override_endpoint.clone(),
            cloud_api_key: override_key.clone(),
            asr_mode: Some("cloud".into()),
            echo_cancellation: override_aec,
            mic_noise_suppression: override_nr,
            ..Default::default()
        }
        .with_defaults(cfg, |name| name == "plugin");
        prop_assert_eq!(
            req.provider_name(),
            if plugin { "plugin" } else { "FunASR WS" }
        );
        if plugin {
            prop_assert!(req.cloud_endpoint.is_none() && req.cloud_api_key.is_none());
            let settings = req.cloud_plugin_settings.unwrap().0;
            prop_assert_eq!(&settings["endpoint"], override_endpoint.as_deref().unwrap_or("separate.url"));
            prop_assert_eq!(&settings["apiKey"], override_key.as_deref().unwrap_or("separate.key"));
            prop_assert_eq!(&settings["apiSecret"], "separate.secret");
        } else {
            prop_assert!(req.cloud_plugin_settings.is_none());
            prop_assert_eq!(req.cloud_endpoint.as_deref(), Some(override_endpoint.as_deref().unwrap_or("default.url")));
            prop_assert_eq!(req.cloud_api_key.as_deref(), Some(override_key.as_deref().unwrap_or("default.key")));
        }
        prop_assert_eq!(req.echo_cancellation, override_aec.or(default_aec));
        prop_assert_eq!(
            req.mic_noise_suppression,
            Some(override_nr.unwrap_or(default_nr))
        );
    }
}

#[test]
fn all_hardware_states_report_the_first_actionable_diagnosis() {
    use crate::audio::macos_perm::{InputHardwareState, evaluate_hardware_state};
    // The four OS statuses and every combination of the six diagnostic flags.
    for bits in 0..256 {
        let state = InputHardwareState {
            auth_status: bits & 3,
            has_usage_desc: bits & 4 != 0,
            clamshell_closed: bits & 8 != 0,
            is_builtin: bits & 16 != 0,
            is_alive: bits & 32 != 0,
            is_muted: bits & 64 != 0,
            volume_zero: bits & 128 != 0,
        };
        let expected = [
            (matches!(state.auth_status, 1 | 2), "permission_denied"),
            (
                state.auth_status == 0 && !state.has_usage_desc,
                "no_usage_desc",
            ),
            (!state.is_alive, "device_offline"),
            (
                state.is_builtin && state.clamshell_closed,
                "clamshell_builtin_mic",
            ),
            (state.is_muted, "device_muted"),
            (state.volume_zero, "volume_zero"),
        ]
        .into_iter()
        .find_map(|(blocked, code)| blocked.then_some(code));
        let actual = evaluate_hardware_state(state, "Mic");
        assert_eq!(
            actual.as_ref().map(|issue| issue.code),
            expected,
            "{state:?}"
        );
        if let Some(issue) = actual {
            assert!(!issue.badge.is_empty() && !issue.message.is_empty());
        }
    }
}

#[test]
fn cloud_tail_does_not_hold_the_microphone_or_delay_audio_publication() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use tungstenite::Message;

    let tmp = TempDir::new().unwrap();
    let mut rt = EchoRuntime::open(tmp.path().to_owned()).unwrap();
    let (notify, saved) = mpsc::channel();
    rt.emitter = Arc::new(move |event| {
        if event.topic == "session_state" && event.json.contains("audio_saved") {
            notify.send(event.json).unwrap();
        }
    });
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}", server.local_addr().unwrap());
    let (audio, received) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let timeout = Duration::from_secs(4);
    let peer = std::thread::spawn(move || {
        let (stream, _) = server.accept().unwrap();
        stream.set_read_timeout(Some(timeout)).unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let mut bytes = 0;
        loop {
            match socket.read().unwrap() {
                Message::Binary(chunk) => {
                    if bytes == 0 {
                        audio.send(()).unwrap();
                    }
                    bytes += chunk.len();
                }
                Message::Text(v) if v.contains("CloseStream") => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        wait.recv_timeout(timeout).unwrap();
        socket
            .send(Message::Text(
                r#"{"channel":{"alternatives":[{"transcript":"late final"}]},"is_final":true}"#
                    .into(),
            ))
            .unwrap();
        socket.close(None).unwrap();
        bytes
    });
    let local = || StartSessionRequest {
        simulate_input: Some(true),
        asr_mode: Some("local".into()),
        ..Default::default()
    };
    let id = rt
        .start(StartSessionRequest {
            asr_mode: Some("cloud".into()),
            cloud_provider: Some("Deepgram WS".into()),
            cloud_endpoint: Some(url),
            ..local()
        })
        .unwrap()
        .id;
    received.recv_timeout(timeout).unwrap();
    std::thread::scope(|scope| {
        let start = Instant::now();
        let stop = scope.spawn(|| rt.stop(&id));
        let data = saved.recv_timeout(timeout).unwrap();
        let elapsed = start.elapsed();
        let event: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(event["sessionId"], id);
        assert_eq!(event["session"]["status"], "completed");
        let s = rt.session(&id).unwrap();
        assert!(tmp.path().join(&s.audio_path).is_file());
        assert!(rt.delete(&id).is_err());
        let next = rt.start(local()).unwrap();
        assert!(!stop.is_finished());
        eprintln!(
            "Published {elapsed:?}, restarted after {:?}",
            start.elapsed()
        );
        release.send(()).unwrap();
        let summary = stop.join().unwrap().unwrap();
        assert_eq!(summary.id, id);
        assert_eq!(summary.duration_ms, peer.join().unwrap() as i64 / 32);
        let late = |id| {
            rt.db
                .get_session_segments(id)
                .unwrap()
                .iter()
                .filter(|row| row.text == "late final")
                .count()
        };
        assert_eq!(late(&id), 1);
        assert_eq!(late(&next.id), 0);
        assert_eq!(rt.session(&next.id).unwrap().status, "recording");
        rt.stop(&next.id).unwrap();
        assert!(rt.delete(&id).unwrap());
    });
}

#[test]
fn drain_guard_clears_draining_set_on_unwind() {
    let tmp = TempDir::new().unwrap();
    let rt = EchoRuntime::open(tmp.path().to_owned()).unwrap();
    rt.draining.lock().unwrap().insert("s-panic".into());
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = DrainGuard {
            draining: &rt.draining,
            id: "s-panic".into(),
        };
        panic!("simulated stop unwind");
    }));
    assert!(res.is_err());
    assert!(!rt.draining.lock().unwrap().contains("s-panic"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]

    #[test]
    fn concurrent_cloud_drains_isolate_late_finals_and_protect_deletion(
        n_drain in 1usize..=3,
        next_is_cloud in any::<bool>(),
        reverse_release in any::<bool>(),
        ops in prop::collection::vec(0..3u8, 2..6),
    ) {
        use std::sync::mpsc;
        use std::time::Duration;
        use tungstenite::Message;

        let tmp = TempDir::new().unwrap();
        let mut rt = EchoRuntime::open(tmp.path().to_owned()).unwrap();
        let (notify, saved) = mpsc::channel();
        rt.emitter = Arc::new(move |event| {
            if event.topic == "session_state" && event.json.contains("audio_saved") {
                let _ = notify.send(event.json);
            }
        });
        let timeout = Duration::from_secs(5);
        let spawn_peer = |tag: usize| {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("ws://{}", server.local_addr().unwrap());
            let (audio_tx, audio_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let peer = std::thread::spawn(move || {
                let (stream, _) = server.accept().unwrap();
                stream.set_read_timeout(Some(timeout)).unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                let mut sent_audio = false;
                loop {
                    match socket.read().unwrap() {
                        Message::Binary(chunk) => {
                            if !sent_audio && !chunk.is_empty() {
                                sent_audio = true;
                                audio_tx.send(()).unwrap();
                            }
                        }
                        Message::Text(v) if v.contains("CloseStream") => break,
                        other => panic!("unexpected {other:?}"),
                    }
                }
                release_rx.recv_timeout(timeout).unwrap();
                socket
                    .send(Message::Text(
                        format!(
                            r#"{{"channel":{{"alternatives":[{{"transcript":"late final {tag}"}}]}},"is_final":true}}"#
                        )
                        .into(),
                    ))
                    .unwrap();
                let _ = socket.close(None);
            });
            (url, audio_rx, release_tx, peer)
        };

        let base_local = || StartSessionRequest {
            simulate_input: Some(true),
            asr_mode: Some("local".into()),
            ..Default::default()
        };

        let mut ids = Vec::with_capacity(n_drain);
        let mut releases = Vec::with_capacity(n_drain);
        let mut peers = Vec::with_capacity(n_drain);

        std::thread::scope(|scope| {
            let mut stops = Vec::with_capacity(n_drain);
            for i in 0..n_drain {
                let (url, audio_rx, release_tx, peer) = spawn_peer(i);
                let id = rt
                    .start(StartSessionRequest {
                        asr_mode: Some("cloud".into()),
                        cloud_provider: Some("Deepgram WS".into()),
                        cloud_endpoint: Some(url),
                        ..base_local()
                    })
                    .unwrap()
                    .id;
                audio_rx.recv_timeout(timeout).unwrap();
                let rt_ref = &rt;
                let id_ref = id.clone();
                let stop = scope.spawn(move || rt_ref.stop(&id_ref));
                loop {
                    let msg = saved.recv_timeout(timeout).unwrap();
                    let event: serde_json::Value = serde_json::from_str(&msg).unwrap();
                    if event["sessionId"] == id {
                        break;
                    }
                }
                ids.push(id);
                releases.push(release_tx);
                peers.push(peer);
                stops.push(stop);
            }

            let next_peer = if next_is_cloud {
                Some(spawn_peer(99))
            } else {
                None
            };
            let next_req = match &next_peer {
                Some((url, ..)) => StartSessionRequest {
                    asr_mode: Some("cloud".into()),
                    cloud_provider: Some("Deepgram WS".into()),
                    cloud_endpoint: Some(url.clone()),
                    ..base_local()
                },
                None => base_local(),
            };
            let next = rt.start(next_req).unwrap();

            for (idx, op) in ops.into_iter().enumerate() {
                let target = &ids[idx % n_drain];
                match op {
                    0 => prop_assert!(rt.delete(target).is_err()),
                    1 => prop_assert!(rt.stop(target).is_err()),
                    _ => prop_assert!(rt.delete(&next.id).is_err()),
                }
                prop_assert!(!stops[idx % n_drain].is_finished());
            }

            let order: Vec<usize> = if reverse_release {
                (0..n_drain).rev().collect()
            } else {
                (0..n_drain).collect()
            };
            for i in order {
                releases[i].send(()).unwrap();
            }
            for (i, stop) in stops.into_iter().enumerate() {
                let summary = stop.join().unwrap().unwrap();
                prop_assert_eq!(summary.id, ids[i].clone());
                prop_assert_eq!(summary.status, "completed");
            }
            for peer in peers {
                peer.join().unwrap();
            }

            if let Some((_, audio_rx, release_tx, peer)) = next_peer {
                audio_rx.recv_timeout(timeout).unwrap();
                release_tx.send(()).unwrap();
                prop_assert_eq!(rt.stop(&next.id).unwrap().status, "completed");
                peer.join().unwrap();
            } else {
                prop_assert_eq!(rt.stop(&next.id).unwrap().status, "completed");
            }

            prop_assert!(rt.draining.lock().unwrap().is_empty());

            let count_tag = |session_id: &str, tag: usize| {
                let needle = format!("late final {tag}");
                rt.db
                    .get_session_segments(session_id)
                    .unwrap()
                    .iter()
                    .filter(|row| row.text == needle)
                    .count()
            };
            for (i, id) in ids.iter().enumerate() {
                for j in 0..n_drain {
                    prop_assert_eq!(count_tag(id, j), usize::from(i == j));
                }
                prop_assert_eq!(count_tag(&next.id, i), 0);
                prop_assert!(rt.delete(id).unwrap());
            }
            prop_assert!(rt.delete(&next.id).unwrap());
            Ok(())
        })?;
    }
}
