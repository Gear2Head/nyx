//! Meeting notes: while one runs, what is said around the wake words is cut at pauses and written
//! by the same decoders as commands, on a thread of its own. The audio lives only in memory, and
//! only until it is written; a command, a dictation and Nyx's own voice never get in.

use std::collections::VecDeque;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::engine::{Decoders, lock};
use crate::gate::FRAME;
use crate::{Event, Meeting, VoiceError, silero, whisper};

const MS: usize = 16;
/// Audio kept from before speech is noticed, so its first syllable is not lost.
const LEAD: usize = 500 * MS;
/// Frames without speech that end a piece, on top of the 0.3 s Silero takes to notice.
const PAUSE: u32 = 25;
/// From here on a shorter pause ends a piece, and from [`LONG`] on none is needed: whisper takes 30 s.
const FULL: usize = 15_000 * MS;
const LONG: usize = 20_000 * MS;
/// What is left before a wake word is a piece only when it can hold a word.
const LEAST: usize = LEAD + 300 * MS;
/// The wake word's start is not known better than this.
const GUARD: usize = 100 * MS;
/// Without a frame for this long the microphone was away, and what comes next is a new piece.
const GAP: Duration = Duration::from_secs(1);
/// Pieces that may wait to be written; 16 of them are at least a minute of talk.
const WAITING: usize = 16;
/// How long one piece waits for a model that is still loading.
const PATIENCE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);

/// Speech between two pauses.
#[derive(Debug, PartialEq)]
struct Piece {
    at: Instant,
    audio: Vec<i16>,
}

/// Cuts what is heard into pieces.
#[derive(Default)]
struct Cutter {
    /// The newest [`LEAD`] samples while nobody speaks.
    lead: VecDeque<i16>,
    /// The speech now heard, from its lead on; empty while nobody speaks.
    audio: Vec<i16>,
    quiet: u32,
    framed: Option<Instant>,
}

impl Cutter {
    /// Takes a frame and whether speech goes on in it. Answers the piece before a gap of the
    /// microphone, if this frame ends one.
    fn hear(&mut self, frame: &[i16], speaking: bool, now: Instant) -> Option<Piece> {
        let gap = self
            .framed
            .is_some_and(|at| now.saturating_duration_since(at) > GAP);
        let before = if gap { self.take() } else { None };
        self.framed = Some(now);
        if self.audio.is_empty() {
            if speaking {
                self.audio.extend(self.lead.drain(..));
                self.audio.extend_from_slice(frame);
            } else {
                let over = (self.lead.len() + frame.len()).saturating_sub(LEAD);
                self.lead.drain(..over.min(self.lead.len()));
                self.lead.extend(frame);
            }
        } else {
            self.audio.extend_from_slice(frame);
        }
        self.quiet = if speaking { 0 } else { self.quiet + 1 };
        before
    }

    /// The piece that ends here, if one does. `settled` says that no wake word can still be found
    /// in what was heard; the energy gate gives that at least every 8 s, so a piece stays under
    /// whisper's 30 s.
    fn cut(&mut self, settled: bool) -> Option<Piece> {
        let len = self.audio.len();
        let ends = settled
            && (self.quiet >= PAUSE || (len >= FULL && self.quiet > 0) || len >= LONG)
            || len + FRAME > whisper::MAX_AUDIO;
        if ends && len > 0 { self.take() } else { None }
    }

    /// All that was heard but its newest `samples`, which belong to a wake word and what follows.
    fn before(&mut self, samples: usize) -> Option<Piece> {
        let at = self.start();
        self.audio
            .truncate(self.audio.len().saturating_sub(samples + GUARD));
        let piece = self.take()?;
        (piece.audio.len() >= LEAST).then_some(Piece { at: at?, ..piece })
    }

    fn take(&mut self) -> Option<Piece> {
        let at = self.start();
        self.quiet = 0;
        self.lead.clear();
        let audio = mem::take(&mut self.audio);
        (!audio.is_empty()).then_some(Piece { at: at?, audio })
    }

    /// When the speech now heard began.
    fn start(&self) -> Option<Instant> {
        let long = Duration::from_millis((self.audio.len() / MS) as u64);
        self.framed.map(|at| at.checked_sub(long).unwrap_or(at))
    }
}

/// What the engine tells the thread that writes.
#[derive(Default)]
struct Shared {
    /// A command is heard, whose decoding comes first.
    command: AtomicBool,
    gpu: AtomicBool,
    /// The engine stops: nothing more is written.
    closing: AtomicBool,
}

/// One meeting being heard. Dropping it leaves unwritten what still waits; [`Hearing::end`] does not.
pub struct Hearing {
    cutter: Cutter,
    vad: silero::Vad,
    pieces: SyncSender<Piece>,
    shared: Arc<Shared>,
    notes: Sender<Meeting>,
}

