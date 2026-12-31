//! Text-to-speech backends: system speech commands and OpenAI-compatible
//! `/audio/speech` synthesis with asynchronous playback control.

use crate::VoiceError;
use pg_config::{TTS_PROVIDER_CLOUD, TTS_PROVIDER_OFF, TTS_PROVIDER_SYSTEM, VoiceConfig};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tempfile::NamedTempFile;

const MAX_SENTENCE_CHARS: usize = 120;

/// Effective TTS provider; an empty value defaults to system speech.
pub fn tts_provider(config: &VoiceConfig) -> &str {
    let value = config.tts_provider.trim();
    if value.is_empty() {
        TTS_PROVIDER_SYSTEM
    } else {
        value
    }
}

pub fn tts_enabled(config: &VoiceConfig) -> bool {
    tts_provider(config) != TTS_PROVIDER_OFF
}

/// Remove Markdown syntax that should not be read aloud, including fenced
/// code blocks.
pub fn clean_markdown_for_speech(text: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut line = line.to_owned();
        for marker in ["**", "__", "~~", "`"] {
            line = line.replace(marker, "");
        }
        let mut cleaned = String::new();
        let mut chars = line.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '[' {
                let mut label = String::new();
                while let Some(&next) = chars.peek() {
                    chars.next();
                    if next == ']' {
                        if chars.peek() == Some(&'(') {
                            for inner in chars.by_ref() {
                                if inner == ')' {
                                    break;
                                }
                            }
                        }
                        break;
                    }
                    label.push(next);
                }
                cleaned.push_str(&label);
            } else if ch == '#' || ch == '>' {
                // Markdown heading / blockquote markers at line start.
                if cleaned.trim().is_empty() {
                    continue;
                }
                cleaned.push(ch);
            } else {
                cleaned.push(ch);
            }
        }
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(cleaned);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Split text into speakable sentences, respecting punctuation and a maximum
/// character count so long replies can be synthesized incrementally.
pub fn split_sentences(text: &str) -> Vec<String> {
    let cleaned = clean_markdown_for_speech(text);
    let mut sentences = Vec::new();
    let mut current = String::new();
    let mut chars = cleaned.chars().peekable();
    let mut count = 0usize;
    while let Some(ch) = chars.next() {
        current.push(ch);
        count += 1;
        let boundary = matches!(ch, '。' | '！' | '？' | '!' | '?' | ';' | '；' | '\n');
        let dot = ch == '.'
            && chars
                .peek()
                .is_none_or(|next| next.is_whitespace() || matches!(next, '"' | '\'' | ')' | '）'));
        if boundary || dot || count >= MAX_SENTENCE_CHARS {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                sentences.push(trimmed.to_owned());
            }
            current.clear();
            count = 0;
        }
    }
    let tail = current.trim();
    if !tail.is_empty() {
        sentences.push(tail.to_owned());
    }
    sentences
}

struct TempGuard {
    _file: NamedTempFile,
}

struct PlaybackState {
    child: Option<Child>,
    spd_say: bool,
}

#[derive(Clone)]
pub struct TtsPlayback {
    state: Arc<Mutex<PlaybackState>>,
    _temp: Option<Arc<TempGuard>>,
}

impl TtsPlayback {
    fn new(child: Child, spd_say: bool, temp: Option<Arc<TempGuard>>) -> Self {
        Self {
            state: Arc::new(Mutex::new(PlaybackState {
                child: Some(child),
                spd_say,
            })),
            _temp: temp,
        }
    }

