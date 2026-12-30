//! The words of the song that plays, from a TTML file of the user's or from LRCLIB, shown in the
//! panel's media band and, if the user wants, on the desktop. Off until the user turns them on
//! there, fetched only while one of the two shows, and only for a music player's song: a browser
//! tab's title is never sent anywhere.

use std::{
    cell::{Cell, RefCell},
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

use nyx_light::ui::{Island, LyricWord};
use nyx_lyrics::Lyrics;
use nyx_talk::Language;
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};

use super::{Live, media::Player, words::Words};

/// Songs whose words are kept.
const KEPT: usize = 8;
/// How often the words on the desktop follow the song.
const PACE: Duration = Duration::from_millis(100);
/// So long before the end of a song its follower's words are looked for: late enough that the
/// queue seldom changes after it.
const AHEAD: Duration = Duration::from_secs(30);
/// The most files looked at in the user's folder.
const MAX_FILES: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
struct Song {
    title: String,
    artist: String,
}

impl Song {
    /// Whether both are the same song: a player may name all its artists or only the first.
    fn is(&self, other: &Self) -> bool {
        let first = |song: &Self| song.artist.split([',', ';']).next().map(nyx_intent::fold);
        self.title == other.title && first(self) == first(other)
    }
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
    /// The user wants the words on the desktop too.
    desktop: Cell<bool>,
    /// They are there, only while a song plays and nothing full-screen is in front.
    words: RefCell<Option<Words>>,
    pace: Timer,
    /// The song whose follower was already asked for.
    ahead: RefCell<Option<Song>>,
}

impl State {
    pub(super) fn forget_failed(&self) {
        self.songs
            .borrow_mut()
            .retain(|(_, found)| !matches!(found, Found::Failed(_)));
    }

    pub(super) fn follow_unseen(&self) {
        if let Some(words) = self.words.borrow().as_ref() {
            words.follow_unseen();
        }
    }
}

/// Takes up the user's choice.
pub fn start(live: &Live) {
    let (on, desktop) =
        super::read_prefs().map_or((false, false), |p| (p.lyrics, p.desktop_lyrics));
    live.lyrics.enabled.set(on);
    live.lyrics.desktop.set(desktop);
    live.window.global::<Island>().set_lyrics_on(on);
}

pub fn set_desktop(live: &Live, on: bool) {
    live.lyrics.desktop.set(on);
    refresh(live);
}

/// Has the words' window made anew, for other monitors.
pub fn replace_words(live: &Live) {
    live.lyrics.words.take();
    refresh(live);
}

/// Whether the words are wanted on the desktop now; keeps their pace while they are, and takes the
/// window away when they are not.
fn on_desktop(live: &Live) -> bool {
    let lyrics = &live.lyrics;
    let running = live.timeline.get().is_some_and(|t| t.running);
    let on = lyrics.enabled.get() && lyrics.desktop.get() && running && !super::front::covered();
    if !on {
        lyrics.pace.stop();
        lyrics.words.take();
    } else if !lyrics.pace.running() {
        lyrics
            .pace
            .start(TimerMode::Repeated, PACE, || super::with_live(refresh));
    }
    on
}

