//! Streaming local recognition through the installed sherpa-onnx C API.
//!
//! The desktop package ships `libsherpa-onnx-c-api.so`; we load it at runtime
//! (so builds still work without the library) and run an online transducer
//! recognizer on a worker thread. Partial text is emitted after every audio
//! chunk; `finish` flushes the final segment.

use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
    thread,
};

use pg_config::VoiceConfig;

use crate::{LocalModel, VoiceError, local_model_available};

type Sender = async_channel::Sender<Command>;
type Receiver = async_channel::Receiver<Command>;

#[derive(Debug)]
enum Command {
    Audio(Vec<i16>),
    Finish,
}

/// Event emitted by [`StreamingSession::events`].
pub enum StreamEvent {
    Ready,
    Partial(String),
    Final(Result<String, VoiceError>),
}

#[derive(Debug)]
pub enum StreamError {
    Library(String),
    Model(String),
    Engine(String),
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Library(message) | Self::Model(message) | Self::Engine(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for StreamError {}

impl From<StreamError> for VoiceError {
    fn from(error: StreamError) -> Self {
        Self::Process(error.to_string())
    }
}

/// One active streaming recognition session. Dropping it cancels the worker.
pub struct StreamingSession {
    commands: Option<Sender>,
    events: async_channel::Receiver<StreamEvent>,
}

impl StreamingSession {
    pub fn start(config: &VoiceConfig) -> Result<Self, VoiceError> {
        let model = LocalModel::discover(config)?;
        let (commands, command_rx) = async_channel::unbounded();
        let (event_tx, event_rx) = async_channel::unbounded();
        thread::Builder::new()
            .name("graphite-voice-recognizer".into())
            .spawn(move || worker(model, command_rx, event_tx))
            .map_err(|error| VoiceError::Process(format!("无法启动语音识别线程：{error}")))?;
        Ok(Self {
            commands: Some(commands),
            events: event_rx,
        })
    }

    pub fn push_audio(&self, samples: &[i16]) {
        if let Some(commands) = &self.commands {
            let _ = commands.send_blocking(Command::Audio(samples.to_vec()));
        }
    }

    pub fn finish(&mut self) {
        if let Some(commands) = self.commands.take() {
            let _ = commands.send_blocking(Command::Finish);
        }
    }

    pub fn events(&self) -> &async_channel::Receiver<StreamEvent> {
        &self.events
    }
}

/// Check that the local streaming model and shared C library are available.
pub fn streaming_available(config: &VoiceConfig) -> Result<(), VoiceError> {
    local_model_available(config)?;
    SherpaApi::load().map(|_| ()).map_err(Into::into)
}

fn worker(model: LocalModel, commands: Receiver, events: async_channel::Sender<StreamEvent>) {
    if let Err(error) = run_worker(&model, &commands, &events) {
        let _ = events.send_blocking(StreamEvent::Final(Err(error)));
    }
}

fn run_worker(
    model: &LocalModel,
    commands: &Receiver,
    events: &async_channel::Sender<StreamEvent>,
) -> Result<(), VoiceError> {
    let api = SherpaApi::load()?;
    let mut engine = OnlineEngine::new(&api, model)?;
    let _ = events.send_blocking(StreamEvent::Ready);
    let mut last = String::new();
    loop {
        match commands.recv_blocking() {
            Ok(Command::Audio(samples)) => {
                if let Some(text) = engine.accept(&samples)? {
                    let text = text.trim().to_owned();
                    if text != last && !text.is_empty() {
                        last = text.clone();
                        let _ = events.send_blocking(StreamEvent::Partial(text));
                    }
                }
            }
            Ok(Command::Finish) => {
                let text = engine.finish()?.trim().to_owned();
                let result = if text.is_empty() {
                    Err(VoiceError::Empty)
                } else {
                    Ok(text)
                };
                let _ = events.send_blocking(StreamEvent::Final(result));
                return Ok(());
            }
            Err(_) => return Ok(()),
        }
    }
}

#[repr(C)]
struct OnlineRecognizer {
    _private: [u8; 0],
}

#[repr(C)]
struct OnlineStream {
    _private: [u8; 0],
}

#[repr(C)]
struct OnlineRecognizerResult {
    text: *const c_char,
    tokens: *const c_char,
    tokens_arr: *const *const c_char,
    timestamps: *mut f32,
    count: i32,
    json: *const c_char,
}

#[repr(C)]
struct OnlineTransducerModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    joiner: *const c_char,
}

#[repr(C)]
struct OnlineParaformerModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
}

