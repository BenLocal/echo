//! Crash boundaries, recording round trips, and exported timestamp regressions.
use std::fs::{self, OpenOptions};
use std::io::Write;

use echo_native::audio::writer::{SessionAudioWriter, read_pcm_i16, recover_unfinished_sessions};
use echo_native::db::Database;
use echo_native::export::{format_export, format_hms, format_srt_time, write_export_file};
use echo_native::player::{compute_waveform, decode_audio_from};
use proptest::prelude::*;

mod support;

proptest! {
    #![proptest_config(support::cases(24))]
    #[test]
    fn recovery_retries_failed_publish_and_trims_only_a_partial_sample(
        frames in 1usize..35_000, stride in 1usize..7500,
        flac in any::<bool>(), legacy in any::<bool>(), odd in any::<bool>(), paused in any::<bool>(),
        seed in any::<u16>()
    ) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let db = Database::open(root).unwrap();
        let codec = if flac { "FLAC" } else { "WAV" };
        let name = if flac {
            "audio/test.flac"
        } else {
            "audio/test.wav"
        };
        let status = if paused { "paused" } else { "recording" };
        let direct = !flac && !legacy;
        let part = root.join(if direct {
            "audio/test.wav.part"
        } else {
            "audio/test.pcm.part"
        });
        let target = root.join(name);
        db.create_session("test", "title", "mic", status, codec, "local", name, 1)
            .unwrap();
        let mut capture =
            SessionAudioWriter::for_codec(root, "test", if direct { codec } else { "FLAC" })
                .unwrap();
        let samples: Vec<_> = (0..frames)
            .map(|n| seed.wrapping_add(n as u16).rotate_left(5) as i16)
            .collect();
        for chunk in samples.chunks(stride) {
            capture.write_i16(chunk).unwrap();
        }
        capture.flush().unwrap();
        drop(capture);
        if odd {
            OpenOptions::new()
                .append(true)
                .open(&part)
                .unwrap()
                .write_all(&[0x7f])
                .unwrap();
        }
        if !direct {
            prop_assert_eq!(read_pcm_i16(&part).unwrap(), &samples[..]);
        }
        // Prevent atomic publish without relying on permissions or a full disk.
        fs::create_dir(&target).unwrap();
        prop_assert!(recover_unfinished_sessions(root, &db).unwrap().is_empty());
        prop_assert!(part.try_exists().unwrap());
        prop_assert_eq!(db.get_session("test").unwrap().unwrap().status, status);
        fs::remove_dir(&target).unwrap();
        let db = Database::open(root).unwrap();
        prop_assert_eq!(
            recover_unfinished_sessions(root, &db).unwrap(),
            vec!["test"]
        );
        prop_assert!(recover_unfinished_sessions(root, &db).unwrap().is_empty());
        let summary = db.get_session("test").unwrap().unwrap();
        prop_assert_eq!(summary.status, "recovered");
        prop_assert_eq!(summary.duration_ms, frames as i64 / 16);
        prop_assert_eq!(
            summary.audio_byte_size,
            target.metadata().unwrap().len() as i64
        );
        prop_assert!(!part.exists());
        prop_assert_eq!(fs::read_dir(root.join("audio")).unwrap().count(), 1);
        let decoded = decode_audio_from(&target, 0).unwrap();
        prop_assert!(
            decoded
                .samples
                .iter()
                .map(|s| (s * 32768.0) as i16)
                .eq(samples)
        );
    }

    #[test]
    fn recovery_after_rename_uses_the_audio_header_and_keeps_missing_files_retryable(
        frames in 1025usize..44_000, flac in any::<bool>(), paused in any::<bool>(),
        gap in 1i64..2001
    ) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let db = Database::open(root).unwrap();
        let codec = if flac { "FLAC" } else { "WAV" };
        let status = if paused { "paused" } else { "recording" };
        let mut writer = SessionAudioWriter::for_codec(root, "done", codec).unwrap();
        writer.write_i16(&vec![3137; frames]).unwrap();
        let (name, size, duration) = writer.finalize(root, "done", codec).unwrap();
        db.create_session("done", "title", "mic", status, codec, "local", &name, 1).unwrap();
        db.update_session_progress("done", duration - gap).unwrap();
        // An interrupted publication can also leave no accessible final file.
        let path = root.join(&name);
        let unavailable = root.join("unavailable");
        fs::rename(&path, &unavailable).unwrap();
        prop_assert!(recover_unfinished_sessions(root, &db).unwrap().is_empty());
        fs::write(&path, b"invalid header").unwrap();
        prop_assert!(recover_unfinished_sessions(root, &db).unwrap().is_empty());
        prop_assert_eq!(db.get_session("done").unwrap().unwrap().status, status);
        fs::remove_file(&path).unwrap();
        fs::rename(&unavailable, &path).unwrap();
        prop_assert_eq!(recover_unfinished_sessions(root, &db).unwrap(), ["done"]);
        let summary = db.get_session("done").unwrap().unwrap();
        prop_assert_eq!(summary.duration_ms, frames as i64 / 16);
        prop_assert_eq!(summary.audio_byte_size, size);
        prop_assert!(recover_unfinished_sessions(root, &db).unwrap().is_empty());
    }

    #[test]
    fn exported_cues_round_trip_extreme_timestamps_and_unicode(
        start in prop_oneof![any::<i64>(), Just(i64::MAX), Just(i64::MIN)],
        extra in 0i64..5000, text in "[a-zA-Z中文😀_ ]{1,90}", marked in any::<bool>()
    ) {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(temp.path()).unwrap();
        db.create_session("one", "会议", "mixed", "completed", "wav", "local", "", 0)
            .unwrap();
        let row = db
            .insert_segment(
                "one",
                start,
                start.saturating_add(extra),
                &text,
                None,
                true,
                marked,
            )
            .unwrap();
        let session = db.get_session("one").unwrap().unwrap();
        let rows = [row];
        let stamp = format_srt_time(start);
        let parts = stamp
            .split([':', ','])
            .map(|num| num.parse::<i64>().unwrap())
            .collect::<Vec<_>>();
        prop_assert_eq!(parts.len(), 4);
        prop_assert_eq!(
            ((parts[0] * 60 + parts[1]) * 60 + parts[2]) * 1000 + parts[3],
            start.max(0)
        );
        prop_assert!(stamp.starts_with(&format_hms(start)));
        for format in ["srt", "txt", "md"] {
            let preview = format_export(&session, &rows, format).unwrap();
            let output = temp.path().join("new").join(format);
            write_export_file(&session, &rows, format, &output).unwrap();
            prop_assert_eq!(fs::read_to_string(output).unwrap(), &preview.content[..]);
            prop_assert_eq!(preview.segment_count, 1);
            prop_assert_eq!(preview.char_count as usize, preview.content.chars().count());
            prop_assert!(preview.content.contains(&text));
            if format == "srt" {
                let end = rows[0].end_ms.max(start.max(0).saturating_add(500));
                let expected = format!("1\n{} --> {}\n{}\n", stamp, format_srt_time(end), text);
                prop_assert_eq!(preview.content, expected);
            } else if format == "md" {
                prop_assert_eq!(preview.content.contains("[书签]"), marked);
            }
        }
    }
}

