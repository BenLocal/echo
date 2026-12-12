//! Compare the streaming Sherpa ONNX output of two models on real speech.
//! Run via verification/gtcrn.py --audio ... with mono PCM16 test files.
use anyhow::{Context, Result, ensure};
use sherpa_onnx::{
    OfflineSpeechDenoiserGtcrnModelConfig, OfflineSpeechDenoiserModelConfig, OnlineSpeechDenoiser,
    OnlineSpeechDenoiserConfig,
};

fn denoiser(path: &str) -> Result<OnlineSpeechDenoiser> {
    OnlineSpeechDenoiser::create(&OnlineSpeechDenoiserConfig {
        model: OfflineSpeechDenoiserModelConfig {
            gtcrn: OfflineSpeechDenoiserGtcrnModelConfig {
                model: Some(path.into()),
            },
            num_threads: 1,
            ..Default::default()
        },
    })
    .with_context(|| format!("Cannot load {path}"))
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        args.len() >= 3,
        "expected two ONNX paths and at least one WAV path"
    );
    let models = [denoiser(&args[0])?, denoiser(&args[1])?];
    let mut total = 0;
    for path in &args[2..] {
        let mut file = hound::WavReader::open(path)?;
        let spec = file.spec();
        ensure!(
            spec.channels == 1 && spec.sample_rate == 16000 && spec.bits_per_sample == 16,
            "{path} must be mono PCM16 at 16 kHz"
        );
        let pcm = file
            .samples::<i16>()
            .map(|s| s.map(|v| f32::from(v) / 32768.0))
            .collect::<hound::Result<Vec<_>>>()?;
        ensure!(!pcm.is_empty(), "{path} is empty");
        for size in [160, 377, 4096] {
            let mut offset = 0;
            for block in pcm.chunks(size).chain([&[][..]]) {
                let [before, after] = models.each_ref().map(|model| {
                    if block.is_empty() {
                        model.flush().samples
                    } else {
                        model.run(block, 16000).samples
                    }
                });
                ensure!(
                    bytemuck::cast_slice::<_, u32>(&before)
                        == bytemuck::cast_slice::<_, u32>(&after),
                    "{path} differs at block starting at output {offset}, chunk size {size}"
                );
                offset += before.len();
            }
            ensure!(
                offset == pcm.len(),
                "{path} got {offset} samples for {} inputs",
                pcm.len()
            );
            for model in &models {
                model.reset();
            }
            total += offset;
        }
        println!("{path} {} samples x 3 exact", pcm.len());
    }
    println!("{total} samples verified");
    Ok(())
}
