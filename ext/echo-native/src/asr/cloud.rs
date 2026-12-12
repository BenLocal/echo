//! Cloud streaming WebSocket ASR clients.

use super::{queue, worker::Worker};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use echo_asr_provider::{AudioInput, CloudAsrProvider, CloudAsrSession, CloudSettings, Subtitle};
use serde_json::Value;
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::{Message, stream::MaybeTlsStream};
use uuid::Uuid;

use crate::asr::{AsrEngine, AsrOutput, AsrSink};
use crate::audio::resampler::f32_to_i16;
use crate::audio::writer::pcm_bytes;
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

/// Streaming cloud WebSocket ASR engine.
pub struct CloudWsAsrEngine {
    provider: String,
    endpoint: String,
    api_key: String,
    api_secret: String,
    sink: AsrSink,
    warn: Arc<dyn Fn(String) + Send + Sync>,
    worker: Worker<u8>,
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
            worker: Worker::default(),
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

        self.worker.start("echo-cloud-asr", move |rx| {
            let result = match optional_session {
                Some(session) => run_optional_provider(session, rx, &sink),
                None => run_ws_loop(&provider, &endpoint, &api_key, sample_rate, rx, &sink),
            };
            if let Err(err) = result {
                log::warn!("cloud ASR session ended with error: {err}");
                if optional.is_some() {
                    warn(format!("{provider}失败：{err}"));
                } else {
                    warn(format!("{provider} 转写连接已中断，请检查服务配置和网络"));
                }
            }
            Ok(())
        })
    }

    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> Result<()> {
        let mut pcm = Vec::with_capacity(pcm_16k_mono.len());
        f32_to_i16(pcm_16k_mono, &mut pcm);
        self.push_recorded(Vec::new(), &pcm)
    }

    fn push_recorded(&mut self, _samples: Vec<f32>, pcm: &[i16]) -> Result<()> {
        // A disconnected reader reports its own provider-specific warning.
        match self.worker.send(&pcm_bytes(pcm)) {
            Err(err) if err.kind() != std::io::ErrorKind::BrokenPipe => Err(err.into()),
            _ => Ok(()),
        }
    }

    fn finish(&mut self) -> Result<()> {
        self.worker.finish()
    }
}

fn next_audio(rx: &mut queue::Receiver<u8>) -> std::io::Result<AudioInput> {
    // Limit a message to 100 ms of mono 16 kHz signed little-endian PCM.
    let mut bytes = Vec::new();
    Ok(if !rx.read(&mut bytes, 3200, false)? {
        AudioInput::Finish
    } else if bytes.is_empty() {
        AudioInput::Pending
    } else {
        AudioInput::Pcm(bytes)
    })
}

fn run_optional_provider(
    session: Box<dyn CloudAsrSession>,
    mut rx: queue::Receiver<u8>,
    sink: &AsrSink,
) -> Result<()> {
    // The plugin's callback cannot propagate I/O errors. End input, let the
    // plugin flush the accepted prefix, then surface the first read failure.
    let mut failure = None;
    session.run(
        &mut || {
            if failure.is_some() {
                return AudioInput::Finish;
            }
            next_audio(&mut rx).unwrap_or_else(|err| {
                failure = Some(err);
                AudioInput::Finish
            })
        },
        &mut |line| sink(line.into()),
    )?;
    failure.map_or(Ok(()), |err| Err(err.into()))
}

