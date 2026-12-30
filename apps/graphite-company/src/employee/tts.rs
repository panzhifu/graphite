//! Selected-agent text-to-speech queue. Only the selected employee's natural
//! language stream is fed into this controller; non-selected agents only show
//! bubbles.

use pg_config::VoiceConfig;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

const MAX_PENDING_CHARS: usize = 120;

struct SpeechJob {
    generation: u64,
    text: String,
    config: VoiceConfig,
    api_key: Option<String>,
}

struct Inner {
    generation: u64,
    jobs: VecDeque<SpeechJob>,
    current: Option<(u64, pg_voice::TtsPlayback)>,
    buffer: String,
    config: VoiceConfig,
    api_key: Option<String>,
    last_error: Option<String>,
    shutdown: bool,
}

pub(crate) struct TtsController {
    shared: Arc<(Mutex<Inner>, Condvar)>,
    errors: Arc<Mutex<Vec<String>>>,
}

impl TtsController {
    pub(crate) fn new(config: VoiceConfig, api_key: Option<String>) -> Self {
        let shared = Arc::new((
            Mutex::new(Inner {
                generation: 0,
                jobs: VecDeque::new(),
                current: None,
                buffer: String::new(),
                config,
                api_key,
                last_error: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let errors = Arc::new(Mutex::new(Vec::new()));
        let worker_shared = shared.clone();
        let worker_errors = errors.clone();
        let _ = thread::Builder::new()
            .name("company-tts".into())
            .spawn(move || worker(worker_shared, worker_errors));
        Self { shared, errors }
    }

    pub(crate) fn update_config(&mut self, config: VoiceConfig, api_key: Option<String>) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
        inner.config = config;
        inner.api_key = api_key;
    }

    /// Feed a natural-language streaming delta for the selected employee.
    pub(crate) fn push_delta(&mut self, delta: &str, config: &VoiceConfig, api_key: Option<&str>) {
        if !pg_voice::tts_enabled(config) {
            return;
        }
        let (lock, cvar) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
        inner.config = config.clone();
        inner.api_key = api_key.map(str::to_owned);
        inner.buffer.push_str(delta);
        enqueue_ready(&mut inner);
        cvar.notify_all();
    }

    /// Flush any buffered tail after the selected employee's turn ends.
    pub(crate) fn finish_turn(&mut self) {
        let (lock, cvar) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
        let tail = std::mem::take(&mut inner.buffer);
        let tail = tail.trim();
        if !tail.is_empty() {
            push_job(&mut inner, tail.to_owned());
        }
        cvar.notify_all();
    }

    pub(crate) fn stop_all(&mut self) {
        let (lock, cvar) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
        inner.generation = inner.generation.wrapping_add(1);
        inner.jobs.clear();
        inner.buffer.clear();
        inner.last_error = None;
        if let Some((_, playback)) = inner.current.take() {
            playback.stop();
        }
        cvar.notify_all();
    }

    pub(crate) fn drain_errors(&mut self) -> Vec<String> {
        let mut errors = self
            .errors
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        errors.drain(..).collect()
    }
}

impl Drop for TtsController {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
        inner.shutdown = true;
        inner.generation = inner.generation.wrapping_add(1);
        inner.jobs.clear();
        if let Some((_, playback)) = inner.current.take() {
            playback.stop();
        }
        cvar.notify_all();
    }
}

fn push_job(inner: &mut Inner, text: String) {
    let job = SpeechJob {
        generation: inner.generation,
        text,
        config: inner.config.clone(),
        api_key: inner.api_key.clone(),
    };
    inner.jobs.push_back(job);
}

fn enqueue_ready(inner: &mut Inner) {
    loop {
        let Some(cut) = last_boundary(&inner.buffer) else {
            if inner.buffer.chars().count() >= MAX_PENDING_CHARS {
                let prefix: String = inner.buffer.chars().take(MAX_PENDING_CHARS).collect();
                let rest: String = inner.buffer.chars().skip(MAX_PENDING_CHARS).collect();
                inner.buffer = rest;
                for sentence in pg_voice::split_sentences(&prefix) {
                    if !sentence.trim().is_empty() {
                        push_job(inner, sentence);
                    }
                }
                continue;
            }
            return;
        };
        let prefix: String = inner.buffer.chars().take(cut).collect();
        let rest: String = inner.buffer.chars().skip(cut).collect();
        inner.buffer = rest;
        for sentence in pg_voice::split_sentences(&prefix) {
            if !sentence.trim().is_empty() {
                push_job(inner, sentence);
            }
        }
    }
}

fn last_boundary(text: &str) -> Option<usize> {
    let mut found = None;
    for (index, ch) in text.chars().enumerate() {
        if matches!(ch, '。' | '！' | '？' | '!' | '?' | ';' | '；' | '\n') {
            found = Some(index + 1);
        }
    }
    found
}

fn worker(shared: Arc<(Mutex<Inner>, Condvar)>, errors: Arc<Mutex<Vec<String>>>) {
    let (lock, cvar) = &*shared;
    loop {
        let job = {
            let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
            loop {
                if inner.shutdown {
                    return;
                }
                if let Some(job) = inner.jobs.pop_front() {
                    if job.generation != inner.generation {
                        continue;
                    }
                    break job;
                }
                inner = cvar.wait(inner).unwrap_or_else(|error| error.into_inner());
            }
        };
        let playback = match pg_voice::start_speech(&job.config, job.api_key.as_deref(), &job.text)
        {
            Ok(playback) => playback,
            Err(error) => {
                let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
                if inner.generation == job.generation && !inner.shutdown {
                    let message = error.to_string();
                    if inner.last_error.as_deref() != Some(message.as_str()) {
                        inner.last_error = Some(message.clone());
                        if let Ok(mut list) = errors.lock() {
                            list.push(message);
                        }
                    }
                }
                continue;
            }
        };
        {
            let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
            if inner.generation != job.generation || inner.shutdown {
                drop(inner);
                playback.stop();
                continue;
            }
            inner.last_error = None;
            inner.current = Some((job.generation, playback.clone()));
        }
        playback.wait();
        let mut inner = lock.lock().unwrap_or_else(|error| error.into_inner());
        if inner
            .current
            .as_ref()
            .is_some_and(|(generation, _)| *generation == job.generation)
        {
            inner.current = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_find_last_sentence_punctuation() {
        assert_eq!(last_boundary("你好。世界！"), Some(6));
        assert_eq!(last_boundary("还没有结束"), None);
        assert_eq!(last_boundary("first line\nsecond"), Some(11));
    }
}
