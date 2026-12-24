//! The dynamic TTS entry points are type-checked against the linked C API.
//! Linked models keep the full sherpa-onnx wrapper for custom token frontends.
use crate::tts::{GenerationConfig, OfflineTtsModelConfig};
use libloading::Library;
use roomkit::ChannelError;
use sherpa_onnx_sys::{
    self as sys, SherpaOnnxGeneratedAudio as Audio,
    SherpaOnnxGeneratedAudioProgressCallbackWithArg as Callback,
    SherpaOnnxGenerationConfig as Generation, SherpaOnnxOfflineTts as Handle,
};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    path::Path,
    ptr,
    sync::Arc,
};
type Text = *const c_char;

api! {
   create: SherpaOnnxCreateOfflineTts(*const sys::OfflineTtsConfig)->*const Handle,
   destroy: SherpaOnnxDestroyOfflineTts(*const Handle),
   rate: SherpaOnnxOfflineTtsSampleRate(*const Handle)->i32,
   speakers: SherpaOnnxOfflineTtsNumSpeakers(*const Handle)->i32,
   generate: SherpaOnnxOfflineTtsGenerateWithConfig(*const Handle,Text,*const Generation,Callback,*mut c_void)->*const Audio,
   release: SherpaOnnxDestroyOfflineTtsGeneratedAudio(*const Audio),
}

pub(crate) enum Engine {
    #[cfg(feature = "linked")]
    Linked(sherpa_onnx::OfflineTts),
    Installed(Installed),
}

impl Engine {
    pub(crate) fn create(
        api: Arc<Api>,
        model: &OfflineTtsModelConfig,
    ) -> Result<Self, ChannelError> {
        #[cfg(feature = "linked")]
        if api._library.is_none() {
            let cfg = sherpa_onnx::OfflineTtsConfig {
                model: model.clone(),
                max_num_sentences: 1,
                ..Default::default()
            };
            return sherpa_onnx::OfflineTts::create(&cfg)
                .map(Self::Linked)
                .ok_or_else(|| "could not load native TTS model".into());
        }
        Installed::load(api, model).map(Self::Installed)
    }
    pub(crate) fn sample_rate(&self) -> i32 {
        match self {
            #[cfg(feature = "linked")]
            Self::Linked(engine) => engine.sample_rate(),
            // SAFETY: the model stays alive until Installed::drop.
            Self::Installed(engine) => unsafe { (engine.api.rate)(engine.ptr) },
        }
    }
    pub(crate) fn num_speakers(&self) -> i32 {
        match self {
            #[cfg(feature = "linked")]
            Self::Linked(engine) => engine.num_speakers(),
            // SAFETY: the model stays alive until Installed::drop.
            Self::Installed(engine) => unsafe { (engine.api.speakers)(engine.ptr) },
        }
    }
    pub(crate) fn generate(
        &self,
        text: &str,
        config: &GenerationConfig,
        mut emit: impl FnMut(&[f32]) -> bool + Send + 'static,
    ) -> Result<(), ChannelError> {
        if text.contains('\0') {
            return Err("invalid TTS input".into());
        }
        match self {
            #[cfg(feature = "linked")]
            Self::Linked(engine) => {
                let result =
                    engine.generate_with_config(text, config, Some(move |s: &[f32], _| emit(s)));
                if result.is_none_or(|clip| clip.samples().is_empty()) {
                    return Err("native TTS returned no audio".into());
                }
                Ok(())
            }
            Self::Installed(engine) => engine.generate(text, config, &mut emit),
        }
    }
}

pub(crate) struct Installed {
    api: Arc<Api>,
    ptr: *const Handle,
}
// SAFETY: exclusive access behind the provider's owned mutex. No callback
// escapes the synchronous call. The library outlives the native handle.
unsafe impl Send for Installed {}
impl Drop for Installed {
    fn drop(&mut self) {
        // SAFETY: the sole owner destroys the non-null result of create once.
        unsafe { (self.api.destroy)(self.ptr) }
    }
}

