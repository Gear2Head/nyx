//! "Ekran kaydını başlat": a film of the monitor under the pointer in the Videos folder, with the
//! sound of the computer. The microphone is in it only when the user asks for it, each time anew.
//! Like a meeting note only the user's own words, key or menu begin one: it is no
//! [`crate::command::Action`], so no routine, timer, plan or model can. Nothing is sent anywhere.

use std::{
    cell::RefCell,
    fs,
    time::{Duration, Instant},
};

use nyx_record::{End, News, Options, Recorder};
use windows::Win32::UI::Shell::FOLDERID_Videos;

use crate::{gate, island, island::clock, meeting::clock_time, screenshot, watch};

const NONE_RUNS: &str = "Şu an ekran kaydı yok.";

struct Run {
    recorder: Recorder,
    /// Counts the recordings, so the late news of one say nothing of the next.
    id: u64,
    /// When the first picture was in; `None` before.
    began: Option<Instant>,
    microphone: bool,
    /// The user ended it, and the file is being closed.
    ending: bool,
}

#[derive(Default)]
struct State {
    run: Option<Run>,
    last: u64,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Start { microphone: bool },
    End,
}

/// Whether `text` begins or ends a recording of the screen and asks for nothing else.
pub fn wish(text: &str) -> Option<Wish> {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|word| !["hey", "nyx", "lutfen"].contains(word))
        .collect();
    let (microphone, words) = match &words[..] {
        ["mikrofonla" | "mikrofonlu", rest @ ..] => (true, rest),
        ["ekran", what, "mikrofonla", rest @ ..] => (true, &[&["ekran", *what], rest].concat()[..]),
        all => (false, all),
    };
    match words {
        ["ekran", "kaydi" | "kaydini", "baslat" | "al"]
        | ["ekran", "kaydina", "basla"]
        | ["ekrani", "kaydet"]
        | ["start", "screen", "recording"]
        | ["record", "the" | "my", "screen"] => Some(Wish::Start { microphone }),
        [
            "ekran",
            "kaydi" | "kaydini",
            "bitir" | "durdur" | "sonlandir",
        ]
        | ["stop", "screen", "recording"]
            if !microphone =>
        {
            Some(Wish::End)
        }
        ["start", "screen", "recording", "with", "microphone"] => {
            Some(Wish::Start { microphone: true })
        }
        _ => None,
    }
}

/// Does what `text` asks for; `None` when that is nothing of a recording's.
pub fn heard(text: &str) -> Option<Result<String, String>> {
    Some(match wish(text)? {
        Wish::Start { microphone } => begin(microphone),
        Wish::End => end(),
    })
}

/// The key and the menu: ends the recording that runs, or begins one.
pub fn toggle(microphone: bool) {
    let done = if with(|s| s.run.is_some()) {
        end()
    } else {
        begin(microphone)
    };
    let (Ok(line) | Err(line)) = done;
    watch::show_silently(&line);
}

/// How long the film is by now, and whether the microphone is in it; `None` when none is made.
pub fn running() -> Option<(Duration, bool)> {
    with(|s| {
        let run = s.run.as_ref().filter(|run| !run.ending)?;
        Some((run.began?.elapsed(), run.microphone))
    })
}

fn begin(microphone: bool) -> Result<String, String> {
    if with(|s| s.run.is_some()) {
        return Err("Ekran kaydı zaten sürüyor.".into());
    }
    gate::pass("record")?;
    let failed = |why: String| format!("Ekran kaydı başlatılamadı: {why}");
    let folder = screenshot::known(&FOLDERID_Videos)
        .map_err(failed)?
        .join("Nyx");
    fs::create_dir_all(&folder).map_err(|e| failed(e.to_string()))?;
    let options = Options {
        file: folder.join(screenshot::file_name(clock::now(), "mp4")),
        microphone,
    };
    let id = with(|s| {
        s.last += 1;
        s.last
    });
    let recorder = Recorder::start(options, move |news| {
        // Fails only while the app quits.
        let _ = slint::invoke_from_event_loop(move || came(id, news));
    })
    .map_err(|e| failed(e.to_string()))?;
    with(|s| {
        s.run = Some(Run {
            recorder,
            id,
            began: None,
            microphone,
            ending: false,
        });
    });
    Ok(if microphone {
        "Ekran kaydı başlıyor, mikrofon açık."
    } else {
        "Ekran kaydı başlıyor, mikrofon kapalı."
    }
    .into())
}