#[repr(C)]
struct OnlineZipformer2CtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
struct OnlineNemoCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
struct OnlineToneCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
struct KaldiModelConfig {
    model_dir: *const c_char,
}

#[repr(C)]
struct OnlineModelConfig {
    transducer: OnlineTransducerModelConfig,
    paraformer: OnlineParaformerModelConfig,
    zipformer2_ctc: OnlineZipformer2CtcModelConfig,
    tokens: *const c_char,
    num_threads: i32,
    provider: *const c_char,
    debug: i32,
    model_type: *const c_char,
    modeling_unit: *const c_char,
    bpe_vocab: *const c_char,
    tokens_buf: *const c_char,
    tokens_buf_size: i32,
    nemo_ctc: OnlineNemoCtcModelConfig,
    t_one_ctc: OnlineToneCtcModelConfig,
    kaldi: KaldiModelConfig,
}

#[repr(C)]
struct FeatureConfig {
    sample_rate: i32,
    feature_dim: i32,
}

#[repr(C)]
struct OnlineCtcFstDecoderConfig {
    graph: *const c_char,
    max_active: i32,
}

#[repr(C)]
struct HomophoneReplacerConfig {
    dict_dir: *const c_char,
    lexicon: *const c_char,
    rule_fsts: *const c_char,
}

#[repr(C)]
struct OnlineRecognizerConfig {
    feat_config: FeatureConfig,
    model_config: OnlineModelConfig,
    decoding_method: *const c_char,
    max_active_paths: i32,
    enable_endpoint: i32,
    rule1_min_trailing_silence: f32,
    rule2_min_trailing_silence: f32,
    rule3_min_utterance_length: f32,
    hotwords_file: *const c_char,
    hotwords_score: f32,
    ctc_fst_decoder_config: OnlineCtcFstDecoderConfig,
    rule_fsts: *const c_char,
    rule_fars: *const c_char,
    blank_penalty: f32,
    hotwords_buf: *const c_char,
    hotwords_buf_size: i32,
    hr: HomophoneReplacerConfig,
}

type CreateRecognizerFn =
    unsafe extern "C" fn(*const OnlineRecognizerConfig) -> *const OnlineRecognizer;
type DestroyRecognizerFn = unsafe extern "C" fn(*const OnlineRecognizer);
type CreateStreamFn = unsafe extern "C" fn(*const OnlineRecognizer) -> *const OnlineStream;
type DestroyStreamFn = unsafe extern "C" fn(*const OnlineStream);
type AcceptWaveformFn = unsafe extern "C" fn(*const OnlineStream, i32, *const f32, i32);
type IsReadyFn = unsafe extern "C" fn(*const OnlineRecognizer, *const OnlineStream) -> i32;
type DecodeFn = unsafe extern "C" fn(*const OnlineRecognizer, *const OnlineStream);
type GetResultFn = unsafe extern "C" fn(
    *const OnlineRecognizer,
    *const OnlineStream,
) -> *const OnlineRecognizerResult;
type DestroyResultFn = unsafe extern "C" fn(*const OnlineRecognizerResult);
type InputFinishedFn = unsafe extern "C" fn(*const OnlineStream);

struct SherpaApi {
    _library: libloading::Library,
    create_recognizer: CreateRecognizerFn,
    destroy_recognizer: DestroyRecognizerFn,
    create_stream: CreateStreamFn,
    destroy_stream: DestroyStreamFn,
    accept_waveform: AcceptWaveformFn,
    is_ready: IsReadyFn,
    decode: DecodeFn,
    get_result: GetResultFn,
    destroy_result: DestroyResultFn,
    input_finished: InputFinishedFn,
}

