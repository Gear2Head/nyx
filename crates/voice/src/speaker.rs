//! Speaker embeddings through the sherpa-onnx library Silero already uses.

use std::ffi::{CString, c_char, c_float, c_void};
use std::path::Path;

use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};

use crate::VoiceError;

#[repr(C)]
struct Config {
    model: *const c_char,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
}

type Ptr = *const c_void;

/// Loaded once and used from one thread at a time.
pub struct Voiceprint {
    create_stream: unsafe extern "C" fn(Ptr) -> Ptr,
    accept: unsafe extern "C" fn(Ptr, i32, *const c_float, i32),
    finished: unsafe extern "C" fn(Ptr),
    ready: unsafe extern "C" fn(Ptr, Ptr) -> i32,
    compute: unsafe extern "C" fn(Ptr, Ptr) -> *const c_float,
    free_embedding: unsafe extern "C" fn(*const c_float),
    free_stream: unsafe extern "C" fn(Ptr),
    destroy: unsafe extern "C" fn(Ptr),
    dim: usize,
    ptr: Ptr,
    _library: Library,
}

impl Voiceprint {
    pub fn load(library: &Path, model: &Path) -> Result<Self, VoiceError> {
        for path in [library, model] {
            if !path.is_absolute() || !path.is_file() {
                return Err(VoiceError::ModelMissing(path.to_owned()));
            }
        }
        let library_error = |error: libloading::Error| VoiceError::Library(error.to_string());
        let bad_model = || VoiceError::ModelLoad(model.to_owned());
        let name = model
            .to_str()
            .and_then(|path| CString::new(path).ok())
            .ok_or_else(bad_model)?;
        // SAFETY: the signatures are those of sherpa-onnx's `c-api.h`, and the library outlives
        // every pointer taken from it.
        unsafe {
            // onnxruntime.dll comes only from the same folder, never the current directory or PATH.
            let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
            let library = Library::load_with_flags(library, flags).map_err(library_error)?;
            macro_rules! symbol {
                ($name:literal) => {
                    *library.get($name).map_err(library_error)?
                };
            }
            let create: unsafe extern "C" fn(*const Config) -> Ptr =
                symbol!(b"SherpaOnnxCreateSpeakerEmbeddingExtractor\0");
            let dim: unsafe extern "C" fn(Ptr) -> i32 =
                symbol!(b"SherpaOnnxSpeakerEmbeddingExtractorDim\0");
            let create_stream = symbol!(b"SherpaOnnxSpeakerEmbeddingExtractorCreateStream\0");
            let accept = symbol!(b"SherpaOnnxOnlineStreamAcceptWaveform\0");
            let finished = symbol!(b"SherpaOnnxOnlineStreamInputFinished\0");
            let ready = symbol!(b"SherpaOnnxSpeakerEmbeddingExtractorIsReady\0");
            let compute = symbol!(b"SherpaOnnxSpeakerEmbeddingExtractorComputeEmbedding\0");
            let free_embedding = symbol!(b"SherpaOnnxSpeakerEmbeddingExtractorDestroyEmbedding\0");
            let free_stream = symbol!(b"SherpaOnnxDestroyOnlineStream\0");
            let destroy = symbol!(b"SherpaOnnxDestroySpeakerEmbeddingExtractor\0");
            let config = Config {
                model: name.as_ptr(),
                num_threads: 2,
                debug: 0,
                provider: c"cpu".as_ptr(),
            };
            let ptr = create(&config);
            if ptr.is_null() {
                return Err(bad_model());
            }
            Ok(Self {
                create_stream,
                accept,
                finished,
                ready,
                compute,
                free_embedding,
                free_stream,
                destroy,
                dim: usize::try_from(dim(ptr)).unwrap_or(0),
                ptr,
                _library: library,
            })
        }
    }

    /// The embedding of 16 kHz speech; `None` when it is too short to make one.
    pub fn embed(&mut self, samples: &[i16]) -> Option<Vec<f32>> {
        let samples: Vec<c_float> = samples.iter().map(|&s| f32::from(s) / 32_768.0).collect();
        let length = i32::try_from(samples.len()).ok()?;
        // SAFETY: the stream and the embedding are freed here; `dim` is the embedding's length.
        unsafe {
            let stream = (self.create_stream)(self.ptr);
            if stream.is_null() {
                return None;
            }
            (self.accept)(stream, 16_000, samples.as_ptr(), length);
            (self.finished)(stream);
            let mut embedding = None;
            if (self.ready)(self.ptr, stream) != 0 {
                let values = (self.compute)(self.ptr, stream);
                if !values.is_null() {
                    embedding = Some(std::slice::from_raw_parts(values, self.dim).to_vec());
                    (self.free_embedding)(values);
                }
            }
            (self.free_stream)(stream);
            embedding
        }
    }
}

// SAFETY: the extractor has no ties to the thread that made it, and `&mut self` keeps it to one.
unsafe impl Send for Voiceprint {}

impl Drop for Voiceprint {
    fn drop(&mut self) {
        // SAFETY: made by the matching create, freed once.
        unsafe { (self.destroy)(self.ptr) };
    }
}
