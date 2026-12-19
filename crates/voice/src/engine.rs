use std::collections::VecDeque;
use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use crate::capture::{self, Signal};
use crate::gate::{FRAME, Gate, HANGOVER_FRAMES, Vad};
use crate::silero;
use crate::vosk::{Model, Recognition, Recognizer};
use crate::wake::{Detector, WakeWord};
use crate::whisper::{self, Server};
use crate::{CommandAsr, Config, Event, Input, State, Trigger, VoiceError};

const SAMPLES_PER_MS: usize = 16;
const PREROLL: usize = 15;
const MAX_UTTERANCE: usize = 8_000 * SAMPLES_PER_MS;
const WAIT_FOR_COMMAND: Duration = Duration::from_secs(4);
/// Speech left after the wake word beyond the gate's hangover means the command was said in the same breath.
const SAME_BREATH: usize = HANGOVER_FRAMES * FRAME + 250 * SAMPLES_PER_MS;
const MAX_PHRASES: usize = 4096;
/// Grammar decoding can stretch the wake word into the first command syllable.
const CUT_GUARD_MS: usize = 100;
/// 10 min of fed speech; a fresh wake recognizer keeps libvosk's word times small and exact.
const RECYCLE_WAKE: usize = 600_000 * SAMPLES_PER_MS;
/// 1 s of failing 20 ms frames in a row.
const REBUILD_AFTER: u32 = 50;

#[derive(Debug, Clone, Copy)]
enum Which {
    Wake,
    Command,
}

struct Asr {
    model: Model,
    wake: Recognizer,
    wake_grammar: String,
    command: Recognizer,
    command_grammar: Option<String>,
    /// Decoder failures in a row, per `Which`.
    failures: [u32; 2],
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
        Ok(Self {
            wake: Recognizer::new(&model, Some(&grammar))?,
            wake_grammar: grammar,
            command: Recognizer::new(&model, None)?,
            command_grammar: None,
            failures: [0; 2],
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
        }
    }

    fn rebuild(&mut self, which: Which) -> Result<(), VoiceError> {
        let grammar = match which {
            Which::Wake => Some(self.wake_grammar.as_str()),
            Which::Command => self.command_grammar.as_deref(),
        };
        let fresh = Recognizer::new(&self.model, grammar)?;
        *self.recognizer(which) = fresh;
        Ok(())
    }

    /// Returns whether libvosk reached an endpoint. Of a run of decoder failures only the first is
    /// reported, and the recognizer is rebuilt after `REBUILD_AFTER` of them.
    fn accept(&mut self, which: Which, samples: &[i16], events: &Sender<Event>) -> bool {
        let slot = which as usize;
        match self.recognizer(which).accept(samples) {
            Ok(endpoint) => {
                self.failures[slot] = 0;
                endpoint
            }
            Err(error) => {
                self.failures[slot] += 1;
                if self.failures[slot] == 1 {
                    let _ = events.send(Event::Error(error));
                }
                if self.failures[slot] >= REBUILD_AFTER {
                    self.failures[slot] = 0;
                    if let Err(error) = self.rebuild(which) {
                        let _ = events.send(Event::Error(error));
                    }
                }
                false
            }
        }
    }
}

/// Silero ends commands and whisper transcribes them; both load on the first command and unload when idle.
struct Transcriber {
    config: CommandAsr,
    server: Server,
    vad: Option<silero::Vad>,
    /// Silero failed to load; retried after the next idle unload.
    vad_failed: bool,
    /// A Silero load failure is reported once per run.
    vad_warned: bool,
    last_used: Instant,
    /// One warning per run of server failures, so a missing server does not flood the log.
    warned: bool,
}

impl Transcriber {
    fn new(config: CommandAsr) -> Self {
        Self {
            server: Server::new(config.whisper.clone(), config.gpu),
            config,
            vad: None,
            vad_failed: false,
            vad_warned: false,
            last_used: Instant::now(),
            warned: false,
        }
    }

    fn warn(&mut self, error: VoiceError, events: &Sender<Event>) {
        if !self.warned {
            self.warned = true;
            let _ = events.send(Event::Error(error));
        }
    }

