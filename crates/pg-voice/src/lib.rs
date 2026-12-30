//! General voice-input backend: local speech recognition through the system
//! `sherpa-onnx` model, or cloud transcription through an OpenAI-compatible
//! `/audio/transcriptions` endpoint.

use pg_config::VoiceConfig;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};
use tempfile::NamedTempFile;

mod streaming;
pub use streaming::{StreamEvent, StreamingSession, streaming_available};
pub mod tts;
pub use tts::{
    TtsPlayback, clean_markdown_for_speech, split_sentences, start_speech, synthesize_cloud,
    tts_enabled, tts_provider,
};

pub const VOICE_PROVIDER_LOCAL: &str = "local";
pub const VOICE_PROVIDER_CLOUD: &str = "cloud";

#[derive(Debug)]
pub enum VoiceError {
    NotConfigured(String),
    Io(String),
    Process(String),
    Http(String),
    Empty,
}

impl std::fmt::Display for VoiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured(message)
            | Self::Io(message)
            | Self::Process(message)
            | Self::Http(message) => f.write_str(message),
            Self::Empty => f.write_str("没有识别到语音内容"),
        }
    }
}

impl std::error::Error for VoiceError {}

impl From<std::io::Error> for VoiceError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// One active recording. Dropping without `stop` discards it.
pub struct VoiceSession {
    kind: SessionKind,
}

enum SessionKind {
    Local(LocalSession),
    Cloud(CloudSession),
}

struct Recorder {
    child: Child,
    file: NamedTempFile,
}

impl Recorder {
    fn start() -> Result<Self, VoiceError> {
        let file = tempfile::Builder::new()
            .prefix("graphite-voice-")
            .suffix(".wav")
            .tempfile()?;
        let path = file.path().to_path_buf();
        let child = Command::new("pw-record")
            .args(["--channels", "1", "--rate", "16000", "--format", "s16"])
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .or_else(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    Command::new("parecord")
                        .args([
                            "--format=s16le",
                            "--rate=16000",
                            "--channels=1",
                            "--file-format=wav",
                        ])
                        .arg(&path)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                } else {
                    Err(error)
                }
            })
            .map_err(|error| {
                VoiceError::Process(format!(
                    "无法启动麦克风录制（pw-record / parecord）：{error}"
                ))
            })?;
        Ok(Self { child, file })
    }

    fn finish(mut self) -> Result<Vec<u8>, VoiceError> {
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .args(["-INT", &self.child.id().to_string()])
                .status();
        }
        if self.child.wait().is_err() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let path = self.file.path();
        let mut bytes = Vec::new();
        fs::File::open(path)?.read_to_end(&mut bytes)?;
        if bytes.len() <= 44 {
            return Err(VoiceError::Empty);
        }
        Ok(bytes)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct LocalSession {
    recorder: Recorder,
    model: LocalModel,
}

struct CloudSession {
    recorder: Recorder,
    config: VoiceConfig,
    api_key: String,
}

pub(crate) struct LocalModel {
    pub(crate) tokens: PathBuf,
    pub(crate) encoder: PathBuf,
    pub(crate) decoder: Option<PathBuf>,
    pub(crate) joiner: Option<PathBuf>,
    pub(crate) zipformer_ctc: Option<PathBuf>,
}

impl LocalModel {
    pub(crate) fn discover(config: &VoiceConfig) -> Result<Self, VoiceError> {
        let dir = if config.local_model_dir.trim().is_empty() {
            detect_local_model_dir()?
        } else {
            PathBuf::from(config.local_model_dir.trim())
        };
        Self::from_dir(&dir)
    }

    fn from_dir(dir: &Path) -> Result<Self, VoiceError> {
        let tokens = dir.join("tokens.txt");
        if !tokens.is_file() {
            return Err(VoiceError::NotConfigured(format!(
                "本地语音模型缺少 tokens.txt：{}",
                dir.display()
            )));
        }
        let encoder = dir.join("encoder.int8.onnx");
        let decoder = dir.join("decoder.onnx");
        let joiner = dir.join("joiner.int8.onnx");
        if encoder.is_file() && decoder.is_file() && joiner.is_file() {
            return Ok(Self {
                tokens,
                encoder,
                decoder: Some(decoder),
                joiner: Some(joiner),
                zipformer_ctc: None,
            });
        }
        let ctc = dir.join("model.int8.onnx");
        if ctc.is_file() {
            return Ok(Self {
                tokens,
                encoder: ctc,
                decoder: None,
                joiner: None,
                zipformer_ctc: Some(dir.join("model.int8.onnx")),
            });
        }
        Err(VoiceError::NotConfigured(format!(
            "本地语音模型文件不完整：{}",
            dir.display()
        )))
    }

