use std::collections::VecDeque;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nyx_lang::Language;

use crate::capture::{self, Signal};
use crate::endpoint::{Complete, Decoding, Early};
use crate::gate::{self, FRAME, Gate, HANGOVER_FRAMES, Vad};
use crate::hers::{HERS, Hers, STOP, calls_over_her, said_alone};
use crate::meeting::{Hearing, Written};
use crate::seda::Seda;
use crate::silero;
use crate::vosk::{Model, Recognition, Recognizer, Word};
use crate::wake::{Detector, Hit, WakeWord, hears, sounds_like_nyx};
use crate::whisper::{self, Server};
use crate::{CommandAsr, Config, Event, Input, Meeting, State, Trigger, VoiceError};

const SAMPLES_PER_MS: usize = 16;
const SAMPLES_PER_SEC: f64 = 16_000.0;
const PREROLL: usize = 15;
const MAX_UTTERANCE: usize = 8_000 * SAMPLES_PER_MS;
pub(crate) const WAIT_FOR_COMMAND: Duration = Duration::from_secs(4);
const GREETING_WAIT: Duration = Duration::from_millis(1800);
/// A microphone sends a frame every 20 ms, silent or not; after this long without one a command
/// waits for nothing.
const MIC_GONE: Duration = Duration::from_secs(3);
/// How often a command looks for that.
const MIC_LOOK: Duration = Duration::from_millis(200);
/// Audio kept from before a listen's speech is noticed, so its first syllable is not lost.
const LEAD: usize = 1_000 * SAMPLES_PER_MS;
/// Speech left after the wake word beyond the gate's hangover means the command was said in the same breath.
const SAME_BREATH: usize = HANGOVER_FRAMES * FRAME + 250 * SAMPLES_PER_MS;
const MAX_PHRASES: usize = 4096;
/// Grammar decoding can stretch the wake word into the first command syllable.
const CUT_GUARD_MS: usize = 100;
/// 10 min of fed speech; a fresh wake recognizer keeps libvosk's word times small and exact.
const RECYCLE_WAKE: usize = 600_000 * SAMPLES_PER_MS;
/// Audio after a wake word's end that free decoding gets to finish the word.
const CONFIRM_TAIL_MS: usize = 250;
/// Free decoding gets at most this much audio before the wake word's end, so a long segment does
/// not hold up the engine.
const CONFIRM_HEAD: usize = 2_000 * SAMPLES_PER_MS;
/// Audio kept while she speaks: what free decoding needs of a word found late.
const OVER_KEPT: usize = 4_000 * SAMPLES_PER_MS;
/// How often, in frames, the words said over her voice are looked at.
const OVER_LOOK: u32 = 5;
/// At how many looks in a row "Nyx" and "dur" must be there to count.
const NYX_LOOKS: u32 = 4;
const STOP_LOOKS: u32 = 2;
/// The least certainty of "dur"; the user's were 0.86 to 1 over a simulated echo.
const STOP_SURE: f32 = 0.7;
/// 1 s of failing 20 ms frames in a row.
const REBUILD_AFTER: u32 = 50;
/// seda holds about 150 MB; unloaded this long after its last command so idle RAM stays flat.
const SEDA_IDLE: Duration = Duration::from_secs(2 * 60);
/// How long a finished command waits for seda still loading (3 to 7 s measured) before taking Vosk's text.
const SEDA_WAIT: Duration = Duration::from_millis(1500);
const SEDA_POLL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy)]
enum Which {
    Wake,
    Command,
    Verify,
    Over,
}

struct Asr {
    model: Model,
    wake: Recognizer,
    wake_grammar: String,
    command: Recognizer,
    command_grammar: Option<String>,
    /// Free decoding that must back a wake word's hit before it counts; see [`Engine::wake`].
    verify: Recognizer,
    /// Hears "Nyx" and "dur" over her own voice; see [`Engine::over`].
    over: Recognizer,
    over_grammar: String,
    /// Decoder failures in a row, per `Which`.
    failures: [u32; 4],
    /// A failed recycle of `verify` was reported; the next is not until one succeeds.
    verify_recycle_warned: bool,
    detector: Detector,
}

impl Asr {
    fn load(config: &Config, events: &Sender<Event>) -> Result<Self, VoiceError> {
        let model = Model::load(&config.library, &config.model_dir)?;
        let mut spellings = Vec::new();
        for (word, candidates) in WakeWord::SPELLINGS {
            match candidates
                .iter()
                .find(|spelling| spelling.split_whitespace().all(|word| model.knows(word)))
            {
                Some(spelling) => spellings.push((spelling.to_string(), word)),
                None => {
                    let _ = events.send(Event::Error(VoiceError::WakeWordUnknown(word)));
                }
            }
        }
        if spellings.is_empty() {
            return Err(VoiceError::Grammar);
        }
        let grammar: Vec<&str> = spellings
            .iter()
            .map(|(spelling, _)| spelling.as_str())
            .chain(["[unk]"])
            .collect();
        let grammar = serde_json::to_string(&grammar).map_err(|_| VoiceError::Grammar)?;
        // Kübra's name is left out: she is never called over Nyx's voice.
        let over: Vec<&str> = spellings
            .iter()
            .filter(|(_, word)| *word == WakeWord::Nyx)
            .map(|(spelling, _)| spelling.as_str())
            .chain([STOP, "[unk]"])
            .collect();
        let over = serde_json::to_string(&over).map_err(|_| VoiceError::Grammar)?;
        Ok(Self {
            wake: Recognizer::new(&model, Some(&grammar))?,
            wake_grammar: grammar,
            command: Recognizer::new(&model, None)?,
            command_grammar: None,
            verify: Recognizer::new(&model, None)?,
            over: Recognizer::new(&model, Some(&over))?,
            over_grammar: over,
            failures: [0; 4],
            verify_recycle_warned: false,
            model,
            detector: Detector::new(config.thresholds, spellings),
        })
    }

    fn set_phrases(&mut self, phrases: &[String]) -> Result<(), VoiceError> {
        let grammar = if phrases.is_empty() {
            None
        } else {
            // Vosk vocabularies are lower case, and Turkish dotted and dotless I must survive that.
            let phrases: Vec<String> = phrases
                .iter()
                .take(MAX_PHRASES)
                .map(|phrase| phrase.replace('I', "ı").replace('İ', "i").to_lowercase())
                .chain(["[unk]".to_owned()])
                .collect();
            Some(serde_json::to_string(&phrases).map_err(|_| VoiceError::Grammar)?)
        };
        self.command = Recognizer::new(&self.model, grammar.as_deref())?;
        self.command_grammar = grammar;
        self.failures[Which::Command as usize] = 0;
        Ok(())
    }

    fn recognizer(&mut self, which: Which) -> &mut Recognizer {
        match which {
            Which::Wake => &mut self.wake,
            Which::Command => &mut self.command,
            Which::Verify => &mut self.verify,
            Which::Over => &mut self.over,
        }
    }

    fn rebuild(&mut self, which: Which) -> Result<(), VoiceError> {
        let grammar = match which {
            Which::Wake => Some(self.wake_grammar.as_str()),
            Which::Command => self.command_grammar.as_deref(),
            Which::Verify => None,
            Which::Over => Some(self.over_grammar.as_str()),
        };
        let fresh = Recognizer::new(&self.model, grammar)?;
        *self.recognizer(which) = fresh;
        Ok(())
    }

    /// Returns whether libvosk reached an endpoint; see [`decode`].
    fn accept(&mut self, which: Which, samples: &[i16], events: &Sender<Event>) -> bool {
        let (recognizer, grammar) = match which {
            Which::Wake => (&mut self.wake, Some(self.wake_grammar.as_str())),
            Which::Command => (&mut self.command, self.command_grammar.as_deref()),
            Which::Verify => (&mut self.verify, None),
            Which::Over => (&mut self.over, Some(self.over_grammar.as_str())),
        };
        let failures = &mut self.failures[which as usize];
        decode(
            &self.model,
            (recognizer, grammar),
            failures,
            REBUILD_AFTER,
            false,
            samples,
            events,
        )
        .unwrap_or(false)
    }

    /// Like the wake recognizer, a fresh one keeps word times small and exact; a failed rebuild
    /// keeps the old one, tries again on the next hit and is reported once.
    fn recycle_verify(&mut self, events: &Sender<Event>) {
        if self.verify.fed() >= RECYCLE_WAKE {
            match self.rebuild(Which::Verify) {
                Ok(()) => self.verify_recycle_warned = false,
                // A recognizer that cannot be built reads as a dead engine to the hub; the old one
                // still decodes, so this is a decoder failure.
                Err(_) if !mem::replace(&mut self.verify_recycle_warned, true) => {
                    let _ = events.send(Event::Error(VoiceError::Decode));
                }
                Err(_) => {}
            }
        }
    }

    /// Whether the words so far over her voice hold "Nyx", and "dur".
    fn called(&mut self) -> (bool, bool) {
        let words = format!(" {} ", self.over.partial());
        let has = |word: &str| words.contains(&format!(" {word} "));
        let nyx = self
            .detector
            .spellings
            .iter()
            .any(|(spelling, word)| *word == WakeWord::Nyx && has(spelling));
        (nyx, has(STOP))
    }
}

/// Free decoding by `verify` of `clip` around a word that ended `end` seconds into its clock; the
/// words come back on that clock. `None` when the decoder failed. Fed once per hit, so it is
/// rebuilt at its first failure.
fn free(
    model: &Model,
    verify: &mut Recognizer,
    failures: &mut u32,
    clip: Clip,
    end: f64,
    events: &Sender<Event>,
) -> Option<Recognition> {
    let end = ((end * 1000.0) as usize + CONFIRM_TAIL_MS) * SAMPLES_PER_MS;
    let end = end.saturating_sub(clip.base).min(clip.audio.len());
    let audio = &clip.audio[end.saturating_sub(CONFIRM_HEAD)..end];
    // Free decoding keeps its own clock; this moves its words onto the clip's.
    let shift = ((clip.base + end - audio.len()) as f64 - verify.fed() as f64) / SAMPLES_PER_SEC;
    let decoded = decode(model, (verify, None), failures, 1, true, audio, events);
    let mut heard = verify.finish();
    for word in &mut heard.words {
        word.start += shift;
        word.end += shift;
    }
    decoded.map(|_| heard)
}

/// Audio a recognizer was fed, up to now, and where on its clock, in samples, it begins.
#[derive(Clone, Copy)]
struct Clip<'a> {
    audio: &'a [i16],
    base: usize,
}

impl Clip<'_> {
    /// How many samples ago `seconds` on the recognizer's clock was.
    fn samples_since(&self, seconds: f64) -> u64 {
        let at = (seconds * SAMPLES_PER_SEC) as usize;
        (self.base + self.audio.len()).saturating_sub(at) as u64
    }

    /// When `seconds` on the recognizer's clock was heard.
    fn at(&self, seconds: f64) -> Instant {
        let now = Instant::now();
        let ago = Duration::from_millis(self.samples_since(seconds) / SAMPLES_PER_MS as u64);
        now.checked_sub(ago).unwrap_or(now)
    }

    /// What she said while `from` to `to` seconds on the recognizer's clock was heard.
    fn words_of(&self, hers: &Hers, from: f64, to: f64) -> Vec<String> {
        hers.words(self.at(from), self.at(to))
    }
}

/// Feeds `samples` to `recognizer`: whether libvosk reached an endpoint, `None` when it failed.
/// The recognizer is rebuilt from `model` and `grammar` after every `rebuild_after` failures in a
/// row; of such a run only the first decoder failure and the first failed rebuild are reported.
/// An `optional` recognizer's failed rebuild is left to that decoder failure's report, as the hub
/// takes a recognizer that cannot be built for a dead engine.
fn decode(
    model: &Model,
    (recognizer, grammar): (&mut Recognizer, Option<&str>),
    failures: &mut u32,
    rebuild_after: u32,
    optional: bool,
    samples: &[i16],
    events: &Sender<Event>,
) -> Option<bool> {
    match recognizer.accept(samples) {
        Ok(endpoint) => {
            *failures = 0;
            Some(endpoint)
        }
        Err(error) => {
            let (report, rebuild) = failed_again(failures, rebuild_after);
            if report {
                let _ = events.send(Event::Error(error));
            }
            if rebuild {
                match Recognizer::new(model, grammar) {
                    Ok(fresh) => *recognizer = fresh,
                    Err(error) if *failures == rebuild_after && !optional => {
                        let _ = events.send(Event::Error(error));
                    }
                    Err(_) => {}
                }
            }
            None
        }
    }
}

/// Counts one more failure in a row: whether to report it, the first of the run, and whether to
/// rebuild, every `rebuild_after` of them.
fn failed_again(failures: &mut u32, rebuild_after: u32) -> (bool, bool) {
    *failures = failures.saturating_add(1);
    (*failures == 1, failures.is_multiple_of(rebuild_after))
}