impl Hearing {
    pub fn start(
        vad: &silero::Paths,
        decoders: &Arc<Mutex<Decoders>>,
        gpu: bool,
        notes: Sender<Meeting>,
        events: Sender<Event>,
    ) -> Result<Self, VoiceError> {
        let vad = silero::Vad::load(vad)?;
        let shared = Arc::new(Shared::default());
        shared.gpu.store(gpu, Ordering::Release);
        let (pieces, waiting) = mpsc::sync_channel(WAITING);
        // Weak, so that between two pieces a command's own decoding finds itself alone.
        let (weak, flags, sink) = (Arc::downgrade(decoders), shared.clone(), notes.clone());
        thread::Builder::new()
            .name("nyx-voice-meeting".into())
            .spawn(move || write(&waiting, &weak, &flags, &sink, &events))
            .map_err(|error| VoiceError::Thread(error.to_string()))?;
        Ok(Self {
            cutter: Cutter::default(),
            vad,
            pieces,
            shared,
            notes,
        })
    }

    /// Before the wake word is looked for in `frame`.
    pub fn hear(&mut self, frame: &[i16]) {
        let speaking = self.vad.push(frame);
        let piece = self.cutter.hear(frame, speaking, Instant::now());
        self.send(piece);
    }

    /// After it, when none was found; see [`Cutter::cut`].
    pub fn cut(&mut self, settled: bool) {
        let piece = self.cutter.cut(settled);
        self.send(piece);
    }

    /// A wake word began `samples` ago.
    pub fn called(&mut self, samples: usize) {
        let piece = self.cutter.before(samples);
        self.send(piece);
        self.vad.reset();
    }

    /// What comes next is not the meeting's: a command, or Nyx speaks.
    pub fn rest(&mut self) {
        if let Some(piece) = self.cutter.take() {
            self.send(Some(piece));
            self.vad.reset();
        }
    }

    /// Whether a command is heard, and whether whisper may use the GPU.
    pub fn now(&self, command: bool, gpu: bool) {
        self.shared.command.store(command, Ordering::Release);
        self.shared.gpu.store(gpu, Ordering::Release);
    }

    /// Writes what was heard until now; [`Meeting::Over`] tells when that is done.
    pub fn end(mut self) {
        self.rest();
        self.now(false, self.shared.gpu.load(Ordering::Acquire));
    }

    /// The engine stops, which waits for the piece now written only.
    pub fn close(self) {
        self.shared.closing.store(true, Ordering::Release);
    }

    fn send(&self, piece: Option<Piece>) {
        let Some(piece) = piece else { return };
        let at = piece.at;
        // The engine must keep taking frames, so a full queue loses the piece, and that is told.
        if self.pieces.try_send(piece).is_err() {
            let _ = self.notes.send(Meeting::Lost(at));
        }
    }
}

/// What came of one try to write a piece.
#[derive(Debug, PartialEq)]
pub enum Written {
    Text(String),
    /// It held no words.
    Nothing,
    /// A model is still loading.
    Later,
    /// No model can write it.
    Never,
}

fn write(
    pieces: &Receiver<Piece>,
    decoders: &Weak<Mutex<Decoders>>,
    shared: &Shared,
    notes: &Sender<Meeting>,
    events: &Sender<Event>,
) {
    let closing = || shared.closing.load(Ordering::Acquire);
    for piece in pieces {
        let written = patiently(PATIENCE, || {
            while shared.command.load(Ordering::Acquire) && !closing() {
                thread::sleep(POLL);
            }
            if closing() {
                return None;
            }
            let decoders = decoders.upgrade()?;
            let mut decoders = lock(&decoders);
            decoders.switch_gpu(shared.gpu.load(Ordering::Acquire));
            let written = decoders.write(&piece.audio, events);
            // A game that began meanwhile gets the GPU now, not after the next silence.
            decoders.switch_gpu(shared.gpu.load(Ordering::Acquire));
            Some(written)
        });
        let news = match written {
            // The engine stopped.
            None => return,
            Some(Written::Nothing) => continue,
            Some(Written::Text(text)) => Meeting::Text { at: piece.at, text },
            Some(Written::Later | Written::Never) => Meeting::Lost(piece.at),
        };
        let _ = notes.send(news);
    }
    let _ = notes.send(Meeting::Over);
}