    pub fn stop(&self) {
        let spd_say = {
            let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            guard.spd_say
        };
        if spd_say {
            let _ = Command::new("spd-say")
                .arg("--stop")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    /// Wait until playback finishes or is stopped.
    pub fn wait(&self) {
        loop {
            let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(child) = guard.child.as_mut() else {
                return;
            };
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => {
                    guard.child = None;
                    return;
                }
                Ok(None) => {}
            }
            drop(guard);
            thread::sleep(Duration::from_millis(30));
        }
    }
}

/// Start speaking `text` with the configured backend. Returns a playback handle
/// that can be stopped from another thread.
pub fn start_speech(
    config: &VoiceConfig,
    api_key: Option<&str>,
    text: &str,
) -> Result<TtsPlayback, VoiceError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(VoiceError::Empty);
    }
    match tts_provider(config) {
        TTS_PROVIDER_OFF => Err(VoiceError::NotConfigured("语音朗读已关闭".into())),
        TTS_PROVIDER_CLOUD => {
            let key = api_key
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    VoiceError::NotConfigured("云端语音朗读需要 API Key，请在语音设置中保存".into())
                })?;
            let audio = synthesize_cloud(config, key, text)?;
            play_audio(audio)
        }
        TTS_PROVIDER_SYSTEM => speak_system(config, text),
        other => Err(VoiceError::NotConfigured(format!(
            "不支持的朗读方式：{other}"
        ))),
    }
}

pub fn synthesize_cloud(
    config: &VoiceConfig,
    api_key: &str,
    text: &str,
) -> Result<Vec<u8>, VoiceError> {
    let base = if config.tts_base_url.trim().is_empty() {
        config.cloud_base_url.trim()
    } else {
        config.tts_base_url.trim()
    };
    let base = base.trim_end_matches('/');
    if base.is_empty() {
        return Err(VoiceError::NotConfigured("云端朗读地址为空".into()));
    }
    let model = if config.tts_model.trim().is_empty() {
        "tts-1"
    } else {
        config.tts_model.trim()
    };
    let voice = if config.tts_voice.trim().is_empty() {
        "alloy"
    } else {
        config.tts_voice.trim()
    };
    let body = serde_json::json!({
        "model": model,
        "input": text,
        "voice": voice,
    });
    let bytes = serde_json::to_vec(&body)
        .map_err(|error| VoiceError::Http(format!("序列化云端朗读请求失败：{error}")))?;
    let url = format!("{base}/audio/speech");
    let response = ureq::post(&url)
        .set("Authorization", &format!("Bearer {api_key}"))
        .set("Content-Type", "application/json")
        .send_bytes(&bytes)
        .map_err(|error| VoiceError::Http(format!("云端语音朗读请求失败：{error}")))?;
    let mut audio = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut audio)
        .map_err(|error| VoiceError::Http(format!("读取云端语音响应失败：{error}")))?;
    if audio.is_empty() {
        Err(VoiceError::Empty)
    } else {
        Ok(audio)
    }
}

fn play_audio(audio: Vec<u8>) -> Result<TtsPlayback, VoiceError> {
    let mut file = tempfile::Builder::new()
        .prefix("graphite-tts-")
        .suffix(".mp3")
        .tempfile()
        .map_err(|error| VoiceError::Io(error.to_string()))?;
    file.write_all(&audio)
        .map_err(|error| VoiceError::Io(error.to_string()))?;
    file.flush()
        .map_err(|error| VoiceError::Io(error.to_string()))?;
    let path = file.path().to_path_buf();
    let temp = Arc::new(TempGuard { _file: file });
    let attempts: Vec<(&str, Vec<String>)> = vec![
        ("pw-play", vec![path.to_string_lossy().into_owned()]),
        ("paplay", vec![path.to_string_lossy().into_owned()]),
        (
            "ffplay",
            vec![
                "-nodisp".into(),
                "-autoexit".into(),
                "-loglevel".into(),
                "quiet".into(),
                path.to_string_lossy().into_owned(),
            ],
        ),
        (
            "mpv",
            vec![
                "--no-video".into(),
                "--really-quiet".into(),
                path.to_string_lossy().into_owned(),
            ],
        ),
    ];
    for (program, args) in attempts {
        match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => return Ok(TtsPlayback::new(child, false, Some(temp))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(VoiceError::Process(format!(
                    "无法启动音频播放程序 {program}：{error}"
                )));
            }
        }
    }
    Err(VoiceError::Process(
        "找不到音频播放程序（已尝试 pw-play / paplay / ffplay / mpv）".into(),
    ))
}

