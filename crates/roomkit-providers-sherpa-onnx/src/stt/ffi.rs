//! The only unsafe module. Both installations use the pinned 2.0.4 C ABI.
//! Each stream owns its recognizer, which in turn keeps the library loaded.
#![expect(unsafe_code, reason = "Calls to the sherpa-onnx C API")]
use super::{SherpaOnnxSttMode as Mode, SherpaOnnxSttOptions as Options};
use libloading::Library;
use roomkit::ChannelError;
use sherpa_onnx_sys::{
    self as sys, OfflineRecognizer as Offline, OfflineStream, OnlineRecognizer as Online,
    OnlineStream,
};
use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
    sync::Arc,
};

type Text = *const c_char;

// The linked build also type-checks every dynamic symbol against sherpa-onnx-sys.
macro_rules! api {
    ($($name:ident: $symbol:ident($($arg:ty),*) $(-> $ret:ty)?),+ $(,)?) => {
        pub(super) struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
            _library: Option<Library>,
        }
        impl Api {
            #[cfg(feature = "linked")]
            pub(super) fn linked() -> Self {
                Self { $($name: sys::$symbol,)+ _library:None }
            }

            pub(super) fn installed(path:&Path) -> Result<Self, ChannelError> {
                if !path.is_absolute() || !path.is_file() {
                    return Err("expected an absolute path to the installed sherpa-onnx C library".into());
                }
                // SAFETY: the host supplies its trusted binary separately from model
                // settings. Check its stable version function before using any structs.
                let library = unsafe { Library::new(path)? };
                let version = unsafe { library.get::<unsafe extern "C" fn() -> Text>(b"SherpaOnnxGetVersionStr\0")?() };
                if version.is_null() || unsafe { CStr::from_ptr(version) } != c"2.0.4" {
                    return Err("Sherpa-ONNX STT requires the 2.0.4 runtime".into());
                }
                // SAFETY: symbols match the checked ABI and never outlive the handle.
                Ok(Self { $($name: unsafe { *library.get(concat!(stringify!($symbol), "\0").as_bytes())? },)+
                    _library: Some(library) })
            }
        }
    };
}
api! {
    online: SherpaOnnxCreateOnlineRecognizer(*const sys::OnlineRecognizerConfig) -> *const Online,
    free_online: SherpaOnnxDestroyOnlineRecognizer(*const Online),
    start: SherpaOnnxCreateOnlineStream(*const Online) -> *const OnlineStream,
    free_stream: SherpaOnnxDestroyOnlineStream(*const OnlineStream),
    feed: SherpaOnnxOnlineStreamAcceptWaveform(*const OnlineStream,i32,*const f32,i32),
    prompt: SherpaOnnxOnlineStreamSetOption(*const OnlineStream,Text,Text),
    finish: SherpaOnnxOnlineStreamInputFinished(*const OnlineStream),
    ready: SherpaOnnxIsOnlineStreamReady(*const Online,*const OnlineStream) -> i32,
    decode: SherpaOnnxDecodeOnlineStream(*const Online,*const OnlineStream),
    endpoint: SherpaOnnxOnlineStreamIsEndpoint(*const Online,*const OnlineStream) -> i32,
    reset: SherpaOnnxOnlineStreamReset(*const Online,*const OnlineStream),
    result: SherpaOnnxGetOnlineStreamResultAsJson(*const Online, *const OnlineStream) -> Text,
    free_result: SherpaOnnxDestroyOnlineStreamResultJson(Text),
    offline: SherpaOnnxCreateOfflineRecognizer(*const sys::OfflineRecognizerConfig) -> *const Offline,
    free_offline: SherpaOnnxDestroyOfflineRecognizer(*const Offline),
    passage: SherpaOnnxCreateOfflineStream(*const Offline) -> *const OfflineStream,
    passage_prompt: SherpaOnnxOfflineStreamSetOption(*const OfflineStream,Text,Text),
    free_passage: SherpaOnnxDestroyOfflineStream(*const OfflineStream),
    accept: SherpaOnnxAcceptWaveformOffline(*const OfflineStream,i32,*const f32,i32),
    transcribe: SherpaOnnxDecodeOfflineStream(*const Offline,*const OfflineStream),
    batch_result: SherpaOnnxGetOfflineStreamResultAsJson(*const OfflineStream) -> Text,
    free_batch: SherpaOnnxDestroyOfflineStreamResultJson(Text),
}

enum Handle {
    Online(*const Online),
    Offline(*const Offline),
}
pub(super) struct Model {
    api: Arc<Api>,
    handle: Handle,
}