/// Silero ends commands and whisper transcribes them, or seda on the CPU while whisper cannot; each
/// loads on its first command and unloads when idle.
struct Transcriber {
    config: CommandAsr,
    /// Shared with the one background decoding of a command. A cancelled command leaves its own
    /// running, for seconds when the server hangs, so only a command's end waits for it.
    decoders: Arc<Mutex<Decoders>>,
    vad: Option<silero::Vad>,
    /// Silero failed to load; retried after the next idle unload.
    vad_failed: bool,
    /// A Silero load failure is reported once per run.
    vad_warned: bool,
    last_used: Instant,
    /// What the command under way is spoken in.
    language: Language,
}

/// What turns a command's audio into text.
pub(crate) struct Decoders {
    server: Server,
    /// One warning per run of server failures, so a missing server does not flood the log.
    warned: bool,
    seda: SedaState,
    /// The language `seda` was loaded for.
    seda_language: Language,
    /// It failed because its files were not there, so it is tried again once they are.
    seda_missing: bool,
    config: CommandAsr,
    seda_used: Instant,
}

/// seda loads on its own thread, as it takes seconds and the engine must keep taking frames.
enum SedaState {
    Off,
    Loading(JoinHandle<Result<Seda, VoiceError>>),
    Ready(Seda),
    /// Reported once and not retried this run.
    Failed,
}

impl Transcriber {
    fn new(config: CommandAsr) -> Self {
        Self {
            decoders: Arc::new(Mutex::new(Decoders {
                server: Server::new(config.whisper.clone(), config.gpu, config.hint.clone()),
                warned: false,
                seda: SedaState::Off,
                seda_language: Language::Turkish,
                seda_missing: false,
                config: config.clone(),
                seda_used: Instant::now(),
            })),
            config,
            vad: None,
            vad_failed: false,
            vad_warned: false,
            last_used: Instant::now(),
            language: Language::Turkish,
        }
    }

    /// Waits for a decoding still under way.
    fn decoders(&self) -> MutexGuard<'_, Decoders> {
        let mut decoders = lock(&self.decoders);
        decoders.switch_gpu(self.config.gpu);
        decoders.server.language = self.language;
        decoders
    }

    /// `None` while a decoding is under way.
    fn free_decoders(&self) -> Option<MutexGuard<'_, Decoders>> {
        let mut decoders = match self.decoders.try_lock() {
            Ok(decoders) => decoders,
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        decoders.switch_gpu(self.config.gpu);
        decoders.server.language = self.language;
        Some(decoders)
    }

    /// Whether a background decoding is alive: its thread holds the only other handle.
    fn decoding(&self) -> bool {
        Arc::strong_count(&self.decoders) > 1
    }

    /// Takes hold at once, or when a decoding under way is done.
    fn switch_gpu(&mut self, gpu: bool) {
        self.config.gpu = gpu;
        drop(self.free_decoders());
    }

    /// Starts loading the server and readies the VAD as a command begins.
    fn begin(&mut self, events: &Sender<Event>) {
        self.last_used = Instant::now();
        if let Some(mut decoders) = self.free_decoders() {
            decoders.begin(events);
        }
        match &mut self.vad {
            Some(vad) => vad.reset(),
            None if self.vad_failed => {}
            None => match silero::Vad::load(&self.config.vad) {
                Ok(vad) => self.vad = Some(vad),
                Err(error) => {
                    self.vad_failed = true;
                    if !self.vad_warned {
                        self.vad_warned = true;
                        let _ = events.send(Event::Error(error));
                    }
                }
            },
        }
    }

    fn unload_idle(&mut self, events: &Sender<Event>) {
        if let Some(mut decoders) = self.free_decoders() {
            decoders.unload_idle(self.config.idle_unload, events);
        }
        if idle(self.last_used, Instant::now(), self.config.idle_unload) {
            self.vad = None;
            self.vad_failed = false;
        }
    }

    /// Starts transcribing `audio`, which holds speech, on a thread of its own; `None` while a
    /// cancelled command's is still alive, or when no thread starts.
    fn decode(&mut self, audio: &[i16], events: &Sender<Event>) -> Option<Decoding> {
        self.last_used = Instant::now();
        if self.decoding() {
            return None;
        }
        drop(self.free_decoders());
        let (decoders, audio, events) = (self.decoders.clone(), audio.to_vec(), events.clone());
        thread::Builder::new()
            .name("nyx-voice-early".into())
            .spawn(move || lock(&decoders).transcribe(&audio, &events))
            .ok()
    }
}

impl Drop for Transcriber {
    /// A stopped engine leaves no decoding inside the model files; each ends within seconds.
    fn drop(&mut self) {
        while self.decoding() {
            thread::sleep(SEDA_POLL);
        }
    }
}

/// A decoder that panicked is asked again: each request starts from its own state.
pub(crate) fn lock(decoders: &Mutex<Decoders>) -> MutexGuard<'_, Decoders> {
    decoders.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Decoders {
    fn warn(&mut self, error: VoiceError, events: &Sender<Event>) {
        if !self.warned {
            self.warned = true;
            let _ = events.send(Event::Error(error));
        }
    }

    /// Off frees the VRAM right away for whatever asked for the GPU.
    pub(crate) fn switch_gpu(&mut self, gpu: bool) {
        self.server.gpu = gpu;
        if !gpu {
            self.server.stop();
        }
    }

    fn begin(&mut self, events: &Sender<Event>) {
        if let Err(error) = self.server.warm() {
            self.warn(error, events);
        }
        // Whisper will not hear this command, so seda gets the time the user speaks to load.
        if !self.server.running() {
            self.warm_seda(events);
        }
    }

    fn unload_idle(&mut self, after: Duration, events: &Sender<Event>) {
        // A load no command waited for would otherwise hold its memory until the next command.
        self.settle_seda(events);
        self.server.unload_after(after);
        if let SedaState::Ready(_) = self.seda
            && idle(self.seda_used, Instant::now(), SEDA_IDLE)
        {
            self.seda = SedaState::Off;
        }
    }

    /// Whisper's text, else seda's when it was readied for whisper being off.
    fn transcribe(&mut self, audio: &[i16], events: &Sender<Event>) -> Option<whisper::Transcript> {
        let whisper = match self.server.transcribe(audio) {
            Ok(transcript) => {
                self.warned = false;
                transcript
            }
            Err(error) => {
                self.warn(error, events);
                None
            }
        };
        whisper.or_else(|| self.seda(audio, events))
    }

    /// Writes a piece of a meeting, loading a model for it when none is there.
    pub(crate) fn write(&mut self, audio: &[i16], events: &Sender<Event>) -> Written {
        // The one chosen now; a command's stays what it was as it began.
        let command = mem::replace(&mut self.server.language, spoken(false));
        let written = self.write_piece(audio, events);
        self.server.language = command;
        written
    }

    fn write_piece(&mut self, audio: &[i16], events: &Sender<Event>) -> Written {
        self.begin(events);
        match self.transcribe(audio, events) {
            Some(transcript) => Written::Text(transcript.text),
            None if self.server.ready() => Written::Nothing,
            None => match self.seda {
                SedaState::Ready(_) => Written::Nothing,
                // A whisper that may still come up writes it later.
                SedaState::Failed if !self.server.running() => Written::Never,
                _ => Written::Later,
            },
        }
    }

    fn warm_seda(&mut self, events: &Sender<Event>) {
        self.seda_used = Instant::now();
        // One still loading for the other language is let finish: this command goes without.
        if self.seda_language != self.server.language && !matches!(self.seda, SedaState::Loading(_))
        {
            self.seda = SedaState::Off;
        }
        if matches!(self.seda, SedaState::Failed)
            && self.seda_missing
            && self.config.spare(self.seda_language).present()
        {
            self.seda = SedaState::Off;
        }
        if let SedaState::Off = self.seda {
            self.seda_language = self.server.language;
            let paths = self.config.spare(self.server.language).clone();
            match thread::Builder::new()
                .name("nyx-voice-seda".into())
                .spawn(move || Seda::load(&paths))
            {
                Ok(loading) => self.seda = SedaState::Loading(loading),
                Err(error) => self.seda_failed(VoiceError::Thread(error.to_string()), events),
            }
        }
    }

    /// Takes a finished load without waiting; `false` while seda is still loading.
    fn settle_seda(&mut self, events: &Sender<Event>) -> bool {
        match mem::replace(&mut self.seda, SedaState::Off) {
            SedaState::Loading(loading) if !loading.is_finished() => {
                self.seda = SedaState::Loading(loading);
                return false;
            }
            SedaState::Loading(loading) => match loading.join() {
                Ok(Ok(seda)) => self.seda = SedaState::Ready(seda),
                Ok(Err(error)) => self.seda_failed(error, events),
                Err(_) => self.seda_failed(VoiceError::Thread("seda yüklenemedi".into()), events),
            },
            other => self.seda = other,
        }
        true
    }

    fn seda_failed(&mut self, error: VoiceError, events: &Sender<Event>) {
        self.seda = SedaState::Failed;
        self.seda_missing = !self.config.spare(self.seda_language).present();
        let _ = events.send(Event::Error(error));
    }

    /// seda's text for the command; `None` when it was not readied as the command began, is
    /// still loading after `SEDA_WAIT` or heard no words. A load started only now would not finish
    /// in time, and a whisper that failed now leaves seda to the next command's `begin`.
    fn seda(&mut self, audio: &[i16], events: &Sender<Event>) -> Option<whisper::Transcript> {
        let deadline = Instant::now() + SEDA_WAIT;
        while !self.settle_seda(events) {
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(SEDA_POLL);
        }
        let SedaState::Ready(seda) = &mut self.seda else {
            return None;
        };
        if self.seda_language != self.server.language {
            return None;
        }
        let mut transcript = seda.transcribe(audio);
        if let (Language::English, Some(transcript)) = (self.server.language, &mut transcript) {
            transcript.text = transcript.text.to_lowercase();
        }
        // Decoding can take a while on a busy CPU; the idle clock starts once it is done.
        self.seda_used = Instant::now();
        transcript
    }
}

impl Drop for Decoders {
    fn drop(&mut self) {
        // A detached load would still be inside the DLL and model files as the engine shuts down;
        // it ends within seconds.
        if let SedaState::Loading(loading) = mem::replace(&mut self.seda, SedaState::Off) {
            let _ = loading.join();
        }
    }
}

fn idle(last_used: Instant, now: Instant, after: Duration) -> bool {
    now.saturating_duration_since(last_used) >= after
}

/// Audio Silero heard no speech in is decoded by no model, which would invent words for silence.
fn worth_decoding(audio: &[i16], silero: bool, voiced: bool) -> bool {
    !audio.is_empty() && (voiced || !silero)
}

/// How long a command waits for speech to begin, and the most samples it hears: all whisper takes,
/// so a long sentence is not cut. A `short` one, a sentence for Kübra or her code, which the hub
/// waits 20 s for, keeps 8 s.
fn window(by: Trigger, short: bool, listen_wait: Duration) -> (Duration, usize) {
    let wait = match by {
        Trigger::Listen => listen_wait,
        Trigger::Wake | Trigger::Hotkey | Trigger::Dictate => WAIT_FOR_COMMAND,
    };
    let most = if short {
        MAX_UTTERANCE
    } else {
        whisper::MAX_AUDIO
    };
    (wait, most)
}

/// The wait for a command after a wake word the hub wants to greet is short.
fn greeting_wait(by: Trigger, tap: &crate::Tap, wait: Duration) -> Duration {
    if by == Trigger::Wake && tap.hurries() {
        GREETING_WAIT.min(wait)
    } else {
        wait
    }
}

/// Whether a key is held for it, which alone ends it.
fn held(by: Trigger) -> bool {
    matches!(by, Trigger::Hotkey | Trigger::Dictate)
}

/// Whether a command's speech is over: Silero heard it end, or the energy gate did, so a command
/// too quiet or short for Silero finishes on Vosk instead of waiting to be cancelled. The gate
/// also ends any speech after 8 s, which must not cut a listen Silero still hears.
/// shortcut: without Silero a listen still ends at the gate's 8 s, until the gate gets its own cap.
fn speech_over(by: Trigger, voiced: bool, speaking: bool, gate_end: bool) -> bool {
    (voiced && !speaking) || (gate_end && !(by == Trigger::Listen && speaking))
}

/// Drops all but the newest [`LEAD`] samples of a listen no speech has begun in, so the wait takes
/// nothing from the answer.
fn trim_wait(audio: &mut Vec<i16>, fed: &mut usize) {
    audio.drain(..audio.len().saturating_sub(LEAD));
    *fed = (*fed).min(LEAD);
}

/// What was heard since she began to speak.
#[derive(Default)]
struct Over {
    /// The newest of it, some more than [`OVER_KEPT`].
    audio: Vec<i16>,
    frames: u32,
    /// At how many looks in a row "Nyx" and "dur" were there.
    seen: (u32, u32),
}

