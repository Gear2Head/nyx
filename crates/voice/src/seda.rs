//! seda-v0.1, a streaming Turkish zipformer transducer, through the sherpa-onnx C API on the CPU.
//! Commands fall back to it when whisper cannot run; it beats free Vosk decoding on intents. While
//! English is spoken, a model of the same kind for English stands in for it.

use std::ffi::{CStr, CString, c_char, c_float, c_void};
use std::mem;
use std::path::{Path, PathBuf};

use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};

use crate::VoiceError;
use crate::model::Artifact;
use crate::whisper::Transcript;

/// The release whose `c-api.h` the `Config` layout below was copied from.
const VERSION: &str = "2.0.4";
/// Two threads keep a game that took the GPU from losing much CPU as well.
const THREADS: i32 = 2;

/// The model files, at a pinned revision of the author's repository; sherpa-onnx comes with Silero.
pub const FILES: [(&str, Artifact); 4] = [
    (
        "encoder.int8.onnx",
        Artifact {
            url: "https://huggingface.co/atasoglu/seda-v0.1/resolve/5cbbda1b34bde5e3004e79b137dc3871587ea282/encoder.int8.onnx",
            size: 70_487_305,
            sha256: "2596861911cec5ca1de31adc12a7fc983d05395434f92239f4e007eeae3a5dcc",
            archive: false,
            root: None,
        },
    ),
    (
        "decoder.onnx",
        Artifact {
            url: "https://huggingface.co/atasoglu/seda-v0.1/resolve/5cbbda1b34bde5e3004e79b137dc3871587ea282/decoder.onnx",
            size: 2_093_081,
            sha256: "dc28b7ae3f5e67c0daa2d51886dae2ac8287a25333f46a363f3684b3cd1220c9",
            archive: false,
            root: None,
        },
    ),
    (
        "joiner.int8.onnx",
        Artifact {
            url: "https://huggingface.co/atasoglu/seda-v0.1/resolve/5cbbda1b34bde5e3004e79b137dc3871587ea282/joiner.int8.onnx",
            size: 259_417,
            sha256: "b4d1cff7c410d14c85c143885954be09a6a4a076cd35d22aeba58655665582bb",
            archive: false,
            root: None,
        },
    ),
    (
        "tokens.txt",
        Artifact {
            url: "https://huggingface.co/atasoglu/seda-v0.1/resolve/5cbbda1b34bde5e3004e79b137dc3871587ea282/tokens.txt",
            size: 5_203,
            sha256: "f6e134fa357558d0c4ab56fbe380323c30e3d50a13fe402a68328d5a13c2236b",
            archive: false,
            root: None,
        },
    ),
];

/// Its English counterpart, by the authors of sherpa-onnx (Apache-2.0), trained on LibriSpeech; it
/// writes capitals only. The files of the same name on Hugging Face are another export of it.
pub(crate) const ENGLISH: Artifact = Artifact {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-streaming-zipformer-en-2023-06-26.tar.bz2",
    size: 310_414_022,
    sha256: "639e25b578e9e997131402199419c13a941f8e4e198e2da1ce57dbf5cf401282",
    archive: true,
    root: Some("sherpa-onnx-streaming-zipformer-en-2023-06-26"),
};

/// Downloads the English model unless it is there.
pub fn ensure_english(paths: &Paths) -> Result<(), VoiceError> {
    crate::model::ensure(&ENGLISH, &paths.model, &paths.model.join(paths.files[3]))
}