impl From<Subtitle> for AsrOutput {
    fn from(line: Subtitle) -> Self {
        let Subtitle {
            utterance_id,
            text,
            start_ms,
            end_ms,
            is_final,
        } = line;
        let start_ms = start_ms.max(0);
        let end_ms = end_ms.max(start_ms);
        if is_final {
            Self::Final {
                utterance_id,
                text,
                start_ms,
                end_ms,
            }
        } else {
            Self::Interim {
                utterance_id,
                text,
                start_ms,
                end_ms,
            }
        }
    }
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

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

// Configure the transport before the HTTP upgrade. A peer can accept TCP and
// never complete the handshake, while recording stop waits for this thread.
fn open_socket(
    provider: &str,
    endpoint: &str,
    mut key: &str,
    timeout: Duration,
) -> Result<tungstenite::WebSocket<MaybeTlsStream<TcpStream>>> {
    let mut url = url::Url::parse(endpoint).context("URL 格式无效")?;
    let mut redirects = 0;
    loop {
        ensure!(
            matches!(url.scheme(), "ws" | "wss"),
            "WebSocket 地址必须以 ws:// 或 wss:// 开头"
        );
        let mut req = url.as_str().into_client_request()?;
        if !key.trim().is_empty() {
            let scheme = if provider.to_ascii_lowercase().contains("deepgram") {
                "Token"
            } else {
                "Bearer"
            };
            req.headers_mut().insert(
                "Authorization",
                HeaderValue::from_str(&format!("{scheme} {}", key.trim()))?,
            );
        }
        let stream = url
            .socket_addrs(|| None)?
            .iter()
            .find_map(|addr| TcpStream::connect_timeout(addr, timeout).ok())
            .context("无法连接转写服务")?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        match tungstenite::client_tls(req, stream) {
            Ok((socket, _)) => return Ok(socket),
            Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(reply)))
                if reply.status().is_redirection() && redirects < 3 =>
            {
                redirects += 1;
                let location = reply.headers().get("location").context("缺少重定向地址")?;
                let next = url.join(location.to_str()?)?;
                ensure!(
                    url.scheme() != "wss" || next.scheme() == "wss",
                    "拒绝不安全的重定向"
                );
                if url.origin() != next.origin() {
                    key = "";
                }
                url = next;
            }
            Err(err) => bail!("WebSocket 握手失败：{err}"),
        }
    }
}

fn run_ws_loop(
    provider: &str,
    endpoint: &str,
    api_key: &str,
    sample_rate: u32,
    mut rx: queue::Receiver<u8>,
    sink: &AsrSink,
) -> Result<()> {
    let mut socket = open_socket(provider, endpoint, api_key, CONNECT_TIMEOUT)?;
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

    let transport = match socket.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::NativeTls(s) => s.get_ref(),
        _ => bail!("unknown WebSocket transport"),
    };
    transport.set_read_timeout(Some(Duration::from_millis(20)))?;
    transport.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut close_by = None;
    let mut utterance_id = Uuid::new_v4().to_string();
    let mut active_start_ms: i64 = 0;
    let mut sent_samples: u64 = 0;

    loop {
        // Closing the audio sender marks end of input. The server may still
        // have one or more final hypotheses to send before closing the socket.
        if close_by.is_some_and(|deadline| Instant::now() >= deadline) {
            let _ = socket.close(None);
            bail!("timed out waiting for final cloud transcription");
        }
        // Read responses even when a slow socket has accumulated a backlog.
        for _ in 0..8 {
            if close_by.is_some() {
                break;
            }
            match next_audio(&mut rx)? {
                AudioInput::Pending => break,
                AudioInput::Pcm(bytes) => {
                    sent_samples += (bytes.len() / 2) as u64;
                    socket.send(Message::Binary(bytes.into()))?;
                }
                AudioInput::Finish => {
                    let finish = if is_deepgram {
                        serde_json::json!({"type":"CloseStream"})
                    } else {
                        serde_json::json!({
                            "header":{"action":"finish-task","task_id":task_id,"streaming":"duplex"},
                            "payload":{"input":{}}
                        })
                    };
                    socket.send(Message::Text(finish.to_string().into()))?;
                    close_by = Some(Instant::now() + Duration::from_secs(2));
                }
            }
        }

        match socket.read() {
            Ok(Message::Text(txt)) => {
                let Ok(value) = serde_json::from_str::<Value>(&txt) else {
                    continue;
                };
                if close_by.is_some()
                    && (value["header"]["event"] == "task-finished" || value["type"] == "Metadata")
                {
                    let _ = socket.close(None);
                    break;
                }
                if let Some(out) = parse_cloud_message(
                    is_deepgram,
                    &value,
                    &mut utterance_id,
                    &mut active_start_ms,
                    crate::audio::frames::frames_to_ms(sent_samples, sample_rate),
                ) {
                    sink(out);
                }
            }
            Ok(Message::Close(_)) if close_by.is_some() => break,
            Ok(Message::Close(_)) => bail!("cloud connection closed before end of input"),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
    }

    Ok(())
}