impl Over {
    /// Takes one look's words and tells whether one of them has been there long enough to be said
    /// to its end, "Nyx" with [`CONFIRM_TAIL_MS`] after it.
    fn stays(&mut self, (nyx, stop): (bool, bool)) -> bool {
        let count = |there, seen| if there { seen + 1 } else { 0 };
        self.seen = (count(nyx, self.seen.0), count(stop, self.seen.1));
        let stays = self.seen.0 >= NYX_LOOKS || self.seen.1 >= STOP_LOOKS;
        if stays {
            self.seen = (0, 0);
        }
        stays
    }
}

enum Mode {
    Wake,
    Command {
        by: Trigger,
        /// For Kübra: it keeps 8 s and ends by silence alone, and nothing of it is checked.
        short: bool,
        since: Instant,
        heard: bool,
        fed: usize,
        parts: Vec<Recognition>,
        /// The command audio for whisper, at most `whisper::MAX_AUDIO` samples.
        audio: Vec<i16>,
        /// Silero has heard speech since the command began.
        voiced: bool,
        early: Early,
    },
}

/// The pieces of a dictation that goes on over pauses.
#[derive(Default)]
struct Pieces {
    texts: Vec<String>,
    /// How many samples they were.
    fed: usize,
}

struct Engine {
    events: Sender<Event>,
    asr: Result<Asr, VoiceError>,
    gate: Gate,
    preroll: VecDeque<[i16; FRAME]>,
    segment: Vec<i16>,
    /// Wake recognizer sample count where `segment` begins.
    segment_base: usize,
    recycle_every: usize,
    /// Wake recognizer sample count at which it is renewed next.
    recycle_at: usize,
    recycled: u32,
    /// Samples received since start; the audio clock for wake debouncing.
    heard: u64,
    /// What Nyx says aloud.
    hers: &'static Hers,
    /// The sample up to which the microphone may have heard her.
    her_until: u64,
    /// While she speaks and no command is heard.
    over: Option<Over>,
    /// When the wake word of the command now heard was said, if that was over her voice.
    called_over: Option<Instant>,
    mode: Mode,
    /// The press of the last [`Input::Dictate`].
    turn: u32,
    /// What a hands-free dictation said before its last pause; `None` for any other command.
    pieces: Option<Pieces>,
    /// When the last frame came.
    framed: Option<Instant>,
    /// [`VoiceError::MicSilent`] was told; the next frame takes it back.
    mic_gone: bool,
    pending_phrases: Option<Vec<String>>,
    /// How long the last `Input::Listen` waits for speech to begin.
    listen_wait: Duration,
    /// Tells a whole command from half a sentence; without it silence alone ends a command.
    complete: Option<Complete>,
    tap: crate::Tap,
    /// The meeting now written down.
    meeting: Option<Hearing>,
    transcriber: Option<Transcriber>,
    /// Set by `Voice::cancel`; read between inputs and once a transcription returns, so a cancel
    /// is never lost to a full input ring.
    cancelled: Arc<AtomicBool>,
}

pub fn run(
    config: Config,
    inputs: Receiver<Input>,
    input: SyncSender<Input>,
    events: Sender<Event>,
    cancelled: Arc<AtomicBool>,
) {
    let mut engine = Engine::new(&config, events);
    engine.cancelled = cancelled;
    let capture = match (&engine.asr, Signal::new()) {
        (Err(_), _) => None,
        (Ok(_), Err(error)) => {
            engine.emit(Event::Error(VoiceError::Audio(error)));
            None
        }
        (Ok(_), Ok(stop)) => {
            let stop = Arc::new(stop);
            let (signal, sink) = (stop.clone(), engine.events.clone());
            match thread::Builder::new()
                .name("nyx-voice-capture".into())
                .spawn(move || capture::run(input, sink, signal))
            {
                Ok(thread) => Some((stop, thread)),
                Err(error) => {
                    engine.emit(Event::Error(VoiceError::Thread(error.to_string())));
                    None
                }
            }
        }
    };
    engine.emit(Event::State(State::Idle));
    hear(&mut engine, &inputs);
    if let Some(meeting) = engine.meeting.take() {
        meeting.close();
    }
    // A stopped engine hears nothing; the bars must not keep its last loudness.
    crate::set_mic_level(0.0);
    crate::forget_frames();
    if let Some((stop, thread)) = capture {
        stop.set();
        let _ = thread.join();
    }
}

