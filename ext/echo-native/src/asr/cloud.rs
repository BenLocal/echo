//! Cloud streaming WebSocket ASR clients.

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use echo_asr_provider::{AudioInput, CloudAsrProvider, CloudAsrSession, CloudSettings, Subtitle};
use serde_json::Value;
use tungstenite::Message;
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use uuid::Uuid;

use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::resampler::f32_to_i16;
use crate::types::CloudTestResultDto;

pub(crate) fn optional_cloud_provider() -> Option<&'static str> {
    echo_asr_provider::providers()
        .first()
        .map(|provider| provider.name())
}

fn resolve_provider(provider: &str) -> Result<Option<&'static dyn CloudAsrProvider>> {
    let optional = echo_asr_provider::provider(provider);
    let builtin = provider.to_ascii_lowercase();
    ensure!(
        optional.is_some() || builtin.contains("funasr") || builtin.contains("deepgram"),
        "此版本不支持所选的云端转写服务"
    );
    Ok(optional)
}

fn configure_provider(
    provider: &dyn CloudAsrProvider,
    endpoint: &str,
    api_key: &str,
    api_secret: &str,
    sample_rate: u32,
) -> Result<Box<dyn CloudAsrSession>> {
    let settings = CloudSettings::from([
        ("endpoint".to_owned(), endpoint.to_owned()),
        ("apiKey".to_owned(), api_key.to_owned()),
        ("apiSecret".to_owned(), api_secret.to_owned()),
    ]);
    provider.configure(&settings, sample_rate)
}

enum WsCommand {
    Pcm(Vec<u8>),
    Finish,
}

/// Streaming cloud WebSocket ASR engine.
pub struct CloudWsAsrEngine {
    provider: String,
    endpoint: String,
    api_key: String,
    api_secret: String,
    sink: AsrSink,
    warn: Arc<dyn Fn(String) + Send + Sync>,
    tx: Option<Sender<WsCommand>>,
    worker: Option<JoinHandle<()>>,
}

impl CloudWsAsrEngine {
    /// Creates a new cloud streaming engine.
    pub fn new(
        provider: String,
        endpoint: String,
        api_key: String,
        api_secret: String,
        sink: AsrSink,
        warn: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Self {
        Self {
            provider,
            endpoint,
            api_key,
            api_secret,
            sink,
            warn,
            tx: None,
            worker: None,
        }
    }
}

impl AsrEngine for CloudWsAsrEngine {
    fn start(&mut self, sample_rate: u32) -> Result<()> {
        let optional = resolve_provider(&self.provider)?;
        let optional_session = optional
            .map(|provider| {
                configure_provider(
                    provider,
                    &self.endpoint,
                    &self.api_key,
                    &self.api_secret,
                    sample_rate,
                )
            })
            .transpose()?;
        let endpoint = normalize_endpoint(&self.provider, &self.endpoint, sample_rate);
        let api_key = self.api_key.clone();
        let provider = self.provider.clone();
        let sink = self.sink.clone();
        let warn = self.warn.clone();

        let (tx, rx) = mpsc::channel::<WsCommand>();
        self.tx = Some(tx);

        let handle = thread::Builder::new()
            .name("echo-cloud-asr".to_owned())
            .spawn(move || {
                let result = match optional_session {
                    Some(session) => run_optional_provider(session, rx, &sink),
                    None => run_ws_loop(&provider, &endpoint, &api_key, sample_rate, rx, &sink),
                };
                if let Err(err) = result {
                    log::warn!("cloud ASR session ended with error: {err}");
                    if optional.is_some() {
                        warn(format!("{provider}失败：{err}"));
                    }
                }
            })?;
        self.worker = Some(handle);
        Ok(())
    }

    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        let Some(tx) = &self.tx else {
            return Ok(());
        };
        let mut i16_buf = Vec::with_capacity(pcm_16k_mono.len());
        f32_to_i16(pcm_16k_mono, &mut i16_buf);
        let bytes: Vec<u8> = i16_buf.iter().flat_map(|&s| s.to_le_bytes()).collect();
        let _ = tx.send(WsCommand::Pcm(bytes));
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WsCommand::Finish);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        Ok(())
    }
}

