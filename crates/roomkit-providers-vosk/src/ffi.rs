//! The only unsafe boundary: the C interface of the installed Vosk library.
#![expect(unsafe_code, reason = "calls to the C interface of Vosk")]
use crate::VoskError;
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_float, c_int, c_void},
    path::Path,
    ptr::NonNull,
    sync::Arc,
};

type Text = *const c_char;
type Object = *mut c_void;

macro_rules! api {
    ($($name:ident: $symbol:literal($($arg:ty),*) $(-> $ret:ty)?),+ $(,)?) => {
        /// The functions that this crate calls. They pass no structure.
        pub(crate) struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
        }

        impl Api {
            pub(crate) fn open(path: &Path) -> Result<Self, VoskError> {
                // SAFETY: the application names the library that it installed.
                let library = unsafe { Library::new(path) }.map_err(|_| VoskError::Library)?;
                let api = Self {
                    // SAFETY: the names and the types are those of `vosk_api.h`.
                    $($name: *unsafe { library.get($symbol) }.map_err(|_| VoskError::Library)?,)+
                };
                // The library stays open until the process ends, so the functions do too.
                std::mem::forget(library);
                Ok(api)
            }
        }
    };
}

api! {
    set_log_level: b"vosk_set_log_level\0"(c_int),
    model_new: b"vosk_model_new\0"(Text) -> Object,
    model_free: b"vosk_model_free\0"(Object),
    find_word: b"vosk_model_find_word\0"(Object, Text) -> c_int,
    recognizer_new: b"vosk_recognizer_new\0"(Object, c_float) -> Object,
    recognizer_new_grm: b"vosk_recognizer_new_grm\0"(Object, c_float, Text) -> Object,
    recognizer_free: b"vosk_recognizer_free\0"(Object),
    set_words: b"vosk_recognizer_set_words\0"(Object, c_int),
    accept: b"vosk_recognizer_accept_waveform\0"(Object, Text, c_int) -> c_int,
    result: b"vosk_recognizer_result\0"(Object) -> Text,
    partial_result: b"vosk_recognizer_partial_result\0"(Object) -> Text,
    final_result: b"vosk_recognizer_final_result\0"(Object) -> Text,
}

/// The weights, which the recognizers of every stream only read.
pub(crate) struct Model {
    api: Arc<Api>,
    handle: NonNull<c_void>,
}

// SAFETY: Vosk counts the owners of a model with an atomic, and recognizers of
// several threads share it.
unsafe impl Send for Model {}
unsafe impl Sync for Model {}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: the handle is live, and this is its only release.
        unsafe { (self.api.model_free)(self.handle.as_ptr()) };
    }
}

impl Model {
    pub(crate) fn load(api: Arc<Api>, directory: &Path) -> Result<Self, VoskError> {
        let path = directory.to_str().and_then(|path| CString::new(path).ok());
        let path = path.ok_or(VoskError::Model)?;
        // SAFETY: the path is a C string that lives during the call.
        let handle = unsafe {
            // Its journal, on the error output, would hold what people say.
            (api.set_log_level)(-1);
            (api.model_new)(path.as_ptr())
        };
        let handle = NonNull::new(handle).ok_or(VoskError::Model)?;
        Ok(Self { api, handle })
    }

    pub(crate) fn knows(&self, word: &str) -> bool {
        CString::new(word).is_ok_and(|word| {
            // SAFETY: the model is live, and the word is a C string.
            unsafe { (self.api.find_word)(self.handle.as_ptr(), word.as_ptr()) >= 0 }
        })
    }
}

/// The ear of one stream.
pub(crate) struct Recognizer {
    model: Arc<Model>,
    handle: NonNull<c_void>,
}

// SAFETY: a recognizer moves between threads and is never shared by two.
unsafe impl Send for Recognizer {}

impl Drop for Recognizer {
    fn drop(&mut self) {
        // SAFETY: the handle is live, and this is its only release.
        unsafe { (self.model.api.recognizer_free)(self.handle.as_ptr()) };
    }
}

impl Recognizer {
    /// `grammar` is a JSON list of phrases whose words the model knows. Vosk
    /// would leave out the others, and crash on an empty list.
    pub(crate) fn new(
        model: Arc<Model>,
        rate: f32,
        grammar: Option<&CStr>,
    ) -> Result<Self, VoskError> {
        let (api, weights) = (&model.api, model.handle.as_ptr());
        // SAFETY: the model is live, and Vosk reads the list during the call.
        let handle = unsafe {
            match grammar {
                Some(grammar) => (api.recognizer_new_grm)(weights, rate, grammar.as_ptr()),
                None => (api.recognizer_new)(weights, rate),
            }
        };
        let handle = NonNull::new(handle).ok_or(VoskError::Inference)?;
        // SAFETY: the recognizer is live.
        unsafe { (api.set_words)(handle.as_ptr(), 1) };
        Ok(Self { model, handle })
    }

    /// Hear PCM16. True when a silence ended what was said.
    pub(crate) fn accept(&mut self, pcm: &[u8]) -> Result<bool, VoskError> {
        let length = c_int::try_from(pcm.len()).map_err(|_| VoskError::Audio)?;
        // SAFETY: the recognizer is live, and Vosk copies `length` bytes.
        let state =
            unsafe { (self.model.api.accept)(self.handle.as_ptr(), pcm.as_ptr().cast(), length) };
        match state {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(VoskError::Inference),
        }
    }

    pub(crate) fn partial(&mut self) -> Result<String, VoskError> {
        self.read(self.model.api.partial_result)
    }

    pub(crate) fn result(&mut self) -> Result<String, VoskError> {
        self.read(self.model.api.result)
    }

    pub(crate) fn final_result(&mut self) -> Result<String, VoskError> {
        self.read(self.model.api.final_result)
    }

    fn read(&self, text: unsafe extern "C" fn(Object) -> Text) -> Result<String, VoskError> {
        // SAFETY: the recognizer is live and owns the text until its next call.
        let text = unsafe {
            let text = text(self.handle.as_ptr());
            if text.is_null() {
                return Err(VoskError::Inference);
            }
            CStr::from_ptr(text)
        };
        Ok(text.to_string_lossy().into_owned())
    }
}