impl SherpaApi {
    fn load() -> Result<Self, StreamError> {
        // Keep both the common loader name and the packaged absolute path for
        // systems whose linker cache does not include /usr/lib.
        let library = unsafe { libloading::Library::new("libsherpa-onnx-c-api.so") }
            .or_else(|_| unsafe { libloading::Library::new("/usr/lib/libsherpa-onnx-c-api.so") })
            .map_err(|error| {
                StreamError::Library(format!(
                    "无法加载本地流式语音识别库 libsherpa-onnx-c-api.so：{error}"
                ))
            })?;
        unsafe {
            macro_rules! symbol {
                ($name:literal, $ty:ty) => {{
                    let symbol: libloading::Symbol<'_, $ty> =
                        library.get($name).map_err(|error| {
                            StreamError::Library(format!(
                                "语音识别库缺少符号 {}：{error}",
                                String::from_utf8_lossy($name)
                            ))
                        })?;
                    *symbol
                }};
            }
            Ok(Self {
                create_recognizer: symbol!(
                    b"SherpaOnnxCreateOnlineRecognizer\0",
                    CreateRecognizerFn
                ),
                destroy_recognizer: symbol!(
                    b"SherpaOnnxDestroyOnlineRecognizer\0",
                    DestroyRecognizerFn
                ),
                create_stream: symbol!(b"SherpaOnnxCreateOnlineStream\0", CreateStreamFn),
                destroy_stream: symbol!(b"SherpaOnnxDestroyOnlineStream\0", DestroyStreamFn),
                accept_waveform: symbol!(
                    b"SherpaOnnxOnlineStreamAcceptWaveform\0",
                    AcceptWaveformFn
                ),
                is_ready: symbol!(b"SherpaOnnxIsOnlineStreamReady\0", IsReadyFn),
                decode: symbol!(b"SherpaOnnxDecodeOnlineStream\0", DecodeFn),
                get_result: symbol!(b"SherpaOnnxGetOnlineStreamResult\0", GetResultFn),
                destroy_result: symbol!(
                    b"SherpaOnnxDestroyOnlineRecognizerResult\0",
                    DestroyResultFn
                ),
                input_finished: symbol!(b"SherpaOnnxOnlineStreamInputFinished\0", InputFinishedFn),
                _library: library,
            })
        }
    }
}

struct OnlineEngine<'a> {
    api: &'a SherpaApi,
    recognizer: *const OnlineRecognizer,
    stream: *const OnlineStream,
}

impl<'a> OnlineEngine<'a> {
    fn new(api: &'a SherpaApi, model: &LocalModel) -> Result<Self, StreamError> {
        let mut owned: Vec<CString> = Vec::new();
        let mut cstring = |path: &Path| -> Result<*const c_char, StreamError> {
            let value = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| {
                StreamError::Model(format!("语音模型路径包含非法字符：{}", path.display()))
            })?;
            let pointer = value.as_ptr();
            owned.push(value);
            Ok(pointer)
        };
        let encoder = cstring(&model.encoder)?;
        let decoder = match &model.decoder {
            Some(path) => Some(cstring(path)?),
            None => None,
        };
        let joiner = match &model.joiner {
            Some(path) => Some(cstring(path)?),
            None => None,
        };
        let tokens = cstring(&model.tokens)?;
        let provider = CString::new("cpu").expect("static provider");
        let decoding = CString::new("greedy_search").expect("static decoding method");
        let mut config: OnlineRecognizerConfig = unsafe { std::mem::zeroed() };
        config.feat_config = FeatureConfig {
            sample_rate: 16_000,
            feature_dim: 80,
        };
        config.model_config.num_threads = 2;
        config.model_config.provider = provider.as_ptr();
        config.model_config.tokens = tokens;
        config.decoding_method = decoding.as_ptr();
        config.enable_endpoint = 0;
        config.max_active_paths = 4;
        config.rule1_min_trailing_silence = 2.4;
        config.rule2_min_trailing_silence = 1.2;
        config.rule3_min_utterance_length = 20.0;
        config.hotwords_score = 1.5;
        if model.zipformer_ctc.is_some() {
            config.model_config.zipformer2_ctc.model = encoder;
        } else {
            config.model_config.transducer.encoder = encoder;
            config.model_config.transducer.decoder = decoder
                .ok_or_else(|| StreamError::Model("流式语音模型缺少 decoder.onnx".into()))?;
            config.model_config.transducer.joiner = joiner
                .ok_or_else(|| StreamError::Model("流式语音模型缺少 joiner.int8.onnx".into()))?;
        }
        let recognizer = unsafe { (api.create_recognizer)(&config) };
        drop(owned);
        drop(provider);
        drop(decoding);
        if recognizer.is_null() {
            return Err(StreamError::Engine(
                "无法创建本地流式语音识别器（模型文件或识别库不兼容）".into(),
            ));
        }
        let stream = unsafe { (api.create_stream)(recognizer) };
        if stream.is_null() {
            unsafe { (api.destroy_recognizer)(recognizer) };
            return Err(StreamError::Engine("无法创建语音识别流".into()));
        }
        Ok(Self {
            api,
            recognizer,
            stream,
        })
    }

    fn accept(&mut self, samples: &[i16]) -> Result<Option<String>, VoiceError> {
        if samples.is_empty() {
            return Ok(None);
        }
        let floats: Vec<f32> = samples
            .iter()
            .map(|sample| f32::from(*sample) / 32768.0)
            .collect();
        unsafe {
            (self.api.accept_waveform)(
                self.stream,
                16_000,
                floats.as_ptr(),
                i32::try_from(floats.len()).unwrap_or(i32::MAX),
            );
            self.decode_ready();
        }
        self.result().map(Some)
    }

    fn finish(&mut self) -> Result<String, VoiceError> {
        unsafe {
            (self.api.input_finished)(self.stream);
            self.decode_ready();
        }
        self.result()
    }

    fn decode_ready(&mut self) {
        unsafe {
            while (self.api.is_ready)(self.recognizer, self.stream) != 0 {
                (self.api.decode)(self.recognizer, self.stream);
            }
        }
    }

    fn result(&self) -> Result<String, VoiceError> {
        let result = unsafe { (self.api.get_result)(self.recognizer, self.stream) };
        if result.is_null() {
            return Err(VoiceError::Process("语音识别没有返回结果".into()));
        }
        let text = unsafe {
            let pointer = (*result).text;
            let text = if pointer.is_null() {
                String::new()
            } else {
                CStr::from_ptr(pointer).to_string_lossy().into_owned()
            };
            (self.api.destroy_result)(result);
            text
        };
        Ok(text)
    }
}

