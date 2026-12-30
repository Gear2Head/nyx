//! `nyxfall.exe --nyx [--owner PID]`: the screen agent as Nyx's child process. Goals, answers
//! and stops come as JSON lines on stdin; steps, questions and results go back as JSON lines on
//! stdout, which Nyx shows in its island. The model stays loaded between goals until stdin
//! closes: Nyx closes it to unload, and a Nyx that died closes it too.
//!
//! ```text
//! in:  {"cmd":"goal","goal":"Not Defteri'ni aç"}   {"cmd":"say","text":"hayır, Paint'i aç"}
//!      {"cmd":"goal","goal":"bu hata ne","look":true}   (answered only; nothing is touched)
//!      {"cmd":"answer","id":1,"yes":true}   {"cmd":"stop"}
//! out: {"event":"step","n":1,"of":15,"text":"aç: Notepad"}   {"event":"note","text":"…"}
//!      {"event":"ask","id":1,"text":"…"}   {"event":"end","ok":true,"text":"Hedefe ulaşıldı."}
//! ```

use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use crate::action::LIMITS;
use crate::daemon;
use crate::guard::Uia;
use crate::overlay::{self, Overlay};
use crate::run::{self, End, Host};
use crate::server::{self, Loaded};

/// The longest line read from Nyx.
const MAX_LINE: u64 = 4096;
/// An approval Nyx never answers is a refusal after this; the island's own limit is 60 s.
const ASK_LIMIT: Duration = Duration::from_secs(75);
const POLL: Duration = Duration::from_millis(30);

/// A goal is being run; a bad line then stops it, else it is answered with an end.
static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "cmd", rename_all = "lowercase", deny_unknown_fields)]
pub enum In {
    Goal {
        goal: String,
        #[serde(default)]
        model: Option<String>,
        /// A question about the screen: answered, with no action on the computer.
        #[serde(default)]
        look: bool,
    },
    /// The user changes the running goal.
    Say {
        text: String,
    },
    Answer {
        id: u32,
        yes: bool,
    },
    Stop,
}