fn end() -> Result<String, String> {
    with(|s| {
        let run = s.run.as_mut().ok_or(NONE_RUNS)?;
        run.ending = true;
        run.recorder.stop();
        Ok(String::from("Ekran kaydı bitiriliyor."))
    })
    .inspect(|_| island::activities_changed())
}

fn came(id: u64, news: News) {
    if with(|s| s.run.as_ref().is_none_or(|run| run.id != id)) {
        return;
    }
    let line = match news {
        News::Began => {
            with(|s| {
                if let Some(run) = &mut s.run {
                    run.began = Some(Instant::now());
                }
            });
            return island::activities_changed();
        }
        News::Ended { why, length } => ended(&why, length),
        News::Failed(why) => format!("Ekran kaydı başlatılamadı: {why}."),
    };
    // Its thread has nothing left to do, so this waits for nothing.
    drop(with(|s| s.run.take()));
    island::activities_changed();
    watch::show_silently(&line);
}

fn ended(why: &End, length: Duration) -> String {
    let length = clock_time(length.as_secs());
    let saved = format!("Ekran kaydı ({length}) Videolar klasöründeki Nyx klasöründe.");
    let because = match why {
        End::Asked => return saved,
        End::Broken(why) => {
            return format!("Ekran kaydı {length} sonra bozuldu: {why}. Dosya açılmayabilir.");
        }
        End::DiskFull => "Disk dolmak üzere, kaydı bitirdim.",
        End::MonitorGone => "Ekran ayrıldı, kaydı bitirdim.",
        End::Resized => "Ekran çözünürlüğü değişti, kaydı bitirdim.",
        End::Slept => "Bilgisayar uyudu, kaydı bitirdim.",
    };
    format!("{because} {saved}")
}

/// Nyx or Windows ends: the film is made whole first.
pub fn stop() {
    drop(with(|s| s.run.take()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_plain_sentence_begins_or_ends_one() {
        let start = |microphone| Some(Wish::Start { microphone });
        for (text, wanted) in [
            ("Ekran kaydını başlat.", start(false)),
            ("hey nyx ekran kaydı al", start(false)),
            ("ekran kaydına başla", start(false)),
            ("Ekranı kaydet", start(false)),
            ("start screen recording", start(false)),
            ("Record my screen", start(false)),
            ("mikrofonla ekran kaydı al", start(true)),
            ("ekran kaydını mikrofonla başlat", start(true)),
            ("start screen recording with microphone", start(true)),
            ("ekran kaydını bitir", Some(Wish::End)),
            ("Ekran kaydını durdur lütfen", Some(Wish::End)),
            ("stop screen recording", Some(Wish::End)),
            ("", None),
            ("mikrofonla", None),
            ("ekran kaydı", None),
            ("ekran görüntüsü al", None),
            ("ekran kaydını başlatma", None),
            ("yarın ekran kaydını başlat", None),
            ("ekran kaydını başlat ve ışığı kapat", None),
            ("mikrofonla ekran kaydını bitir", None),
        ] {
            assert_eq!(wish(text), wanted, "{text}");
        }
        assert!(crate::voice::errands("ekran kaydını başlat"));
    }

    #[test]
    fn a_test_records_nothing_and_none_is_there_to_end() {
        gate::held();
        assert!(heard("ekran kaydını başlat").unwrap().is_err());
        assert_eq!(gate::held(), ["record"]);
        assert!(running().is_none());
        assert_eq!(heard("ekran kaydını bitir"), Some(Err(NONE_RUNS.into())));
    }

    #[test]
    fn each_end_is_told_with_its_reason_and_place() {
        let minute = Duration::from_secs(61);
        assert_eq!(
            ended(&End::Asked, minute),
            "Ekran kaydı (01:01) Videolar klasöründeki Nyx klasöründe."
        );
        for why in [End::DiskFull, End::MonitorGone, End::Resized, End::Slept] {
            let line = ended(&why, minute);
            assert!(nyx_english::reply(&line).is_some(), "{line}");
            assert!(
                line.contains("bitirdim") && line.contains("Videolar"),
                "{line}"
            );
        }
        let line = ended(&End::Broken("x".into()), minute);
        assert!(!line.contains("Videolar") && nyx_english::reply(&line).is_some());
    }
}