    fn args(&self) -> Vec<String> {
        let mut args = vec![
            format!("--tokens={}", self.tokens.display()),
            "--provider=cpu".into(),
            "--num-threads=2".into(),
        ];
        if let Some(ctc) = &self.zipformer_ctc {
            args.push(format!("--zipformer2-ctc-model={}", ctc.display()));
        } else {
            args.push(format!("--encoder={}", self.encoder.display()));
            if let Some(decoder) = &self.decoder {
                args.push(format!("--decoder={}", decoder.display()));
            }
            if let Some(joiner) = &self.joiner {
                args.push(format!("--joiner={}", joiner.display()));
            }
        }
        args
    }
}

fn detect_local_model_dir() -> Result<PathBuf, VoiceError> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let root = home
        .map(|home| {
            home.join(".local")
                .join("share")
                .join("vinput")
                .join("models")
                .join("sherpa-onnx")
        })
        .ok_or_else(|| VoiceError::NotConfigured("找不到本地语音模型目录".into()))?;
    let preferred = root.join("x-asr-960ms-streaming-zipformer-transducer-zh-en-punct-int8");
    if preferred.join("tokens.txt").is_file() {
        return Ok(preferred);
    }
    let entries = fs::read_dir(&root).map_err(|_| {
        VoiceError::NotConfigured(format!("找不到本地语音模型：{}", root.display()))
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.join("tokens.txt").is_file() {
            return Ok(path);
        }
    }
    Err(VoiceError::NotConfigured(format!(
        "找不到本地语音模型：{}",
        root.display()
    )))
}

impl VoiceSession {
    /// Start capturing microphone audio. Local sessions prepare recognition
    /// lazily; cloud sessions require a saved API key.
    pub fn start(config: &VoiceConfig, api_key: Option<&str>) -> Result<Self, VoiceError> {
        match config.provider.trim() {
            "" | VOICE_PROVIDER_LOCAL => {
                let model = LocalModel::discover(config)?;
                let recorder = Recorder::start()?;
                Ok(Self {
                    kind: SessionKind::Local(LocalSession { recorder, model }),
                })
            }
            VOICE_PROVIDER_CLOUD => {
                let key = api_key
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        VoiceError::NotConfigured(
                            "云端语音识别需要 API Key，请在语音设置中保存".into(),
                        )
                    })?;
                let recorder = Recorder::start()?;
                Ok(Self {
                    kind: SessionKind::Cloud(CloudSession {
                        recorder,
                        config: config.clone(),
                        api_key: key.to_owned(),
                    }),
                })
            }
            other => Err(VoiceError::NotConfigured(format!(
                "不支持的语音识别方式：{other}"
            ))),
        }
    }

    pub fn stop(self) -> Result<String, VoiceError> {
        match self.kind {
            SessionKind::Local(session) => {
                let wav = session.recorder.finish()?;
                transcribe_local(&session.model, &wav)
            }
            SessionKind::Cloud(session) => {
                let wav = session.recorder.finish()?;
                transcribe_cloud(&session.config, &session.api_key, &wav)
            }
        }
    }
}