// SAFETY: same sharing contract as sherpa-onnx's Rust recognizers. A decode
// only mutates its own stream. The last owner releases the model.
unsafe impl Send for Model {}
unsafe impl Sync for Model {}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: only successful constructors yield a Model.
        unsafe {
            match self.handle {
                Handle::Online(ptr) => (self.api.free_online)(ptr),
                Handle::Offline(ptr) => (self.api.free_offline)(ptr),
            }
        }
    }
}

impl Model {
    pub(super) fn load(api: Arc<Api>, cfg: &Options) -> Result<Self, ChannelError> {
        cfg.check_files()?;
        let handle = if cfg.online() {
            online(&api, cfg)?
        } else {
            offline(&api, cfg)?
        };
        Ok(Self { api, handle })
    }

    pub(super) fn transcribe(
        &self,
        rate: i32,
        samples: &[f32],
        language: Option<&str>,
    ) -> Result<String, ChannelError> {
        let Handle::Offline(ptr) = self.handle else {
            return Err("expected an offline model".into());
        };
        let n = i32::try_from(samples.len())?;
        let prompt = language.map(CString::new).transpose()?;
        // SAFETY: this call owns the stream, the sample slice is valid for n
        // floats and the returned JSON is a separate, caller-owned allocation.
        unsafe {
            let stream = (self.api.passage)(ptr);
            if stream.is_null() {
                return Err("cannot create offline stream".into());
            }
            if let Some(language) = prompt {
                (self.api.passage_prompt)(stream, c"language".as_ptr(), language.as_ptr());
            }
            (self.api.accept)(stream, rate, samples.as_ptr(), n);
            (self.api.transcribe)(ptr, stream);
            let json = (self.api.batch_result)(stream);
            let result = read_json(json, self.api.free_batch);
            (self.api.free_passage)(stream);
            result
        }
    }
}

fn online(api: &Api, cfg: &Options) -> Result<Handle, ChannelError> {
    let encoder = CString::new(cfg.encoder.as_str())?;
    let decoder = CString::new(cfg.decoder.as_str())?;
    let joiner = CString::new(cfg.joiner.as_str())?;
    let tokens = CString::new(cfg.tokens.as_str())?;
    let provider = CString::new(cfg.provider.as_str())?;
    // SAFETY: the C config contains only numbers and nullable pointers.
    let mut raw: sys::OnlineRecognizerConfig = unsafe { std::mem::zeroed() };
    raw.feat_config = sys::FeatureConfig {
        sample_rate: cfg.sample_rate,
        feature_dim: 80,
    };
    raw.model_config.transducer = sys::OnlineTransducerModelConfig {
        encoder: encoder.as_ptr(),
        decoder: decoder.as_ptr(),
        joiner: joiner.as_ptr(),
    };
    raw.model_config.tokens = tokens.as_ptr();
    raw.model_config.num_threads = cfg.num_threads;
    raw.model_config.provider = provider.as_ptr();
    raw.decoding_method = c"greedy_search".as_ptr();
    raw.enable_endpoint = i32::from(cfg.enable_endpoint_detection);
    raw.rule1_min_trailing_silence = cfg.rule1_min_trailing_silence;
    raw.rule2_min_trailing_silence = cfg.rule2_min_trailing_silence;
    raw.rule3_min_utterance_length = cfg.rule3_min_utterance_length;
    // SAFETY: the constructor copies all strings during the call.
    let ptr = unsafe { (api.online)(&raw const raw) };
    if ptr.is_null() {
        return Err("cannot open online Sherpa-ONNX model".into());
    }
    Ok(Handle::Online(ptr))
}

