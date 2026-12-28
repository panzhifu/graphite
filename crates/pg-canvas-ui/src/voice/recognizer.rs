//! Speech recognizers for the shared voice-input component.
//!
//! Linux local mode captures with PipeWire (`pw-record`, falling back to the
//! shared cpal microphone) and streams PCM to the installed sherpa-onnx C API
//! for live partial text while speaking (falling back to stop-time CLI
//! transcription when the shared library is unavailable). It deliberately does
//! not drive the `vinput` daemon:
//! that daemon broadcasts its session on D-Bus and the fcitx5-vinput addon
//! reacts to the same session, committing the recognized text into the focused
//! input while this component also inserts it, doubling the text. Using one
//! capture path and one insertion path avoids both the duplicate service and
//! the duplicate text.
//!
//! macOS and Windows local mode uses the platform speech recognizer.
//! Cloud mode buffers microphone PCM and posts a WAV file to the configured
//! OpenAI-compatible endpoint on stop.

#[cfg(any(target_os = "macos", target_os = "windows"))]
use gpui_kit::component::speech::SystemRecognizer;
use gpui_kit::{
    App, Task,
    component::speech::{
        AudioFormat, AudioInput, RecognitionSession, SpeechError, SpeechRecognizer, SpeechSink,
    },
};
#[cfg(target_os = "linux")]
use gpui_kit::{Subscription, component::speech::AudioSink};
use pg_config::VoiceConfig;
use std::{io, rc::Rc, time::Duration};

#[cfg(target_os = "linux")]
use std::{
    io::{BufReader, Read},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};

const STOP_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn make_speech_state(
    config: &VoiceConfig,
    api_key: Option<&str>,
    cx: &mut gpui_kit::Context<gpui_kit::component::speech::SpeechState>,
) -> gpui_kit::component::speech::SpeechState {
    let recognizer: Rc<dyn SpeechRecognizer> =
        if config.provider.trim() == pg_config::VOICE_PROVIDER_CLOUD {
            Rc::new(CloudRecognizer {
                config: config.clone(),
                api_key: api_key.map(str::to_owned),
            })
        } else {
            local_recognizer(config)
        };
    gpui_kit::component::speech::SpeechState::new(cx)
        .recognizer(recognizer)
        .input(platform_input())
        .system_fallback(false)
        .stop_timeout(STOP_TIMEOUT)
}

fn platform_input() -> Rc<dyn AudioInput> {
    #[cfg(target_os = "linux")]
    {
        Rc::new(PwRecordInput)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Rc::new(gpui_kit::component::speech::Microphone::default())
    }
}

fn local_recognizer(config: &VoiceConfig) -> Rc<dyn SpeechRecognizer> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let recognizer = SystemRecognizer::new();
        let recognizer = match system_locale(&config.language) {
            Some(locale) => recognizer.locale(locale),
            None => recognizer,
        };
        Rc::new(recognizer)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if pg_voice::streaming_available(config).is_ok() {
            Rc::new(StreamingSherpaRecognizer::new(config.clone()))
        } else {
            Rc::new(LocalSherpaRecognizer::new(config.clone()))
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn system_locale(language: &str) -> Option<String> {
    let language = language.trim();
    if language.is_empty() {
        return None;
    }
    Some(match language.to_ascii_lowercase().as_str() {
        "zh" | "zh-en" => "zh-CN".to_owned(),
        "en" => "en-US".to_owned(),
        _ => language.to_owned(),
    })
}

fn speech_error(message: impl Into<String>) -> SpeechError {
    SpeechError::recognizer(io::Error::other(message.into()))
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Default)]
struct PwRecordInput;