#[test]
fn cached_frame_peaks_and_partial_boundaries_match_raw_pcm() {
    let temp = tempfile::tempdir().unwrap();

    let mut input = vec![0_i16; 136 * 12_000 + 839];
    let mut expected = Vec::new();
    for i in 0..136 {
        let lo = i * input.len() / 136;
        let hi = (i + 1) * input.len() / 136;
        // Exercise full interior frames, boundary fragments and the final sample.
        let value = if i == 135 {
            i16::MIN
        } else {
            (i as i16 + 1) * 207
        };
        input[match i % 3 {
            0 => hi - 1,
            1 => lo,
            _ => lo + 6000,
        }] = value;
        expected.push(0.08 + f64::from(value.unsigned_abs()) / 32768.0 * 0.88);
    }
    for codec in ["FLAC", "WAV"] {
        let mut writer = SessionAudioWriter::for_codec(temp.path(), "test", codec).unwrap();
        for frame in input.chunks(317) {
            writer.write_i16(frame).unwrap();
        }
        let (path, _, duration) = writer.finalize(temp.path(), "test", codec).unwrap();
        let path = temp.path().join(path);
        assert_eq!(duration, input.len() as i64 / 16);
        assert_eq!(compute_waveform(&path, 136).unwrap(), expected);
        if codec == "WAV" {
            let mut reader = hound::WavReader::open(&path).unwrap();
            assert_eq!(reader.spec().sample_rate, 16000);
            assert!(
                reader
                    .samples::<i16>()
                    .map(Result::unwrap)
                    .eq(input.iter().copied())
            );
        }
        assert!(
            decode_audio_from(&path, 0)
                .unwrap()
                .samples
                .iter()
                .map(|s| (s * 32768.0) as i16)
                .eq(input.iter().copied())
        );
    }
}

