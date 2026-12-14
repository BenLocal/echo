//! Replay 48 kHz stereo input, drain the production DSP and seal a real archive.
//! Arguments: seconds, effects (plain/agc/aec/full), codec, optional output folder.
//! ECHO_TEST_WAV supplies mono 16 kHz PCM16 speech. ECHO_PACED=1 follows wall time.
use anyhow::{Result, ensure};
use echo_native::audio::{resampler, writer::SessionAudioWriter};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../src/audio/denoise.rs"]
mod denoise;
#[path = "../src/audio/echo_cancel.rs"]
mod echo_cancel;
#[allow(dead_code)]
#[path = "../src/audio/mixer.rs"]
mod mixer;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let seconds: usize = args[1].parse()?;
    let mode = args[2].as_str();
    let codec = &args[3];
    ensure!(matches!(mode, "plain" | "agc" | "aec" | "full") && (1..=86400).contains(&seconds));
    let tmp = tempfile::tempdir()?;
    let dir = args
        .get(4)
        .map(PathBuf::from)
        .unwrap_or_else(|| tmp.path().into());
    let paced = std::env::var("ECHO_PACED").as_deref() == Ok("1");
    let mut writer = SessionAudioWriter::for_codec(&dir, "replay", codec)?;
    let mut filter = (mode == "full")
        .then(denoise::MicDenoiser::new)
        .transpose()?;
    let mut echo = matches!(mode, "aec" | "full").then(echo_cancel::EchoCanceller::new);
    let mut mixer = mixer::Mixer::new(mixer::MixSettings {
        auto_gain: mode != "plain",
        mic: 100,
        system: 100,
    });
    let mut resampler = resampler::MonoResampler::new(48000, 2);
    let speech = std::env::var_os("ECHO_TEST_WAV")
        .map(|p| -> Result<Vec<f32>> {
            let mut reader = hound::WavReader::open(p)?;
            let s = reader.spec();
            ensure!(s.channels == 1 && s.sample_rate == 16000 && s.bits_per_sample == 16);
            Ok(reader
                .samples::<i16>()
                .map(|x| x.map(|v| v as f32 / 32768.))
                .collect::<hound::Result<_>>()?)
        })
        .transpose()?;
    // Two seconds each of silence, near speech, echo only, double talk and music/noise.
    let mut seed = 42u32;
    let mut frames = Vec::new();
    for i in 0..1000 {
        let mut mic = [0.; 960];
        let mut render = [0i16; 160];
        for j in 0..160 {
            let n = i * 160 + j;
            let t = n as f32 / 16000.;
            let far = |t: f32| {
                if t >= 4. {
                    0.1 * ((t * 1700.).sin() + (t * 2720.).sin())
                } else {
                    0.
                }
            };
            let near = match i / 200 {
                1 | 3 => 0.15 * (t * 1200.).sin(),
                4 => {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed as i32) as f32 * 1e-11
                }
                _ => 0.,
            };
            let sample = if let Some(v) = &speech {
                v.get(n).copied().unwrap_or_default()
            } else {
                render[j] = (32767. * far(t)) as i16;
                near + 0.4 * far(t - 0.04)
            };
            mic[j * 6..j * 6 + 6].fill(sample);
        }
        frames.push((mic, render));
    }
    let mut timings = Vec::with_capacity(6000);
    let mut pcm = Vec::with_capacity(2048);
    let mut count = 0;
    let mut clipped = 0;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut save = |out: Vec<f32>| -> Result<()> {
        ensure!(out.iter().all(|s| s.is_finite() && s.abs() <= 0.94001));
        pcm.clear();
        resampler::f32_to_i16(&out, &mut pcm);
        clipped += pcm.iter().filter(|v| v.unsigned_abs() >= 32767).count();
        count += pcm.len();
        hash.update(bytemuck::cast_slice(&pcm));
        writer.write_i16(&pcm)
    };
    let mut mix_frame = |mic: Vec<f32>, system: Vec<i16>| {
        let mixed = denoise::denoise_and_mix(filter.as_mut(), &mut mixer, &mic, &system);
        save(mixed)
    };
    let start = Instant::now();
    let mut late = 0;
    for (i, (input, render)) in frames.iter().cycle().take(seconds * 100).enumerate() {
        if paced {
            let due = start + Duration::from_millis(i as u64 * 10);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            late += usize::from(due.elapsed() >= Duration::from_millis(10));
        }
        let now = Instant::now();
        let mut mic = Vec::with_capacity(160);
        resampler.push_interleaved(input, &mut mic);
        let (mic, system) = match echo.as_mut() {
            Some(e) => e.process(&mic, render),
            None => (mic, render.to_vec()),
        };
        mix_frame(mic, system)?;
        timings.push(now.elapsed().as_nanos() as u64);
        if timings.len() == 6000 || i + 1 == seconds * 100 {
            timings.sort_unstable();
            let p = |q: usize| timings[(timings.len() * q).div_ceil(100) - 1];
            println!(
                "frames={} p50_ns={} p95_ns={} p99_ns={} max_ns={} late={late}",
                i + 1,
                p(50),
                p(95),
                p(99),
                timings.last().unwrap()
            );
            timings.clear();
        }
    }
    if let Some(mut e) = echo {
        let (mic, system) = e.flush();
        mix_frame(mic, system)?;
    }
    if let Some(mut f) = filter {
        let (m, s) = f.flush();
        save(mixer.process(&m, s))?;
    }
    save(mixer.flush())?;
    let (_, bytes, ms) = writer.finalize(&dir, "replay", codec)?;
    ensure!(count == seconds * 16000 && ms == seconds as i64 * 1000 && clipped == 0);
    println!(
        "elapsed_us={} samples={count} clipped={clipped} bytes={bytes} {:?}",
        start.elapsed().as_micros(),
        hash.finish()
    );
    Ok(())
}
