use std::ffi::{CStr, CString, c_char, c_float, c_int, c_short, c_void};
use std::path::Path;
use std::sync::Arc;

use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};

use crate::VoiceError;

pub const RATE: f32 = 16_000.0;

type Ptr = *mut c_void;

struct Api {
    model_new: unsafe extern "C" fn(*const c_char) -> Ptr,
    model_free: unsafe extern "C" fn(Ptr),
    find_word: unsafe extern "C" fn(Ptr, *const c_char) -> c_int,
    recognizer_new: unsafe extern "C" fn(Ptr, c_float) -> Ptr,
    recognizer_new_grm: unsafe extern "C" fn(Ptr, c_float, *const c_char) -> Ptr,
    set_words: unsafe extern "C" fn(Ptr, c_int),
    partial_result: unsafe extern "C" fn(Ptr) -> *const c_char,
    accept: unsafe extern "C" fn(Ptr, *const c_short, c_int) -> c_int,
    result: unsafe extern "C" fn(Ptr) -> *const c_char,
    final_result: unsafe extern "C" fn(Ptr) -> *const c_char,
    reset: unsafe extern "C" fn(Ptr),
    recognizer_free: unsafe extern "C" fn(Ptr),
    _library: Library,
}

impl Api {
    fn load(path: &Path) -> Result<Self, VoiceError> {
        if !path.is_absolute() {
            return Err(VoiceError::Library(format!(
                "mutlak yol değil: {}",
                path.display()
            )));
        }
        if !path.is_file() {
            return Err(VoiceError::LibraryMissing(path.to_owned()));
        }
        let library_error = |error: libloading::Error| VoiceError::Library(error.to_string());
        // Dependencies come only from libvosk's own folder (MinGW runtime) and System32, never the current directory or PATH.
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        let library = unsafe { Library::load_with_flags(path, flags) }.map_err(library_error)?;
        unsafe {
            macro_rules! symbol {
                ($name:literal) => {
                    *library.get($name).map_err(library_error)?
                };
            }
            let set_log_level: unsafe extern "C" fn(c_int) = symbol!(b"vosk_set_log_level\0");
            set_log_level(-1);
            Ok(Self {
                model_new: symbol!(b"vosk_model_new\0"),
                model_free: symbol!(b"vosk_model_free\0"),
                find_word: symbol!(b"vosk_model_find_word\0"),
                recognizer_new: symbol!(b"vosk_recognizer_new\0"),
                recognizer_new_grm: symbol!(b"vosk_recognizer_new_grm\0"),
                set_words: symbol!(b"vosk_recognizer_set_words\0"),
                partial_result: symbol!(b"vosk_recognizer_partial_result\0"),
                accept: symbol!(b"vosk_recognizer_accept_waveform_s\0"),
                result: symbol!(b"vosk_recognizer_result\0"),
                final_result: symbol!(b"vosk_recognizer_final_result\0"),
                reset: symbol!(b"vosk_recognizer_reset\0"),
                recognizer_free: symbol!(b"vosk_recognizer_free\0"),
                _library: library,
            })
        }
    }
}

pub struct Model {
    api: Arc<Api>,
    ptr: Ptr,
}

impl Model {
    pub fn load(library: &Path, dir: &Path) -> Result<Self, VoiceError> {
        if !dir.join("final.mdl").is_file() {
            return Err(VoiceError::ModelMissing(dir.to_owned()));
        }
        let api = Arc::new(Api::load(library)?);
        // shortcut: libvosk opens files with narrow ANSI paths, so non-ASCII profile paths fail; pass a short path if that ever matters.
        let path = dir
            .to_str()
            .and_then(|path| CString::new(path).ok())
            .ok_or_else(|| VoiceError::ModelLoad(dir.to_owned()))?;
        let ptr = unsafe { (api.model_new)(path.as_ptr()) };
        if ptr.is_null() {
            return Err(VoiceError::ModelLoad(dir.to_owned()));
        }
        Ok(Self { api, ptr })
    }