#[test]
fn duration_survives_publish_before_the_first_callback_or_during_silence() {
    for codec in ["FLAC", "WAV"] {
        for frames in [0, 1, 15, 16, 1024] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let db = Database::open(root).unwrap();
            let mut writer = SessionAudioWriter::for_codec(root, "test", codec).unwrap();
            if frames > 0 {
                writer.write_i16(&vec![0; frames]).unwrap();
            }
            let (file, _, ms) = writer.finalize(root, "test", codec).unwrap();
            assert_eq!(ms, frames as i64 / 16);
            db.create_session("test", "test", "mic", "recording", codec, "local", &file, 1)
                .unwrap();
            // File has its final name, but the transaction marking it complete never ran.
            assert_eq!(recover_unfinished_sessions(root, &db).unwrap(), ["test"]);
            assert_eq!(
                db.get_session("test").unwrap().unwrap().duration_ms,
                ms,
                "{codec} {frames}"
            );
            let decoded = decode_audio_from(&root.join(file), 0).unwrap();
            assert_eq!(decoded.duration_ms, ms);
            assert_eq!(decoded.samples, vec![0.0; frames.max(1)]);
        }
    }
}

#[test]
#[ignore = "requires independent flac and ffmpeg executables"]
fn external_decoders_preserve_every_pcm_sample() {
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    // One sample either side of the preview, peak and FLAC block boundaries.
    for size in [
        0, 1, 15, 135, 136, 137, 1023, 1024, 1025, 2047, 2048, 2049, 65535, 159_997,
    ] {
        let input: Vec<_> = (0..size).map(|i| (i * 9961 + 7) as i16).collect();
        let mut raw: Vec<_> = input.iter().flat_map(|x| x.to_le_bytes()).collect();
        if size == 0 {
            raw.extend(0_i16.to_le_bytes());
        }
        for codec in ["FLAC", "WAV"] {
            let mut writer = SessionAudioWriter::for_codec(dir.path(), "external", codec).unwrap();
            for chunk in input.chunks(317) {
                writer.write_i16(chunk).unwrap();
            }
            let (file, _, _) = writer.finalize(dir.path(), "external", codec).unwrap();
            let path = dir.path().join(file);
            if codec == "FLAC" {
                assert!(
                    Command::new("flac")
                        .arg("-t")
                        .arg(&path)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            let decoded = Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args(["-f", "s16le", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success(),
                "{}",
                String::from_utf8_lossy(&decoded.stderr)
            );
            assert_eq!(decoded.stdout.len(), raw.len());
            assert!(decoded.stdout == raw, "PCM mismatch in {codec}");
        }
    }
}