    /// Starts loading the server and readies the VAD as a command begins.
    fn begin(&mut self, events: &Sender<Event>) {
        self.last_used = Instant::now();
        if let Err(error) = self.server.warm() {
            self.warn(error, events);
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

    fn unload_idle(&mut self) {
        self.server.unload_after(self.config.idle_unload);
        if self.last_used.elapsed() >= self.config.idle_unload {
            self.vad = None;
            self.vad_failed = false;
        }
    }
}

enum Mode {
    Wake,
    Command {
        by: Trigger,
        since: Instant,
        heard: bool,
        fed: usize,
        parts: Vec<Recognition>,
        /// The command audio for whisper, at most `whisper::MAX_AUDIO` samples.
        audio: Vec<i16>,
        /// Silero has heard speech since the command began.
        voiced: bool,
    },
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
    mode: Mode,
    pending_phrases: Option<Vec<String>>,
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
    for input in inputs {
        engine.take_cancel();
        match input {
            Input::Frame(frame) => engine.frame(&frame),
            Input::HotkeyDown => engine.hotkey_down(),
            Input::HotkeyUp => engine.hotkey_up(),
            Input::Listen => engine.begin(Trigger::Listen),
            // Only wakes the loop; the flag above did the work.
            Input::Cancel => {}
            Input::Phrases(phrases) => {
                engine.pending_phrases = Some(phrases);
                engine.apply_phrases();
            }
            Input::Gpu(gpu) => {
                if let Some(transcriber) = &mut engine.transcriber {
                    transcriber.server.gpu = gpu;
                    // Frees the VRAM right away for whatever asked for the GPU.
                    if !gpu {
                        transcriber.server.stop();
                    }
                }
            }
            Input::Stop => break,
        }
    }
    if let Some((stop, thread)) = capture {
        stop.set();
        let _ = thread.join();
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
            mode: Mode::Wake,
            pending_phrases: None,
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

    fn emit(&self, event: Event) {
        // The hub dropping its receiver only means nobody listens any more.
        let _ = self.events.send(event);
    }

    fn frame(&mut self, frame: &[i16; FRAME]) {
        self.heard += frame.len() as u64;
        let vad = self.gate.push(frame);
        let Ok(asr) = &mut self.asr else { return };
        match &mut self.mode {
            Mode::Wake => match vad {
                Vad::Silence => {
                    if let Some(transcriber) = &mut self.transcriber {
                        transcriber.unload_idle();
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
                        let recognition = asr.wake.result();
                        self.wake(recognition, true);
                    }
                }
                Vad::Speech => {
                    if self.segment.len() < MAX_UTTERANCE {
                        self.segment.extend_from_slice(frame);
                    }
                    if asr.accept(Which::Wake, frame, &self.events) {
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
                since,
                heard,
                fed,
                parts,
                audio,
                voiced,
            } => {
                if *fed < MAX_UTTERANCE {
                    *fed += frame.len();
                    if asr.accept(Which::Command, frame, &self.events) {
                        parts.push(asr.command.result());
                    }
                }
                *heard |= vad == Vad::Start;
                let full = *fed >= MAX_UTTERANCE;
                let silero = self.transcriber.as_mut().and_then(|t| t.vad.as_mut());
                // Without Silero the energy gate's own end decides, as before.
                let (ended, waiting) = match silero {
                    Some(silero) => {
                        let speaking = silero.push(frame);
                        *voiced |= speaking;
                        // The energy gate's end still counts, so a command too quiet or short for
                        // Silero finishes on Vosk instead of waiting to be cancelled.
                        let gate_end = *heard && vad == Vad::End;
                        ((*voiced && !speaking) || gate_end, !*voiced && !*heard)
                    }
                    None => (*heard && vad == Vad::End, !*heard),
                };
                if self.transcriber.is_some() && audio.len() < whisper::MAX_AUDIO {
                    audio.extend_from_slice(frame);
                }
                match by {
                    Trigger::Hotkey if full => self.finish(),
                    Trigger::Wake | Trigger::Listen if ended || full => self.finish(),
                    Trigger::Wake | Trigger::Listen
                        if waiting && since.elapsed() > WAIT_FOR_COMMAND =>
                    {
                        self.cancel()
                    }
                    _ => {}
                }
            }
        }
    }

    /// `ongoing` means the speech segment is still running after `recognition`.
    fn wake(&mut self, recognition: Recognition, ongoing: bool) {
        let Ok(asr) = &mut self.asr else { return };
        let now = Instant::now();
        let audio_time = Duration::from_millis(self.heard / SAMPLES_PER_MS as u64);
        let Some(hit) = asr.detector.pick(&recognition.words, audio_time) else {
            return;
        };
        self.emit(Event::Wake {
            word: hit.word,
            confidence: hit.confidence,
            at: now,
        });
        let Ok(asr) = &mut self.asr else { return };
        if ongoing {
            asr.wake.finish();
        }
        let end = ((hit.end * 1000.0) as usize).saturating_sub(CUT_GUARD_MS) * SAMPLES_PER_MS;
        let cut = end
            .saturating_sub(self.segment_base)
            .min(self.segment.len());
        let tail = &self.segment[cut..];
        let mut parts = Vec::new();
        if asr.accept(Which::Command, tail, &self.events) {
            parts.push(asr.command.result());
        }
        let same_breath = tail.len() > SAME_BREATH;
        let mut heard = ongoing || same_breath;
        let mut voiced = false;
        let mut audio = Vec::new();
        if let Some(transcriber) = &mut self.transcriber {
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
        self.mode = Mode::Command {
            by: Trigger::Wake,
            since: now,
            heard,
            fed: tail_len,
            parts,
            audio,
            voiced,
        };
        self.emit(Event::State(State::Listening));
        if !ongoing && same_breath {
            self.finish();
        }
    }

    fn hotkey_down(&mut self) {
        self.begin(Trigger::Hotkey);
    }

    /// A held hotkey hears until it is let go; a listen button waits for speech to start and end.
    fn begin(&mut self, by: Trigger) {
        let asr = match &mut self.asr {
            Ok(asr) => asr,
            Err(error) => {
                let error = error.clone();
                return self.emit(Event::Error(error));
            }
        };
        if let Mode::Command { .. } = self.mode {
            asr.command.finish();
        }
        if self.gate.active() {
            asr.wake.finish();
        }
        self.segment.clear();
        if let Some(transcriber) = &mut self.transcriber {
            transcriber.begin(&self.events);
        }
        self.mode = Mode::Command {
            by,
            since: Instant::now(),
            heard: by == Trigger::Hotkey,
            fed: 0,
            parts: Vec::new(),
            audio: Vec::new(),
            voiced: false,
        };
        self.emit(Event::State(State::Listening));
    }

    fn hotkey_up(&mut self) {
        if let Mode::Command {
            by: Trigger::Hotkey,
            ..
        } = self.mode
        {
            self.finish();
        }
    }

    fn finish(&mut self) {
        let Mode::Command {
            by,
            fed,
            mut parts,
            audio,
            voiced,
            ..
        } = mem::replace(&mut self.mode, Mode::Wake)
        else {
            return;
        };
        self.emit(Event::State(State::Processing));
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
        let (text, confidence) = match self.transcribe(&audio, voiced) {
            Some(transcript) => (transcript.text, transcript.confidence),
            None => (whole.text.clone(), whole.confidence()),
        };
        // Cancelled while whisper was busy: the words are dropped.
        if self.cancelled.swap(false, Ordering::AcqRel) {
            return self.idle();
        }
        self.emit(Event::Utterance {
            text,
            by,
            confidence,
            audio_ms: u32::try_from(fed / SAMPLES_PER_MS).unwrap_or(u32::MAX),
        });
        self.idle();
    }

    /// Whisper's text for the command, or `None` to keep Vosk's. Audio Silero heard no speech in
    /// never reaches whisper, which would otherwise invent a sentence for silence.
    fn transcribe(&mut self, audio: &[i16], voiced: bool) -> Option<whisper::Transcript> {
        let transcriber = self.transcriber.as_mut()?;
        if audio.is_empty() || (transcriber.vad.is_some() && !voiced) {
            return None;
        }
        transcriber.last_used = Instant::now();
        match transcriber.server.transcribe(audio) {
            Ok(transcript) => {
                transcriber.warned = false;
                transcript
            }
            Err(error) => {
                transcriber.warn(error, &self.events);
                None
            }
        }
    }

    fn cancel(&mut self) {
        if let Ok(asr) = &mut self.asr {
            asr.command.finish();
        }
        self.mode = Mode::Wake;
        self.idle();
    }

    fn idle(&mut self) {
        self.preroll.clear();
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

#[cfg(test)]
mod tests {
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
        engine.hotkey_down();
        engine.hotkey_up();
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
        for input in [Input::Cancel, Input::Listen, Input::Stop] {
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
            since: Instant::now(),
            heard: false,
            fed: 0,
            parts: Vec::new(),
            audio: Vec::new(),
            voiced: false,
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
        // Zero when too little VRAM is free to even try the server; never one per command.
        assert!(errors.len() <= 1, "{errors:?}");
        assert!(
            errors
                .iter()
                .all(|error| error.starts_with("ses modeli yok")),
            "{errors:?}"
        );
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
        let (events, received) = mpsc::channel();
        let config = Config::new().expect("config");
        config
            .command
            .as_ref()
            .expect("command asr")
            .ensure()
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
            engine.hotkey_down();
            feed(&mut engine, &wav(bytes));
            let started = Instant::now();
            engine.hotkey_up();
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
        let command = wav(include_bytes!("../testdata/cmd_muzigi_durdur.wav"));
        // Its leading silence is left out too, so an empty `between` is one breath.
        let start = command
            .iter()
            .position(|sample| sample.unsigned_abs() > 500)
            .expect("speech");
        let (events, received) = mpsc::channel();
        let config = Config::new().expect("config");
        let mut engine = Engine::new(&config, events);
        assert!(engine.asr.is_ok());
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
        let config = Config::new().expect("config");
        let command = config.command.expect("command asr");
        command.ensure().expect("models");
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
            assert!(texts.iter().all(|text| text.contains("ışık")), "{texts:?}");
        }

        engine.pending_phrases = Some(vec![
            "Işıkları aç".into(),
            "ışıkları kapat".into(),
            "müzik aç".into(),
        ]);
        engine.apply_phrases();
        engine.hotkey_down();
        let mut held = pause[..4_000].to_vec();
        held.extend_from_slice(&speech);
        feed(&mut engine, &held);
        let started = Instant::now();
        engine.hotkey_up();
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
        engine.begin(Trigger::Listen);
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
        engine.begin(Trigger::Listen);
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
        engine.begin(Trigger::Listen);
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
                    Event::State(_) => {}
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
        let bad: Vec<(usize, &String)> = texts
            .iter()
            .enumerate()
            .filter(|(_, text)| {
                !text.ends_with("ışıkları aç") || text.split_whitespace().count() > 3
            })
            .collect();
        assert!(bad.is_empty(), "{bad:?}");
    }
}