/// Takes what comes in until it is told to stop.
fn hear(engine: &mut Engine, inputs: &Receiver<Input>) {
    loop {
        // Only a command waits for something the microphone may never send.
        let input = if let Mode::Command { .. } = engine.mode {
            inputs.recv_timeout(MIC_LOOK)
        } else {
            inputs.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        engine.take_cancel();
        let input = match input {
            Ok(input) => input,
            Err(RecvTimeoutError::Timeout) => {
                engine.look_for_mic();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match input {
            Input::Frame(frame) => engine.frame(&frame),
            Input::HotkeyDown => engine.begin(Trigger::Hotkey, false),
            Input::HotkeyUp => engine.let_go(Trigger::Hotkey, true),
            Input::Dictate { turn, free } => {
                engine.turn = turn;
                engine.dictate(free);
            }
            // The late end of an earlier press ends nothing.
            Input::DictateEnd { turn, keep } => {
                if turn == engine.turn {
                    engine.let_go(Trigger::Dictate, keep);
                }
            }
            Input::Listen { wait, code } => {
                engine.listen_wait = wait;
                engine.begin(Trigger::Listen, code);
            }
            // Only wakes the loop; the flag above did the work.
            Input::Cancel => {}
            Input::Phrases(phrases) => {
                engine.pending_phrases = Some(phrases);
                engine.apply_phrases();
            }
            Input::Gpu(gpu) => {
                if let Some(transcriber) = &mut engine.transcriber {
                    transcriber.switch_gpu(gpu);
                }
            }
            Input::Meeting(notes) => engine.meet(notes),
            Input::Stop => break,
        }
    }
}

impl Engine {
    fn new(config: &Config, events: Sender<Event>) -> Self {
        let asr = Asr::load(config, &events);
        if let Err(error) = &asr {
            let _ = events.send(Event::Error(error.clone()));
        }
        Self {
            events,
            asr,
            gate: Gate::default(),
            preroll: VecDeque::with_capacity(PREROLL),
            segment: Vec::new(),
            segment_base: 0,
            recycle_every: RECYCLE_WAKE,
            recycle_at: RECYCLE_WAKE,
            recycled: 0,
            heard: 0,
            hers: &HERS,
            her_until: 0,
            over: None,
            called_over: None,
            mode: Mode::Wake,
            turn: 0,
            pieces: None,
            framed: None,
            mic_gone: false,
            pending_phrases: None,
            listen_wait: WAIT_FOR_COMMAND,
            complete: config.complete.clone(),
            tap: config.tap.clone(),
            meeting: None,
            transcriber: config.command.clone().map(Transcriber::new),
            cancelled: Arc::default(),
        }
    }

    /// Ends the command being heard if a cancel came; one that came while idle is used up.
    fn take_cancel(&mut self) {
        if self.cancelled.swap(false, Ordering::AcqRel)
            && let Mode::Command { .. } = self.mode
        {
            self.cancel();
        }
    }

    /// Ends a command once the microphone has sent nothing for [`MIC_GONE`]: with what was said until
    /// then, else with a word about it. A held key is the user's to let go.
    fn look_for_mic(&mut self) {
        let Mode::Command {
            by,
            since,
            heard,
            voiced,
            ..
        } = self.mode
        else {
            return;
        };
        let last = self.framed.map_or(since, |at| at.max(since));
        if held(by) || last.elapsed() < MIC_GONE {
            return;
        }
        // No frame comes to take the bars down.
        crate::set_mic_level(0.0);
        if heard || voiced {
            return self.finish();
        }
        self.cancel();
        self.mic_gone = true;
        self.emit(Event::Error(VoiceError::MicSilent));
    }

    fn emit(&self, event: Event) {
        // The hub dropping its receiver only means nobody listens any more.
        let _ = self.events.send(event);
    }

    fn frame(&mut self, frame: &[i16; FRAME]) {
        self.heard += frame.len() as u64;
        crate::note_frame(frame);
        self.framed = Some(Instant::now());
        if mem::take(&mut self.mic_gone) {
            self.emit(Event::Microphone);
        }
        let vad = self.gate.push(frame);
        let hearing = matches!(self.mode, Mode::Command { .. });
        crate::set_mic_level(if hearing {
            gate::loudness(gate::rms(frame))
        } else {
            0.0
        });
        let audible = self.hers.audible();
        if audible {
            self.her_until = self.heard;
        }
        if !audible || hearing {
            self.over = None;
        } else if self.over(frame) {
            return;
        }
        if let (Some(meeting), Some(transcriber)) = (&mut self.meeting, &self.transcriber) {
            meeting.now(hearing, transcriber.config.gpu);
            if audible || hearing {
                meeting.rest();
            } else {
                meeting.hear(frame);
            }
        }
        // Whether no wake word can still be found in what was heard.
        let mut settled = matches!(vad, Vad::Silence | Vad::End);
        let Ok(asr) = &mut self.asr else { return };
        match &mut self.mode {
            Mode::Wake => match vad {
                Vad::Silence => {
                    if let Some(transcriber) = &mut self.transcriber {
                        transcriber.unload_idle(&self.events);
                    }
                    if self.preroll.len() == PREROLL {
                        self.preroll.pop_front();
                    }
                    self.preroll.push_back(*frame);
                }
                Vad::Start => {
                    if asr.wake.fed() >= self.recycle_at {
                        match asr.rebuild(Which::Wake) {
                            Ok(()) => {
                                self.recycle_at = self.recycle_every;
                                self.recycled += 1;
                            }
                            Err(error) => {
                                // Retrying on every segment would repeat the same error; wait another window.
                                self.recycle_at += self.recycle_every;
                                let _ = self.events.send(Event::Error(error));
                            }
                        }
                    }
                    self.segment.clear();
                    self.segment_base = asr.wake.fed();
                    self.segment.extend(self.preroll.drain(..).flatten());
                    self.segment.extend_from_slice(frame);
                    if asr.accept(Which::Wake, &self.segment, &self.events) {
                        settled = true;
                        let recognition = asr.wake.result();
                        self.wake(recognition, true);
                    }
                }
                Vad::Speech => {
                    // The preroll comes on top of the gate's longest speech, so a wake word in its
                    // last moments is still there for free decoding to check.
                    if self.segment.len() < MAX_UTTERANCE + PREROLL * FRAME {
                        self.segment.extend_from_slice(frame);
                    }
                    if asr.accept(Which::Wake, frame, &self.events) {
                        settled = true;
                        let recognition = asr.wake.result();
                        self.wake(recognition, true);
                    }
                }
                Vad::End => {
                    self.segment.extend_from_slice(frame);
                    asr.accept(Which::Wake, frame, &self.events);
                    let recognition = asr.wake.finish();
                    self.wake(recognition, false);
                    self.segment.clear();
                }
            },
            Mode::Command {
                by,
                short,
                since,
                heard,
                fed,
                parts,
                audio,
                voiced,
                early,
            } => {
                let (wait, cap) = window(*by, *short, self.listen_wait);
                let free = *by == Trigger::Dictate && self.pieces.is_some();
                if *fed < cap {
                    *fed += frame.len();
                    if asr.accept(Which::Command, frame, &self.events) {
                        parts.push(asr.command.result());
                    }
                }
                if self.transcriber.is_some() && audio.len() < whisper::MAX_AUDIO {
                    audio.extend_from_slice(frame);
                }
                *heard |= vad == Vad::Start;
                let full = *fed >= cap;
                let gate_end = *heard && vad == Vad::End;
                let silero = self.transcriber.as_mut().and_then(|t| t.vad.as_mut());
                // Without Silero the energy gate's own end decides, as before.
                let (ended, waiting) = match silero {
                    Some(silero) => {
                        let speaking = silero.push(frame);
                        *voiced |= speaking;
                        let judge = self
                            .complete
                            .as_ref()
                            .filter(|_| *voiced && !*short && !held(*by));
                        let ended = match (judge, &mut self.transcriber) {
                            (Some(complete), Some(transcriber)) => {
                                early.over(speaking, complete, || {
                                    transcriber.decode(audio, &self.events)
                                })
                            }
                            _ => speech_over(*by, *voiced, speaking, gate_end),
                        };
                        (ended, !*voiced && !*heard)
                    }
                    None => (gate_end, !*heard),
                };
                if waiting && (free || *by == Trigger::Listen) {
                    trim_wait(audio, fed);
                }
                match by {
                    Trigger::Dictate if free && (ended || full) => self.close(false),
                    // Any other dictation that is full still waits for the key: it is written where the
                    // cursor is once that is up.
                    Trigger::Hotkey if full => self.finish(),
                    Trigger::Wake | Trigger::Listen if ended || full => self.finish(),
                    Trigger::Wake | Trigger::Listen
                        if waiting && since.elapsed() > greeting_wait(*by, &self.tap, wait) =>
                    {
                        self.cancel()
                    }
                    _ => {}
                }
            }
        }
        if let (Some(meeting), Mode::Wake) = (&mut self.meeting, &self.mode) {
            meeting.cut(settled);
        }
    }

    /// Begins a meeting whose words go to `notes`; the one that runs ends, with or without a next.
    fn meet(&mut self, notes: Option<Sender<Meeting>>) {
        if let Some(meeting) = self.meeting.take() {
            meeting.end();
        }
        let Some(notes) = notes else { return };
        let started = match (&self.asr, &self.transcriber) {
            (Err(error), _) => Err(error.clone()),
            (_, None) => Err(VoiceError::Library("yazıya döken model kapalı".into())),
            (Ok(_), Some(transcriber)) => {
                let config = &transcriber.config;
                let decoders = &transcriber.decoders;
                let events = self.events.clone();
                Hearing::start(&config.vad, decoders, config.gpu, notes.clone(), events)
            }
        };
        match started {
            Ok(meeting) => self.meeting = Some(meeting),
            // Fails only when nobody waits for the notes any more.
            Err(error) => drop(notes.send(Meeting::Failed(error))),
        }
    }

    /// Hears one frame while she speaks. Her own voice holds the energy gate open, so words said
    /// over it are looked for as they come instead of at the gate's end: "Nyx" begins a command,
    /// which is `true`, and "dur" said alone is told to the hub.
    fn over(&mut self, frame: &[i16; FRAME]) -> bool {
        let Ok(asr) = &mut self.asr else { return false };
        let mut over = self.over.take().unwrap_or_else(|| {
            // A fresh recognizer for every reply keeps its clock small and exact; the old one
            // still works when it cannot be built.
            if asr.rebuild(Which::Over).is_err() {
                asr.over.finish();
            }
            Over::default()
        });
        if over.audio.len() >= 2 * OVER_KEPT {
            over.audio.drain(..OVER_KEPT);
        }
        over.audio.extend_from_slice(frame);
        over.frames += 1;
        let words = if asr.accept(Which::Over, frame, &self.events) {
            asr.over.result().words
        } else if over.frames.is_multiple_of(OVER_LOOK) {
            if over.stays(asr.called()) {
                asr.over.finish().words
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let clip = Clip {
            audio: &over.audio,
            base: asr.over.fed().saturating_sub(over.audio.len()),
        };
        if let Some(hit) = self.confirmed(&words, clip) {
            self.command(hit, clip, self.gate.active());
            return true;
        }
        if self.hushed(&words, clip) {
            self.emit(Event::Hush);
        }
        self.over = Some(over);
        false
    }

    /// Whether one of `words` is a "dur" the user said alone over her voice.
    fn hushed(&mut self, words: &[Word], clip: Clip) -> bool {
        let Ok(asr) = &mut self.asr else { return false };
        asr.recycle_verify(&self.events);
        words.iter().any(|word| {
            let slot = &mut asr.failures[Which::Verify as usize];
            word.confidence >= STOP_SURE
                && word.word == STOP
                && free(
                    &asr.model,
                    &mut asr.verify,
                    slot,
                    clip,
                    word.end,
                    &self.events,
                )
                .is_some_and(|heard| {
                    said_alone(
                        word,
                        &heard.words,
                        &clip.words_of(self.hers, word.start, word.end),
                    )
                })
        })
    }

    /// `ongoing` means the speech segment is still running after `recognition`.
    fn wake(&mut self, recognition: Recognition, ongoing: bool) {
        let segment = mem::take(&mut self.segment);
        let clip = Clip {
            audio: &segment,
            base: self.segment_base,
        };
        match self.confirmed(&recognition.words, clip) {
            Some(hit) => self.command(hit, clip, ongoing),
            None => self.segment = segment,
        }
    }

    /// The wake word among `words` that free decoding of `clip`, their audio, backs.
    fn confirmed(&mut self, words: &[Word], clip: Clip) -> Option<Hit> {
        let asr = self.asr.as_mut().ok()?;
        let audio_time = Duration::from_millis(self.heard / SAMPLES_PER_MS as u64);
        // The wake grammar forces any speech into its few words: a noisy "Nyx" or a command came
        // out as "kübra" at 0.83 to 0.98, above her threshold. Free decoding of the same audio
        // rarely hears her name then, so her privileged mode also needs it there. Plain talk
        // ("müziği durdur") came out as "ni x" at 0.81 to 0.84 the same way, so Nyx needs free
        // decoding to back her hit too.
        asr.recycle_verify(&self.events);
        let (events, heard) = (&self.events, self.heard);
        let (hers, her_until) = (self.hers, self.her_until);
        let Asr {
            model,
            verify,
            failures,
            detector,
            ..
        } = asr;
        let confirm = |hit: &Hit| {
            let over = heard.saturating_sub(clip.samples_since(hit.start)) < her_until;
            // Over Nyx's voice Kübra's name is taken for an echo, as before.
            if over && hit.word == WakeWord::Kubra {
                return false;
            }
            let slot = &mut failures[Which::Verify as usize];
            let free = free(model, verify, slot, clip, hit.end, events);
            match (hit.word, free) {
                (WakeWord::Kubra, Some(free)) => hears(WakeWord::Kubra, &free),
                // A failure only means her name was not heard.
                (WakeWord::Kubra, None) => false,
                (WakeWord::Nyx, Some(free)) if over => {
                    let hers = clip.words_of(hers, hit.start, hit.end);
                    calls_over_her(&free.words, hit.start, hit.end, &hers)
                }
                (WakeWord::Nyx, Some(free)) => sounds_like_nyx(&free.words, hit.start, hit.end),
                // A failing decoder must not leave Nyx deaf: her grammar hit stands then, as
                // before, unless it may be her own voice.
                (WakeWord::Nyx, None) => !over,
            }
        };
        detector.pick(words, audio_time, confirm)
    }

    /// Begins the command after `hit`, a wake word found in `clip`.
    fn command(&mut self, hit: Hit, clip: Clip, ongoing: bool) {
        let now = Instant::now();
        let over = self.heard.saturating_sub(clip.samples_since(hit.start)) < self.her_until;
        self.emit(Event::Wake {
            word: hit.word,
            confidence: hit.confidence,
            at: now,
            over,
        });
        self.called_over = over.then(|| clip.at(hit.start));
        if let Some(meeting) = &mut self.meeting {
            meeting.called(clip.samples_since(hit.start) as usize);
        }
        let Ok(asr) = &mut self.asr else { return };
        // The gate's speech, or a word found over her voice, is still being decoded.
        asr.wake.finish();
        let end = ((hit.end * 1000.0) as usize).saturating_sub(CUT_GUARD_MS) * SAMPLES_PER_MS;
        let cut = end.saturating_sub(clip.base).min(clip.audio.len());
        let tail = &clip.audio[cut..];
        self.tap.set(&clip.audio[..cut]);
        let mut parts = Vec::new();
        if asr.accept(Which::Command, tail, &self.events) {
            parts.push(asr.command.result());
        }
        let same_breath = tail.len() > SAME_BREATH;
        let mut heard = ongoing || same_breath;
        let mut voiced = false;
        let mut audio = Vec::new();
        if let Some(transcriber) = &mut self.transcriber {
            transcriber.language = spoken(hit.word == WakeWord::Kubra);
            transcriber.begin(&self.events);
            if let Some(silero) = &mut transcriber.vad {
                // Fed the wake word's end, Silero reports speech about a second later and ends the
                // command then; and a gate held open by noise is no command, so Silero decides.
                voiced = silero.push(&tail[(CUT_GUARD_MS * SAMPLES_PER_MS).min(tail.len())..]);
                heard = voiced;
            }
            audio.extend_from_slice(&tail[..tail.len().min(whisper::MAX_AUDIO)]);
        }
        let tail_len = tail.len();
        let short = hit.word == WakeWord::Kubra;
        self.mode = Mode::Command {
            by: Trigger::Wake,
            short,
            since: now,
            heard,
            fed: tail_len,
            parts,
            audio,
            voiced,
            early: Early::default(),
        };
        self.emit(Event::State(State::Listening));
        // The next frame asks whether what was said in the same breath is a whole command.
        let judged = voiced && !short && self.complete.is_some();
        if !ongoing && same_breath && !judged {
            self.finish();
        }
    }

    /// A held hotkey hears until it is let go; a listen button waits for speech to start and end.
    /// `short` is a listen for Kübra's code.
    fn begin(&mut self, by: Trigger, short: bool) {
        let asr = match &mut self.asr {
            Ok(asr) => asr,
            Err(error) => {
                let error = error.clone();
                return self.emit(Event::Error(error));
            }
        };
        // Before the other models, whose errors do not end it.
        if by == Trigger::Dictate {
            let _ = self.events.send(Event::Dictating(self.turn));
        }
        self.pieces = None;
        if let Mode::Command { .. } = self.mode {
            asr.command.finish();
        }
        if self.gate.active() {
            asr.wake.finish();
        }
        self.segment.clear();
        self.called_over = None;
        if let Some(meeting) = &mut self.meeting {
            meeting.rest();
        }
        if let Some(transcriber) = &mut self.transcriber {
            transcriber.language = spoken(short);
            transcriber.begin(&self.events);
        }
        self.mode = Mode::Command {
            by,
            short,
            since: Instant::now(),
            heard: held(by),
            fed: 0,
            parts: Vec::new(),
            audio: Vec::new(),
            voiced: false,
            early: Early::default(),
        };
        self.emit(Event::State(State::Listening));
    }

    /// Hears words to be written; `free`, over pauses until [`Engine::let_go`].
    fn dictate(&mut self, free: bool) {
        self.begin(Trigger::Dictate, false);
        if let (true, Mode::Command { heard, .. }) = (free, &mut self.mode) {
            *heard = false;
            self.pieces = Some(Pieces::default());
        }
    }

    /// Hears the next piece of a hands-free dictation. What came in while the last one was written
    /// waits in the ring.
    /// shortcut: the ring holds 2.5 s, so on a slow CPU the first words after a pause may be lost;
    /// decode the pieces on a thread of their own if that happens.
    fn hear_on(&mut self, pieces: Pieces) {
        self.pieces = Some(pieces);
        if let Some(transcriber) = &mut self.transcriber {
            transcriber.begin(&self.events);
        }
        self.mode = Mode::Command {
            by: Trigger::Dictate,
            short: false,
            since: Instant::now(),
            heard: false,
            fed: 0,
            parts: Vec::new(),
            audio: Vec::new(),
            voiced: false,
            early: Early::default(),
        };
    }

    /// The held key of `by` came up; one whose command is over already ends nothing.
    fn let_go(&mut self, key: Trigger, keep: bool) {
        match self.mode {
            Mode::Command { by, .. } if by == key && keep => self.finish(),
            Mode::Command { by, .. } if by == key => self.cancel(),
            _ => {}
        }
    }

    fn finish(&mut self) {
        self.close(true);
    }

    /// Ends the command; one that is not the `last` piece of a hands-free dictation goes on.
    fn close(&mut self, last: bool) {
        let Mode::Command {
            by,
            fed,
            mut parts,
            audio,
            voiced,
            early,
            ..
        } = mem::replace(&mut self.mode, Mode::Wake)
        else {
            return;
        };
        match by {
            Trigger::Wake => self.tap.add(&audio),
            _ => self.tap.set(&audio),
        }
        if last {
            self.emit(Event::State(State::Processing));
        }
        let called_over = self.called_over.take();
        let Ok(asr) = &mut self.asr else { return };
        parts.push(asr.command.finish());
        let words: Vec<_> = parts
            .iter()
            .flat_map(|part| part.words.iter().cloned())
            .collect();
        let whole = Recognition {
            text: parts
                .iter()
                .map(|part| part.text.as_str())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            words,
        };
        // Before whisper takes its time.
        let ended = whole.words.iter().rfind(|word| word.word != "[unk]");
        let clock = Clip {
            audio: &[],
            base: asr.command.fed(),
        };
        let ended = ended.map(|word| clock.at(word.end));
        let transcript = match early.take() {
            Some(transcript) => transcript,
            None => self.transcribe(&audio, voiced),
        };
        let english = (self.transcriber.as_ref()).is_some_and(|t| t.language == Language::English);
        let (mut text, also, confidence) = match transcript {
            Some(transcript) => {
                let also = if english {
                    String::new()
                } else {
                    second_hearing(&whole.text, &transcript.text)
                };
                (transcript.text, also, transcript.confidence)
            }
            // What the Turkish Vosk makes of English is nobody's words.
            None if english => Default::default(),
            None => (whole.text.clone(), String::new(), whole.confidence()),
        };
        // Cancelled while whisper was busy: the words are dropped.
        if self.cancelled.swap(false, Ordering::AcqRel) {
            return self.idle();
        }
        let mut fed = fed;
        if let Some(mut pieces) = self.pieces.take() {
            pieces.fed += fed;
            // Vosk makes words of the silence after the last pause.
            if voiced || self.transcriber.is_none() {
                pieces.texts.push(text);
            }
            if !last {
                return self.hear_on(pieces);
            }
            (text, fed) = (pieces.texts.join(" "), pieces.fed);
        }
        // Said over her voice, the wake word is followed by the rest of what she was saying until
        // she is cut; that is not the command, which is still to come.
        if let Some(called) = called_over
            && self.hers.rest(&text, called, ended)
        {
            return self.begin(Trigger::Wake, false);
        }
        self.lend_audio();
        self.emit(Event::Utterance {
            text,
            also,
            by,
            confidence,
            audio_ms: u32::try_from(fed / SAMPLES_PER_MS).unwrap_or(u32::MAX),
        });
        self.idle();
    }

    /// Whisper's text for the command, else seda's when it was readied for whisper being off;
    /// `None` keeps Vosk's.
    fn transcribe(&mut self, audio: &[i16], voiced: bool) -> Option<whisper::Transcript> {
        let transcriber = self.transcriber.as_mut()?;
        if !worth_decoding(audio, transcriber.vad.is_some(), voiced) {
            return None;
        }
        transcriber.last_used = Instant::now();
        transcriber.decoders().transcribe(audio, &self.events)
    }

    fn cancel(&mut self) {
        self.called_over = None;
        if let Ok(asr) = &mut self.asr {
            asr.command.finish();
        }
        self.mode = Mode::Wake;
        self.lend_audio();
        self.idle();
    }

    /// Ahead of what it belongs to, on the same channel, so the two cannot be mismatched.
    fn lend_audio(&mut self) {
        if self.tap.armed() {
            self.emit(Event::Audio(self.tap.take()));
        }
    }

    fn idle(&mut self) {
        self.preroll.clear();
        self.pieces = None;
        // Speech still running after a command must line up with the wake recognizer's clock.
        self.segment.clear();
        if let Ok(asr) = &self.asr {
            self.segment_base = asr.wake.fed();
        }
        self.apply_phrases();
        self.emit(Event::State(State::Idle));
    }

    fn apply_phrases(&mut self) {
        if let (Mode::Wake, Ok(asr)) = (&self.mode, &mut self.asr)
            && let Some(phrases) = self.pending_phrases.take()
            && let Err(error) = asr.set_phrases(&phrases)
        {
            self.emit(Event::Error(error));
        }
    }
}

/// What a command is spoken in; a `short` one is for Kübra, who knows only Turkish.
fn spoken(short: bool) -> Language {
    if short {
        Language::Turkish
    } else {
        crate::language()
    }
}

/// What Vosk heard of the words another model wrote as `text`, for the hub to guess from; empty
/// when it adds nothing.
fn second_hearing(vosk: &str, text: &str) -> String {
    let plain = |s: &str| {
        s.replace('I', "ı")
            .replace('İ', "i")
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let heard: Vec<&str> = vosk.split_whitespace().filter(|w| *w != "[unk]").collect();
    let heard = heard.join(" ");
    if text.is_empty() || plain(&heard) == plain(text) {
        String::new()
    } else {
        heard
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_second_hearing_that_differs_is_passed_on() {
        assert_eq!(super::second_hearing("ışıkları aç", "Işıkları aç."), "");
        assert_eq!(
            super::second_hearing("[unk] ışık aç [unk]", "Zırva"),
            "ışık aç"
        );
        assert_eq!(super::second_hearing("[unk]", "Zırva"), "");
        assert_eq!(super::second_hearing("ışık aç", ""), "");
    }

    use std::sync::mpsc;

    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;

    use super::*;

    fn rss_mb() -> f64 {
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok =
            unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) }.as_bool();
        assert!(ok);
        counters.WorkingSetSize as f64 / 1_048_576.0
    }

    /// 16 kHz mono 16-bit PCM samples of a RIFF file.
    fn wav(bytes: &[u8]) -> Vec<i16> {
        let mut at = 12;
        while at + 8 <= bytes.len() {
            let len =
                u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
                    as usize;
            let body = &bytes[at + 8..(at + 8 + len).min(bytes.len())];
            if &bytes[at..at + 4] == b"fmt " {
                assert_eq!(
                    &body[..16],
                    &[1, 0, 1, 0, 0x80, 0x3E, 0, 0, 0, 0x7D, 0, 0, 2, 0, 16, 0]
                );
            }
            if &bytes[at..at + 4] == b"data" {
                return body
                    .as_chunks()
                    .0
                    .iter()
                    .map(|&pair| i16::from_le_bytes(pair))
                    .collect();
            }
            at += 8 + len + len % 2;
        }
        panic!("no data chunk");
    }

    fn feed(engine: &mut Engine, audio: &[i16]) -> Duration {
        let mut slowest = Duration::ZERO;
        for frame in audio.as_chunks::<FRAME>().0 {
            let started = Instant::now();
            engine.frame(frame);
            slowest = slowest.max(started.elapsed());
        }
        slowest
    }

    /// Every call here is made on the engine's thread, which must keep taking audio while a server
    /// that hangs still holds a cancelled command's decoding.
    #[test]
    fn a_hung_decoding_blocks_nothing_and_stays_the_only_one() {
        let nowhere = std::env::temp_dir().join("nyx-no-models-here");
        let mut transcriber = Transcriber::new(CommandAsr::under(&nowhere));
        let (events, _received) = mpsc::channel();
        let (locked, hangs) = mpsc::channel();
        let (release, hung) = mpsc::channel::<()>();
        let decoders = transcriber.decoders.clone();
        let old = thread::spawn(move || {
            let _held = lock(&decoders);
            let _ = locked.send(());
            let _ = hung.recv();
        });
        hangs.recv().expect("decoding");
        transcriber.begin(&events);
        transcriber.unload_idle(&events);
        transcriber.switch_gpu(false);
        assert!(transcriber.decode(&[0; FRAME], &events).is_none());
        assert!(transcriber.free_decoders().is_none(), "still hung");
        release.send(()).expect("hung");
        old.join().expect("ends");
        let server_on = transcriber.free_decoders().map(|d| d.server.gpu);
        assert_eq!(server_on, Some(false), "the switch is not lost");
        let next = transcriber.decode(&[0; FRAME], &events).expect("decodes");
        assert_eq!(next.join().expect("ends"), None);
    }

    #[test]
    fn missing_model_is_reported_on_start_and_on_hotkey() {
        let (events, received) = mpsc::channel();
        let config = Config {
            model_dir: "nowhere/model".into(),
            library: "nowhere/libvosk.dll".into(),
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        engine.frame(&[0; FRAME]);
        engine.begin(Trigger::Hotkey, false);
        engine.let_go(Trigger::Hotkey, true);
        let messages: Vec<String> = received
            .try_iter()
            .map(|event| match event {
                Event::Error(error) => error.to_string(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(messages.len(), 2);
        assert!(
            messages
                .iter()
                .all(|message| message.starts_with("ses modeli yok"))
        );
    }

    #[test]
    fn listen_reports_a_missing_model_and_cancel_ends_only_a_command() {
        let (events, received) = mpsc::channel();
        let config = Config {
            model_dir: "nowhere/model".into(),
            library: "nowhere/libvosk.dll".into(),
            command: None,
            ..Config::new().expect("config")
        };
        let (inputs_tx, inputs) = mpsc::sync_channel(8);
        for input in [
            Input::Cancel,
            Input::Listen {
                wait: WAIT_FOR_COMMAND,
                code: false,
            },
            Input::Stop,
        ] {
            inputs_tx.send(input).expect("queued");
        }
        run(config.clone(), inputs, inputs_tx, events, Arc::default());
        let heard: Vec<Event> = received.try_iter().collect();
        assert!(
            matches!(heard.as_slice(), [Event::Error(_), Event::State(State::Idle), Event::Error(error)] if error.to_string().starts_with("ses modeli yok")),
            "{heard:?}"
        );

        let (events, received) = mpsc::channel();
        let mut engine = Engine::new(&config, events);
        received.try_iter().for_each(drop);
        engine.mode = Mode::Command {
            by: Trigger::Listen,
            short: false,
            since: Instant::now(),
            heard: false,
            fed: 0,
            parts: Vec::new(),
            audio: Vec::new(),
            voiced: false,
            early: Early::default(),
        };
        engine.frame(&[0; FRAME]);
        engine.cancelled.store(true, Ordering::Release);
        engine.take_cancel();
        assert!(matches!(engine.mode, Mode::Wake));
        assert!(!engine.cancelled.load(Ordering::Acquire), "used up");
        assert!(matches!(
            received.try_iter().collect::<Vec<_>>().as_slice(),
            [Event::State(State::Idle)]
        ));
    }

    /// What the engine tells of a command by `by` whose microphone sent its last frame `quiet` ago,
    /// followed by one more frame when `back`.
    fn without_frames(by: Trigger, heard: bool, quiet: Duration, back: bool) -> Vec<Event> {
        let (events, received) = mpsc::channel();
        let config = Config {
            model_dir: "nowhere/model".into(),
            library: "nowhere/libvosk.dll".into(),
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        received.try_iter().for_each(drop);
        engine.mode = Mode::Command {
            by,
            short: false,
            since: Instant::now()
                .checked_sub(MIC_GONE * 2)
                .expect("up for seconds"),
            heard,
            fed: 0,
            parts: Vec::new(),
            audio: Vec::new(),
            voiced: false,
            early: Early::default(),
        };
        engine.framed = Instant::now().checked_sub(quiet);
        let (sender, inputs) = mpsc::sync_channel(8);
        let later = thread::spawn(move || {
            thread::sleep(MIC_LOOK * 3);
            if back {
                sender.send(Input::Frame([0; FRAME])).expect("queued");
            }
            sender.send(Input::Stop).expect("queued");
        });
        hear(&mut engine, &inputs);
        later.join().expect("ends");
        received.try_iter().collect()
    }

    #[test]
    fn a_listen_without_a_microphone_ends_and_says_why() {
        let told = without_frames(Trigger::Listen, false, MIC_GONE, true);
        assert!(
            matches!(
                told.as_slice(),
                [
                    Event::State(State::Idle),
                    Event::Error(VoiceError::MicSilent),
                    Event::Microphone
                ]
            ),
            "{told:?}"
        );
        assert_eq!(
            VoiceError::MicSilent.to_string(),
            "mikrofondan ses gelmiyor"
        );
    }

    #[test]
    fn what_was_said_before_the_microphone_went_is_kept() {
        let told = without_frames(Trigger::Wake, true, MIC_GONE, false);
        assert!(
            matches!(told.as_slice(), [Event::State(State::Processing)]),
            "{told:?}"
        );
    }

    #[test]
    fn only_its_own_key_ends_a_dictation_and_unwanted_words_are_dropped() {
        let command = |by| Mode::Command {
            by,
            short: false,
            since: Instant::now(),
            heard: true,
            fed: 0,
            parts: Vec::new(),
            audio: Vec::new(),
            voiced: false,
            early: Early::default(),
        };
        let (events, received) = mpsc::channel();
        let config = Config {
            model_dir: "nowhere/model".into(),
            library: "nowhere/libvosk.dll".into(),
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        received.try_iter().for_each(drop);
        for (by, key) in [
            (Trigger::Dictate, Trigger::Hotkey),
            (Trigger::Hotkey, Trigger::Dictate),
            (Trigger::Wake, Trigger::Dictate),
        ] {
            engine.mode = command(by);
            for keep in [true, false] {
                engine.let_go(key, keep);
            }
            assert!(matches!(engine.mode, Mode::Command { .. }), "{by:?}");
            assert!(received.try_iter().next().is_none());
        }
        engine.mode = command(Trigger::Dictate);
        engine.let_go(Trigger::Dictate, false);
        let told: Vec<Event> = received.try_iter().collect();
        assert!(
            matches!(told.as_slice(), [Event::State(State::Idle)]),
            "{told:?}"
        );
        engine.mode = command(Trigger::Dictate);
        engine.let_go(Trigger::Dictate, true);
        let told: Vec<Event> = received.try_iter().collect();
        assert!(
            matches!(told.as_slice(), [Event::State(State::Processing), ..]),
            "{told:?}"
        );
        // The end of an earlier press, held up on its way, is not that of this one.
        engine.turn = 2;
        for (turn, over) in [(1, false), (2, true)] {
            engine.mode = command(Trigger::Dictate);
            let (input, inputs) = mpsc::sync_channel(2);
            for end in [Input::DictateEnd { turn, keep: true }, Input::Stop] {
                assert!(input.send(end).is_ok());
            }
            hear(&mut engine, &inputs);
            assert_eq!(matches!(engine.mode, Mode::Wake), over, "{turn}");
        }
    }

    #[test]
    fn a_hands_free_dictation_goes_on_over_a_pause_and_ends_with_all_its_words() {
        let (events, received) = mpsc::channel();
        let config = Config {
            model_dir: "nowhere/model".into(),
            library: "nowhere/libvosk.dll".into(),
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        received.try_iter().for_each(drop);
        engine.hear_on(Pieces::default());
        assert!(matches!(
            engine.mode,
            Mode::Command {
                by: Trigger::Dictate,
                heard: false,
                ..
            }
        ));
        engine.hear_on(Pieces {
            texts: vec!["bir".into()],
            fed: FRAME,
        });
        assert!(received.try_iter().next().is_none(), "nobody is told");
        engine.let_go(Trigger::Dictate, false);
        assert!(matches!(engine.mode, Mode::Wake), "Esc");
        assert!(engine.pieces.is_none());
        // Without models nothing begins, so nothing is kept for a later command either.
        engine.dictate(true);
        assert!(engine.pieces.is_none());
    }

    #[test]
    fn a_held_key_and_a_short_gap_wait_for_the_microphone() {
        let told = without_frames(Trigger::Hotkey, false, MIC_GONE, false);
        assert!(told.is_empty(), "{told:?}");
        let told = without_frames(Trigger::Listen, false, MIC_GONE / 3, false);
        assert!(told.is_empty(), "{told:?}");
    }

    #[test]
    fn a_listen_waits_as_asked_and_only_kubra_s_words_keep_eight_seconds() {
        let eight = Duration::from_secs(8);
        for by in [Trigger::Listen, Trigger::Wake, Trigger::Hotkey] {
            let wait = if by == Trigger::Listen {
                eight
            } else {
                WAIT_FOR_COMMAND
            };
            assert_eq!(window(by, false, eight), (wait, whisper::MAX_AUDIO));
            assert_eq!(window(by, true, eight), (wait, MAX_UTTERANCE), "her code");
        }
    }

    #[test]
    fn the_gate_s_longest_speech_does_not_cut_a_listen() {
        assert!(!speech_over(Trigger::Listen, true, true, true));
        assert!(speech_over(Trigger::Wake, true, true, true));
        assert!(speech_over(Trigger::Listen, true, false, false), "silence");
        assert!(speech_over(Trigger::Listen, false, false, true), "quiet");
        assert!(!speech_over(Trigger::Listen, false, false, false));
    }

    #[test]
    fn the_wait_takes_nothing_from_the_answer() {
        let (mut audio, mut fed) = (vec![0; LEAD], LEAD + FRAME);
        audio.extend([7; FRAME]);
        trim_wait(&mut audio, &mut fed);
        assert_eq!((audio.len(), fed), (LEAD, LEAD));
        assert!(audio.ends_with(&[7; FRAME]), "the newest stays");
        let (mut audio, mut fed) = (Vec::new(), FRAME);
        trim_wait(&mut audio, &mut fed);
        assert_eq!((audio.len(), fed), (0, FRAME));
    }

    #[test]
    fn failing_whisper_warns_once_and_keeps_vosk() {
        let (events, received) = mpsc::channel();
        let nowhere = std::path::Path::new(r"C:\nowhere\models");
        let config = Config {
            model_dir: nowhere.join("vosk"),
            library: nowhere.join("libvosk.dll"),
            command: Some(CommandAsr::under(nowhere)),
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        received.try_iter().for_each(drop);
        // As a command begins, whisper fails to start and seda starts loading in its place.
        let events = engine.events.clone();
        engine
            .transcriber
            .as_mut()
            .expect("transcriber")
            .begin(&events);
        for _ in 0..3 {
            assert_eq!(engine.transcribe(&[100; FRAME], true), None);
        }
        assert_eq!(engine.transcribe(&[], true), None);
        let errors: Vec<String> = received
            .try_iter()
            .map(|event| match event {
                Event::Error(error) => error.to_string(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        // Silero's and seda's are reported once each, never one per command; whisper's is missing
        // when too little VRAM is free to even try the server.
        assert!(errors.len() <= 3, "{errors:?}");
        assert_eq!(
            errors
                .iter()
                .filter(|error| error.contains("seda-v0.1"))
                .count(),
            1,
            "{errors:?}"
        );
        assert!(
            errors
                .iter()
                .all(|error| error.starts_with("ses modeli yok")),
            "{errors:?}"
        );
    }

    #[test]
    fn english_never_falls_back_to_a_turkish_model() {
        let (events, received) = mpsc::channel();
        let nowhere = std::path::Path::new(r"C:\nowhere\models");
        let mut transcriber = Transcriber::new(CommandAsr::under(nowhere));
        for (language, model) in [
            (Language::Turkish, "seda-v0.1"),
            (Language::English, "zipformer-en"),
            (Language::Turkish, "seda-v0.1"),
        ] {
            transcriber.language = language;
            transcriber.begin(&events);
            let mut decoders = transcriber.decoders();
            assert_eq!(decoders.seda(&[100; FRAME], &events), None);
            assert_eq!(decoders.seda_language, language);
            drop(decoders);
            let told = received
                .try_iter()
                .filter(|e| matches!(e, Event::Error(e) if e.to_string().contains(model)))
                .count();
            assert_eq!(told, 1, "{model}");
        }
    }

    #[test]
    fn only_audio_with_speech_is_decoded() {
        let audio = [100; FRAME];
        assert!(!worth_decoding(&[], false, true));
        assert!(
            worth_decoding(&audio, false, false),
            "no Silero: the gate decided"
        );
        assert!(!worth_decoding(&audio, true, false), "Silero heard nothing");
        assert!(worth_decoding(&audio, true, true));
    }

    #[test]
    fn seda_unloads_only_after_its_idle_time() {
        let used = Instant::now();
        assert!(!idle(used, used, SEDA_IDLE));
        assert!(!idle(
            used,
            used + SEDA_IDLE - Duration::from_millis(1),
            SEDA_IDLE
        ));
        assert!(idle(used, used + SEDA_IDLE, SEDA_IDLE));
        // A clock read before the last use never counts as idle.
        assert!(!idle(used + SEDA_IDLE, used, SEDA_IDLE));
    }

    #[test]
    fn a_failing_decoder_is_reported_once_and_rebuilt_on_schedule() {
        let run = |rebuild_after, times| {
            let mut failures = 0;
            let (mut reports, mut rebuilds) = (Vec::new(), Vec::new());
            for n in 1..=times {
                let (report, rebuild) = failed_again(&mut failures, rebuild_after);
                if report {
                    reports.push(n);
                }
                if rebuild {
                    rebuilds.push(n);
                }
            }
            (reports, rebuilds)
        };
        assert_eq!(run(REBUILD_AFTER, 120), (vec![1], vec![50, 100]));
        assert_eq!(run(1, 3), (vec![1], vec![1, 2, 3]));
        let mut failures = u32::MAX;
        assert_eq!(failed_again(&mut failures, 1), (false, true));
    }

    /// Held by every test that starts whisper-server: servers loading side by side on one GPU
    /// time out and leave the command to Vosk.
    fn one_gpu_test() -> std::sync::MutexGuard<'static, ()> {
        static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
        GPU.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lower case with Turkish dotted and dotless I, letters and spaces only.
    fn plain(text: &str) -> String {
        text.replace('I', "ı")
            .replace('İ', "i")
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || c.is_whitespace())
            .collect()
    }

    #[test]
    #[ignore = "needs libvosk, the Turkish model, whisper-server with its model, sherpa-onnx and Silero under %LOCALAPPDATA%\\GearTech\\Nyx\\models, and a GPU"]
    fn whisper_transcribes_fixture_commands() {
        let _gpu = one_gpu_test();
        let (events, received) = mpsc::channel();
        let config = Config::new().expect("config");
        config
            .command
            .as_ref()
            .expect("command asr")
            .ensure(Language::Turkish)
            .expect("models");
        let mut engine = Engine::new(&config, events);
        assert!(
            engine.asr.is_ok(),
            "{:?}",
            received.try_iter().collect::<Vec<_>>()
        );
        let pause = vec![0i16; 16_000];
        let cases: [(&[u8], &str); 3] = [
            (
                include_bytes!("../testdata/cmd_muzigi_durdur.wav"),
                "müziği durdur",
            ),
            (
                include_bytes!("../testdata/cmd_ekran_modunu_ac.wav"),
                "ekran modunu aç",
            ),
            (
                include_bytes!("../testdata/cmd_discord_gurultu.wav"),
                "uygulamasını açar mısın",
            ),
        ];
        for (bytes, expected) in cases {
            engine.begin(Trigger::Hotkey, false);
            feed(&mut engine, &wav(bytes));
            let started = Instant::now();
            engine.let_go(Trigger::Hotkey, true);
            let took = started.elapsed();
            let text = received
                .try_iter()
                .find_map(|event| match event {
                    Event::Utterance { text, .. } => Some(text),
                    Event::Error(error) => panic!("{error}"),
                    _ => None,
                })
                .expect("utterance");
            println!("{text:?} in {took:?}");
            assert!(plain(&text).contains(expected), "{text:?}");
        }

        // Wake word, then Silero ends the command once the speech stops.
        let mut audio = pause.clone();
        audio.extend(wav(include_bytes!("../testdata/nyx_isiklari_ac.wav")));
        let spoken_until = audio
            .iter()
            .rposition(|sample| sample.unsigned_abs() > 1_000)
            .expect("speech");
        audio.extend_from_slice(&pause);
        audio.extend_from_slice(&pause);
        let mut ended = None;
        for (index, frame) in audio.as_chunks::<FRAME>().0.iter().enumerate() {
            let started = Instant::now();
            engine.frame(frame);
            let took = started.elapsed();
            for event in received.try_iter() {
                match event {
                    Event::Utterance {
                        text,
                        by: Trigger::Wake,
                        ..
                    } => ended = Some((index, took, text)),
                    Event::Error(error) => panic!("{error}"),
                    _ => {}
                }
            }
            if ended.is_some() {
                break;
            }
        }
        let (index, took, text) = ended.expect("wake command");
        let after_ms = ((index + 1) * FRAME).saturating_sub(spoken_until) / SAMPLES_PER_MS;
        println!("{text:?}: Silero ended {after_ms} ms after the speech, whisper took {took:?}");
        assert!(plain(&text).contains("ışıkları aç"), "{text:?}");
        assert!(after_ms <= 600, "end of speech took {after_ms} ms");
    }

    /// Commands whose words must all be heard for the intent to count: the fixtures here, plus
    /// `kind: "cmd"` entries of `manifest.json` in `NYX_VOICE_CORPUS` when that is set.
    fn intent_cases() -> Vec<(Vec<i16>, Vec<String>)> {
        let mut cases: Vec<(Vec<i16>, Vec<String>)> = [
            (
                &include_bytes!("../testdata/cmd_muzigi_durdur.wav")[..],
                &["müzi", "durdur"][..],
            ),
            (
                include_bytes!("../testdata/cmd_ekran_modunu_ac.wav"),
                &["ekran", "mod", "aç"],
            ),
            (
                include_bytes!("../testdata/cmd_discord_gurultu.wav"),
                &["discord|diskor", "aç"],
            ),
        ]
        .into_iter()
        .map(|(bytes, keys)| (wav(bytes), keys.iter().map(|key| key.to_string()).collect()))
        .collect();
        let Ok(dir) = std::env::var("NYX_VOICE_CORPUS") else {
            return cases;
        };
        let dir = std::path::Path::new(&dir);
        let manifest = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest");
        let entries: Vec<serde_json::Value> = serde_json::from_str(&manifest).expect("json");
        for entry in entries.iter().filter(|entry| entry["kind"] == "cmd") {
            let bytes =
                std::fs::read(dir.join(entry["file"].as_str().expect("file"))).expect("wav");
            let keys = entry["keys"].as_array().expect("keys");
            let keys = keys.iter().map(|key| key.as_str().expect("key").to_owned());
            cases.push((wav(&bytes), keys.collect()));
        }
        cases
    }

    #[test]
    #[ignore = "needs libvosk, the Turkish model, sherpa-onnx and seda-v0.1 under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn seda_hears_more_intents_than_vosk() {
        let _gpu = one_gpu_test();
        let config = Config::new().expect("config");
        let command = config.command.clone().expect("command asr");
        let model = Model::load(&config.library, &config.model_dir).expect("vosk");
        let before = rss_mb();
        let started = Instant::now();
        let mut seda = Seda::load(&command.seda).expect("seda");
        println!(
            "seda load {:?}, rss +{:.0} MB",
            started.elapsed(),
            rss_mb() - before
        );
        let cases = intent_cases();
        let (mut by_vosk, mut by_seda, mut seda_time) = (0, 0, Duration::ZERO);
        for (audio, keys) in &cases {
            let mut vosk = Recognizer::new(&model, None).expect("recognizer");
            let mut parts = Vec::new();
            for chunk in audio.chunks(FRAME) {
                if vosk.accept(chunk).expect("decode") {
                    parts.push(vosk.result().text);
                }
            }
            parts.push(vosk.finish().text);
            let vosk = parts.join(" ");
            let started = Instant::now();
            let heard = seda.transcribe(audio).map(|t| t.text).unwrap_or_default();
            seda_time += started.elapsed();
            // Each key is a word start, with spellings a phonetic decoder may write after `|`.
            let hit = |text: &str| {
                let words = plain(text);
                keys.iter().all(|key| {
                    key.split('|')
                        .any(|key| words.split_whitespace().any(|word| word.starts_with(key)))
                })
            };
            by_vosk += usize::from(hit(&vosk));
            by_seda += usize::from(hit(&heard));
            println!("{keys:?}\n  vosk {vosk:?}\n  seda {heard:?}");
        }
        let percent = |hits: usize| hits * 100 / cases.len();
        println!(
            "{} commands: seda {by_seda} ({} %), vosk {by_vosk} ({} %), seda {:?} per command, rss +{:.0} MB",
            cases.len(),
            percent(by_seda),
            percent(by_vosk),
            seda_time / cases.len() as u32,
            rss_mb() - before
        );
        assert!(by_seda >= by_vosk, "seda {by_seda}, vosk {by_vosk}");
        drop(seda);
        println!("after unload rss +{:.0} MB", rss_mb() - before);
    }

    #[test]
    #[ignore = "needs libvosk, the Turkish model, sherpa-onnx, Silero and seda-v0.1 under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn without_the_gpu_seda_hears_the_command() {
        let _gpu = one_gpu_test();
        let (events, received) = mpsc::channel();
        let mut config = Config::new().expect("config");
        config.command.as_mut().expect("command asr").gpu = false;
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
        engine.begin(Trigger::Hotkey, false);
        let transcriber = engine.transcriber.as_mut().expect("transcriber");
        assert!(
            matches!(transcriber.decoders().seda, SedaState::Loading(_)),
            "loads as the command begins"
        );
        let started = Instant::now();
        while !transcriber.decoders().settle_seda(&engine.events) {
            assert!(started.elapsed() < Duration::from_secs(30), "seda load");
            thread::sleep(SEDA_POLL);
        }
        println!("seda loaded in {:?}", started.elapsed());
        feed(
            &mut engine,
            &wav(include_bytes!("../testdata/cmd_ekran_modunu_ac.wav")),
        );
        let started = Instant::now();
        engine.let_go(Trigger::Hotkey, true);
        let took = started.elapsed();
        let text = received
            .try_iter()
            .find_map(|event| match event {
                Event::Utterance { text, .. } => Some(text),
                Event::Error(error) => panic!("{error}"),
                _ => None,
            })
            .expect("utterance");
        println!("{text:?} in {took:?}");
        // Vosk alone hears "ekran modunda".
        assert!(plain(&text).contains("ekran modunu aç"), "{text:?}");
    }

    /// The wake words heard in `audio` led by `lead_ms` of silence, with `hum` mixed in.
    fn wakes_in(
        engine: &mut Engine,
        received: &Receiver<Event>,
        audio: &[i16],
        lead_ms: usize,
        hum_on: bool,
    ) -> Vec<WakeWord> {
        if let Mode::Command { .. } = engine.mode {
            engine.cancel();
        }
        received.try_iter().for_each(drop);
        let mut audio = [&vec![0; lead_ms * SAMPLES_PER_MS][..], audio, &[0; 32_000]].concat();
        let len = audio.len();
        if hum_on {
            for (sample, noise) in audio.iter_mut().zip(hum(len / SAMPLES_PER_MS + 1)) {
                *sample = sample.saturating_add(noise);
            }
        }
        feed(engine, &audio);
        received
            .try_iter()
            .filter_map(|event| match event {
                Event::Wake { word, .. } => Some(word),
                _ => None,
            })
            .collect()
    }

    #[test]
    #[ignore = "needs libvosk.dll and the Turkish model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn a_noisy_nyx_is_never_heard_as_kubra() {
        let (events, received) = mpsc::channel();
        let config = Config {
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
        let nyx = wav(include_bytes!("../testdata/nyx_isiklari_ac.wav"));
        let kubra = wav(include_bytes!("../testdata/kubra_alone.wav"));
        // Under this hum the wake grammar alone heard "kübra" for this "Nyx" at one of these starts.
        let mut heard = Vec::new();
        for shift in 0..8 {
            let lead = 500 + shift * 5;
            heard.extend(wakes_in(&mut engine, &received, &nyx, lead, true));
            let clean = wakes_in(&mut engine, &received, &kubra, lead, false);
            assert_eq!(clean, [WakeWord::Kubra], "a clear Kübra still counts");
        }
        println!("{heard:?}");
        assert!(!heard.contains(&WakeWord::Kubra), "{heard:?}");
    }

    #[test]
    #[ignore = "needs libvosk.dll and the Turkish model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn plain_talk_does_not_wake_nyx() {
        let (events, received) = mpsc::channel();
        let config = Config {
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
        // The wake grammar alone heard "ni x" at 0.81 to 0.84 in this command said without her name.
        let talk = wav(include_bytes!("../testdata/cmd_muzigi_durdur.wav"));
        let nyx = wav(include_bytes!("../testdata/nyx_alone.wav"));
        for lead in [300, 500, 777, 1000, 1250] {
            assert_eq!(wakes_in(&mut engine, &received, &talk, lead, false), []);
            assert_eq!(
                wakes_in(&mut engine, &received, &nyx, lead, false),
                [WakeWord::Nyx]
            );
        }
    }

    #[test]
    #[ignore = "needs libvosk.dll and the Turkish model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn a_nyx_late_in_a_long_segment_still_wakes() {
        let (events, received) = mpsc::channel();
        let config = Config {
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
        let nyx = wav(include_bytes!("../testdata/nyx_alone.wav"));
        // Her name ends 573 ms into the clip.
        const NAME_END_MS: usize = 573;
        // A low tone holds the gate open to its 8 s limit, and her name ends in its last 0.3 s:
        // past the 8 s of the segment once its preroll is counted, so free decoding got none of it.
        for name_end in [1_500, 4_000, 7_750, 7_850, 7_950] {
            let tone = (0..(name_end - NAME_END_MS) * SAMPLES_PER_MS).map(|i| {
                (600.0 * (i as f32 * 100.0 * std::f32::consts::TAU / 16_000.0).sin()) as i16
            });
            let said: Vec<i16> = tone.chain(nyx.iter().copied()).collect();
            assert_eq!(
                wakes_in(&mut engine, &received, &said, 300, false),
                [WakeWord::Nyx],
                "her name ending {name_end} ms into the gate's speech"
            );
        }
    }

    #[test]
    fn a_word_over_her_voice_counts_once_it_stayed() {
        let looks = |looks: &[(bool, bool)]| {
            let mut over = Over::default();
            looks
                .iter()
                .map(|&look| over.stays(look))
                .collect::<Vec<_>>()
        };
        let (nyx, stop, none) = ((true, false), (false, true), (false, false));
        assert_eq!(looks(&[nyx; 5]), [false, false, false, true, false]);
        assert_eq!(looks(&[stop, stop]), [false, true]);
        assert_eq!(looks(&[nyx, nyx, nyx, none, nyx, stop]), [false; 6]);
    }

    /// Her command said in the name's breath repeats her own words, in real time as the moment she
    /// is cut decides.
    #[test]
    #[ignore = "needs libvosk.dll and the Turkish model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn a_command_of_her_own_words_is_kept_once_she_is_cut() {
        let (events, received) = mpsc::channel();
        let config = Config {
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
        engine.hers = Hers::already_saying("Işıkları açıyorum, ışıkları aç.");
        let nyx = wav(include_bytes!("../testdata/nyx_isiklari_ac.wav"));
        let audio = [&[0; 16_000][..], &nyx, &[0; 32_000]].concat();
        let (begun, mut said) = (Instant::now(), None);
        for (i, frame) in audio.as_chunks::<FRAME>().0.iter().enumerate() {
            let due = begun + Duration::from_millis(20 * i as u64);
            thread::sleep(due.saturating_duration_since(Instant::now()));
            engine.frame(frame);
            for event in received.try_iter() {
                match event {
                    Event::Wake { over, .. } => {
                        assert!(over);
                        engine.hers.silent();
                    }
                    Event::Utterance { text, .. } => said = Some(text),
                    _ => {}
                }
            }
        }
        println!("{said:?}");
        assert!(said.is_some_and(|text| text.contains("ışık")));
    }

    /// What an engine without whisper hears as she says `line`, which is `her` at an echo of
    /// `loud`, with `user` said over her from 1.5 s on.
    fn over_her(line: &str, her: &[i16], loud: f64, user: &[i16]) -> Vec<Event> {
        const AT: usize = 1_500 * SAMPLES_PER_MS;
        let level = |audio: &[i16]| {
            let loud = audio
                .iter()
                .map(|&s| f64::from(s))
                .filter(|s| s.abs() > 200.0);
            let (sum, n) = loud.fold((0.0, 0.0), |(sum, n), s| (sum + s * s, n + 1.0));
            f64::sqrt(sum / n)
        };
        let gain = loud / level(her);
        let mut audio: Vec<i16> = her
            .iter()
            .cycle()
            .take(AT + user.len() + 32_000)
            .map(|&s| (f64::from(s) * gain) as i16)
            .collect();
        for (sample, word) in audio[AT..].iter_mut().zip(user) {
            *sample = sample.saturating_add(*word);
        }
        let (events, received) = mpsc::channel();
        let config = Config {
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
        engine.hers = Hers::already_saying(line);
        feed(&mut engine, &audio);
        received
            .try_iter()
            .filter(|event| !matches!(event, Event::State(_)))
            .collect()
    }

    #[test]
    #[ignore = "needs libvosk.dll and the Turkish model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn her_own_voice_does_not_cut_her() {
        let lines: [(&str, &[u8]); 4] = [
            // The wake grammar hears both "ni x" and "dur" in it.
            (
                "Müziği durdur.",
                include_bytes!("../testdata/cmd_muzigi_durdur.wav"),
            ),
            (
                "Ekran modunu aç.",
                include_bytes!("../testdata/cmd_ekran_modunu_ac.wav"),
            ),
            ("Niks.", include_bytes!("../testdata/nyx_alone.wav")),
            ("Dur.", include_bytes!("../testdata/dur_alone.wav")),
        ];
        for (line, her) in lines {
            for loud in [3_000.0, 800.0, 200.0] {
                let heard = over_her(line, &wav(her), loud, &[]);
                assert!(heard.is_empty(), "{line} at {loud}: {heard:?}");
            }
        }
    }

    #[test]
    #[ignore = "needs libvosk.dll and the Turkish model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn the_user_s_word_over_her_voice_cuts_her() {
        let her = wav(include_bytes!("../testdata/cmd_ekran_modunu_ac.wav"));
        let over = |loud, user: &[u8]| over_her("Ekran modunu aç.", &her, loud, &wav(user));
        // About 25 dB under the user, as from headphones or quiet speakers.
        for loud in [100.0, 200.0] {
            let heard = over(loud, include_bytes!("../testdata/dur_alone.wav"));
            assert!(matches!(heard[..], [Event::Hush, ..]), "{loud}: {heard:?}");
            let heard = over(loud, include_bytes!("../testdata/nyx_alone.wav"));
            // Her own sentence, still heard after the name, is no command.
            assert!(
                matches!(
                    heard[..],
                    [Event::Wake {
                        word: WakeWord::Nyx,
                        ..
                    }]
                ),
                "{loud}: {heard:?}"
            );
            let heard = over(loud, include_bytes!("../testdata/cmd_muzigi_durdur.wav"));
            assert!(heard.is_empty(), "a word of a sentence: {heard:?}");
            let heard = over(loud, include_bytes!("../testdata/kubra_alone.wav"));
            assert!(heard.is_empty(), "never over her voice: {heard:?}");
        }
    }

    /// Faint steady noise that holds the energy gate open while Vosk and Silero hear silence.
    fn hum(ms: usize) -> Vec<i16> {
        let mut seed = 1u32;
        (0..ms * SAMPLES_PER_MS)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 16) as i16 >> 5
            })
            .collect()
    }

    /// The wake word, `between`, then a command; returns what was heard and whether the wake word
    /// was found while the energy gate still heard speech.
    fn after_the_wake_word(between: &[i16]) -> (String, bool) {
        let _gpu = one_gpu_test();
        let command = wav(include_bytes!("../testdata/cmd_muzigi_durdur.wav"));
        // Its leading silence is left out too, so an empty `between` is one breath.
        let start = command
            .iter()
            .position(|sample| sample.unsigned_abs() > 500)
            .expect("speech");
        let (events, received) = mpsc::channel();
        let mut config = Config::new().expect("config");
        config.complete = Some(Complete::new(|text| plain(text).contains("durdur")));
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
        // A command said in the wake word's breath gives whisper 1.5 s to load, which a cold
        // start may miss; these tests are about the cut and Silero, so it loads first.
        let mut decoders = engine.transcriber.as_ref().expect("whisper").decoders();
        let server = &mut decoders.server;
        let warm_by = Instant::now() + Duration::from_secs(60);
        let nyx = wav(include_bytes!("../testdata/nyx_alone.wav"));
        while server.transcribe(&nyx).expect("whisper-server").is_none() {
            assert!(
                server.running(),
                "whisper-server is off: GPU off or short of VRAM"
            );
            assert!(Instant::now() < warm_by, "whisper-server did not load");
        }
        drop(decoders);
        let audio = [
            &[0; 16_000][..],
            // The clip's own trailing silence is left out, so `between` follows the word.
            &wav(include_bytes!("../testdata/nyx_alone.wav"))[..700 * SAMPLES_PER_MS],
            between,
            &command[start.saturating_sub(50 * SAMPLES_PER_MS)..],
            &[0; 32_000],
        ]
        .concat();
        let (mut text, mut found) = (None, None);
        for frame in audio.as_chunks::<FRAME>().0 {
            engine.frame(frame);
            for event in received.try_iter() {
                match event {
                    Event::Wake { .. } if found.is_none() => found = Some(engine.gate.active()),
                    Event::Utterance { text: said, .. } => text = Some(said),
                    Event::Error(error) => panic!("{error}"),
                    _ => {}
                }
            }
        }
        (text.expect("utterance"), found.expect("wake word"))
    }

    #[test]
    #[ignore = "needs libvosk, the Turkish model, whisper-server with its model, sherpa-onnx and Silero under %LOCALAPPDATA%\\GearTech\\Nyx\\models, and a GPU"]
    fn a_command_after_a_pause_is_heard_whole() {
        // Silero fed this wake word's end alone used to report speech a second later and end
        // the command 1.5 s after the wake word, before or while it was said.
        let (text, _) = after_the_wake_word(&[0; 1_800 * SAMPLES_PER_MS]);
        println!("{text:?}");
        assert!(plain(&text).contains("müziği durdur"), "{text:?}");
    }

    #[test]
    #[ignore = "needs libvosk, the Turkish model, whisper-server with its model, sherpa-onnx and Silero under %LOCALAPPDATA%\\GearTech\\Nyx\\models, and a GPU"]
    fn a_wake_word_found_before_the_gate_ends_still_waits_for_the_command() {
        // Faint steady noise keeps the gate in its speech while Vosk and Silero hear silence, so
        // the wake word is found before the gate ends; that end is not the command's.
        let between = [hum(1_500), vec![0; 1_200 * SAMPLES_PER_MS]].concat();
        let (text, during_speech) = after_the_wake_word(&between);
        println!("{text:?}, found during speech: {during_speech}");
        assert!(
            during_speech,
            "the wake word must be found inside the gate's speech"
        );
        assert!(plain(&text).contains("müziği durdur"), "{text:?}");
    }

    #[test]
    #[ignore = "needs libvosk, the Turkish model, whisper-server with its model, sherpa-onnx and Silero under %LOCALAPPDATA%\\GearTech\\Nyx\\models, and a GPU"]
    fn a_command_found_with_its_wake_word_goes_to_whisper() {
        // The gate ends before the wake word is found, so the tail holds the whole command and
        // ends in the gate's hangover silence; Silero must still count it as speech or whisper
        // is skipped.
        let (text, during_speech) = after_the_wake_word(&[]);
        println!("{text:?}, found during speech: {during_speech}");
        assert!(
            !during_speech,
            "the wake word must be found at the gate's end"
        );
        // Vosk writes no punctuation.
        assert!(text.ends_with('.'), "{text:?}");
        assert!(plain(&text).contains("müziği durdur"), "{text:?}");
    }

    #[test]
    #[ignore = "needs sherpa-onnx and Silero under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn silero_ends_speech_and_ignores_noise() {
        let _gpu = one_gpu_test();
        let config = Config::new().expect("config");
        let command = config.command.expect("command asr");
        command.ensure(Language::Turkish).expect("models");
        let mut vad = silero::Vad::load(&command.vad).expect("vad");
        let mut noise = 12_345u32;
        let hiss: Vec<i16> = (0..16_000 * 3)
            .map(|_| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((noise >> 16) as i16) / 40
            })
            .collect();
        assert!(
            hiss.as_chunks::<FRAME>()
                .0
                .iter()
                .all(|frame| !vad.push(frame)),
            "hiss is not speech"
        );
        vad.reset();
        let speech = wav(include_bytes!("../testdata/cmd_muzigi_durdur.wav"));
        let frames: Vec<bool> = speech
            .iter()
            .chain(&[0; 16_000])
            .copied()
            .collect::<Vec<_>>()
            .as_chunks::<FRAME>()
            .0
            .iter()
            .map(|frame| vad.push(frame))
            .collect();
        let first = frames.iter().position(|&on| on).expect("speech found");
        let last = frames.iter().rposition(|&on| on).expect("speech ends");
        let spoken_until = speech
            .iter()
            .rposition(|sample| sample.unsigned_abs() > 1_000)
            .expect("loud part")
            / FRAME;
        println!("speech frames {first}..={last}, loud audio ends at frame {spoken_until}");
        assert!(
            frames[first..=last].iter().all(|&on| on),
            "no cut inside the command"
        );
        assert!(
            last > spoken_until && last <= spoken_until + 25,
            "ended {} ms after speech",
            (last - spoken_until) * 20
        );
    }

    #[test]
    #[ignore = "needs libvosk.dll and the Turkish model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn recognises_generated_wav() {
        let _gpu = one_gpu_test();
        let (events, received) = mpsc::channel();
        let before = rss_mb();
        let started = Instant::now();
        let mut engine = Engine::new(&Config::new().expect("config"), events);
        println!(
            "load {:?}, model rss +{:.1} MB",
            started.elapsed(),
            rss_mb() - before
        );
        let Ok(asr) = &engine.asr else {
            panic!("{:?}", received.try_iter().collect::<Vec<_>>());
        };
        println!("wake spellings {:?}", asr.detector.spellings);

        let speech = wav(include_bytes!("../testdata/nyx_isiklari_ac.wav"));
        let pause = vec![0; 16_000];
        let mut audio = Vec::new();
        for _ in 0..2 {
            audio.extend_from_slice(&pause);
            audio.extend_from_slice(&speech);
        }
        audio.extend_from_slice(&pause);
        // The second pass recycles the wake recognizer before every segment, so its clock restarts each time.
        for recycle in [RECYCLE_WAKE, 1] {
            (engine.recycle_every, engine.recycle_at) = (recycle, recycle);
            let started = Instant::now();
            let slowest = feed(&mut engine, &audio);
            println!(
                "wake path: {} ms audio in {:?}, slowest frame {slowest:?}",
                audio.len() / SAMPLES_PER_MS,
                started.elapsed()
            );
            let heard: Vec<Event> = received.try_iter().collect();
            println!("{heard:#?}");
            let wakes = heard
                .iter()
                .filter(|event| matches!(event, Event::Wake { .. }))
                .count();
            let texts: Vec<&str> = heard
                .iter()
                .filter_map(|event| match event {
                    Event::Utterance {
                        text,
                        by: Trigger::Wake,
                        ..
                    } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(wakes, 2);
            assert_eq!(texts.len(), 2);
            // Whisper, when it is up, writes "Işıkları aç.".
            assert!(
                texts.iter().all(|text| plain(text).contains("ışık")),
                "{texts:?}"
            );
        }

        engine.pending_phrases = Some(vec![
            "Işıkları aç".into(),
            "ışıkları kapat".into(),
            "müzik aç".into(),
        ]);
        engine.apply_phrases();
        engine.begin(Trigger::Hotkey, false);
        let mut held = pause[..4_000].to_vec();
        held.extend_from_slice(&speech);
        feed(&mut engine, &held);
        let started = Instant::now();
        engine.let_go(Trigger::Hotkey, true);
        println!("hotkey finish {:?}", started.elapsed());
        let heard: Vec<Event> = received.try_iter().collect();
        println!("{heard:#?}");
        assert!(heard.iter().any(|event| matches!(
            event,
            Event::Utterance { text, by: Trigger::Hotkey, .. } if text.contains("ışıkları aç")
        )));
    }

    #[test]
    #[ignore = "needs libvosk.dll and the Turkish model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn listen_hears_until_the_speech_ends() {
        let (events, received) = mpsc::channel();
        let config = Config {
            command: None,
            ..Config::new().expect("config")
        };
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
        received.try_iter().for_each(drop);
        engine.begin(Trigger::Listen, false);
        let pause = vec![0i16; 16_000];
        let mut audio = pause.clone();
        audio.extend(wav(include_bytes!("../testdata/cmd_muzigi_durdur.wav")));
        audio.extend_from_slice(&pause);
        feed(&mut engine, &audio);
        let heard: Vec<Event> = received.try_iter().collect();
        println!("{heard:#?}");
        assert!(heard.iter().any(|event| matches!(
            event,
            Event::Utterance { text, by: Trigger::Listen, .. } if plain(text).contains("durdur")
        )));
        assert!(matches!(heard.last(), Some(Event::State(State::Idle))));

        // Silence alone is dropped after the wait, with no utterance.
        engine.begin(Trigger::Listen, false);
        received.try_iter().for_each(drop);
        if let Mode::Command { since, .. } = &mut engine.mode {
            *since -= WAIT_FOR_COMMAND + Duration::from_millis(1);
        }
        feed(&mut engine, &pause);
        let heard: Vec<Event> = received.try_iter().collect();
        assert!(
            matches!(heard.as_slice(), [Event::State(State::Idle)]),
            "{heard:?}"
        );

        // A cancel that comes while the words are worked out drops them.
        engine.begin(Trigger::Listen, false);
        received.try_iter().for_each(drop);
        engine.cancelled.store(true, Ordering::Release);
        feed(&mut engine, &audio);
        let heard: Vec<Event> = received.try_iter().collect();
        assert!(
            !heard
                .iter()
                .any(|event| matches!(event, Event::Utterance { .. })),
            "{heard:?}"
        );
        assert!(matches!(heard.last(), Some(Event::State(State::Idle))));
    }

    #[test]
    #[ignore = "decodes about 17 minutes of audio; needs libvosk.dll and the Turkish model"]
    fn commands_stay_aligned_over_hundreds_of_segments() {
        let _gpu = one_gpu_test();
        const REPEATS: usize = 320;
        let (events, received) = mpsc::channel();
        let mut engine = Engine::new(&Config::new().expect("config"), events);
        assert!(
            engine.asr.is_ok(),
            "{:?}",
            received.try_iter().collect::<Vec<_>>()
        );
        let speech = wav(include_bytes!("../testdata/nyx_isiklari_ac.wav"));
        let pause = vec![0; 16_000];
        let started = Instant::now();
        let (mut texts, mut wakes, mut recycled_at) = (Vec::new(), 0, None);
        for round in 0..REPEATS {
            feed(&mut engine, &pause);
            feed(&mut engine, &speech);
            if recycled_at.is_none() && engine.recycled > 0 {
                recycled_at = Some(round);
            }
            for event in received.try_iter() {
                match event {
                    Event::Wake { .. } => wakes += 1,
                    Event::Utterance { text, .. } => texts.push(text),
                    Event::Error(error) => panic!("round {round}: {error}"),
                    Event::State(_)
                    | Event::Hush
                    | Event::Hold(_)
                    | Event::Dictating(_)
                    | Event::Audio(_)
                    | Event::Microphone
                    | Event::Echo => {}
                }
            }
        }
        feed(&mut engine, &pause);
        texts.extend(received.try_iter().filter_map(|event| match event {
            Event::Utterance { text, .. } => Some(text),
            _ => None,
        }));
        let fed_speech = engine.asr.as_ref().map_or(0, |asr| asr.wake.fed());
        println!(
            "{REPEATS} rounds in {:?}, wakes {wakes}, recycled {} times (first in round {recycled_at:?}), wake clock now {} s",
            started.elapsed(),
            engine.recycled,
            fed_speech / 16_000
        );
        let mut counts = std::collections::BTreeMap::new();
        for text in &texts {
            *counts.entry(text.as_str()).or_insert(0) += 1;
        }
        println!("{counts:#?}");
        assert_eq!(wakes, REPEATS);
        assert_eq!(texts.len(), REPEATS);
        assert!(engine.recycled >= 1, "the run must cross a recycle window");
        // A correct cut keeps the whole command and at most one stray syllable of the wake word.
        // Whisper, when it is up, writes "Işıkları aç." with its case and full stop.
        let bad: Vec<(usize, &String)> = texts
            .iter()
            .enumerate()
            .filter(|(_, text)| {
                let text = plain(text);
                !text.ends_with("ışıkları aç") || text.split_whitespace().count() > 3
            })
            .collect();
        assert!(bad.is_empty(), "{bad:?}");
    }
}
