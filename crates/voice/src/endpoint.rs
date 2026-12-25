//! Ends a command by what was said, not only by silence. At a short pause the audio so far is
//! transcribed in the background; a whole command ends there, as fast as ever, and anything else
//! ("Spotify'dan …") gets a longer pause to go on in.

use std::fmt;
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::gate::FRAME;
use crate::whisper::Transcript;

/// Silence, beyond the short pause Silero ends speech at, that ends a sentence no check calls
/// whole: 1.1 s in all, over the 0.5 to 0.8 s people stop for to think.
const LONG_PAUSE: usize = 800 * 16;

/// The same for a sentence that clearly breaks off ("ışığı kapat ve"): 2.3 s in all, after which
/// it is taken as it is.
const HELD_PAUSE: usize = 2000 * 16;

/// Whether a transcript is a whole command, asked on the engine's thread at a short pause; it
/// must be quick.
#[derive(Clone)]
pub struct Complete {
    whole: Check,
    unfinished: Check,
}

type Check = Arc<dyn Fn(&str) -> bool + Send + Sync>;

impl Complete {
    pub fn new(check: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self {
            whole: Arc::new(check),
            unfinished: Arc::new(|_| false),
        }
    }

    /// Waits longer for a sentence `unfinished` says breaks off, whatever the other check makes
    /// of it.
    pub fn holding(mut self, unfinished: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        self.unfinished = Arc::new(unfinished);
        self
    }
}

impl fmt::Debug for Complete {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Complete")
    }
}

/// `None` when no recognizer heard words.
pub type Decoding = JoinHandle<Option<Transcript>>;

#[derive(Default)]
enum State {
    #[default]
    Nothing,
    /// `stale` once speech went on: the text will miss the rest.
    Decoding {
        thread: Decoding,
        stale: bool,
    },
    Heard(Option<Transcript>),
}

/// The transcript made at a command's latest pause.
#[derive(Default)]
pub struct Early {
    state: State,
    /// Samples of silence since the short pause.
    quiet: usize,
    /// The text heard at this pause breaks off.
    held: bool,
}

impl Early {
    /// Takes one more frame of a command speech has begun in and answers whether the command is
    /// over. `decode` starts transcribing what was heard so far; while it answers `None` it is
    /// asked again, and only the long pause ends the command. Hearing no words ends it at once.
    pub fn over(
        &mut self,
        speaking: bool,
        complete: &Complete,
        decode: impl FnOnce() -> Option<Decoding>,
    ) -> bool {
        if speaking {
            self.quiet = 0;
            self.held = false;
            match &mut self.state {
                State::Decoding { stale, .. } => *stale = true,
                state => *state = State::Nothing,
            }
            return false;
        }
        self.quiet += FRAME;
        if let State::Decoding { thread, stale } = &self.state
            && thread.is_finished()
        {
            let stale = *stale;
            let text = self.join();
            if !stale {
                self.held = text
                    .as_ref()
                    .is_some_and(|t| (complete.unfinished)(&t.text));
                let over = !self.held && text.as_ref().is_none_or(|t| (complete.whole)(&t.text));
                self.state = State::Heard(text);
                if over {
                    return true;
                }
            }
        }
        if let State::Nothing = self.state
            && let Some(thread) = decode()
        {
            self.state = State::Decoding {
                thread,
                stale: false,
            };
        }
        let pause = if self.held { HELD_PAUSE } else { LONG_PAUSE };
        self.quiet >= pause
    }

    /// The transcript of the whole command, waiting for it if it is under way; `None` when speech
    /// went on after it or none was made.
    pub fn take(mut self) -> Option<Option<Transcript>> {
        match self.state {
            State::Decoding { stale: false, .. } => Some(self.join()),
            State::Heard(ref mut text) => Some(text.take()),
            _ => None,
        }
    }