fn offline(api: &Api, cfg: &Options) -> Result<Handle, ChannelError> {
    let encoder = CString::new(cfg.encoder.as_str())?;
    let decoder = CString::new(cfg.decoder.as_str())?;
    let joiner = CString::new(cfg.joiner.as_str())?;
    let tokens = CString::new(cfg.tokens.as_str())?;
    let provider = CString::new(cfg.provider.as_str())?;
    let hint = CString::new(cfg.model_type.as_str())?;
    let language = CString::new(cfg.language.as_str())?;
    let task = CString::new(cfg.task.as_str())?;
    let frontend = CString::new(cfg.conv_frontend.as_str())?;
    let tokenizer = CString::new(cfg.tokenizer.as_str())?;
    // SAFETY: the C config contains only numbers and nullable pointers.
    let mut raw: sys::OfflineRecognizerConfig = unsafe { std::mem::zeroed() };
    raw.feat_config = sys::FeatureConfig {
        sample_rate: cfg.sample_rate,
        feature_dim: 80,
    };
    raw.decoding_method = c"greedy_search".as_ptr();
    let model = &mut raw.model_config;
    model.tokens = tokens.as_ptr();
    model.num_threads = cfg.num_threads;
    model.provider = provider.as_ptr();
    match cfg.mode {
        Mode::Transducer => {
            model.model_type = hint.as_ptr();
            model.transducer = sys::OfflineTransducerModelConfig {
                encoder: encoder.as_ptr(),
                decoder: decoder.as_ptr(),
                joiner: joiner.as_ptr(),
            };
        }
        Mode::Whisper => {
            model.whisper.encoder = encoder.as_ptr();
            model.whisper.decoder = decoder.as_ptr();
            model.whisper.language = language.as_ptr();
            model.whisper.task = task.as_ptr();
        }
        Mode::Qwen3Asr => {
            raw.feat_config.feature_dim = 128;
            model.qwen3_asr = sys::OfflineQwen3ASRModelConfig {
                conv_frontend: frontend.as_ptr(),
                encoder: encoder.as_ptr(),
                decoder: decoder.as_ptr(),
                tokenizer: tokenizer.as_ptr(),
                // Match the default decoding settings of Sherpa 2.0.4.
                max_total_len: 512,
                max_new_tokens: 128,
                temperature: 1e-6,
                top_p: 0.8,
                seed: 42,
                hotwords: std::ptr::null(),
            };
        }
        Mode::Moonshine => {
            model.moonshine.encoder = encoder.as_ptr();
            model.moonshine.merged_decoder = decoder.as_ptr();
        }
    }
    // SAFETY: the constructor copies all strings during the call.
    let ptr = unsafe { (api.offline)(&raw const raw) };
    if ptr.is_null() {
        return Err("cannot open offline Sherpa-ONNX model".into());
    }
    Ok(Handle::Offline(ptr))
}

/// Caller passes the owned C string and its matching deallocator.
unsafe fn read_json(ptr: Text, free: unsafe extern "C" fn(Text)) -> Result<String, ChannelError> {
    #[derive(serde::Deserialize)]
    struct ResultText {
        text: String,
    }
    if ptr.is_null() {
        return Err("missing Sherpa-ONNX transcription".into());
    }
    // SAFETY: read before freeing, including on JSON errors.
    let result = serde_json::from_slice::<ResultText>(unsafe { CStr::from_ptr(ptr) }.to_bytes());
    unsafe { free(ptr) };
    Ok(result?.text)
}

pub(super) struct Stream {
    model: Arc<Model>,
    recognizer: *const Online,
    ptr: *const OnlineStream,
}
// SAFETY: a stream moves between workers with its model, never shared.
unsafe impl Send for Stream {}
impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: unique owner and model is still alive.
        unsafe { (self.model.api.free_stream)(self.ptr) };
    }
}

impl Stream {
    pub(super) fn new(model: Arc<Model>, language: Option<&str>) -> Result<Self, ChannelError> {
        let Handle::Online(recognizer) = model.handle else {
            return Err("offline model cannot stream".into());
        };
        // SAFETY: recognizer lives for the stream's full lifetime.
        let ptr = unsafe { (model.api.start)(recognizer) };
        if ptr.is_null() {
            return Err("cannot create online stream".into());
        }
        let stream = Self {
            model,
            recognizer,
            ptr,
        };
        if let Some(lang) = language {
            let lang = CString::new(lang)?;
            // SAFETY: set_option copies its arguments before returning.
            unsafe { (stream.model.api.prompt)(ptr, c"language".as_ptr(), lang.as_ptr()) };
        }
        Ok(stream)
    }

    pub(super) fn feed(&mut self, rate: i32, samples: &[f32]) -> Result<(), ChannelError> {
        let n = i32::try_from(samples.len())?;
        // SAFETY: live stream, n valid floats read synchronously.
        unsafe { (self.model.api.feed)(self.ptr, rate, samples.as_ptr(), n) };
        Ok(())
    }
    pub(super) fn finish(&mut self) {
        // SAFETY: only this worker accesses the live stream.
        unsafe { (self.model.api.finish)(self.ptr) };
    }
    pub(super) fn decode_one(&mut self) -> bool {
        // SAFETY: the stream belongs to this recognizer.
        unsafe {
            if (self.model.api.ready)(self.recognizer, self.ptr) == 0 {
                return false;
            }
            (self.model.api.decode)(self.recognizer, self.ptr);
        }
        true
    }
    pub(super) fn endpoint(&self) -> bool {
        // SAFETY: the stream belongs to this recognizer.
        unsafe { (self.model.api.endpoint)(self.recognizer, self.ptr) != 0 }
    }
    pub(super) fn reset(&mut self) {
        // SAFETY: the stream belongs to this recognizer.
        unsafe { (self.model.api.reset)(self.recognizer, self.ptr) };
    }
    pub(super) fn text(&self) -> Result<String, ChannelError> {
        // SAFETY: this call owns the result and uses its paired deallocator.
        unsafe {
            read_json(
                (self.model.api.result)(self.recognizer, self.ptr),
                self.model.api.free_result,
            )
        }
    }
}