fn parse_cloud_message(
    is_deepgram: bool,
    v: &Value,
    utterance_id: &mut String,
    active_start_ms: &mut i64,
    fallback_now_ms: i64,
) -> Option<AsrOutput> {
    let (text, start_ms, end_ms, is_final) = if is_deepgram {
        let start = v["start"].as_f64().unwrap_or(0.0);
        let duration = v["duration"].as_f64().unwrap_or(0.5);
        (
            v.pointer("/channel/alternatives/0/transcript")?.as_str()?,
            (start * 1000.0).round() as i64,
            ((start + duration) * 1000.0).round() as i64,
            v["is_final"].as_bool().unwrap_or(false),
        )
    } else {
        let sentence = v.pointer("/payload/output/sentence")?;
        let start = sentence["begin_time"].as_i64().unwrap_or(*active_start_ms);
        (
            sentence["text"].as_str()?,
            start,
            sentence["end_time"]
                .as_i64()
                .unwrap_or_else(|| fallback_now_ms.max(start.saturating_add(200))),
            sentence["sentence_end"].as_bool().unwrap_or(false),
        )
    };
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let id = if is_final {
        *active_start_ms = end_ms.max(start_ms).max(0);
        std::mem::replace(utterance_id, Uuid::new_v4().to_string())
    } else {
        utterance_id.clone()
    };
    Some(
        Subtitle {
            utterance_id: id,
            text: text.to_owned(),
            start_ms,
            end_ms,
            is_final,
        }
        .into(),
    )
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
        let url = normalize_endpoint(provider, endpoint, 16_000);
        let mut socket = open_socket(provider, &url, api_key, CONNECT_TIMEOUT)?;
        let _ = socket.close(None);
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::thread;

    #[test]
    fn redirects_refresh_the_request_without_forwarding_keys_to_other_origins() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        for same_origin in [false, true] {
            let entry = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let url = format!("ws://{}/start", entry.local_addr().unwrap());
            let peer = thread::spawn(move || {
                let (mut stream, _) = entry.accept().unwrap();
                let dest = if same_origin {
                    entry
                } else {
                    TcpListener::bind(("127.0.0.1", 0)).unwrap()
                };
                let location = if same_origin {
                    "/next".to_owned()
                } else {
                    format!("ws://{}/next", dest.local_addr().unwrap())
                };
                let headers = |stream: &TcpStream| {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    BufReader::new(stream)
                        .lines()
                        .map(Result::unwrap)
                        .take_while(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n")
                        .to_lowercase()
                };
                assert!(headers(&stream).contains("authorization: token demo"));
                write!(stream, "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n").unwrap();
                drop(stream);
                let (mut next, _) = dest.accept().unwrap();
                let request = headers(&next);
                assert!(request.starts_with("get /next "));
                assert_eq!(request.contains("authorization: token demo"), same_origin);
                next.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            });
            let error =
                open_socket("Deepgram WS", &url, "demo", Duration::from_secs(1)).unwrap_err();
            assert!(error.to_string().contains("403"), "{error}");
            peer.join().unwrap();
        }
    }

    #[test]
    fn stalled_upgrade_cannot_hold_the_recording_open() {
        let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("ws://{}", server.local_addr().unwrap());
        let (done, wait) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || {
            let (_stream, _) = server.accept().unwrap();
            wait.recv_timeout(Duration::from_secs(2)).is_ok()
        });
        assert!(open_socket("Deepgram WS", &url, "", Duration::from_millis(150)).is_err());
        let _ = done.send(());
        assert!(
            peer.join().unwrap(),
            "handshake only returned when the peer timed out"
        );
    }

    #[test]
    fn an_early_close_warns_once_and_stops_accepting_input() {
        let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("ws://{}", server.local_addr().unwrap());
        let peer = thread::spawn(move || {
            let (stream, _) = server.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            socket.close(None).unwrap();
        });
        let (warn, warnings) = std::sync::mpsc::channel();
        let mut engine = CloudWsAsrEngine::new(
            "Deepgram WS".into(),
            url,
            String::new(),
            String::new(),
            Arc::new(|_| {}),
            Arc::new(move |msg| warn.send(msg).unwrap()),
        );
        engine.start(16_000).unwrap();
        warnings.recv_timeout(Duration::from_secs(3)).unwrap();
        for _ in 0..3 {
            engine.push_recorded(Vec::new(), &[1; 160]).unwrap();
            assert!(engine.worker.input.is_none());
        }
        engine.finish().unwrap();
        peer.join().unwrap();
        assert!(warnings.try_recv().is_err());
    }

    #[test]
    fn a_blocked_cloud_connection_drains_pcm_before_closing() {
        for provider in ["Deepgram WS", "FunASR WS"] {
            let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let url = format!("ws://{}", server.local_addr().unwrap());
            let (gate, ready) = std::sync::mpsc::channel();
            let peer = thread::spawn(move || {
                let (stream, _) = server.accept().unwrap();
                ready.recv().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                let mut bytes = Vec::new();
                loop {
                    match socket.read().unwrap() {
                        Message::Binary(b) => {
                            assert!(!b.is_empty() && b.len() <= 3200 && b.len().is_multiple_of(2));
                            bytes.extend_from_slice(&b);
                        }
                        Message::Text(t) if t.contains("run-task") => {}
                        Message::Text(t)
                            if t.contains("CloseStream") || t.contains("finish-task") =>
                        {
                            break;
                        }
                        other => panic!("unexpected packet {other:?}"),
                    }
                }
                socket.close(None).unwrap();
                bytes
            });
            let (warn, warnings) = std::sync::mpsc::channel();
            let mut engine = CloudWsAsrEngine::new(
                provider.into(),
                url,
                String::new(),
                String::new(),
                Arc::new(|_| {}),
                Arc::new(move |msg| warn.send(msg).unwrap()),
            );
            engine.start(16_000).unwrap();
            assert!(engine.start(16_000).is_err());
            let pcm: Vec<i16> = (0..105_937).map(|n| (n * 139) as i16).collect();
            for block in pcm.chunks(173) {
                engine.push_recorded(Vec::new(), block).unwrap();
            }
            gate.send(()).unwrap();
            engine.finish().unwrap();
            assert_eq!(peer.join().unwrap(), pcm_bytes(&pcm).as_ref());
            assert!(warnings.try_recv().is_err());
        }
    }

    struct CheckSettings(CloudSettings, u32);

    impl CloudAsrProvider for CheckSettings {
        fn name(&self) -> &'static str {
            "test"
        }
        fn settings_fields(&self) -> &'static [echo_asr_provider::CloudSettingField] {
            &[]
        }
        fn configure(
            &self,
            settings: &CloudSettings,
            rate: u32,
        ) -> Result<Box<dyn CloudAsrSession>> {
            assert_eq!(settings, &self.0);
            assert_eq!(rate, self.1);
            bail!("verified")
        }
    }

    proptest! {
        #[test]
        fn plugin_init_is_idempotent_and_forwards_every_setting(
            repetitions in 1usize..10, rate in 8000u32..96001,
            url in ".{0,40}", key in ".{0,24}", secret in ".{0,24}"
        ) {
            for _ in 0..repetitions {
                crate::asr::init_cloud_plugins().unwrap();
            }
            let plugins = echo_asr_provider::providers();
            prop_assert_eq!(plugins.len(), usize::from(cfg!(echo_iflytek)));
            prop_assert_eq!(
                optional_cloud_provider(),
                cfg!(echo_iflytek).then_some("讯飞转写")
            );
            let checker = CheckSettings(
                CloudSettings::from([
                    ("endpoint".to_owned(), url.clone()),
                    ("apiKey".to_owned(), key.clone()),
                    ("apiSecret".to_owned(), secret.clone()),
                ]),
                rate,
            );
            let err = configure_provider(&checker, &url, &key, &secret, rate)
                .err()
                .unwrap();
            prop_assert_eq!(err.to_string(), "verified");
        }

        #[test]
        fn cloud_revisions_keep_ids_until_final_and_never_invert_time(
            deepgram in any::<bool>(), start in any::<i64>(), end in any::<i64>(),
            flags in prop::collection::vec(any::<bool>(),1..15)
        ) {
            let mut id = String::from("first");
            let mut active = 0;
            for final_flag in flags {
                let raw = if deepgram {
                    serde_json::json!({"channel":{"alternatives":[{"transcript":" test "}]},"start":start,"duration":end,"is_final":final_flag})
                } else {
                    serde_json::json!({"payload":{"output":{"sentence":{"text":" test ","begin_time":start,"end_time":end,"sentence_end":final_flag}}}})
                };
                let previous = id.clone();
                let line = parse_cloud_message(deepgram, &raw, &mut id, &mut active, 0).unwrap();
                let (actual, uid, text, lo, hi) = match line {
                    AsrOutput::Final {
                        utterance_id,
                        text,
                        start_ms,
                        end_ms,
                    } => (true, utterance_id, text, start_ms, end_ms),
                    AsrOutput::Interim {
                        utterance_id,
                        text,
                        start_ms,
                        end_ms,
                    } => (false, utterance_id, text, start_ms, end_ms),
                };
                prop_assert_eq!(actual, final_flag);
                prop_assert_eq!(&uid, &previous);
                prop_assert_eq!(id != previous, final_flag);
                prop_assert_eq!(text, "test");
                prop_assert!(lo >= 0 && hi >= lo);
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(12))]
        #[test]
        fn a_final_sent_after_the_last_pcm_reaches_the_sink(
            deepgram in any::<bool>(), blocks in 1usize..7, delay in 0u64..35,
        ) {
            let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let url = format!("ws://{}", server.local_addr().unwrap());
            let peer = thread::spawn(move || {
                let (stream, _) = server.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                let mut received = Vec::new();
                loop {
                    match socket.read().unwrap() {
                        Message::Binary(bytes) => received.extend_from_slice(&bytes),
                        Message::Text(t)
                            if t.contains("CloseStream") || t.contains("finish-task") =>
                        {
                            break;
                        }
                        Message::Text(t) if t.contains("run-task") => continue,
                        unexpected => panic!("unexpected message: {unexpected:?}"),
                    }
                }
                thread::sleep(Duration::from_millis(delay));
                let line = if deepgram {
                    r#"{"channel":{"alternatives":[{"transcript":"done"}]},"is_final":true}"#
                } else {
                    r#"{"payload":{"output":{"sentence":{"text":"done","sentence_end":true}}}}"#
                };
                let _ = socket.send(Message::Text(line.into()));
                let _ = socket.close(None);
                received
            });
            let (tx, rx) = std::sync::mpsc::channel();
            let name = if deepgram { "Deepgram WS" } else { "FunASR WS" };
            let mut engine = CloudWsAsrEngine::new(
                name.into(),
                url,
                String::new(),
                String::new(),
                Arc::new(move |line| tx.send(line).unwrap()),
                Arc::new(|_| {}),
            );
            engine.start(16_000).unwrap();
            for _ in 0..blocks {
                engine.push_pcm(&[0.0, 1.0, -1.0]).unwrap();
            }
            engine.finish().unwrap();
            engine.finish().unwrap();
            prop_assert_eq!(
                peer.join().unwrap(),
                [0u8, 0, 255, 127, 1, 128].repeat(blocks)
            );
            let finals: Vec<_> = rx
                .try_iter()
                .filter_map(|line| match line {
                    AsrOutput::Final { text, .. } => Some(text),
                    _ => None,
                })
                .collect();
            prop_assert_eq!(finals, vec!["done"]);
        }
    }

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
