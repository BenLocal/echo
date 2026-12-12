//! Compare streaming audio against independent whole-buffer reference calculations.
use std::sync::Arc;

use echo_native::audio::resampler::{MonoResampler, TARGET_SAMPLE_RATE, f32_to_i16};
use echo_native::audio::writer::{write_flac_i16, write_wav_i16};
use echo_native::player::{PlayerController, compute_waveform, decode_audio_from};
use proptest::prelude::*;

mod support;

fn fixture(n: usize, seed: u32) -> Vec<i16> {
    (0..n)
        .map(|i| ((i as u32 ^ seed).wrapping_mul(214013).rotate_left(13) >> 16) as i16)
        .collect()
}

proptest! {
    #![proptest_config(support::cases(32))]

    #[test]
    fn packet_seek_and_peaks_match_original_pcm(
        frames in 1..36_000usize, seed in any::<u32>(),
        rate in prop::sample::select(vec![8_000, 16_000, 44_100, 48_000]),
        bins in 0..216usize,
        offsets in prop::collection::vec(-10i64..4_500, 1..12)
    ) {
        let root = tempfile::tempdir().unwrap();
        let pcm = fixture(frames, seed);
        let duration = frames as i64 * 1000 / i64::from(rate);
        for ext in ["wav", "flac"] {
            let path = root.path().join(format!("sample.{ext}"));
            if ext == "wav" {
                write_wav_i16(&path, &pcm, rate).unwrap();
            } else {
                write_flac_i16(&path, &pcm, rate).unwrap();
            }
            for ms in [0, duration / 2, duration, duration + 1, i64::MAX]
                .into_iter()
                .chain(offsets.iter().copied())
            {
                let decoded = decode_audio_from(&path, ms).unwrap();
                let from =
                    ((ms.max(0) as u128 * u128::from(rate) / 1000).min(frames as u128)) as usize;
                prop_assert_eq!(decoded.duration_ms, duration);
                prop_assert_eq!(
                    decoded.samples.len(),
                    frames - from,
                    "{} seek {}ms",
                    ext,
                    ms
                );
                prop_assert!(
                    decoded
                        .samples
                        .iter()
                        .zip(&pcm[from..])
                        .all(|(s, p)| *s == *p as f32 / 32768.0)
                );
            }
            if ext == "flac" && frames >= 136 {
                let preview = compute_waveform(&path, 136).unwrap();
                let file = std::fs::read(&path).unwrap();
                prop_assert_eq!(&file[46..51], b"EcHo\x01");
                // Model an older file with just the last STREAMINFO block.
                let mut old = file[..42].to_vec();
                old[4] = 0x80;
                old.extend_from_slice(&file[51 + 136 * 2..]);
                let legacy = root.path().join("old.flac");
                std::fs::write(&legacy, &old).unwrap();
                prop_assert_eq!(&preview, &compute_waveform(&legacy, 136).unwrap());
                let mut damaged = file;
                damaged[51..53].fill(0xff);
                std::fs::write(&legacy, &damaged).unwrap();
                prop_assert_eq!(&preview, &compute_waveform(&legacy, 136).unwrap());
            }
            if ext == "wav" && frames >= 136 {
                let mut file = std::fs::read(&path).unwrap();
                prop_assert_eq!(&file[36..40], b"EcHo");
                let preview = compute_waveform(&path, 136).unwrap();
                let old = root.path().join("legacy.wav");
                file[44] += 1; // Unrecognized EcHo version.
                std::fs::write(&old, &file).unwrap();
                prop_assert_eq!(&preview, &compute_waveform(&old, 136).unwrap());
                file.drain(36..318);
                let size = (file.len() as u32 - 8).to_le_bytes();
                file[4..8].copy_from_slice(&size);
                std::fs::write(&old, &file).unwrap();
                prop_assert_eq!(&preview, &compute_waveform(&old, 136).unwrap());
            }
            let bars = compute_waveform(&path, bins).unwrap();
            let bins = bins.max(1);
            prop_assert_eq!(bars.len(), bins);
            for (i, bar) in bars.iter().enumerate() {
                let (lo, hi) = if frames < bins {
                    (i.min(frames), (i + 1).min(frames))
                } else {
                    (frames * i / bins, frames * (i + 1) / bins)
                };
                let expected = pcm[lo..hi]
                    .iter()
                    .map(|x| x.unsigned_abs())
                    .max()
                    .map_or(0.10, |p| 0.08 + 0.88 * f64::from(p) / 32768.0);
                prop_assert_eq!(*bar, expected);
            }
        }
    }

    #[test]
    fn resampling_is_independent_of_callback_boundaries(
        channels in 1usize..=6, frames in 1usize..800, seed in any::<u32>(),
        rate in prop::sample::select(vec![8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 96_000, 192_000]),
        block in 1usize..65
    ) {
        let input: Vec<_> = fixture(frames * channels, seed)
            .into_iter()
            .map(|x| x as f32 / 32768.0)
            .collect();
        let mut resampler = MonoResampler::new(rate, channels);
        let mut actual = Vec::new();
        for chunk in input.chunks(block * channels) {
            resampler.push_interleaved(chunk, &mut actual);
            resampler.push_interleaved(&[], &mut actual);
        }
        let mono: Vec<_> = input
            .chunks_exact(channels)
            .map(|xs| xs.iter().sum::<f32>() / channels as f32)
            .collect();
        let target = TARGET_SAMPLE_RATE as usize;
        prop_assert_eq!(actual.len(), 1 + (frames - 1) * target / rate as usize);
        for (i, &sample) in actual.iter().enumerate() {
            let p = i * rate as usize;
            let left = mono[p / target];
            let right = mono[(p / target + 1).min(frames - 1)];
            let expected = left + (right - left) * ((p % target) as f32 / target as f32);
            prop_assert!((sample - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn volume_and_pcm_are_bounded(values in prop::collection::vec(any::<f32>(),0..50)) {
        let player = PlayerController::new(Arc::new(|_| {}));
        let mut pcm = vec![1];
        f32_to_i16(&values, &mut pcm);
        prop_assert_eq!(pcm.len(), values.len() + 1);
        prop_assert_eq!(pcm[0], 1);
        for (&x, &int) in values.iter().zip(&pcm[1..]) {
            player.set_volume(x as f64);
            prop_assert!((0.0..=1.5).contains(&player.volume()));
            prop_assert!(int >= -32767);
            if x.is_finite() {
                prop_assert!((int as f32 / 32767.0 - x.clamp(-1.0, 1.0)).abs() < 0.000016);
            }
        }
    }
}

#[test]
fn last_sample_and_replacement_are_visible_in_the_preview() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sample.wav");
    let player = PlayerController::new(Arc::new(|_| {}));
    let mut pcm = vec![0; 137];
    pcm[136] = i16::MIN;
    write_wav_i16(&path, &pcm, 16000).unwrap();
    assert_eq!(player.waveform(&path, 136).unwrap()[135], 0.96);
    write_wav_i16(&path, &[0; 138], 16000).unwrap();
    assert_eq!(player.waveform(&path, 136).unwrap()[135], 0.08);
    std::fs::remove_file(&path).unwrap();
    assert!(player.waveform(&path, 136).is_err());
}

#[test]
fn archive_previews_survive_restart_validate_and_follow_the_recording() {
    use echo_native::db::Database;
    use rusqlite::Connection;
    use std::fs;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("one.wav");
    let make = |value: i16| {
        let mut w = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..4096 {
            w.write_sample(value).unwrap();
        }
        w.finalize().unwrap();
    };
    make(1252);
    let original = fs::read(&path).unwrap();
    let expected = compute_waveform(&path, 136).unwrap();
    let db = Database::open(root.path()).unwrap();
    db.create_session(
        "one",
        "old",
        "mic",
        "completed",
        "WAV",
        "local",
        "one.wav",
        1,
    )
    .unwrap();
    let observer = Connection::open(root.path().join("echo.db")).unwrap();
    observer
        .execute_batch(
            "CREATE TABLE cache_log(written INTEGER);
         CREATE TRIGGER count_cache AFTER INSERT ON waveform_cache BEGIN
             INSERT INTO cache_log VALUES(1);
         END;",
        )
        .unwrap();
    let writes = || {
        observer
            .query_row("SELECT COUNT(*) FROM cache_log", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let player = || PlayerController::new(Arc::new(|_| {}));
    let load = |p: &PlayerController, db: &Database, bins| {
        p.archive_waveform(&path, bins, Some((db, "one"))).unwrap()
    };
    assert_eq!(load(&player(), &db, 136), expected);
    assert_eq!(writes(), 1);
    drop(db);
    let db = Database::open(root.path()).unwrap();
    assert_eq!(load(&player(), &db, 136), expected);
    assert_eq!(
        load(&player(), &db, 39),
        compute_waveform(&path, 39).unwrap()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(writes(), 1);
    for blob in [vec![0; 3], vec![255; 136 * 8]] {
        observer
            .execute("UPDATE waveform_cache SET peaks=?1", [blob])
            .unwrap();
        assert_eq!(load(&player(), &db, 136), expected);
    }
    let current = player();
    assert_eq!(load(&current, &db, 136), expected);
    assert_eq!(writes(), 3);
    let time = path.metadata().unwrap().modified().unwrap();
    fs::remove_file(&path).unwrap();
    make(0);
    assert_eq!(path.metadata().unwrap().len(), original.len() as u64);
    // A file copied in to replace the original can retain the same mtime.
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    #[cfg(unix)]
    file.set_modified(time).unwrap();
    #[cfg(not(unix))]
    file.set_modified(time + std::time::Duration::from_secs(2))
        .unwrap();
    drop(file);
    assert_eq!(load(&current, &db, 136), vec![0.08; 136]);
    assert_eq!(load(&player(), &db, 136), vec![0.08; 136]);
    assert_eq!(writes(), 4);
    db.delete_session("one").unwrap();
    let left: i64 = observer
        .query_row("SELECT COUNT(*) FROM waveform_cache", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
    write_wav_i16(&path, &[0; 4096], 16_000).unwrap();
    db.create_session(
        "one",
        "new",
        "mic",
        "completed",
        "WAV",
        "local",
        "one.wav",
        2,
    )
    .unwrap();
    assert_eq!(load(&player(), &db, 136), vec![0.08; 136]);
    assert_eq!(writes(), 4);
}