#[cfg(target_os = "linux")]
impl AudioInput for PwRecordInput {
    fn start(
        &self,
        format: AudioFormat,
        sink: AudioSink,
        cx: &mut App,
    ) -> Result<Subscription, SpeechError> {
        let fallback_sink = sink.clone();
        match start_pw_record(format, sink, cx) {
            Ok(subscription) => Ok(subscription),
            Err(_) => {
                gpui_kit::component::speech::Microphone::default().start(format, fallback_sink, cx)
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn start_pw_record(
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
            SpeechError::input(io::Error::other(format!("无法启动 PipeWire 录音：{error}")))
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

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct StreamingSherpaRecognizer {
    config: VoiceConfig,
    available: std::cell::OnceCell<bool>,
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl StreamingSherpaRecognizer {
    fn new(config: VoiceConfig) -> Self {
        Self {
            config,
            available: std::cell::OnceCell::new(),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl SpeechRecognizer for StreamingSherpaRecognizer {
    fn audio_format(&self) -> AudioFormat {
        AudioFormat::new(16_000, 1)
    }

    fn is_available(&self, _cx: &App) -> bool {
        *self
            .available
            .get_or_init(|| pg_voice::streaming_available(&self.config).is_ok())
    }

    fn start(
        &self,
        sink: SpeechSink,
        cx: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        let session = pg_voice::StreamingSession::start(&self.config)
            .map_err(|error| speech_error(error.to_string()))?;
        let events = session.events().clone();
        let event_sink = sink.clone();
        let task = cx.spawn(async move |cx| {
            while let Ok(event) = events.recv().await {
                let done = cx.update(|cx| match event {
                    pg_voice::StreamEvent::Ready => {
                        event_sink.ready(cx);
                        false
                    }
                    pg_voice::StreamEvent::Partial(text) => {
                        event_sink.hypothesis(text, cx);
                        false
                    }
                    pg_voice::StreamEvent::Final(Ok(text)) => {
                        event_sink.hypothesis(text, cx);
                        event_sink.finish(cx);
                        true
                    }
                    pg_voice::StreamEvent::Final(Err(error)) => {
                        event_sink.error(speech_error(error.to_string()), cx);
                        true
                    }
                });
                if done {
                    break;
                }
            }
        });
        Ok(Box::new(StreamingSherpaSession {
            session,
            _task: task,
        }))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct StreamingSherpaSession {
    session: pg_voice::StreamingSession,
    _task: Task<()>,
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl RecognitionSession for StreamingSherpaSession {
    fn push_audio(&mut self, samples: &[i16], _cx: &mut App) {
        self.session.push_audio(samples);
    }

    fn finish(&mut self, _cx: &mut App) {
        self.session.finish();
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct LocalSherpaRecognizer {
    config: VoiceConfig,
    available: std::cell::OnceCell<bool>,
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl LocalSherpaRecognizer {
    fn new(config: VoiceConfig) -> Self {
        Self {
            config,
            available: std::cell::OnceCell::new(),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl SpeechRecognizer for LocalSherpaRecognizer {
    fn audio_format(&self) -> AudioFormat {
        AudioFormat::new(16_000, 1)
    }

    fn is_available(&self, _cx: &App) -> bool {
        *self
            .available
            .get_or_init(|| pg_voice::local_model_available(&self.config).is_ok())
    }

    fn start(
        &self,
        sink: SpeechSink,
        cx: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        pg_voice::local_model_available(&self.config)
            .map_err(|error| speech_error(error.to_string()))?;
        sink.ready(cx);
        Ok(Box::new(LocalSherpaSession {
            config: self.config.clone(),
            sink,
            samples: Vec::new(),
            task: None,
        }))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct LocalSherpaSession {
    config: VoiceConfig,
    sink: SpeechSink,
    samples: Vec<i16>,
    task: Option<Task<()>>,
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl RecognitionSession for LocalSherpaSession {
    fn push_audio(&mut self, samples: &[i16], _cx: &mut App) {
        self.samples.extend_from_slice(samples);
    }

    fn finish(&mut self, cx: &mut App) {
        if self.task.is_some() {
            return;
        }
        let samples = std::mem::take(&mut self.samples);
        if samples.is_empty() {
            self.sink.error(speech_error("没有录音数据"), cx);
            return;
        }
        let wav = pg_voice::encode_wav(&samples, 16_000);
        let config = self.config.clone();
        let sink = self.sink.clone();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = pg_voice::transcribe_local_wav(&config, &wav);
            let _ = tx.send_blocking(result);
        });
        self.task = Some(cx.spawn(async move |cx| {
            if let Ok(result) = rx.recv().await {
                cx.update(|cx| match result {
                    Ok(text) => {
                        sink.phrase(text, cx);
                        sink.finish(cx);
                    }
                    Err(error) => sink.error(speech_error(error.to_string()), cx),
                });
            }
        }));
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
        if self.task.is_some() {
            return;
        }
        let samples = std::mem::take(&mut self.samples);
        if samples.is_empty() {
            self.sink.error(speech_error("没有录音数据"), cx);
            return;
        }
        let wav = pg_voice::encode_wav(&samples, 16_000);
        let config = self.config.clone();
        let api_key = self.api_key.clone();
        let sink = self.sink.clone();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = pg_voice::transcribe_cloud_wav(&config, &api_key, &wav);
            let _ = tx.send_blocking(result);
        });
        self.task = Some(cx.spawn(async move |cx| {
            if let Ok(result) = rx.recv().await {
                cx.update(|cx| match result {
                    Ok(text) => {
                        sink.phrase(text, cx);
                        sink.finish(cx);
                    }
                    Err(error) => sink.error(speech_error(error.to_string()), cx),
                });
            }
        }));
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
mod tests {
    use super::*;

    #[test]
    fn maps_configured_language_to_system_locale() {
        assert_eq!(system_locale(""), None);
        assert_eq!(system_locale("zh").as_deref(), Some("zh-CN"));
        assert_eq!(system_locale("zh-en").as_deref(), Some("zh-CN"));
        assert_eq!(system_locale("en").as_deref(), Some("en-US"));
        assert_eq!(system_locale("fr-FR").as_deref(), Some("fr-FR"));
    }
}