    pub fn knows(&self, word: &str) -> bool {
        CString::new(word)
            .is_ok_and(|word| unsafe { (self.api.find_word)(self.ptr, word.as_ptr()) } >= 0)
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        // Recognizers hold their own reference to the model inside libvosk.
        unsafe { (self.api.model_free)(self.ptr) };
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub word: String,
    pub confidence: f32,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recognition {
    pub text: String,
    pub words: Vec<Word>,
}

impl Recognition {
    pub fn parse(json: &str) -> Self {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
            return Self::default();
        };
        let number = |word: &serde_json::Value, key| word[key].as_f64().unwrap_or(0.0);
        let words = value["result"]
            .as_array()
            .map(|words| {
                words
                    .iter()
                    .map(|word| Word {
                        word: word["word"].as_str().unwrap_or_default().to_owned(),
                        confidence: number(word, "conf") as f32,
                        start: number(word, "start"),
                        end: number(word, "end"),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            text: value["text"].as_str().unwrap_or_default().to_owned(),
            words,
        }
    }

    pub fn confidence(&self) -> f32 {
        let spoken = self.words.iter().filter(|word| word.word != "[unk]");
        let (sum, count) = spoken.fold((0.0, 0), |(sum, count), word| {
            (sum + word.confidence, count + 1)
        });
        if count == 0 { 0.0 } else { sum / count as f32 }
    }
}

pub struct Recognizer {
    api: Arc<Api>,
    ptr: Ptr,
    fed: usize,
}

impl Recognizer {
    /// `grammar` is a JSON list of phrases; `None` decodes freely.
    pub fn new(model: &Model, grammar: Option<&str>) -> Result<Self, VoiceError> {
        let api = model.api.clone();
        let ptr = match grammar {
            Some(grammar) => {
                let grammar = CString::new(grammar).map_err(|_| VoiceError::Grammar)?;
                unsafe { (api.recognizer_new_grm)(model.ptr, RATE, grammar.as_ptr()) }
            }
            None => unsafe { (api.recognizer_new)(model.ptr, RATE) },
        };
        if ptr.is_null() {
            return Err(VoiceError::Grammar);
        }
        unsafe { (api.set_words)(ptr, 1) };
        Ok(Self { api, ptr, fed: 0 })
    }

    /// Samples accepted since creation; libvosk word times count from there, even across results.
    pub fn fed(&self) -> usize {
        self.fed
    }

    /// Returns whether libvosk reached an endpoint; its result must then be taken with `result`.
    pub fn accept(&mut self, samples: &[i16]) -> Result<bool, VoiceError> {
        let len = c_int::try_from(samples.len()).unwrap_or(c_int::MAX);
        self.fed += len as usize;
        match unsafe { (self.api.accept)(self.ptr, samples.as_ptr(), len) } {
            -1 => Err(VoiceError::Decode),
            code => Ok(code == 1),
        }
    }

    pub fn result(&mut self) -> Recognition {
        self.read(self.api.result)
    }

    pub fn finish(&mut self) -> Recognition {
        let recognition = self.read(self.api.final_result);
        unsafe { (self.api.reset)(self.ptr) };
        recognition
    }

    /// The words so far of speech still going on, without times or certainty; they may change.
    pub fn partial(&mut self) -> String {
        let json = unsafe { (self.api.partial_result)(self.ptr) };
        if json.is_null() {
            return String::new();
        }
        let json = unsafe { CStr::from_ptr(json) }.to_string_lossy();
        serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|value| value["partial"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    fn read(&mut self, get: unsafe extern "C" fn(Ptr) -> *const c_char) -> Recognition {
        let json = unsafe { get(self.ptr) };
        if json.is_null() {
            return Recognition::default();
        }
        Recognition::parse(&unsafe { CStr::from_ptr(json) }.to_string_lossy())
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        unsafe { (self.api.recognizer_free)(self.ptr) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_words_and_skips_unknown_in_confidence() {
        let recognition = Recognition::parse(
            r#"{"result":[{"conf":0.9,"end":0.6,"start":0.2,"word":"kübra"},{"conf":0.1,"end":1.0,"start":0.7,"word":"[unk]"}],"text":"kübra [unk]"}"#,
        );
        assert_eq!(recognition.words.len(), 2);
        assert_eq!(recognition.words[0].word, "kübra");
        assert!((recognition.confidence() - 0.9).abs() < 1e-6);
        assert_eq!(Recognition::parse("not json"), Recognition::default());
        assert_eq!(Recognition::parse(r#"{"text":""}"#).confidence(), 0.0);
    }
}