    /// Waits for the decoding, if any, and leaves nothing behind.
    fn join(&mut self) -> Option<Transcript> {
        match std::mem::take(&mut self.state) {
            // A panicked decoder heard nothing.
            State::Decoding { thread, .. } => thread.join().ok().flatten(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::thread;

    use super::*;

    fn said(text: &str) -> Decoding {
        let text = text.to_owned();
        let thread = thread::spawn(move || {
            (!text.is_empty()).then_some(Transcript {
                text,
                confidence: 1.0,
            })
        });
        while !thread.is_finished() {
            thread::yield_now();
        }
        thread
    }

    fn whole() -> Complete {
        Complete::new(|text| text.ends_with("çal"))
    }

    /// Frames of silence until the command is over, at most 2 s.
    fn silence(early: &mut Early, text: &str) -> usize {
        (1..=100)
            .find(|_| early.over(false, &whole(), || Some(said(text))))
            .expect("ends")
    }

    fn text(early: Early) -> Option<String> {
        early.take().map(|t| t.map_or_else(String::new, |t| t.text))
    }

    #[test]
    fn a_whole_command_ends_at_the_short_pause() {
        let mut early = Early::default();
        assert_eq!(silence(&mut early, "müziği çal"), 2);
        assert_eq!(text(early).as_deref(), Some("müziği çal"));
    }

    #[test]
    fn half_a_sentence_waits_for_the_rest_and_is_heard_again_whole() {
        let mut early = Early::default();
        for _ in 0..LONG_PAUSE / FRAME - 1 {
            assert!(!early.over(false, &whole(), || Some(said("Spotify'dan"))));
        }
        assert!(!early.over(true, &whole(), || unreachable!()));
        assert_eq!(silence(&mut early, "Spotify'dan Duman çal"), 2);
        assert_eq!(text(early).as_deref(), Some("Spotify'dan Duman çal"));
    }

    #[test]
    fn half_a_sentence_nothing_follows_ends_at_the_long_pause_with_its_text() {
        let mut early = Early::default();
        assert_eq!(silence(&mut early, "Cem Adrian'ı"), LONG_PAUSE / FRAME);
        assert_eq!(text(early).as_deref(), Some("Cem Adrian'ı"));
    }

    #[test]
    fn a_sentence_that_breaks_off_waits_longer_even_if_it_reads_as_whole() {
        let holds = Complete::new(|_| true).holding(|text| text.ends_with(" ve"));
        let mut early = Early::default();
        let ended = (1..=200).find(|_| early.over(false, &holds, || Some(said("müziği çal ve"))));
        assert_eq!(ended, Some(HELD_PAUSE / FRAME), "and not for ever");

        let mut early = Early::default();
        for _ in 0..LONG_PAUSE / FRAME + 5 {
            assert!(!early.over(false, &holds, || Some(said("müziği çal ve"))));
        }
        assert!(!early.over(true, &holds, || unreachable!()));
        let ended = (1..=200).find(|_| early.over(false, &holds, || Some(said("müziği çal"))));
        assert_eq!(ended, Some(2), "a whole one still ends at once");
    }

    #[test]
    fn a_text_speech_went_on_after_is_never_used() {
        let mut early = Early::default();
        assert!(!early.over(false, &whole(), || Some(said("müziği çal"))));
        assert!(!early.over(true, &whole(), || unreachable!()));
        assert_eq!(text(early), None, "cut off by the length limit");

        let mut early = Early::default();
        assert!(!early.over(false, &whole(), || Some(said("müziği çal"))));
        early.over(true, &whole(), || unreachable!());
        let again = Cell::new(false);
        assert!(!early.over(false, &whole(), || {
            again.set(true);
            Some(said("müziği çalma"))
        }));
        assert!(again.get(), "decoded anew");
        assert!(!early.over(false, &whole(), || unreachable!()));
        assert_eq!(text(early).as_deref(), Some("müziği çalma"));
    }

    #[test]
    fn without_words_the_short_pause_ends_it() {
        let mut early = Early::default();
        assert_eq!(silence(&mut early, ""), 2);
        assert_eq!(text(early).as_deref(), Some(""));
    }

    #[test]
    fn a_busy_recognizer_is_asked_again_and_cuts_no_sentence_short() {
        let mut early = Early::default();
        for _ in 0..5 {
            assert!(!early.over(false, &whole(), || None));
        }
        assert_eq!(silence(&mut early, "müziği çal"), 2);
        assert_eq!(text(early).as_deref(), Some("müziği çal"));
        let mut early = Early::default();
        let ended = (1..=100).find(|_| early.over(false, &whole(), || None));
        assert_eq!(ended, Some(LONG_PAUSE / FRAME));
        assert_eq!(text(early), None);
    }

    #[test]
    fn dropping_a_command_does_not_wait_for_its_decoding() {
        let (release, hung) = std::sync::mpsc::channel::<()>();
        let mut early = Early::default();
        early.over(false, &whole(), || {
            Some(thread::spawn(move || {
                let _ = hung.recv();
                None
            }))
        });
        // A drop that waited would never come back.
        drop(early);
        release.send(()).expect("still decoding");
    }
}