/// Tries until the model is loaded, or for `patience`.
fn patiently(patience: Duration, mut attempt: impl FnMut() -> Option<Written>) -> Option<Written> {
    let began = Instant::now();
    loop {
        let written = attempt()?;
        if written != Written::Later || began.elapsed() >= patience {
            return Some(written);
        }
        thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: [i16; FRAME] = [7; FRAME];
    const STILL: [i16; FRAME] = [1; FRAME];

    /// Feeds `frames` frames 20 ms apart from `at` on; the pieces, with `at` moved on.
    fn feed(
        cutter: &mut Cutter,
        at: &mut Instant,
        frames: usize,
        speaking: bool,
        settled: bool,
    ) -> Vec<Piece> {
        let frame = if speaking { &SAID } else { &STILL };
        let mut pieces = Vec::new();
        for _ in 0..frames {
            *at += Duration::from_millis(20);
            pieces.extend(cutter.hear(frame, speaking, *at));
            pieces.extend(cutter.cut(settled));
        }
        pieces
    }

    #[test]
    fn a_pause_ends_a_piece_that_keeps_its_first_syllable_and_its_time() {
        let (mut cutter, began) = (Cutter::default(), Instant::now());
        let mut at = began;
        assert!(feed(&mut cutter, &mut at, 100, false, true).is_empty());
        assert_eq!(cutter.lead.len(), LEAD, "only the newest of a silence");
        assert!(feed(&mut cutter, &mut at, 50, true, true).is_empty());
        let short = feed(&mut cutter, &mut at, PAUSE as usize - 1, false, true);
        assert!(short.is_empty(), "a breath");
        assert!(feed(&mut cutter, &mut at, 1, true, true).is_empty());
        let pieces = feed(&mut cutter, &mut at, PAUSE as usize, false, true);
        let [piece] = pieces.as_slice() else {
            panic!("{}", pieces.len())
        };
        assert_eq!(piece.audio.len(), LEAD + (51 + 2 * 25 - 1) * FRAME);
        let start = Duration::from_millis(100 * 20 - 500);
        assert_eq!(piece.at, began + start);
        assert!(cutter.audio.is_empty());
    }

    #[test]
    fn a_piece_waits_for_the_wake_word_s_verdict_and_never_outgrows_whisper() {
        let (mut cutter, mut at) = (Cutter::default(), Instant::now());
        feed(&mut cutter, &mut at, 50, true, false);
        assert!(feed(&mut cutter, &mut at, 200, false, false).is_empty());
        assert_eq!(feed(&mut cutter, &mut at, 1, false, true).len(), 1);
        // Without any pause: at the first verdict after 20 s, and in no case beyond 30 s.
        let long = LONG / FRAME;
        assert!(feed(&mut cutter, &mut at, long - 1, true, true).is_empty());
        assert_eq!(feed(&mut cutter, &mut at, 1, true, true).len(), 1);
        let pieces = feed(&mut cutter, &mut at, 3100, true, false);
        assert_eq!(pieces.len(), 2);
        assert!(
            pieces
                .iter()
                .all(|piece| piece.audio.len() <= whisper::MAX_AUDIO)
        );
    }

    #[test]
    fn a_wake_word_and_what_follows_stay_out() {
        let (mut cutter, mut at) = (Cutter::default(), Instant::now());
        feed(&mut cutter, &mut at, 100, true, false);
        let piece = cutter.before(30 * FRAME).expect("what came before");
        assert_eq!(piece.audio.len(), 70 * FRAME - GUARD);
        assert_eq!(piece.at, at - Duration::from_millis(100 * 20));
        assert!(cutter.audio.is_empty() && cutter.lead.is_empty());
        // Said alone, only its lead is left, which is nothing to write.
        feed(&mut cutter, &mut at, 25, false, false);
        feed(&mut cutter, &mut at, 30, true, false);
        assert_eq!(cutter.before(30 * FRAME), None);
        assert_eq!(cutter.before(10_000_000), None, "older than the piece");
    }

    #[test]
    fn a_microphone_that_was_away_does_not_join_two_sentences() {
        let (mut cutter, mut at) = (Cutter::default(), Instant::now());
        feed(&mut cutter, &mut at, 50, true, true);
        let ended = at;
        at += Duration::from_secs(40);
        let pieces = feed(&mut cutter, &mut at, 1, true, true);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].at, ended - Duration::from_secs(1));
        assert_eq!(cutter.audio.len(), FRAME);
    }

    #[test]
    fn a_loading_model_gets_time_and_a_stopped_engine_none() {
        let mut tries = 0;
        let written = patiently(PATIENCE, || {
            tries += 1;
            Some(if tries < 3 {
                Written::Later
            } else {
                Written::Text("Merhaba.".into())
            })
        });
        assert_eq!(written, Some(Written::Text("Merhaba.".into())));
        assert_eq!(
            patiently(Duration::ZERO, || Some(Written::Later)),
            Some(Written::Later)
        );
        assert_eq!(patiently(PATIENCE, || None), None);
    }
}