impl Drop for CloudWsAsrEngine {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn run_optional_provider(
    session: Box<dyn CloudAsrSession>,
    rx: mpsc::Receiver<WsCommand>,
    sink: &AsrSink,
) -> Result<()> {
    session.run(
        &mut || match rx.try_recv() {
            Ok(WsCommand::Pcm(pcm)) => AudioInput::Pcm(pcm),
            Ok(WsCommand::Finish) | Err(mpsc::TryRecvError::Disconnected) => AudioInput::Finish,
            Err(mpsc::TryRecvError::Empty) => AudioInput::Pending,
        },
        &mut |Subtitle {
                  utterance_id,
                  text,
                  start_ms,
                  end_ms,
                  is_final,
              }| {
            sink(if is_final {
                AsrOutput::Final {
                    utterance_id,
                    text,
                    start_ms,
                    end_ms,
                }
            } else {
                AsrOutput::Interim {
                    utterance_id,
                    text,
                    start_ms,
                    end_ms,
                }
            });
        },
    )
}

fn normalize_endpoint(provider: &str, endpoint: &str, sample_rate: u32) -> String {
    let trimmed = endpoint.trim();
    if provider.to_ascii_lowercase().contains("deepgram") {
        if trimmed.is_empty() || trimmed.contains("dashscope.aliyuncs.com") {
            return format!(
                "wss://api.deepgram.com/v1/listen?encoding=linear16&sample_rate={sample_rate}&channels=1&interim_results=true&punctuate=true&language=multi"
            );
        }
        return trimmed.to_owned();
    }
    if trimmed.is_empty() {
        "wss://dashscope.aliyuncs.com/api-ws/v1/inference".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn build_ws_request(
    provider: &str,
    endpoint: &str,
    api_key: &str,
) -> Result<tungstenite::http::Request<()>> {
    let mut req = endpoint
        .into_client_request()
        .with_context(|| format!("invalid WebSocket endpoint URL: {endpoint}"))?;
    let trimmed_key = api_key.trim();
    if !trimmed_key.is_empty() {
        let auth = if provider.to_ascii_lowercase().contains("deepgram") {
            format!("Token {trimmed_key}")
        } else {
            format!("Bearer {trimmed_key}")
        };
        if let Ok(val) = HeaderValue::from_str(&auth) {
            req.headers_mut().insert("Authorization", val);
        }
    }
    Ok(req)
}

fn run_ws_loop(
    provider: &str,
    endpoint: &str,
    api_key: &str,
    sample_rate: u32,
    rx: mpsc::Receiver<WsCommand>,
    sink: &AsrSink,
) -> Result<()> {
    let req = build_ws_request(provider, endpoint, api_key)?;
    let (mut socket, _) = tungstenite::connect(req)
        .with_context(|| format!("failed to connect WebSocket to {endpoint}"))?;

    let is_deepgram = provider.to_ascii_lowercase().contains("deepgram");
    let task_id = Uuid::new_v4().to_string();

    if !is_deepgram {
        let start_msg = serde_json::json!({
            "header": {
                "action": "run-task",
                "task_id": task_id,
                "streaming": "duplex"
            },
            "payload": {
                "task_group": "audio",
                "task": "asr",
                "function": "recognition",
                "model": "paraformer-realtime-v2",
                "parameters": {
                    "format": "pcm",
                    "sample_rate": sample_rate
                },
                "input": {}
            }
        });
        socket.send(Message::Text(start_msg.to_string().into()))?;
    }

    if let tungstenite::stream::MaybeTlsStream::Plain(s) = socket.get_ref() {
        let _ = s.set_read_timeout(Some(Duration::from_millis(20)));
    } else if let tungstenite::stream::MaybeTlsStream::NativeTls(s) = socket.get_ref() {
        let _ = s
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(20)));
    }

    let mut utterance_id = Uuid::new_v4().to_string();
    let mut active_start_ms: i64 = 0;
    let mut sent_samples: u64 = 0;

    loop {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                WsCommand::Pcm(bytes) => {
                    sent_samples += (bytes.len() / 2) as u64;
                    socket.send(Message::Binary(bytes.into()))?;
                }
                WsCommand::Finish => {
                    if is_deepgram {
                        let _ = socket.send(Message::Text("{\"type\":\"CloseStream\"}".into()));
                    } else {
                        let finish_msg = serde_json::json!({
                            "header": {
                                "action": "finish-task",
                                "task_id": task_id,
                                "streaming": "duplex"
                            },
                            "payload": { "input": {} }
                        });
                        let _ = socket.send(Message::Text(finish_msg.to_string().into()));
                    }
                    let _ = socket.close(None);
                    return Ok(());
                }
            }
        }

