//! Pin the individual INT8 files so progress and verification do not depend
//! on HTTP Content-Length or a multi-gigabyte release archive.
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use ring::digest::{Context as Hash, SHA256};

struct Asset {
    name: &'static str,
    url: &'static str,
    bytes: u64,
    sha256: &'static str,
}

const SV: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07";
const PF: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-streaming-paraformer-bilingual-zh-en/resolve/8e40c43232a1c5c66c82111efc5820d3accca11b";
const SENSEVOICE: &[Asset] = &[
    Asset {
        name: "tokens.txt",
        url: SV,
        bytes: 315894,
        sha256: "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc",
    },
    Asset {
        name: "silero_vad.onnx",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models",
        bytes: 643854,
        sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    },
    Asset {
        name: "model.int8.onnx",
        url: SV,
        bytes: 239233841,
        sha256: "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51",
    },
];
const PARAFORMER: &[Asset] = &[
    Asset {
        name: "tokens.txt",
        url: PF,
        bytes: 75756,
        sha256: "59aba8873a2ed1e122c25fee421e25f283b63290efbde85c1f01a853d83cb6e6",
    },
    Asset {
        name: "decoder.int8.onnx",
        url: PF,
        bytes: 71664561,
        sha256: "f3cca9f77bb9d93c8fcbfb63ae617b6b1ee96818df3aa3b151c40658fe38594f",
    },
    Asset {
        name: "encoder.int8.onnx",
        url: PF,
        bytes: 165462184,
        sha256: "81a70226a8934e6ed92aa1d4fc486b428b5398e2f2619ed4897b7294cab90e9a",
    },
];

pub(super) fn size_label(id: &str) -> String {
    let files = if id == "sensevoice" {
        SENSEVOICE
    } else {
        PARAFORMER
    };
    let bytes: u64 = files.iter().map(|file| file.bytes).sum();
    format!("{:.0} MB", bytes as f64 / 1048576.0)
}

pub(crate) fn download(data: &Path, id: &str, progress: impl FnMut(u64, u64)) -> Result<()> {
    let (folder, prefix, files) = match id {
        "sensevoice" => (super::SV_DIR, "sherpa-onnx-sense-voice", SENSEVOICE),
        "paraformer" => (
            super::PF_DIR,
            "sherpa-onnx-streaming-paraformer",
            PARAFORMER,
        ),
        _ => anyhow::bail!("未知的本地模型"),
    };
    if super::list_local_models(data, id)
        .iter()
        .any(|m| m.active && m.downloaded)
    {
        return Ok(());
    }
    let root = data.join("models");
    std::fs::create_dir_all(&root).context("无法创建模型目录")?;
    let mut dest = root.join(folder);
    if dest.exists() {
        // Leave a user's incomplete manual installation untouched.
        dest = root.join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
    }
    let agent = ureq::AgentBuilder::new()
        .https_only(true)
        .try_proxy_from_env(true)
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    install(
        &dest,
        files,
        |file| {
            let url = format!("{}/{}", file.url, file.name);
            let response = agent.get(&url).call().map_err(|e| match e {
                ureq::Error::Status(code, _) => {
                    anyhow::anyhow!("下载 {} 失败（HTTP {code}）", file.name)
                }
                ureq::Error::Transport(t) => {
                    anyhow::anyhow!("无法连接下载源，请检查网络（{}）", t.kind())
                }
            })?;
            Ok(response.into_reader())
        },
        progress,
    )
}

fn install<R: Read>(
    dest: &Path,
    files: &[Asset],
    mut open: impl FnMut(&Asset) -> Result<R>,
    mut progress: impl FnMut(u64, u64),
) -> Result<()> {
    let staging = tempfile::tempdir_in(dest.parent().context("无效模型路径")?)
        .context("无法创建下载临时目录")?;
    let total = files.iter().map(|f| f.bytes).sum::<u64>();
    let mut done = 0;
    let mut last = 0;
    let mut buf = vec![0u8; 64 * 1024];
    for file in files {
        let mut input = open(file)?;
        let mut output =
            std::fs::File::create(staging.path().join(file.name)).context("无法创建模型文件")?;
        let mut hash = Hash::new(&SHA256);
        let end = done + file.bytes;
        loop {
            let n = input.read(&mut buf).context("下载中断，请检查网络后重试")?;
            if n == 0 {
                break;
            }
            done += n as u64;
            ensure!(done <= end, "{} 文件大小异常", file.name);
            output
                .write_all(&buf[..n])
                .context("无法写入模型，请检查可用磁盘空间")?;
            hash.update(&buf[..n]);
            if done - last >= 512 * 1024 || done == end {
                progress(done, total);
                last = done;
            }
        }
        let digest = hash
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        ensure!(
            done == end && digest == file.sha256,
            "{} 校验失败，请重新下载",
            file.name
        );
    }
    std::fs::rename(staging.path(), dest).context("无法安装模型，请检查目录权限")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn fixture(name: &'static str) -> Asset {
        Asset {
            name,
            url: "",
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        }
    }

    #[test]
    fn bad_file_leaves_no_partial_model_and_retry_publishes_all_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dest = dir.path().join(super::super::SV_DIR);
        let files = [
            fixture("tokens.txt"),
            fixture("silero_vad.onnx"),
            fixture("model.int8.onnx"),
        ];
        for bad in [b"ab".as_slice(), b"abd", b"abcd"] {
            let result = install(
                &dest,
                &files,
                |file| {
                    Ok(if file.name == "model.int8.onnx" {
                        bad
                    } else {
                        b"abc"
                    })
                },
                |_, _| assert!(!dest.exists()),
            );
            assert!(result.is_err());
            assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        }
        let mut events = Vec::new();
        install(
            &dest,
            &files,
            |_| Ok(b"abc".as_slice()),
            |done, total| {
                assert!(!dest.exists());
                events.push((done, total));
            },
        )?;
        assert_eq!(events, [(3, 9), (6, 9), (9, 9)]);
        let assets = super::super::resolve_sensevoice_in(vec![dir.path().to_owned()]).unwrap();
        assert_eq!(std::fs::read(assets.model)?, b"abc");
        Ok(())
    }

    #[test]
    fn only_known_models_can_start_a_download() {
        let dir = tempfile::tempdir().unwrap();
        assert!(download(dir.path(), "../unknown", |_, _| panic!()).is_err());
        assert!(!dir.path().join("models").exists());
    }
}
