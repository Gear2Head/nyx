//! The words of the song that plays, from LRCLIB, shown in the panel's media band. Off until the
//! user turns them on there, fetched only while that band shows, and only for a music player's
//! song: a browser tab's title is never sent anywhere.

use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use nyx_light::ui::{Island, LyricWord};
use nyx_lyrics::Lyrics;
use nyx_talk::Language;
use slint::{ComponentHandle, ModelRc, VecModel};

use super::{Live, media::Player};

/// Songs whose words are kept.
const KEPT: usize = 8;

#[derive(Clone, Debug, PartialEq)]
struct Song {
    title: String,
    artist: String,
}

enum Found {
    Asked,
    Words(Lyrics),
    None(String),
    /// Not answered, so it is asked again once the band was closed.
    Failed(String),
}

#[derive(Default)]
pub struct State {
    enabled: Cell<bool>,
    /// The user asked for Turkish under the line.
    translating: Cell<bool>,
    songs: RefCell<Vec<(Song, Found)>>,
    /// The translated lines of the song shown, by their text.
    translations: RefCell<Vec<(String, Option<String>)>>,
    waiting: Cell<bool>,
    /// What the band shows, so it is set only when it changes.
    shown: RefCell<Option<(Song, usize, usize)>>,
}

impl State {
    pub(super) fn forget_failed(&self) {
        self.songs
            .borrow_mut()
            .retain(|(_, found)| !matches!(found, Found::Failed(_)));
    }
}

/// Takes up the user's choice.
pub fn start(live: &Live) {
    let on = super::read_prefs().is_some_and(|p| p.lyrics);
    live.lyrics.enabled.set(on);
    live.window.global::<Island>().set_lyrics_on(on);
}

pub fn set_enabled(live: &Live, on: bool) {
    if let Err(e) = super::write(|prefs| prefs.lyrics = on) {
        say(live, &format!("Seçim kaydedilemedi: {e}"));
        return;
    }
    live.lyrics.enabled.set(on);
    live.window.global::<Island>().set_lyrics_on(on);
    if !on {
        live.lyrics.songs.borrow_mut().clear();
    }
    live.lyrics.shown.take();
    refresh(live);
}

pub fn translate(live: &Live) {
    let on = !live.lyrics.translating.get();
    live.lyrics.translating.set(on);
    live.window.global::<Island>().set_lyrics_translating(on);
    live.lyrics.shown.take();
    refresh(live);
}

/// One line in place of the words: why there are none.
fn say(live: &Live, line: &str) {
    let island = live.window.global::<Island>();
    island.set_lyric_words(ModelRc::default());
    island.set_lyric_line(line.into());
    island.set_lyric_next("".into());
    island.set_lyric_roman("".into());
    island.set_lyric_translation("".into());
}

fn song(live: &Live) -> Option<Song> {
    let island = live.window.global::<Island>();
    let song = Song {
        title: island.get_title().into(),
        artist: island.get_artist().into(),
    };
    (island.get_media()
        && live.player.get() != Player::Other
        && !song.title.is_empty()
        && !song.artist.is_empty())
    .then_some(song)
}