/// Puts the line on the desktop, or clears it there with an empty one.
fn write_desktop(live: &Live, row: Vec<LyricWord>, next: &str) {
    let mut words = live.lyrics.words.borrow_mut();
    if words.is_none() && !row.is_empty() {
        // Without the window the words are only in the band.
        *words = Words::new().ok();
    }
    if let Some(words) = words.as_ref() {
        words.show(row, next, live.window.global::<Island>().get_accent());
    }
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
    live.lyrics.words.take();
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
/// each pulse and tick while the band shows, and at [`PACE`] while they are on the desktop.
pub fn refresh(live: &Live) {
    let desktop = on_desktop(live);
    let band = live.window.global::<Island>().get_media_band();
    if !(band || desktop) || !live.lyrics.enabled.get() {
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
    if length.is_some_and(|length| length.saturating_sub(position) <= AHEAD) {
        look_ahead(live, &song);
    }
    let songs = live.lyrics.songs.borrow();
    let Some((_, found)) = songs.iter().find(|(s, _)| s.is(&song)) else {
        drop(songs);
        live.lyrics.translations.borrow_mut().clear();
        live.lyrics.shown.take();
        say(live, "Sözler aranıyor…");
        return begin(live, song, length);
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
    if desktop && live.lyrics.words.borrow().is_none() {
        live.lyrics.shown.take();
    }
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
    if desktop && words.synced {
        write_desktop(live, row.clone(), text(line + 1));
    }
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

/// Remembers `song` and looks for its words.
fn begin(live: &Live, song: Song, length: Option<Duration>) {
    let mut songs = live.lyrics.songs.borrow_mut();
    if songs.len() >= KEPT {
        songs.remove(0);
    }
    songs.push((song.clone(), Found::Asked));
    drop(songs);
    ask(song, length);
}

/// Looks for the words of the song after `song`, once. Only a connected Spotify tells its queue;
/// Windows' media controls do not, and then the words come when the song does.
fn look_ahead(live: &Live, song: &Song) {
    if live.player.get() != Player::Spotify
        || live.lyrics.ahead.borrow().as_ref() == Some(song)
        || !nyx_spotify::connected()
        || crate::gate::pass("lyrics").is_err()
    {
        return;
    }
    live.lyrics.ahead.replace(Some(song.clone()));
    let title = song.title.clone();
    // A failure only means that nothing is there ahead of time.
    let _ = std::thread::Builder::new()
        .name("island-lyrics-next".into())
        .spawn(move || {
            let Ok(Some(next)) = nyx_spotify::next_song(&title) else {
                return;
            };
            let _ = slint::invoke_from_event_loop(move || {
                super::with_live(|live| {
                    let song = Song {
                        title: next.title,
                        artist: next.artist,
                    };
                    let known = live.lyrics.songs.borrow().iter().any(|(s, _)| s.is(&song));
                    if live.lyrics.enabled.get() && !known {
                        begin(live, song, Some(next.length));
                    }
                });
            });
        });
}

/// Where the user's own files are.
fn folder() -> Result<PathBuf, String> {
    nyx_voice::local_app_data()
        .map(|base| base.join(r"GearTech\Nyx\sozler"))
        .map_err(|e| e.to_string())
}

pub fn open_folder() -> Result<(), String> {
    folder()
        .and_then(|folder| crate::voice::explore(&folder))
        .map_err(|e| format!("Klasör açılamadı: {e}"))
}

/// The words in "Sanatçı - Şarkı.ttml" of `folder`, whatever its case and marks. The song's name
/// is only compared with the files there and never makes a path.
fn own(folder: &Path, song: &Song) -> Result<Option<Lyrics>, String> {
    let key = |text: &str| -> String {
        let folded = nyx_intent::fold(text);
        folded.chars().filter(|c| c.is_alphanumeric()).collect()
    };
    let named = |title: &str| key(&format!("{}{title}", song.artist));
    let wanted = [
        named(&song.title),
        named(nyx_lyrics::short_title(&song.title)),
    ];
    let file = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .take(MAX_FILES)
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| {
            path.extension()
                .is_some_and(|end| end.eq_ignore_ascii_case("ttml"))
                && path
                    .file_stem()
                    .is_some_and(|name| wanted.contains(&key(&name.to_string_lossy())))
        });
    let Some(file) = file else { return Ok(None) };
    let mut body = Vec::new();
    fs::File::open(file)
        .and_then(|file| {
            // One byte more tells a file that is too large.
            file.take(nyx_lyrics::MAX_BODY as u64 + 1)
                .read_to_end(&mut body)
        })
        .map_err(|e| format!("Söz dosyası okunamadı: {e}"))?;
    nyx_lyrics::parse_ttml(&body)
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
    if let Some(words) = own(&folder()?, song)? {
        return Ok(Some(words));
    }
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
    fn a_file_of_the_users_is_found_by_the_songs_name_only() {
        let dir = std::env::temp_dir().join(format!("nyx-sozler-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let words = |text: &str| format!("<tt><p begin=\"1\">{text}</p></tt>");
        fs::write(
            dir.join("Sezen Aksu - Şarkı Söylemek Lazım.ttml"),
            words("la"),
        )
        .unwrap();
        fs::write(dir.join("Sezen Aksu - Bozuk.ttml"), "<tt>").unwrap();
        fs::write(dir.join("Sezen Aksu - Yok.txt"), words("la")).unwrap();
        let song = |title: &str| Song {
            title: title.into(),
            artist: "Sezen Aksu".into(),
        };
        let found = own(&dir, &song("Şarkı Söylemek Lazım? - Remastered 2015"));
        assert_eq!(found.unwrap().unwrap().lines[0].text, "la");
        assert!(own(&dir, &song("Bozuk")).is_err());
        assert_eq!(own(&dir, &song("Yok")), Ok(None));
        assert_eq!(own(&dir, &song(r"..\Şarkı Söylemek")), Ok(None));
        assert_eq!(own(&dir.join("yok"), &song("Bozuk")), Ok(None));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_song_is_the_same_with_all_its_artists_or_the_first() {
        let song = |title: &str, artist: &str| Song {
            title: title.into(),
            artist: artist.into(),
        };
        assert!(song("Yalan", "Sıla, Mert").is(&song("Yalan", "Sıla")));
        assert!(!song("Yalan", "Sıla").is(&song("Yalan", "Candan Erçetin")));
        assert!(!song("Yalan", "Sıla").is(&song("Yalan (Canlı)", "Sıla")));
    }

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
