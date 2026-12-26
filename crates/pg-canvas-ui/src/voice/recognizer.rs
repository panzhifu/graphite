//! Speech recognizers for the shared voice-input component.
//!
//! Local recognition uses the already-installed `vinput` Fcitx daemon over
//! D-Bus so partial hypotheses stream while speaking. Cloud recognition
//! buffers the captured PCM and posts a WAV file to the configured
//! OpenAI-compatible endpoint on stop.

use gpui_kit::{
    App, Subscription, Task,
    component::speech::{
        AudioFormat, AudioInput, AudioSink, RecognitionSession, SpeechError, SpeechRecognizer,
        SpeechSink,
    },
};
use pg_config::VoiceConfig;
use std::{
    io::{self, BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

const VINPUT_DEST: &str = "org.fcitx.Vinput";
const VINPUT_PATH: &str = "/org/fcitx/Vinput";
const VINPUT_INTERFACE: &str = "org.fcitx.Vinput.Service";
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn make_speech_state(
    config: &VoiceConfig,
    api_key: Option<&str>,
    cx: &mut gpui_kit::Context<gpui_kit::component::speech::SpeechState>,
) -> gpui_kit::component::speech::SpeechState {
    let recognizer: Rc<dyn SpeechRecognizer> = if config.provider == pg_config::VOICE_PROVIDER_CLOUD
    {
        Rc::new(CloudRecognizer {
            config: config.clone(),
            api_key: api_key.map(str::to_owned),
        })
    } else {
        Rc::new(VinputRecognizer)
    };
    gpui_kit::component::speech::SpeechState::new(cx)
        .recognizer(recognizer)
        .input(PwRecordInput)
        .system_fallback(false)
        .stop_timeout(STOP_TIMEOUT)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VinputSignal {
    Partial(String),
    Result(String),
    Status(String),
}

/// Parse one `gdbus monitor` output line for the vinput service.
pub(crate) fn parse_gdbus_line(line: &str) -> Option<VinputSignal> {
    if line.contains("RecognitionPartial (") {
        extract_gvariant_string(line).map(VinputSignal::Partial)
    } else if line.contains("RecognitionResult (") {
        extract_gvariant_string(line).map(VinputSignal::Result)
    } else if line.contains("StatusChanged (") {
        extract_gvariant_string(line).map(VinputSignal::Status)
    } else {
        None
    }
}

fn extract_gvariant_string(line: &str) -> Option<String> {
    let start = line.find("('")? + 2;
    let rest = &line[start..];
    let end = rest.find("',)")?;
    let raw = &rest[..end];
    let mut out = String::new();
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

pub(crate) fn parse_commit_text(payload: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    value
        .get("commit_text")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn gdbus_call(method: &str, args: &[&str]) -> Result<String, String> {
    let destination = format!("{VINPUT_INTERFACE}.{method}");
    let output = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            VINPUT_DEST,
            "--object-path",
            VINPUT_PATH,
            "--method",
            &destination,
        ])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("无法调用 gdbus：{error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if stderr.is_empty() {
            format!("gdbus {method} 失败")
        } else {
            stderr
        })
    }
}

fn speech_error(message: impl Into<String>) -> SpeechError {
    SpeechError::recognizer(io::Error::other(message.into()))
}

/// Microphone capture via PipeWire's `pw-record` (the ALSA default device
/// fails under this desktop, while `pw-record` works directly).
#[derive(Clone, Copy, Default)]
struct PwRecordInput;

impl AudioInput for PwRecordInput {
    fn start(
        &self,
        format: AudioFormat,
        sink: AudioSink,
        cx: &mut App,
    ) -> Result<Subscription, SpeechError> {
        let mut child = Command::new("pw-record")
            .args([
                "--channels",
                &format.channels().to_string(),
                "--rate",
                &format.sample_rate().to_string(),
                "--format",
                "s16",
                "--raw",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| {
                SpeechError::input(io::Error::other(format!("无法启动麦克风录制：{error}")))
            })?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| SpeechError::input(io::Error::other("无法读取麦克风输出")))?;
        let (tx, rx) = async_channel::bounded::<Vec<i16>>(32);
        let reader = std::thread::Builder::new()
            .name("graphite-mic".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut buffer = vec![0u8; 6400];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            let usable = read - (read % 2);
                            if usable == 0 {
                                continue;
                            }
                            let samples: Vec<i16> = buffer[..usable]
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .map(|bytes| i16::from_le_bytes(*bytes))
                                .collect();
                            if tx.send_blocking(samples).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|error| {
                SpeechError::input(io::Error::other(format!("无法启动录音线程：{error}")))
            })?;
        let task = cx.spawn(async move |cx| {
            while let Ok(samples) = rx.recv().await {
                cx.update(|cx| sink.push(samples, cx));
            }
        });
        let child = Arc::new(Mutex::new(Some(child)));
        let stop = child.clone();
        Ok(Subscription::new(move || {
            if let Ok(mut guard) = stop.lock()
                && let Some(mut process) = guard.take()
            {
                let _ = process.kill();
                let _ = process.wait();
            }
            drop(task);
            let _ = &reader;
        }))
    }
}

struct VinputRecognizer;

impl SpeechRecognizer for VinputRecognizer {
    fn audio_format(&self) -> AudioFormat {
        AudioFormat::new(16_000, 1)
    }

    fn is_available(&self, _cx: &App) -> bool {
        true
    }

    fn start(
        &self,
        sink: SpeechSink,
        cx: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        let mut monitor = Command::new("gdbus")
            .args([
                "monitor",
                "--session",
                "--dest",
                VINPUT_DEST,
                "--object-path",
                VINPUT_PATH,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| speech_error(format!("无法启动 gdbus monitor：{error}")))?;
        let stdout = monitor
            .stdout
            .take()
            .ok_or_else(|| speech_error("无法读取 gdbus monitor 输出"))?;
        std::thread::sleep(Duration::from_millis(120));
        if let Err(error) = gdbus_call("StartRecording", &[]) {
            let _ = monitor.kill();
            let _ = monitor.wait();
            return Err(speech_error(format!("无法启动系统语音输入：{error}")));
        }
        let (tx, rx) = async_channel::bounded::<VinputSignal>(64);
        std::thread::Builder::new()
            .name("graphite-vinput".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Some(signal) = parse_gdbus_line(&line)
                        && tx.send_blocking(signal).is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|error| speech_error(format!("无法启动语音监听线程：{error}")))?;
        sink.ready(cx);
        let sink_for_task = sink.clone();
        let task = cx.spawn(async move |cx| {
            while let Ok(signal) = rx.recv().await {
                let done = matches!(&signal, VinputSignal::Status(status) if status == "idle");
                cx.update(|cx| match signal {
                    VinputSignal::Partial(text) => sink_for_task.hypothesis(text, cx),
                    VinputSignal::Result(payload) => {
                        if let Some(text) = parse_commit_text(&payload) {
                            sink_for_task.phrase(text, cx);
                        }
                    }
                    VinputSignal::Status(status) => {
                        if status == "idle" {
                            sink_for_task.finish(cx);
                        }
                    }
                });
                if done {
                    break;
                }
            }
        });
        Ok(Box::new(VinputSession {
            sink,
            monitor,
            task: Some(task),
            finished: false,
        }))
    }
}

struct VinputSession {
    sink: SpeechSink,
    monitor: Child,
    task: Option<Task<()>>,
    finished: bool,
}

impl RecognitionSession for VinputSession {
    fn push_audio(&mut self, _samples: &[i16], _cx: &mut App) {}

    fn finish(&mut self, cx: &mut App) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let Err(error) = gdbus_call("StopRecording", &["__raw__"]) {
            self.sink
                .error(speech_error(format!("停止语音识别失败：{error}")), cx);
        }
    }
}

impl Drop for VinputSession {
    fn drop(&mut self) {
        self.task = None;
        let _ = self.monitor.kill();
        let _ = self.monitor.wait();
        if !self.finished {
            std::thread::spawn(|| {
                let _ = gdbus_call("CancelOperation", &["true"]);
            });
        }
    }
}

struct CloudRecognizer {
    config: VoiceConfig,
    api_key: Option<String>,
}

impl SpeechRecognizer for CloudRecognizer {
    fn audio_format(&self) -> AudioFormat {
        AudioFormat::new(16_000, 1)
    }

    fn is_available(&self, _cx: &App) -> bool {
        true
    }

    fn start(
        &self,
        sink: SpeechSink,
        cx: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        let api_key = self
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| speech_error("云端语音识别需要 API Key，请在设置 → 语音输入中保存"))?;
        sink.ready(cx);
        Ok(Box::new(CloudSession {
            config: self.config.clone(),
            api_key,
            sink,
            samples: Vec::new(),
            task: None,
        }))
    }
}

