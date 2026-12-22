//! The C API of libneutts 2.x (`neutts.h`), the only unsafe code of the crate.
//!
//! An [`Engine`] owns the model and its open voices. It is used by one thread
//! at a time: the provider keeps it in a mutex.
#![expect(
    unsafe_code,
    reason = "a C library can only be called from unsafe code"
)]

use crate::config::{Files, Speaker};
use libloading::Library;
use roomkit::ChannelError;
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, c_char, c_int, c_void},
    fmt,
    mem::ManuallyDrop,
    path::Path,
    ptr::{self, NonNull},
    slice,
};

/// `neutts_options`. The library fills it and reads it back.
#[repr(C)]
#[derive(Clone, Copy)]
struct Options {
    n_threads: c_int,
    data_dir: *const c_char,
    neural_engine: c_int,
    telemetry: c_int,
    reserved: [c_int; 4],
}

type OnAudio<'a> = &'a mut dyn FnMut(&[f32]) -> bool;
type Relay = unsafe extern "C" fn(*const f32, usize, *mut c_void) -> c_int;
type Text = *const c_char;
type Handle = *mut c_void;

/// The functions this crate calls, resolved once.
struct Api {
    last_error: unsafe extern "C" fn() -> Text,
    options_default: unsafe extern "C" fn() -> Options,
    model_open: unsafe extern "C" fn(Text, Text, *const Options, *mut Handle) -> c_int,
    model_close: unsafe extern "C" fn(Handle),
    voice_open: unsafe extern "C" fn(Handle, Text, Text, Text, *mut Handle) -> c_int,
    voice_close: unsafe extern "C" fn(Handle),
    synthesize_stream: unsafe extern "C" fn(
        Handle,
        Handle,
        Text,
        Text,
        u64,
        Relay,
        *mut c_void,
        *mut Handle,
    ) -> c_int,
    audio_cut_short: unsafe extern "C" fn(Handle) -> c_int,
    audio_free: unsafe extern "C" fn(Handle),
    // Never unloaded: Core ML may still be loading on the library's threads.
    _library: ManuallyDrop<Library>,
}

impl Api {
    fn load(path: &Path) -> Result<Self, ChannelError> {
        let failed = |e| format!("cannot load NeuTTS from {}: {e}", path.display());
        // SAFETY: the host names this library as Neuphonic's. Loading it runs
        // only its own initializers.
        let library = unsafe { Library::new(path) }.map_err(failed)?;
        macro_rules! function {
            ($name:literal) => {
                // SAFETY: the declared type is the one `neutts.h` gives this
                // name in 2.x, the version checked below before other calls.
                *unsafe { library.get(concat!($name, "\0").as_bytes()) }.map_err(failed)?
            };
        }
        let version: unsafe extern "C" fn() -> Text = function!("neutts_version");
        // SAFETY: takes nothing and returns a static string.
        let version = text(unsafe { version() });
        if version.split('.').next() != Some("2") {
            return Err(format!("expected NeuTTS 2.x, found {version}").into());
        }
        Ok(Self {
            last_error: function!("neutts_last_error"),
            options_default: function!("neutts_options_default"),
            model_open: function!("neutts_model_open"),
            model_close: function!("neutts_model_close"),
            voice_open: function!("neutts_voice_open"),
            voice_close: function!("neutts_voice_close"),
            synthesize_stream: function!("neutts_synthesize_stream"),
            audio_cut_short: function!("neutts_audio_cut_short"),
            audio_free: function!("neutts_audio_free"),
            _library: ManuallyDrop::new(library),
        })
    }

    /// Turn a status into the library's own explanation. The message belongs
    /// to the calling thread, so this directly follows the call it checks.
    fn check(&self, status: c_int) -> Result<(), ChannelError> {
        if status == 0 {
            return Ok(());
        }
        // SAFETY: takes nothing. The string lives until this thread's next call.
        let reason = text(unsafe { (self.last_error)() });
        Err(format!("NeuTTS: {reason}").into())
    }
}

/// A loaded model with the voices opened so far.
pub(crate) struct Engine {
    api: Api,
    model: NonNull<c_void>,
    voices: BTreeMap<String, NonNull<c_void>>,
}

// SAFETY: the library lets any thread use a model and its voices. The handles
// never leave the engine, and using it takes `&mut self`.
unsafe impl Send for Engine {}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine").finish_non_exhaustive()
    }
}