impl Installed {
    fn load(api: Arc<Api>, model: &OfflineTtsModelConfig) -> Result<Self, ChannelError> {
        let families = [
            &model.vits.model,
            &model.kokoro.model,
            &model.kitten.model,
            &model.pocket.lm_main,
        ];
        if families.iter().filter(|path| path.is_some()).count() != 1 {
            return Err("expected one VITS, Kokoro, Kitten or Pocket model".into());
        }
        // SAFETY: the C API uses a zero-initialized config for unused families.
        let mut cfg: sys::OfflineTtsConfig = unsafe { std::mem::zeroed() };
        let mut strings = Vec::new();
        let mut keep = |s: &Option<String>| -> Result<Text, ChannelError> {
            let Some(value) = s else {
                return Ok(ptr::null());
            };
            let value = CString::new(value.as_str())?;
            let address = value.as_ptr();
            strings.push(value);
            Ok(address)
        };
        cfg.max_num_sentences = 1;
        cfg.model.num_threads = model.num_threads;
        cfg.model.provider = keep(&model.provider)?;

        macro_rules! paths{
            ($family:ident,$($field:ident),+)=>{$(cfg.model.$family.$field=keep(&model.$family.$field)?;)+};
        }
        paths!(vits, model, lexicon, tokens, data_dir);
        paths!(kokoro, model, voices, lexicon, tokens, data_dir, lang);
        paths!(kitten, model, voices, tokens, data_dir, lexicon);
        #[cfg(feature = "linked")]
        {
            cfg.model.debug = i32::from(model.debug);
            paths!(vits, dict_dir);
            paths!(kokoro, dict_dir);
            cfg.model.vits.noise_scale = model.vits.noise_scale;
            cfg.model.vits.noise_scale_w = model.vits.noise_scale_w;
            cfg.model.vits.length_scale = model.vits.length_scale;
            cfg.model.kokoro.length_scale = model.kokoro.length_scale;
            cfg.model.kitten.length_scale = model.kitten.length_scale;
        }
        #[cfg(not(feature = "linked"))]
        {
            // Match the 2.0.4 Rust wrapper's defaults for file-based models.
            cfg.model.vits.noise_scale = 0.667;
            cfg.model.vits.noise_scale_w = 0.8;
            cfg.model.vits.length_scale = 1.;
            cfg.model.kokoro.length_scale = 1.;
            cfg.model.kitten.length_scale = 1.;
        }
        paths!(
            pocket,
            lm_main,
            lm_flow,
            decoder,
            encoder,
            text_conditioner,
            vocab_json,
            token_scores_json
        );
        cfg.model.pocket.voice_embedding_cache_capacity =
            model.pocket.voice_embedding_cache_capacity;
        // SAFETY: the constructor copies settings synchronously, while all strings live.
        let ptr = unsafe { (api.create)(&raw const cfg) };
        if ptr.is_null() {
            return Err("could not load native TTS model".into());
        }
        Ok(Self { api, ptr })
    }

    fn generate(
        &self,
        text: &str,
        cfg: &GenerationConfig,
        emit: &mut dyn FnMut(&[f32]) -> bool,
    ) -> Result<(), ChannelError> {
        #[cfg(feature = "linked")]
        if cfg.tokens.is_some() || cfg.phoneme_codepoints.is_some() {
            return Err("pre-tokenized inputs require the linked engine".into());
        }
        let text = CString::new(text)?;
        let extra = CString::new(
            cfg.extra
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?
                .unwrap_or_else(|| "{}".to_owned()),
        )?;
        #[cfg(feature = "linked")]
        let reference = CString::new(cfg.reference_text.as_deref().unwrap_or_default())?;
        // SAFETY: only scalar fields and pointers. No external tokens or phonemes.
        let mut request: Generation = unsafe { std::mem::zeroed() };
        #[cfg(feature = "linked")]
        {
            request.silence_scale = cfg.silence_scale;
            request.num_steps = cfg.num_steps;
            request.reference_text = reference.as_ptr();
        }
        #[cfg(not(feature = "linked"))]
        {
            request.silence_scale = 0.2;
            request.num_steps = 5;
            request.reference_text = c"".as_ptr();
        }
        request.speed = cfg.speed;
        request.sid = cfg.sid;
        request.extra = extra.as_ptr();
        if let Some(wave) = &cfg.reference_audio {
            request.reference_audio = wave.as_ptr();
            request.reference_audio_len = i32::try_from(wave.len())?;
            request.reference_sample_rate = cfg.reference_sample_rate;
        }
        let mut sink = Sink {
            emit,
            called: false,
            failed: false,
        };
        // SAFETY: all buffers and sink live through the synchronous invocation.
        // Sherpa delivers serialized callbacks and retains no pointers on return.
        let clip = unsafe {
            (self.api.generate)(
                self.ptr,
                text.as_ptr(),
                &raw const request,
                Some(progress),
                (&raw mut sink).cast(),
            )
        };
        if clip.is_null() {
            return Err("native TTS generation failed".into());
        }
        // SAFETY: result belongs to the caller until released below.
        let result = unsafe { &*clip };
        if !sink.called && result.n > 0 {
            // SAFETY: some engines only return the final native sample buffer.
            unsafe { progress(result.samples, result.n, 1., (&raw mut sink).cast()) };
        }
        // SAFETY: no reference to the returned buffer escapes the callback.
        unsafe { (self.api.release)(clip) };
        if sink.failed || !sink.called {
            return Err("native TTS returned no usable audio".into());
        }
        Ok(())
    }
}

struct Sink<'a> {
    emit: &'a mut dyn FnMut(&[f32]) -> bool,
    called: bool,
    failed: bool,
}

unsafe extern "C" fn progress(
    samples: *const f32,
    count: i32,
    _fraction: f32,
    arg: *mut c_void,
) -> i32 {
    // SAFETY: generate supplied the address of a live, exclusive Sink.
    let sink = unsafe { &mut *arg.cast::<Sink<'_>>() };
    if count == 0 {
        return 1;
    }
    let Ok(n) = usize::try_from(count) else {
        sink.failed = true;
        return 0;
    };
    if samples.is_null() || n > isize::MAX.unsigned_abs().saturating_sub(1) / size_of::<f32>() {
        sink.failed = true;
        return 0;
    }
    // SAFETY: Sherpa owns n initialized PCM samples for this callback.
    let wave = unsafe { std::slice::from_raw_parts(samples, n) };
    sink.called = true;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (sink.emit)(wave))).map_or_else(
        |_| {
            sink.failed = true;
            0
        },
        i32::from,
    )
}