struct CloudSession {
    config: VoiceConfig,
    api_key: String,
    sink: SpeechSink,
    samples: Vec<i16>,
    task: Option<Task<()>>,
}

impl RecognitionSession for CloudSession {
    fn push_audio(&mut self, samples: &[i16], _cx: &mut App) {
        self.samples.extend_from_slice(samples);
    }

    fn finish(&mut self, cx: &mut App) {
        let samples = std::mem::take(&mut self.samples);
        let wav = pg_voice::encode_wav(&samples, 16_000);
        let config = self.config.clone();
        let api_key = self.api_key.clone();
        let sink = self.sink.clone();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = pg_voice::transcribe_cloud_wav(&config, &api_key, &wav);
            let _ = tx.send_blocking(result);
        });
        let task = cx.spawn(async move |cx| {
            if let Ok(result) = rx.recv().await {
                cx.update(|cx| match result {
                    Ok(text) => {
                        sink.phrase(text, cx);
                        sink.finish(cx);
                    }
                    Err(error) => sink.error(speech_error(error.to_string()), cx),
                });
            }
        });
        self.task = Some(task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_partial_and_result_signals() {
        let partial = "/org/fcitx/Vinput: org.fcitx.Vinput.Service.RecognitionPartial ('吃鸭头',)";
        assert_eq!(
            parse_gdbus_line(partial),
            Some(VinputSignal::Partial("吃鸭头".into()))
        );
        let result = "/org/fcitx/Vinput: org.fcitx.Vinput.Service.RecognitionResult ('{\"commit_text\":\"你好\",\"candidates\":[]}',)";
        let signal = parse_gdbus_line(result).unwrap();
        let VinputSignal::Result(payload) = signal else {
            panic!("result expected");
        };
        assert_eq!(parse_commit_text(&payload).as_deref(), Some("你好"));
        let status = "/org/fcitx/Vinput: org.fcitx.Vinput.Service.StatusChanged ('idle',)";
        assert_eq!(
            parse_gdbus_line(status),
            Some(VinputSignal::Status("idle".into()))
        );
    }

    #[test]
    fn ignores_monitor_headers_and_decodes_escaped_quotes() {
        assert!(parse_gdbus_line("Monitoring signals on object ...").is_none());
        let line = "/org/fcitx/Vinput: org.fcitx.Vinput.Service.RecognitionPartial ('it\\'s ok',)";
        assert_eq!(
            parse_gdbus_line(line),
            Some(VinputSignal::Partial("it's ok".into()))
        );
    }
}