        match socket.read() {
            Ok(Message::Text(txt)) => {
                if let Some(out) = parse_cloud_message(
                    is_deepgram,
                    &txt,
                    &mut utterance_id,
                    &mut active_start_ms,
                    ((sent_samples * 1000) / (sample_rate as u64)) as i64,
                ) {
                    sink(out);
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => return Err(e.into()),
        }
    }

    Ok(())
}

fn parse_cloud_message(
    is_deepgram: bool,
    raw: &str,
    utterance_id: &mut String,
    active_start_ms: &mut i64,
    fallback_now_ms: i64,
) -> Option<AsrOutput> {
    let v: Value = serde_json::from_str(raw).ok()?;
    if is_deepgram {
        let transcript = v
            .get("channel")?
            .get("alternatives")?
            .get(0)?
            .get("transcript")?
            .as_str()?
            .trim()
            .to_owned();
        if transcript.is_empty() {
            return None;
        }
        let is_final = v.get("is_final").and_then(Value::as_bool).unwrap_or(false);
        let start_s = v.get("start").and_then(Value::as_f64).unwrap_or(0.0);
        let dur_s = v.get("duration").and_then(Value::as_f64).unwrap_or(0.5);
        let start_ms = (start_s * 1000.0).round() as i64;
        let end_ms = ((start_s + dur_s) * 1000.0).round() as i64;
        let id = utterance_id.clone();
        if is_final {
            *utterance_id = Uuid::new_v4().to_string();
            Some(AsrOutput::Final {
                utterance_id: id,
                text: transcript,
                start_ms,
                end_ms,
            })
        } else {
            Some(AsrOutput::Interim {
                utterance_id: id,
                text: transcript,
                start_ms,
                end_ms,
            })
        }
    } else {
        let sentence = v.pointer("/payload/output/sentence")?;
        let text = sentence.get("text")?.as_str()?.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        let begin_ms = sentence
            .get("begin_time")
            .and_then(Value::as_i64)
            .unwrap_or(*active_start_ms);
        let end_ms = sentence
            .get("end_time")
            .and_then(Value::as_i64)
            .unwrap_or(fallback_now_ms.max(begin_ms + 200));
        let sentence_end = sentence
            .get("sentence_end")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let id = utterance_id.clone();
        if sentence_end {
            *utterance_id = Uuid::new_v4().to_string();
            *active_start_ms = end_ms;
            Some(AsrOutput::Final {
                utterance_id: id,
                text,
                start_ms: begin_ms,
                end_ms,
            })
        } else {
            Some(AsrOutput::Interim {
                utterance_id: id,
                text,
                start_ms: begin_ms,
                end_ms,
            })
        }
    }
}

/// Tests WebSocket TLS/handshake connectivity to the configured cloud ASR endpoint.
pub fn test_cloud_connection(
    provider: &str,
    endpoint: &str,
    api_key: &str,
    api_secret: &str,
) -> CloudTestResultDto {
    let started = Instant::now();
    let result = resolve_provider(provider).and_then(|optional| {
        if let Some(optional) = optional {
            return configure_provider(optional, endpoint, api_key, api_secret, 16_000)
                .and_then(|provider| provider.test());
        }
        try_handshake(
            provider,
            &normalize_endpoint(provider, endpoint, 16_000),
            api_key,
        )
    });
    match result {
        Ok(()) => CloudTestResultDto {
            ok: true,
            latency_ms: started.elapsed().as_millis() as u32,
            message: format!("WebSocket 握手成功 ({} ms)", started.elapsed().as_millis()),
        },
        Err(err) => CloudTestResultDto {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u32,
            message: format!("连接失败: {err}"),
        },
    }
}

fn try_handshake(provider: &str, url: &str, api_key: &str) -> Result<()> {
    let parsed = url::Url::parse(url).context("URL 格式无效")?;
    if parsed.scheme() != "ws" && parsed.scheme() != "wss" {
        bail!("WebSocket 地址必须以 ws:// 或 wss:// 开头");
    }
    let req = build_ws_request(provider, url, api_key)?;
    let (mut socket, _) = tungstenite::connect(req)?;
    let _ = socket.close(None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_provider_is_rejected_before_connecting() {
        let result = test_cloud_connection("unavailable local provider", "invalid-url", "", "");
        assert!(!result.ok);
        assert!(result.message.contains("此版本不支持"));
    }

    #[cfg(echo_iflytek)]
    #[test]
    fn registers_the_local_plugin_and_routes_its_configuration() {
        crate::asr::init_cloud_plugins().unwrap();
        assert_eq!(optional_cloud_provider(), Some("讯飞转写"));
        let result = test_cloud_connection("讯飞转写", "invalid-url", "", "");
        assert!(!result.ok);
        assert!(result.message.contains("讯飞"));
    }
}