fn speak_system(config: &VoiceConfig, text: &str) -> Result<TtsPlayback, VoiceError> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let voice = config.tts_voice.trim();
    #[cfg(target_os = "linux")]
    let language = config.language.trim();
    #[cfg(target_os = "windows")]
    let _ = config;
    #[cfg(target_os = "linux")]
    {
        let mut args: Vec<String> = vec!["--wait".into()];
        if !language.is_empty() && language != "zh-en" {
            args.push("--language".into());
            args.push(language.to_owned());
        }
        if !voice.is_empty() {
            args.push("--synthesis-voice".into());
            args.push(voice.to_owned());
        }
        args.push("--".into());
        args.push(text.to_owned());
        match Command::new("spd-say")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => return Ok(TtsPlayback::new(child, true, None)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(VoiceError::Process(format!("无法启动 spd-say：{error}")));
            }
        }
        for program in ["espeak-ng", "espeak"] {
            let mut espeak_args: Vec<String> = Vec::new();
            let voice_name = if voice.is_empty() { language } else { voice };
            if !voice_name.is_empty() {
                espeak_args.push("-v".into());
                espeak_args.push(voice_name.to_owned());
            }
            espeak_args.push(text.to_owned());
            match Command::new(program)
                .args(&espeak_args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => return Ok(TtsPlayback::new(child, false, None)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(VoiceError::Process(format!("无法启动 {program}：{error}")));
                }
            }
        }
        Err(VoiceError::Process(
            "找不到系统语音程序（已尝试 spd-say / espeak-ng / espeak）".into(),
        ))
    }
    #[cfg(target_os = "macos")]
    {
        let mut args: Vec<String> = Vec::new();
        if !voice.is_empty() {
            args.push("-v".into());
            args.push(voice.to_owned());
        }
        args.push(text.to_owned());
        let child = Command::new("say")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| VoiceError::Process(format!("无法启动系统语音 say：{error}")))?;
        Ok(TtsPlayback::new(child, false, None))
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = format!(
            "$t=[System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{}'));\
             Add-Type -AssemblyName System.Speech;\
             $s=New-Object System.Speech.Synthesis.SpeechSynthesizer;\
             if($s.GetInstalledVoices().Count -gt 0){{$s.Speak($t)}}",
            base64_encode(text.as_bytes())
        );
        let child = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| VoiceError::Process(format!("无法启动 Windows 系统语音：{error}")))?;
        Ok(TtsPlayback::new(child, false, None))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (config, text);
        Err(VoiceError::NotConfigured(
            "当前平台不支持系统语音朗读".into(),
        ))
    }
}

#[cfg(target_os = "windows")]
fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sentences_and_limits_length() {
        let text = "你好！今天天气很好。我们来测试一下，这是一个非常非常长的句子，需要被切分成多个片段以便逐句播放，所以我们要在超过限制时切开它，确保语音合成能够流畅播放而不是一次性等待太久。";
        let sentences = split_sentences(text);
        assert!(sentences.len() >= 2);
        assert_eq!(sentences[0], "你好！");
        assert!(
            sentences
                .iter()
                .all(|sentence| sentence.chars().count() <= MAX_SENTENCE_CHARS)
        );
    }

    #[test]
    fn cleans_markdown_code_and_formatting() {
        let text = "## 标题\n\n这是 **重点** 和 `代码`。\n\n```rust\nfn main() {}\n```\n[文档](https://example.com) 结束";
        let cleaned = clean_markdown_for_speech(text);
        assert!(cleaned.contains("标题"));
        assert!(cleaned.contains("重点"));
        assert!(!cleaned.contains("fn main"));
        assert!(!cleaned.contains("https://"));
        assert!(cleaned.contains("文档"));
        assert!(cleaned.contains("结束"));
    }

    #[test]
    fn provider_defaults_to_system_and_can_be_disabled() {
        let mut config = VoiceConfig::default();
        assert_eq!(tts_provider(&config), TTS_PROVIDER_SYSTEM);
        config.tts_provider = TTS_PROVIDER_OFF.into();
        assert!(!tts_enabled(&config));
        assert!(start_speech(&config, None, "你好").is_err());
    }
}