#[derive(Debug, Serialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum Out<'a> {
    Step { n: u32, of: u32, text: &'a str },
    Note { text: &'a str },
    Ask { id: u32, text: &'a str },
    End { ok: bool, text: &'a str },
}

/// One line from Nyx, checked: a goal and what changes it must pass the same check as the pipe's.
pub fn parse(line: &str) -> Result<In, String> {
    let input: In = serde_json::from_str(line.trim()).map_err(|e| format!("bozuk satır: {e}"))?;
    if let In::Goal { goal: text, .. } | In::Say { text } = &input {
        daemon::check(&daemon::Request {
            goal: Some(text.clone()),
            model: None,
            unload: false,
        })?;
    }
    if let In::Goal {
        model: Some(model), ..
    } = &input
    {
        server::model(model)?;
    }
    Ok(input)
}

/// Writes one event as a line; stdout is locked per line, so lines never interleave.
fn emit(out: &Out) {
    if let Ok(mut line) = serde_json::to_vec(out) {
        line.push(b'\n');
        let mut stdout = std::io::stdout().lock();
        // A Nyx that stopped reading has gone; its closed stdin ends this process.
        let _ = stdout.write_all(&line).and_then(|()| stdout.flush());
    }
}

pub fn serve(owner: Option<u32>) -> Result<(), String> {
    // SAFETY: COM for UI Automation on this thread, for the life of the process.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.to_string())?;
    let uia = Uia::new()?;
    let overlay = Overlay::start()?;
    let models = server::models_dir()?;
    let (goals, goal_rx) = mpsc::sync_channel::<(String, Option<String>, bool)>(1);
    let (answers, answer_rx) = mpsc::sync_channel::<(u32, bool)>(4);
    let (says, said_rx) = mpsc::sync_channel::<String>(run::MAX_SAID);
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        loop {
            let mut line = String::new();
            match (&mut stdin).take(MAX_LINE).read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            match parse(&line) {
                // Nyx sends one goal at a time; a second one meanwhile is dropped.
                Ok(In::Goal { goal, model, look }) => {
                    // Cleared here, not as the run begins, so a stop right after it counts.
                    if !BUSY.load(Ordering::SeqCst) {
                        overlay::arm();
                    }
                    if goals
                        .try_send((goal.trim().to_owned(), model, look))
                        .is_err()
                    {
                        emit(&Out::Note {
                            text: "Bir hedef zaten çalışıyor; yenisi alınmadı.",
                        });
                    }
                }
                Ok(In::Say { text }) => {
                    // Without a run there is nothing to change.
                    if BUSY.load(Ordering::SeqCst) && says.try_send(text.trim().to_owned()).is_err()
                    {
                        emit(&Out::Note {
                            text: run::SAID_ENOUGH,
                        });
                    }
                }
                Ok(In::Answer { id, yes }) => {
                    let _ = answers.try_send((id, yes));
                }
                Ok(In::Stop) => overlay::stop(),
                // Nyx is the only writer; a line it got wrong stops what runs, to be safe, and
                // a goal it got wrong ends at once, so Nyx never waits for it.
                Err(why) if BUSY.load(Ordering::SeqCst) => {
                    overlay::stop();
                    emit(&Out::Note { text: &why });
                }
                Err(why) => fail(&why),
            }
        }
        // Nyx closed the pipe or is gone: stop at once; the job takes llama-server down.
        overlay::stop();
        std::process::exit(0);
    });
    let mut server: Option<Loaded> = None;
    // Question ids stay unique for the whole process, so no answer fits a later goal.
    let mut asked = 0;
    for (goal, model, look) in goal_rx {
        // Said too late for the goal before; what comes while the model loads is for this one.
        while said_rx.try_recv().is_ok() {}
        BUSY.store(true, Ordering::SeqCst);
        // The glow and Esc are there from the start, the model's load included.
        overlay.begin("");
        let mut host = Island {
            overlay: &overlay,
            answers: &answer_rx,
            says: &said_rx,
            asked: &mut asked,
            owner,
        };
        let mut course = run::Course::default();
        // Answers left from an earlier goal mean nothing now.
        while answer_rx.try_recv().is_ok() {}
        // One fixed command needs no model, so it does not wait for one to load.
        let end = if look {
            None
        } else {
            run::instant(&goal, &overlay, &uia, &mut host, &mut course)
        };
        let end = end.unwrap_or_else(|| {
            if server.is_none() {
                emit(&Out::Step {
                    n: 0,
                    of: LIMITS.steps,
                    text: "Model yükleniyor…",
                });
            }
            daemon::ready(
                &mut server,
                model.as_deref(),
                &models,
                &mut |note| emit(&Out::Note { text: &note }),
                // Nothing to pause yet: the glow only turns back once the user lets go.
                &|| {
                    overlay.resume();
                    overlay.stopped()
                },
            )
            .map(|running| {
                if look {
                    run::look(&goal, running, &overlay)
                } else {
                    run::run(&goal, running, &overlay, &uia, &mut host, course)
                }
            })
            .unwrap_or_else(|why| not_ready(why, overlay.stopped()))
        });
        overlay.end();
        let (ok, text) = end.told();
        BUSY.store(false, Ordering::SeqCst);
        emit(&Out::End { ok, text: &text });
    }
    Ok(())
}

/// How a goal ends whose model did not get ready: a stop while it loads is no failure.
pub(crate) fn not_ready(why: String, stopped: bool) -> End {
    if stopped {
        End::Stopped("kullanıcı durdurdu".into())
    } else {
        End::Failed(why)
    }
}

/// Ends whatever Nyx waits for with `why`, as when this process cannot start.
pub fn fail(why: &str) {
    emit(&Out::End {
        ok: false,
        text: &format!("Başarısız: {why}"),
    });
}

/// A run shown in Nyx's island: steps as events, approvals on the island's sheet.
struct Island<'a> {
    overlay: &'a Overlay,
    answers: &'a Receiver<(u32, bool)>,
    says: &'a Receiver<String>,
    asked: &'a mut u32,
    owner: Option<u32>,
}