impl Engine {
    pub(crate) fn open(files: &Files) -> Result<Self, ChannelError> {
        let api = Api::load(&files.library)?;
        let backbone = path(&files.backbone)?;
        let decoder = path(&files.decoder)?;
        let data = path(&files.data)?;
        // SAFETY: takes nothing and returns the structure by value.
        let mut options = unsafe { (api.options_default)() };
        options.n_threads = files.threads;
        options.data_dir = data.as_ptr();
        options.neural_engine = files.neural_engine;
        // The library otherwise reports its use to Neuphonic once a day.
        options.telemetry = 0;
        let mut model = ptr::null_mut();
        // SAFETY: the strings and the options outlive the call, which copies them.
        let status = unsafe {
            (api.model_open)(
                backbone.as_ptr(),
                decoder.as_ptr(),
                &raw const options,
                &raw mut model,
            )
        };
        api.check(status)?;
        let model = NonNull::new(model).ok_or("NeuTTS returned no model")?;
        Ok(Self {
            api,
            model,
            voices: BTreeMap::new(),
        })
    }

    fn voice(&mut self, speaker: &Speaker) -> Result<NonNull<c_void>, ChannelError> {
        if let Some(voice) = self.voices.get(&speaker.name) {
            return Ok(*voice);
        }
        let file = path(&speaker.file)?;
        let transcript = CString::new(speaker.transcript.as_str())?;
        let language = CString::new(speaker.language.as_str())?;
        let mut voice = ptr::null_mut();
        // SAFETY: the model is open and the strings outlive the call.
        let status = unsafe {
            (self.api.voice_open)(
                self.model.as_ptr(),
                file.as_ptr(),
                transcript.as_ptr(),
                language.as_ptr(),
                &raw mut voice,
            )
        };
        self.api.check(status)?;
        let voice = NonNull::new(voice).ok_or("NeuTTS returned no voice")?;
        self.voices.insert(speaker.name.clone(), voice);
        Ok(voice)
    }

    /// Speak one passage. `on_audio` gets each block as it is made and stops
    /// the synthesis by returning `false`.
    pub(crate) fn speak(
        &mut self,
        speaker: &Speaker,
        text: &str,
        language: &str,
        seed: u64,
        mut on_audio: OnAudio<'_>,
    ) -> Result<(), ChannelError> {
        let voice = self.voice(speaker)?;
        let text = CString::new(text)?;
        let language = CString::new(language)?;
        let mut audio = ptr::null_mut();
        // SAFETY: the handles are open and the strings outlive the call. The
        // library calls `relay` on this thread, before it returns, with the
        // pointer to `on_audio`.
        let status = unsafe {
            (self.api.synthesize_stream)(
                self.model.as_ptr(),
                voice.as_ptr(),
                text.as_ptr(),
                language.as_ptr(),
                seed,
                relay,
                (&raw mut on_audio).cast(),
                &raw mut audio,
            )
        };
        self.api.check(status)?;
        // SAFETY: a successful call gives an audio handle, freed once here.
        let cut_short = unsafe {
            let cut_short = (self.api.audio_cut_short)(audio);
            (self.api.audio_free)(audio);
            cut_short != 0
        };
        if cut_short {
            return Err("NeuTTS reached its limit of 30 seconds before the end of the text".into());
        }
        Ok(())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: each handle is closed once, the voices before their model.
        unsafe {
            for voice in self.voices.values() {
                (self.api.voice_close)(voice.as_ptr());
            }
            (self.api.model_close)(self.model.as_ptr());
        }
    }
}

unsafe extern "C" fn relay(samples: *const f32, count: usize, user: *mut c_void) -> c_int {
    if samples.is_null() || count == 0 {
        return 1;
    }
    // SAFETY: `user` is the pointer `speak` passed, alive and unaliased during
    // its call, and the library gives `count` readable samples.
    let (on_audio, samples) = unsafe {
        (
            &mut *user.cast::<OnAudio<'_>>(),
            slice::from_raw_parts(samples, count),
        )
    };
    c_int::from(on_audio(samples))
}

fn text(source: Text) -> String {
    if source.is_null() {
        return String::new();
    }
    // SAFETY: the library returns NUL-terminated strings.
    unsafe { CStr::from_ptr(source) }
        .to_string_lossy()
        .into_owned()
}

fn path(path: &Path) -> Result<CString, ChannelError> {
    let name = path
        .to_str()
        .ok_or_else(|| format!("NeuTTS needs a UTF-8 path, not {}", path.display()))?;
    Ok(CString::new(name)?)
}
