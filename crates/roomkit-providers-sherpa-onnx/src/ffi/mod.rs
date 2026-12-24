//! The only unsafe boundary, shared by STT and TTS.
#![expect(unsafe_code, reason = "Calls to the pinned sherpa-onnx C API")]
// The linked build also type-checks every dynamic symbol against sherpa-onnx-sys.
macro_rules! api {
    ($($name:ident: $symbol:ident($($arg:ty),*) $(-> $ret:ty)?),+ $(,)?) => {
        pub(crate) struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
            _library: Option<Library>,
        }
        impl Api {
            #[cfg(feature = "linked")]
            pub(crate) fn linked() -> Self {
                Self { $($name: sys::$symbol,)+ _library:None }
            }

            pub(crate) fn installed(path:&Path) -> Result<Self, ChannelError> {
                if !path.is_absolute() || !path.is_file() {
                    return Err("expected an absolute path to the installed sherpa-onnx C library".into());
                }
                // SAFETY: the host supplies its trusted binary separately from model
                // settings. Check its stable version function before using any structs.
                let library = unsafe { Library::new(path)? };
                let version = unsafe { library.get::<unsafe extern "C" fn() -> Text>(b"SherpaOnnxGetVersionStr\0")?() };
                if version.is_null() || unsafe { CStr::from_ptr(version) } != c"2.0.4" {
                    return Err("Sherpa-ONNX requires the 2.0.4 runtime".into());
                }
                // SAFETY: symbols match the checked ABI and never outlive the handle.
                Ok(Self { $($name: unsafe { *library.get(concat!(stringify!($symbol), "\0").as_bytes())? },)+
                    _library: Some(library) })
            }
        }
    };
}
pub(crate) mod stt;
pub(crate) mod tts;