fn transcribe_local(model: &LocalModel, wav: &[u8]) -> Result<String, VoiceError> {
    let mut file = tempfile::Builder::new()
        .prefix("graphite-voice-")
        .suffix(".wav")
        .tempfile()?;
    use std::io::Write as _;
    file.write_all(wav)?;
    file.flush()?;
    let output = Command::new("sherpa-onnx")
        .args(model.args())
        .arg(file.path())
        .output()
        .map_err(|error| VoiceError::Process(format!("无法启动本地语音识别：{error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(VoiceError::Process(format!(
            "本地语音识别失败：{}",
            stderr.lines().last().unwrap_or("未知错误")
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    match parse_sherpa_text(&stdout) {
        Err(VoiceError::Empty) => parse_sherpa_text(&stderr),
        result => result,
    }
}

/// Parse the JSON objects emitted by sherpa-onnx; join all non-empty text
/// segments in output order.
pub(crate) fn parse_sherpa_text(stdout: &str) -> Result<String, VoiceError> {
    let mut parts = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
            && let Some(text) = value.get("text").and_then(serde_json::Value::as_str)
            && !text.trim().is_empty()
        {
            parts.push(text.trim().to_owned());
        }
    }
    let joined = parts.join("");
    if joined.is_empty() {
        Err(VoiceError::Empty)
    } else {
        Ok(joined)
    }
}

/// Encode 16-bit mono PCM samples as a canonical WAV file.
pub fn encode_wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

/// Check that a local sherpa-onnx model directory is configured and complete.
pub fn local_model_available(config: &VoiceConfig) -> Result<(), VoiceError> {
    LocalModel::discover(config).map(|_| ())
}

/// Transcribe an in-memory WAV recording with the local sherpa-onnx model.
pub fn transcribe_local_wav(config: &VoiceConfig, wav: &[u8]) -> Result<String, VoiceError> {
    let model = LocalModel::discover(config)?;
    transcribe_local(&model, wav)
}

/// Upload a recorded WAV buffer to the configured OpenAI-compatible cloud
/// transcription endpoint.
pub fn transcribe_cloud_wav(
    config: &VoiceConfig,
    api_key: &str,
    wav: &[u8],
) -> Result<String, VoiceError> {
    transcribe_cloud(config, api_key, wav)
}

fn transcribe_cloud(config: &VoiceConfig, api_key: &str, wav: &[u8]) -> Result<String, VoiceError> {
    let base = config.cloud_base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(VoiceError::NotConfigured("云端语音识别地址为空".into()));
    }
    let model = config.cloud_model.trim();
    if model.is_empty() {
        return Err(VoiceError::NotConfigured("云端语音识别模型为空".into()));
    }
    let boundary = format!("----GraphiteVoiceBoundary{:016x}", rand_seed());
    let body = multipart_body(&boundary, model, &config.language, wav);
    let url = format!("{base}/audio/transcriptions");
    let response = ureq::post(&url)
        .set("Authorization", &format!("Bearer {api_key}"))
        .set(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send_bytes(&body)
        .map_err(|error| VoiceError::Http(format!("云端语音识别请求失败：{error}")))?;
    let text = response
        .into_string()
        .map_err(|error| VoiceError::Http(format!("读取云端响应失败：{error}")))?;
    parse_transcription_response(&text)
}

fn rand_seed() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default()
        .hash(&mut hasher);
    std::process::id().hash(&mut hasher);
    hasher.finish()
}

fn multipart_body(boundary: &str, model: &str, language: &str, wav: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n"
        )
        .as_bytes(),
    );
    if !language.trim().is_empty() {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{}\r\n",
                language.trim()
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

pub(crate) fn parse_transcription_response(body: &str) -> Result<String, VoiceError> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|error| VoiceError::Http(format!("云端语音识别响应不是 JSON：{error}")))?;
    let text = value
        .get("text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim();
    if text.is_empty() {
        Err(VoiceError::Empty)
    } else {
        Ok(text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sherpa_json_lines_and_ignores_logs() {
        let stdout = "Recognizer created\n{ \"text\": \"你好\", \"tokens\": []}\n{ \"text\": \"世界\", \"tokens\": []}\n";
        assert_eq!(parse_sherpa_text(stdout).unwrap(), "你好世界");
        assert!(parse_sherpa_text("{ \"text\": \"\" }\n").is_err());
    }

    #[test]
    fn parses_cloud_transcription_response() {
        assert_eq!(
            parse_transcription_response(r#"{"text":" 你好 "}"#).unwrap(),
            "你好"
        );
        assert!(parse_transcription_response(r#"{"text":""}"#).is_err());
    }

    #[test]
    fn local_model_reads_transducer_layout() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "tokens.txt",
            "encoder.int8.onnx",
            "decoder.onnx",
            "joiner.int8.onnx",
        ] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        let model = LocalModel::from_dir(dir.path()).unwrap();
        let args = model.args();
        assert!(args.iter().any(|arg| arg.starts_with("--encoder=")));
        assert!(args.iter().any(|arg| arg.starts_with("--decoder=")));
        assert!(args.iter().any(|arg| arg.starts_with("--joiner=")));
    }

    #[test]
    fn wav_encoder_has_valid_riff_header() {
        let wav = encode_wav(&[1, -2, 3], 16_000);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 6);
        assert_eq!(wav.len(), 50);
    }

    #[test]
    fn local_model_availability_reports_missing_model_dir() {
        let dir = tempfile::tempdir().unwrap();
        let config = VoiceConfig {
            local_model_dir: dir.path().to_string_lossy().into_owned(),
            ..VoiceConfig::default()
        };
        assert!(local_model_available(&config).is_err());
        assert!(transcribe_local_wav(&config, &encode_wav(&[0], 16_000)).is_err());
    }

    #[test]
    fn cloud_multipart_contains_fields_and_audio() {
        let body = multipart_body("b", "whisper-1", "zh", b"RIFF");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\"\r\n\r\nwhisper-1"));
        assert!(text.contains("name=\"language\"\r\n\r\nzh"));
        assert!(text.contains("Content-Type: audio/wav"));
        assert!(body.ends_with(b"--b--\r\n"));
    }
}