/// Downloads the model files that are missing; sherpa-onnx itself comes with Silero.
pub fn ensure(paths: &Paths) -> Result<(), VoiceError> {
    for (name, artifact) in &FILES {
        let file = paths.model.join(name);
        crate::model::ensure(artifact, &file, &file)?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Paths {
    /// The sherpa-onnx C API, shared with Silero.
    pub library: PathBuf,
    pub model: PathBuf,
    /// The encoder, the decoder, the joiner and the tokens in it.
    pub files: [&'static str; 4],
}

impl Paths {
    pub fn under(models: &Path) -> Self {
        Self {
            library: models.join(r"sherpa-onnx-2.0.4\lib\sherpa-onnx-c-api.dll"),
            model: models.join("seda-v0.1"),
            files: FILES.map(|(name, _)| name),
        }
    }

    /// The English model.
    pub fn english(models: &Path) -> Self {
        Self {
            model: models.join("sherpa-onnx-streaming-zipformer-en-2023-06-26"),
            files: [
                "encoder-epoch-99-avg-1-chunk-16-left-128.int8.onnx",
                "decoder-epoch-99-avg-1-chunk-16-left-128.onnx",
                "joiner-epoch-99-avg-1-chunk-16-left-128.int8.onnx",
                "tokens.txt",
            ],
            ..Self::under(models)
        }
    }

    pub fn present(&self) -> bool {
        self.library.is_file()
            && self
                .files
                .iter()
                .all(|name| self.model.join(name).is_file())
    }
}

/// `SherpaOnnxOnlineRecognizerConfig` and its parts, as laid out in sherpa-onnx 2.0.4 `c-api.h`.
#[repr(C)]
struct Config {
    sample_rate: i32,
    feature_dim: i32,
    encoder: *const c_char,
    decoder: *const c_char,
    joiner: *const c_char,
    paraformer: [*const c_char; 2],
    zipformer2_ctc: *const c_char,
    tokens: *const c_char,
    num_threads: i32,
    provider: *const c_char,
    debug: i32,
    model_type: *const c_char,
    modeling_unit: *const c_char,
    bpe_vocab: *const c_char,
    tokens_buf: *const c_char,
    tokens_buf_size: i32,
    nemo_ctc: *const c_char,
    t_one_ctc: *const c_char,
    kaldi: *const c_char,
    decoding_method: *const c_char,
    max_active_paths: i32,
    enable_endpoint: i32,
    rule1_min_trailing_silence: c_float,
    rule2_min_trailing_silence: c_float,
    rule3_min_utterance_length: c_float,
    hotwords_file: *const c_char,
    hotwords_score: c_float,
    ctc_fst_graph: *const c_char,
    ctc_fst_max_active: i32,
    rule_fsts: *const c_char,
    rule_fars: *const c_char,
    blank_penalty: c_float,
    hotwords_buf: *const c_char,
    hotwords_buf_size: i32,
    hr: [*const c_char; 3],
}

type Ptr = *const c_void;

pub struct Seda {
    destroy: unsafe extern "C" fn(Ptr),
    stream_new: unsafe extern "C" fn(Ptr) -> Ptr,
    stream_free: unsafe extern "C" fn(Ptr),
    accept: unsafe extern "C" fn(Ptr, i32, *const c_float, i32),
    finished: unsafe extern "C" fn(Ptr),
    ready: unsafe extern "C" fn(Ptr, Ptr) -> i32,
    decode: unsafe extern "C" fn(Ptr, Ptr),
    json: unsafe extern "C" fn(Ptr, Ptr) -> *const c_char,
    json_free: unsafe extern "C" fn(*const c_char),
    ptr: Ptr,
    _library: Library,
}

impl Seda {
    pub fn load(paths: &Paths) -> Result<Self, VoiceError> {
        let files = paths.files.map(|name| paths.model.join(name));
        for path in files.iter().chain([&paths.library]) {
            if !path.is_absolute() || !path.is_file() {
                return Err(VoiceError::ModelMissing(path.clone()));
            }
        }
        // shortcut: sherpa-onnx opens files with narrow ANSI paths, like libvosk; pass a short path if that ever matters.
        let [encoder, decoder, joiner, tokens] = files.map(|path| {
            path.to_str()
                .and_then(|text| CString::new(text).ok())
                .ok_or(VoiceError::ModelLoad(path))
        });
        let (encoder, decoder, joiner, tokens) = (encoder?, decoder?, joiner?, tokens?);
        let library_error = |error: libloading::Error| VoiceError::Library(error.to_string());
        // onnxruntime.dll comes only from the same folder, never the current directory or PATH.
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        let library =
            unsafe { Library::load_with_flags(&paths.library, flags) }.map_err(library_error)?;
        // Every pointer left null and every number left zero takes sherpa-onnx's default.
        let mut config: Config = unsafe { mem::zeroed() };
        config.sample_rate = 16_000;
        config.feature_dim = 80;
        config.encoder = encoder.as_ptr();
        config.decoder = decoder.as_ptr();
        config.joiner = joiner.as_ptr();
        config.tokens = tokens.as_ptr();
        config.num_threads = THREADS;
        config.provider = c"cpu".as_ptr();
        config.decoding_method = c"greedy_search".as_ptr();
        unsafe {
            macro_rules! symbol {
                ($name:literal) => {
                    *library.get($name).map_err(library_error)?
                };
            }
            // A different release may lay `Config` out differently, which would crash or misread it.
            let version: unsafe extern "C" fn() -> *const c_char =
                symbol!(b"SherpaOnnxGetVersionStr\0");
            let version = version();
            let version = if version.is_null() {
                String::new()
            } else {
                CStr::from_ptr(version).to_string_lossy().into_owned()
            };
            if version != VERSION {
                return Err(VoiceError::Library(format!(
                    "sherpa-onnx {version}, seda için {VERSION} gerekli"
                )));
            }
            let create: unsafe extern "C" fn(*const Config) -> Ptr =
                symbol!(b"SherpaOnnxCreateOnlineRecognizer\0");
            let seda = Self {
                destroy: symbol!(b"SherpaOnnxDestroyOnlineRecognizer\0"),
                stream_new: symbol!(b"SherpaOnnxCreateOnlineStream\0"),
                stream_free: symbol!(b"SherpaOnnxDestroyOnlineStream\0"),
                accept: symbol!(b"SherpaOnnxOnlineStreamAcceptWaveform\0"),
                finished: symbol!(b"SherpaOnnxOnlineStreamInputFinished\0"),
                ready: symbol!(b"SherpaOnnxIsOnlineStreamReady\0"),
                decode: symbol!(b"SherpaOnnxDecodeOnlineStream\0"),
                json: symbol!(b"SherpaOnnxGetOnlineStreamResultAsJson\0"),
                json_free: symbol!(b"SherpaOnnxDestroyOnlineStreamResultJson\0"),
                ptr: create(&config),
                _library: library,
            };
            if seda.ptr.is_null() {
                return Err(VoiceError::ModelLoad(paths.model.clone()));
            }
            Ok(seda)
        }
    }

    /// Decodes a whole command of 16 kHz audio; `None` when it heard no words.
    pub fn transcribe(&mut self, pcm: &[i16]) -> Option<Transcript> {
        let samples: Vec<c_float> = pcm
            .iter()
            .map(|&sample| f32::from(sample) / 32_768.0)
            .collect();
        let len = i32::try_from(samples.len()).unwrap_or(i32::MAX);
        unsafe {
            let stream = (self.stream_new)(self.ptr);
            if stream.is_null() {
                return None;
            }
            (self.accept)(stream, 16_000, samples.as_ptr(), len);
            (self.finished)(stream);
            while (self.ready)(self.ptr, stream) != 0 {
                (self.decode)(self.ptr, stream);
            }
            let json = (self.json)(self.ptr, stream);
            let transcript =
                (!json.is_null()).then(|| parse(&CStr::from_ptr(json).to_string_lossy()));
            if !json.is_null() {
                (self.json_free)(json);
            }
            (self.stream_free)(stream);
            transcript.flatten()
        }
    }
}

// The recognizer has no thread affinity: it loads on one thread and is then used by the engine alone.
unsafe impl Send for Seda {}

impl Drop for Seda {
    fn drop(&mut self) {
        // A failed create leaves it null, and `load` still drops the half-built value.
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
        }
    }
}

/// Text and mean token probability of a sherpa-onnx result; `None` for no words.
fn parse(json: &str) -> Option<Transcript> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let text = value["text"].as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let probabilities: Vec<f64> = value["ys_probs"]
        .as_array()
        .map(|probs| {
            probs
                .iter()
                .filter_map(|p| p.as_f64())
                .map(f64::exp)
                .collect()
        })
        .unwrap_or_default();
    let confidence = if probabilities.is_empty() {
        0.0
    } else {
        (probabilities.iter().sum::<f64>() / probabilities.len() as f64) as f32
    };
    Some(Transcript {
        text: text.to_owned(),
        confidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_and_token_probabilities() {
        let got = parse(r#"{"text":" müziği durdur ","ys_probs":[-0.1,-0.3]}"#).expect("text");
        assert_eq!(got.text, "müziği durdur");
        assert!((got.confidence - ((-0.1f64).exp() + (-0.3f64).exp()) as f32 / 2.0).abs() < 1e-6);
        assert_eq!(parse(r#"{"text":"  "}"#), None);
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"text":"aç"}"#).map(|t| t.confidence), Some(0.0));
    }
}