/// Shows the words at the track's place, asking for them first if they are not here. Called on
/// each pulse and tick while the band shows.
pub fn refresh(live: &Live) {
    if !live.window.global::<Island>().get_media_band() || !live.lyrics.enabled.get() {
        return;
    }
    let Some(song) = song(live) else {
        live.lyrics.shown.take();
        return say(
            live,
            "Sözler yalnız müzik uygulamalarında ve Spotify'da aranır",
        );
    };
    let position = live.timeline.get().map_or(Duration::ZERO, |t| {
        let moved = if t.running {
            t.read.elapsed()
        } else {
            Duration::ZERO
        };
        (t.position + moved).min(t.length)
    });
    let length = live
        .timeline
        .get()
        .map(|t| t.length)
        .filter(|l| !l.is_zero());
    let mut songs = live.lyrics.songs.borrow_mut();
    let Some((_, found)) = songs.iter().find(|(s, _)| *s == song) else {
        if songs.len() >= KEPT {
            songs.remove(0);
        }
        songs.push((song.clone(), Found::Asked));
        drop(songs);
        live.lyrics.translations.borrow_mut().clear();
        live.lyrics.shown.take();
        say(live, "Sözler aranıyor…");
        return ask(song, length);
    };
    let words = match found {
        Found::Asked => return say(live, "Sözler aranıyor…"),
        Found::None(why) | Found::Failed(why) => return say(live, why),
        Found::Words(words) => words,
    };
    // Words without times are shown from the top.
    let (line, started) = if words.synced {
        words.at(position).unwrap_or((0, 0))
    } else {
        (0, 0)
    };
    let key = (song, line, started);
    let text = |i: usize| words.lines.get(i).map_or("", |l| l.text.as_str());
    let translation = if live.lyrics.translating.get() {
        translation(live, text(line))
    } else {
        String::new()
    };
    let island = live.window.global::<Island>();
    island.set_lyric_translation(translation.into());
    if live.lyrics.shown.borrow().as_ref() == Some(&key) {
        return;
    }
    let row: Vec<LyricWord> = words.lines.get(line).map_or_else(Vec::new, |l| {
        l.words
            .iter()
            .enumerate()
            .map(|(i, w)| LyricWord {
                text: w.text.as_str().into(),
                sung: i < started,
            })
            .collect()
    });
    island.set_lyric_line(if row.is_empty() {
        text(line).into()
    } else {
        "".into()
    });
    island.set_lyric_words(ModelRc::new(VecModel::from(row)));
    island.set_lyric_next(text(line + 1).into());
    island.set_lyric_roman(nyx_lyrics::romanise(text(line)).unwrap_or_default().into());
    live.lyrics.shown.replace(Some(key));
}

/// The line in Turkish, asked for from the model on this computer one line at a time.
fn translation(live: &Live, line: &str) -> String {
    if line.trim().is_empty() {
        return String::new();
    }
    let known = live.lyrics.translations.borrow();
    if let Some((_, translated)) = known.iter().find(|(l, _)| l == line) {
        return translated.clone().unwrap_or_else(|| "Çevrilemedi".into());
    }
    drop(known);
    if !live.lyrics.waiting.replace(true) {
        let asked = line.to_owned();
        let sent = crate::talk::lyric(
            line,
            Language::Turkish,
            !super::front::covered(),
            Box::new(move |translated| {
                let _ = slint::invoke_from_event_loop(move || {
                    super::with_live(|live| {
                        live.lyrics.waiting.set(false);
                        live.lyrics
                            .translations
                            .borrow_mut()
                            .push((asked, translated));
                        refresh(live);
                    });
                });
            }),
        );
        if !sent {
            live.lyrics.waiting.set(false);
            return "Çeviri modeli yok".into();
        }
    }
    "…".into()
}

fn ask(song: Song, length: Option<Duration>) {
    let spawned = std::thread::Builder::new()
        .name("island-lyrics".into())
        .spawn(move || {
            let found = match fetch(&song, length) {
                Ok(Some(words)) => Found::Words(words),
                Ok(None) => Found::None("Bu şarkının sözü bulunamadı".into()),
                Err(why) => Found::Failed(why),
            };
            let _ = slint::invoke_from_event_loop(move || {
                super::with_live(|live| {
                    let mut songs = live.lyrics.songs.borrow_mut();
                    if let Some(kept) = songs.iter_mut().find(|(s, _)| *s == song) {
                        kept.1 = found;
                    }
                    drop(songs);
                    refresh(live);
                });
            });
        });
    // Without the thread the band keeps saying it is looking.
    let _ = spawned;
}

fn fetch(song: &Song, length: Option<Duration>) -> Result<Option<Lyrics>, String> {
    crate::gate::pass("lyrics")?;
    let Some(path) = nyx_lyrics::request_path(&song.artist, &song.title, length) else {
        return Ok(None);
    };
    let answer = nyx_http::https(
        "GET",
        nyx_lyrics::HOST,
        &path,
        "User-Agent: Nyx",
        &[],
        nyx_lyrics::MAX_BODY,
    )
    .map_err(|e| format!("LRCLIB'e ulaşılamadı: {e}"))?;
    if answer.status != 200 {
        return Err(format!("LRCLIB yanıt vermedi ({})", answer.status));
    }
    nyx_lyrics::parse_search(&answer.body, length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_search_is_forgotten_and_an_answered_one_kept() {
        let song = |title: &str| Song {
            title: title.into(),
            artist: "a".into(),
        };
        let state = State::default();
        state.songs.borrow_mut().extend([
            (song("yok"), Found::None("bulunamadı".into())),
            (song("ağ"), Found::Failed("ulaşılamadı".into())),
        ]);
        state.forget_failed();
        let songs = state.songs.borrow();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].0, song("yok"));
    }
}
