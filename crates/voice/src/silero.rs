//! Silero VAD v5 through the sherpa-onnx C API, loaded at run time like libvosk.

use std::ffi::{CString, c_char, c_float, c_void};
use std::path::{Path, PathBuf};

use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};

use crate::VoiceError;
use crate::model::Artifact;

pub const LIBRARY: Artifact = Artifact {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MD-Release-no-tts-lib.tar.bz2",
    size: 7_777_074,
    sha256: "ef80beb418fa56d12c5863397848de3b3dd4fac1e61b7f8dc682174f1ea30ae4",
    archive: true,
    root: Some("sherpa-onnx-v2.0.4-win-x64-shared-MD-Release-no-tts-lib"),
};
pub const MODEL: Artifact = Artifact {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
    size: 643_854,
    sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    archive: false,
    root: None,
};

/// Silence that ends speech, and with it a whole command; measured 0.3 s gives about 330 ms end-of-speech delay with no false cuts.
const MIN_SILENCE: f32 = 0.3;

#[derive(Debug, Clone)]
pub struct Paths {
    pub library: PathBuf,
    pub model: PathBuf,
}

impl Paths {
    pub fn under(models: &Path) -> Self {
        Self {
            library: models.join(r"sherpa-onnx-2.0.4\lib\sherpa-onnx-c-api.dll"),
            model: models.join(r"silero-vad\silero_vad.onnx"),
        }
    }
}

pub fn ensure(paths: &Paths) -> Result<(), VoiceError> {
    let dest = paths
        .library
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| {
            VoiceError::Download(format!("üst klasör yok: {}", paths.library.display()))
        })?;
    crate::model::ensure(&LIBRARY, dest, &paths.library)?;
    crate::model::ensure(&MODEL, &paths.model, &paths.model)
}

/// Same layout for Silero and Ten VAD in sherpa-onnx 2.0.4 `c-api.h`.
#[repr(C)]
struct ModelConfig {
    model: *const c_char,
    threshold: c_float,
    min_silence_duration: c_float,
    min_speech_duration: c_float,
    window_size: i32,
    max_speech_duration: c_float,
}

#[repr(C)]
struct Config {
    silero_vad: ModelConfig,
    sample_rate: i32,
    num_threads: i32,
    provider: *const c_char,
    debug: i32,
    ten_vad: ModelConfig,
}

type Ptr = *const c_void;

pub struct Vad {
    accept: unsafe extern "C" fn(Ptr, *const c_float, i32),
    detected: unsafe extern "C" fn(Ptr) -> i32,
    empty: unsafe extern "C" fn(Ptr) -> i32,
    clear: unsafe extern "C" fn(Ptr),
    reset: unsafe extern "C" fn(Ptr),
    destroy: unsafe extern "C" fn(Ptr),
    ptr: Ptr,
    buffer: Vec<c_float>,
    _library: Library,
}

impl Vad {
    pub fn load(paths: &Paths) -> Result<Self, VoiceError> {
        for path in [&paths.library, &paths.model] {
            if !path.is_absolute() || !path.is_file() {
                return Err(VoiceError::ModelMissing(path.clone()));
            }
        }
        let library_error = |error: libloading::Error| VoiceError::Library(error.to_string());
        // onnxruntime.dll comes only from the same folder, never the current directory or PATH.
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        let library =
            unsafe { Library::load_with_flags(&paths.library, flags) }.map_err(library_error)?;
        // shortcut: sherpa-onnx opens files with narrow ANSI paths, like libvosk; pass a short path if that ever matters.
        let model = paths
            .model
            .to_str()
            .and_then(|path| CString::new(path).ok())
            .ok_or_else(|| VoiceError::ModelLoad(paths.model.clone()))?;
        let none = c"";
        let silero = ModelConfig {
            model: model.as_ptr(),
            threshold: 0.5,
            min_silence_duration: MIN_SILENCE,
            min_speech_duration: 0.1,
            window_size: 512,
            max_speech_duration: 20.0,
        };
        let config = Config {
            silero_vad: silero,
            sample_rate: 16_000,
            num_threads: 1,
            provider: c"cpu".as_ptr(),
            debug: 0,
            ten_vad: ModelConfig {
                model: none.as_ptr(),
                threshold: 0.0,
                min_silence_duration: 0.0,
                min_speech_duration: 0.0,
                window_size: 0,
                max_speech_duration: 0.0,
            },
        };
        unsafe {
            macro_rules! symbol {
                ($name:literal) => {
                    *library.get($name).map_err(library_error)?
                };
            }
            let create: unsafe extern "C" fn(*const Config, c_float) -> Ptr =
                symbol!(b"SherpaOnnxCreateVoiceActivityDetector\0");
            let accept = symbol!(b"SherpaOnnxVoiceActivityDetectorAcceptWaveform\0");
            let detected = symbol!(b"SherpaOnnxVoiceActivityDetectorDetected\0");
            let empty = symbol!(b"SherpaOnnxVoiceActivityDetectorEmpty\0");
            let clear = symbol!(b"SherpaOnnxVoiceActivityDetectorClear\0");
            let reset = symbol!(b"SherpaOnnxVoiceActivityDetectorReset\0");
            let destroy = symbol!(b"SherpaOnnxDestroyVoiceActivityDetector\0");
            let ptr = create(&config, 30.0);
            if ptr.is_null() {
                return Err(VoiceError::ModelLoad(paths.model.clone()));
            }
            Ok(Self {
                accept,
                detected,
                empty,
                clear,
                reset,
                destroy,
                ptr,
                buffer: Vec::new(),
                _library: library,
            })
        }
    }

    /// Feeds 16 kHz audio and returns whether it held speech: going on at its end, or a segment
    /// that ended inside it, as in a whole command pushed at once.
    pub fn push(&mut self, samples: &[i16]) -> bool {
        self.buffer.clear();
        self.buffer
            .extend(samples.iter().map(|&sample| f32::from(sample) / 32_768.0));
        let len = i32::try_from(self.buffer.len()).unwrap_or(i32::MAX);
        unsafe {
            (self.accept)(self.ptr, self.buffer.as_ptr(), len);
            // Finished segments would pile up inside the detector; each is cleared once seen.
            let ended = (self.empty)(self.ptr) == 0;
            if ended {
                (self.clear)(self.ptr);
            }
            ended || (self.detected)(self.ptr) != 0
        }
    }

    pub fn reset(&mut self) {
        unsafe { (self.reset)(self.ptr) };
    }
}

impl Drop for Vad {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.ptr) };
    }
}