impl Host for Island<'_> {
    fn step(&mut self, n: u32, text: &str) {
        emit(&Out::Step {
            n,
            of: LIMITS.steps,
            text,
        });
    }

    fn note(&mut self, text: &str) {
        emit(&Out::Note { text });
    }

    fn approve(&mut self, question: &str) -> bool {
        *self.asked += 1;
        let id = *self.asked;
        emit(&Out::Ask { id, text: question });
        let start = Instant::now();
        self.overlay.asking(|| {
            loop {
                match self.answers.recv_timeout(POLL) {
                    Ok((answered, yes)) if answered == id => return yes,
                    // An answer to an older question.
                    Ok(_) => {}
                    Err(RecvTimeoutError::Disconnected) => return false,
                    Err(RecvTimeoutError::Timeout) => {
                        if self.overlay.stopped() || start.elapsed() > ASK_LIMIT {
                            return false;
                        }
                    }
                }
            }
        })
    }

    fn said(&mut self) -> Option<String> {
        self.says.try_recv().ok()
    }

    fn owner(&self) -> Option<u32> {
        self.owner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_from_nyx_are_checked() {
        assert_eq!(
            parse(r#"{"cmd":"goal","goal":"Not Defteri'ni aç"}"#),
            Ok(In::Goal {
                goal: "Not Defteri'ni aç".into(),
                model: None,
                look: false
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"goal","goal":"bu hata ne","look":true}"#),
            Ok(In::Goal {
                goal: "bu hata ne".into(),
                model: None,
                look: true
            })
        );
        assert_eq!(
            parse(r#" {"cmd":"answer","id":2,"yes":false} "#),
            Ok(In::Answer { id: 2, yes: false })
        );
        assert_eq!(parse(r#"{"cmd":"stop"}"#), Ok(In::Stop));
        assert_eq!(
            parse(r#"{"cmd":"say","text":"hayır, Paint'i aç"}"#),
            Ok(In::Say {
                text: "hayır, Paint'i aç".into()
            })
        );
        for bad in [
            "",
            "stop",
            r#"{"cmd":"goal","goal":""}"#,
            r#"{"cmd":"goal","goal":"a\u001bb"}"#,
            r#"{"cmd":"goal","goal":"x","model":"gpt"}"#,
            r#"{"cmd":"goal","goal":"x","run":"calc"}"#,
            r#"{"cmd":"goal","goal":"x","look":"yes"}"#,
            r#"{"cmd":"answer","id":-1,"yes":true}"#,
            r#"{"cmd":"answer","id":1}"#,
            r#"{"cmd":"exec"}"#,
            r#"{"cmd":"say"}"#,
            r#"{"cmd":"say","text":" "}"#,
            r#"{"cmd":"say","text":"a\nb"}"#,
            r#"{"cmd":"say","text":"x","goal":"y"}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        for (cmd, key) in [("goal", "goal"), ("say", "text")] {
            let line = |n| format!(r#"{{"cmd":"{cmd}","{key}":"{}"}}"#, "ş".repeat(n));
            assert!(parse(&line(daemon::MAX_GOAL)).is_ok(), "{cmd}");
            assert!(parse(&line(daemon::MAX_GOAL + 1)).is_err(), "{cmd}");
        }
    }

    #[test]
    fn a_stop_while_the_model_loads_is_not_a_failure() {
        assert_eq!(
            not_ready("kullanıcı durdurdu".into(), true).told(),
            (false, "Durduruldu: kullanıcı durdurdu".into())
        );
        assert_eq!(
            not_ready("model yok".into(), false).told(),
            (false, "Başarısız: model yok".into())
        );
    }

    #[test]
    fn events_have_the_shape_nyx_reads() {
        let line = |out: &Out| serde_json::to_string(out).unwrap();
        assert_eq!(
            line(&Out::Step {
                n: 1,
                of: 15,
                text: "aç: Notepad"
            }),
            r#"{"event":"step","n":1,"of":15,"text":"aç: Notepad"}"#
        );
        assert_eq!(
            line(&Out::Ask { id: 3, text: "?" }),
            r#"{"event":"ask","id":3,"text":"?"}"#
        );
        assert_eq!(
            line(&Out::End {
                ok: false,
                text: "x"
            }),
            r#"{"event":"end","ok":false,"text":"x"}"#
        );
        assert_eq!(
            line(&Out::Note { text: "n" }),
            r#"{"event":"note","text":"n"}"#
        );
    }
}