impl Drop for OnlineEngine<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.stream.is_null() {
                (self.api.destroy_stream)(self.stream);
            }
            if !self.recognizer.is_null() {
                (self.api.destroy_recognizer)(self.recognizer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffi_layout_matches_the_c_api_header() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<OnlineModelConfig>(), 144);
            assert_eq!(std::mem::size_of::<OnlineRecognizerConfig>(), 280);
            assert_eq!(std::mem::size_of::<OnlineRecognizerResult>(), 48);
            assert_eq!(std::mem::align_of::<OnlineRecognizerConfig>(), 8);
        }
    }

    #[test]
    fn streams_partial_text_from_installed_model() {
        let model_dir = std::env::var_os("HOME").map(|home| {
            std::path::PathBuf::from(home)
                .join(".local/share/vinput/models/sherpa-onnx")
                .join("x-asr-960ms-streaming-zipformer-transducer-zh-en-punct-int8")
        });
        let Some(model_dir) = model_dir.filter(|dir| dir.join("tokens.txt").is_file()) else {
            return;
        };
        let wav = model_dir.join("test_wavs/0.wav");
        let bytes = std::fs::read(&wav).expect("read test wav");
        let data_start = bytes
            .windows(4)
            .position(|window| window == b"data")
            .map(|position| position + 8)
            .expect("wav data chunk");
        let samples: Vec<i16> = bytes[data_start..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        let config = VoiceConfig {
            local_model_dir: model_dir.to_string_lossy().into_owned(),
            ..VoiceConfig::default()
        };
        if super::streaming_available(&config).is_err() {
            return;
        }
        let mut session = StreamingSession::start(&config).unwrap();
        let events = session.events().clone();
        let partials = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let partials_task = partials.clone();
        let reader = thread::spawn(move || {
            let mut final_text = None;
            while let Ok(event) = events.recv_blocking() {
                match event {
                    StreamEvent::Ready => {}
                    StreamEvent::Partial(text) => partials_task.lock().unwrap().push(text),
                    StreamEvent::Final(result) => {
                        final_text = Some(result);
                        break;
                    }
                }
            }
            final_text
        });
        for chunk in samples.chunks(1600) {
            session.push_audio(chunk);
        }
        session.finish();
        let result = reader.join().unwrap().expect("final event");
        assert!(result.unwrap().contains("昨天"));
        let partials = partials.lock().unwrap();
        assert!(
            partials.len() > 1,
            "expected live partial updates: {partials:?}"
        );
        assert!(partials.iter().any(|text| text != partials.last().unwrap()));
    }
}
