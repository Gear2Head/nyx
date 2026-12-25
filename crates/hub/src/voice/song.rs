//! "Bu şarkı ne?": names the song that plays, by its player when that surely knows it, else by the
//! sound of the PC. Only the user's own sentence starts it: it is no command of the rules, so no
//! routine, timer or model reaches it. The title and artist come from the internet and are only
//! shown, spoken and searched for.

use std::cell::{Cell, RefCell};

use nyx_song::{Error, Song, recognize};

use super::*;

const LISTENING: &str = "Şarkıyı dinliyorum…";
const TOLD: &str = "Şarkıyı tanımak için sesin kısa bir izi Shazam'ın sunucularına gider, ses \
gitmez. İstemezsen Asistan sayfasından kapat.";
const UNTOLD: &str = "Şarkıyı aramadım: önce ekranda görmen gereken bir not var. Nyx adasını ya da \
sesli yanıtı açıp yeniden sor.";
const OFF: &str = "Şarkı tanıma kapalı; Asistan sayfasından açabilirsin.";
/// How long "onu çal" means the song just named.
const FRESH: Duration = Duration::from_secs(60);
/// How long a search waits for the cancelled one before it to end.
const BUSY_WAIT: Duration = Duration::from_secs(3);
/// The longest title or artist told, in characters.
const MAX_NAME: usize = 80;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(true) };
    /// The user was told what leaves the PC.
    static WARNED: Cell<bool> = const { Cell::new(false) };
    /// Cancels the search under way, which is for the sentence of this ticket.
    static STOP: RefCell<Option<(u64, Arc<AtomicBool>)>> = const { RefCell::new(None) };
    /// What to search Spotify for when the user wants the song just named.
    static FOUND: RefCell<Option<(String, Instant)>> = const { RefCell::new(None) };
    /// [`TOLD`] is being told.
    static NOTICE: Cell<bool> = const { Cell::new(false) };
    /// Waits for [`TOLD`] to be heard or read.
    static FIRST: Timer = Timer::default();
}

/// The choices read at the start.
pub(super) fn start(on: bool, warned: bool) {
    ON.set(on);
    WARNED.set(warned);
}

pub fn on() -> bool {
    ON.get()
}

/// Whether a search or the notice before it is under way.
pub(crate) fn searching() -> bool {
    STOP.with_borrow(Option::is_some) || NOTICE.get()
}

/// The user went on to something else than the song just named.
pub(super) fn forget() {
    FOUND.take();
}

/// Turns the recognition on or off and keeps the choice.
pub fn set_on(on: bool) {
    ON.set(on);
    if !on && cancel() {
        outdate();
        show(NyxState::Idle, "", false);
    }
    let error = island::write(|prefs| prefs.song = on)
        .err()
        .map_or_else(String::new, |e| {
            format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
        });
    with(|s| s.save_error = error);
    crate::shell::voice_changed();
}

/// The words of `text` in small letters and without Turkish ones, whose case is kept after an
/// apostrophe: "Spotify'da" is told from "Spotify'ı".
fn words(text: &str) -> Vec<String> {
    let text = text.replace(['\'', '’'], "");
    let folded = nyx_intent::fold(&text);
    folded.split_whitespace().map(str::to_owned).collect()
}

/// Whether `text` only asks which song plays: "bu şarkı ne", "kim söylüyor bunu", "şarkıyı bul".
/// Every word must belong to such a question, so "bu şarkı ne zaman çıktı" is none.
pub(super) fn asked(text: &str) -> bool {
    /// One pointed at by itself.
    const POINTED: &[&str] = &[
        "sarkiyi", "sarkinin", "sarkisi", "muzigi", "muzigin", "parcayi", "parcanin", "melodiyi",
    ];
    const THING: &[&str] = &["sarki", "muzik", "parca", "melodi"];
    /// What makes a bare "şarkı" the one that plays.
    const THIS: &[&str] = &[
        "bu", "su", "o", "calan", "caliyor", "hangi", "arkadaki", "fondaki",
    ];
    const WHO: &[&str] = &["kim", "kimin", "kime", "sarkici", "sarkicisi"];
    const SINGS: &[&str] = &["soyluyor", "soyleyen"];
    const NAME: &[&str] = &["adi", "adini", "ismi", "ismini"];
    const WHAT: &[&str] = &["ne", "nedir", "neydi", "hangi", "hangisi"];
    const FIND: &[&str] = &["bul", "bulur", "bulsana", "tani", "tanir", "tanisana"];
    const TELL: &[&str] = &["soyle", "soyler", "soylesene", "biliyor"];
    const FILLER: &[&str] = &[
        "bunu", "bunun", "onu", "onun", "an", "anda", "simdi", "acaba", "lutfen", "hadi", "bana",
        "arkada", "fonda", "misin", "musun", "peki", "ait", "ya",
    ];
    let words = words(text);
    let known = [
        POINTED, THING, THIS, WHO, SINGS, NAME, WHAT, FIND, TELL, FILLER,
    ];
    if words.is_empty()
        || !words
            .iter()
            .all(|w| known.iter().any(|l| l.contains(&w.as_str())))
    {
        return false;
    }
    let has = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    let pointed = has(POINTED) || (has(THING) && has(THIS));
    // "Bana bir şarkı söyle" and "şarkıyı söyle" want her to sing.
    let asks = has(WHAT) || has(WHO) || has(NAME) || has(FIND);
    (pointed && asks)
        // "Kim söylüyor bunu", "söyleyen kim".
        || (has(SINGS) && has(&["kim"]))
        // "Şu an ne çalıyor", "çalan ne".
        || (has(&["caliyor", "calan"]) && has(&["ne", "nedir"]))
}

/// The search for the song just named when `text` asks for it: "Spotify'da aç", "onu çal". Any
/// other sentence forgets the song, so a later "çal" goes on with what was paused.
pub(super) fn wanted(text: &str) -> Option<(Action, String)> {
    let (query, at) = FOUND.take()?;
    if at.elapsed() >= FRESH || !plays(text) {
        return None;
    }
    let found = Match {
        intent: "spotify.play".to_owned(),
        slots: [("query".to_owned(), Slot::Text(query))].into(),
        score: 1.0,
        reply: None,
    };
    let action = command::action(&found).ok()?;
    Some((action, "Spotify'da arıyorum.".to_owned()))
}

/// Whether `text` only says to open or play what was just named.
fn plays(text: &str) -> bool {
    const PLAY: &[&str] = &["cal", "calar", "calsana", "oynat", "dinlet"];
    /// Anything can be opened, so these need an [`IT`].
    const OPEN: &[&str] = &["ac", "acar", "acsana"];
    const IT: &[&str] = &["spotifyda", "spotifydan", "onu", "bunu", "sunu", "sarkiyi"];
    const FILLER: &[&str] = &["bu", "o", "lutfen", "hadi", "simdi", "bana", "misin"];
    let words = words(text);
    let count = |list: &[&str]| words.iter().filter(|w| list.contains(&w.as_str())).count();
    let (play, open, it) = (count(PLAY), count(OPEN), count(IT));
    play + open == 1 && (open == 0 || it > 0) && play + open + it + count(FILLER) == words.len()
}

/// Answers `text`, which [`asked`] which song plays.
pub(super) fn name(text: &str) {
    outdate();
    memory::episode(Role::User, text);
    commands_log::record(text, Tier::Rule, &[]);
    let ticket = with(|s| s.ticket);
    if let Some((title, artist, spotify)) = island::song() {
        return tell(&title, &artist, !spotify);
    }
    if !on() {
        return show(NyxState::Error, OFF, true);
    }
    if WARNED.get() {
        return listen(ticket);
    }
    show(NyxState::Thinking, TOLD, false);
    crate::speech::say(TOLD);
    NOTICE.set(true);
    wait(ticket, crate::speech::line(), 0, None, 0);
}

/// Listens once [`TOLD`] was heard, which would else be recorded with the song, or stood where it
/// can be read for `seen` ticks, long enough. Until then nothing counts as told and nothing leaves
/// the PC.
fn wait(ticket: u64, line: Option<u64>, ticks: u32, mut quiet: Option<u32>, seen: u32) {
    if with(|s| s.ticket) != ticket {
        NOTICE.set(false);
        return;
    }
    let (able, speaking) = (crate::speech::able(), crate::speech::speaking());
    let over = question_over(able, speaking, &mut quiet, ticks);
    let heard = able && !speaking && line.is_some_and(crate::speech::heard);
    let seen = if visible() { seen + 1 } else { 0 };
    match told(over, heard, seen) {
        None => FIRST.with(|t| {
            t.start(TimerMode::SingleShot, SPEECH_TICK, move || {
                wait(ticket, line, ticks + 1, quiet, seen);
            });
        }),
        Some(true) => {
            NOTICE.set(false);
            WARNED.set(true);
            if let Err(e) = island::write(|prefs| prefs.song_told = true) {
                // It is only told once more after the next start.
                noted(format!("Şarkı tanıma notu kaydedilemedi: {e}"));
            }
            listen(ticket);
        }
        Some(false) => {
            NOTICE.set(false);
            show(NyxState::Error, UNTOLD, true);
        }
    }
}

/// Whether [`TOLD`] reached the user by now, `None` while it still may: its voice is `over` and was
/// `heard`, or it can be read since `seen` ticks.
fn told(over: bool, heard: bool, seen: u32) -> Option<bool> {
    match (over, heard, seen) {
        (false, ..) => None,
        (true, true, _) => Some(true),
        (true, false, 0) => Some(false),
        _ => (SPEECH_TICK * seen >= island::reading(TOLD)).then_some(true),
    }
}

/// Whether [`TOLD`] stands where the user can read it.
fn visible() -> bool {
    with(|s| s.pill == TOLD)
        && !approving()
        && !island::covered_now()
        && (island::enabled() || crate::bar::shows())
}

/// Has the sound of the PC recognised on a thread. Nothing is said meanwhile, as she would hear
/// herself.
fn listen(ticket: u64) {
    if with(|s| s.ticket) != ticket {
        return;
    }
    crate::speech::stop();
    show(NyxState::Thinking, LISTENING, false);
    let stop = Arc::new(AtomicBool::new(false));
    STOP.set(Some((ticket, stop.clone())));
    if gate::pass("song").is_err() {
        return;
    }
    let spawned = thread::Builder::new()
        .name("nyx-song-name".into())
        .spawn(move || {
            let result = search(recognize, &stop);
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || done(ticket, result));
        });
    if let Err(e) = spawned {
        done(ticket, Err(Error::System(e.to_string())));
    }
}

/// [`recognize`], once the search the user just cancelled let go of the sound.
fn search(
    engine: impl Fn(&AtomicBool) -> Result<Song, Error>,
    stop: &AtomicBool,
) -> Result<Song, Error> {
    let started = Instant::now();
    loop {
        match engine(stop) {
            Err(Error::Busy) if started.elapsed() < BUSY_WAIT => {
                if stop.load(Ordering::Acquire) {
                    return Err(Error::Cancelled);
                }
                thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// Ends the search under way, or the wait before it, without a word; whether there was one.
pub(super) fn cancel() -> bool {
    FIRST.with(Timer::stop);
    let waits = NOTICE.replace(false);
    let Some((_, stop)) = STOP.take() else {
        return waits;
    };
    stop.store(true, Ordering::Release);
    true
}

/// What came of the search for the sentence of `ticket`; a newer sentence or a cancel has it
/// dropped.
fn done(ticket: u64, result: Result<Song, Error>) {
    // Its own flag goes first, or what waits for the end of the search would wait for ever.
    let own = STOP.with_borrow_mut(|stop| stop.take_if(|(of, _)| *of == ticket));
    if own.is_none() {
        return;
    }
    if with(|s| s.ticket) != ticket {
        if with(|s| s.pill == LISTENING) {
            show(NyxState::Idle, "", false);
        }
        return;
    }
    match result {
        Ok(song) => tell(&song.title, &song.artist, true),
        Err(why) => {
            if let Error::System(detail) = &why {
                noted(format!("Şarkı arama: {detail}"));
            }
            show(NyxState::Error, &reason(&why), true);
        }
    }
}

/// Why there is no name, with what the user can do about it.
fn reason(why: &Error) -> String {
    match why {
        Error::Offline => "Şarkı tanıma servisine ulaşamadım; interneti kontrol et.".to_owned(),
        Error::Changed => "Şarkı tanıma servisi değişmiş; Nyx'in güncellenmesi gerek.".to_owned(),
        why => why.to_string(),
    }
}

/// Tells the song and, unless Spotify `plays` it already, keeps it for [`wanted`].
fn tell(title: &str, artist: &str, keep: bool) {
    let (title, artist) = (one_line(title), one_line(artist));
    if keep {
        FOUND.set(Some((format!("{title} {artist}"), Instant::now())));
    }
    show(NyxState::Happy, &format!("Şarkı: {title}, {artist}."), true);
}

/// `text` as one line of at most [`MAX_NAME`] characters, without what breaks or turns it.
fn one_line(text: &str) -> String {
    let flat = text.replace(routines::breaks, " ");
    let words: Vec<&str> = flat.split_whitespace().collect();
    words.join(" ").chars().take(MAX_NAME).collect()
}

#[cfg(test)]
mod tests {
    use super::{super::tests::shown, *};
    use crate::command::Site;

    fn fresh() {
        with(|s| *s = Speech::default());
        start(true, true);
        cancel();
        FOUND.take();
        commands_log::recorded();
        commands_log::written();
        gate::ran();
        gate::held();
        shown();
    }

    fn song() -> Song {
        Song {
            title: "Skapova".into(),
            artist: "Duman".into(),
            link: None,
        }
    }

    fn ticket() -> u64 {
        with(|s| s.ticket)
    }

    fn last() -> String {
        shown().pop().unwrap_or_default()
    }

    const QUESTIONS: &[&str] = &[
        "bu şarkı ne",
        "Bu şarkı ne?",
        "bu şarkı ne ya",
        "çalan şarkı ne",
        "Şu an çalan şarkı ne?",
        "bu müzik ne",
        "şarkıyı bul",
        "bu şarkıyı bul",
        "Bu şarkıyı bulur musun?",
        "çalan şarkıyı tanı",
        "bu şarkının adı ne",
        "Şarkının adı ne?",
        "şarkının adını söyle",
        "bana bu şarkının ismini söyler misin",
        "bu şarkının adını biliyor musun",
        "kim söylüyor bunu",
        "Bunu kim söylüyor?",
        "bu şarkıyı kim söylüyor",
        "bu kimin şarkısı",
        "bu şarkı kimin",
        "bu şarkı kime ait",
        "bu hangi şarkı",
        "hangi şarkı çalıyor",
        "şu an ne çalıyor",
        "arkada çalan müzik ne",
        "bu çalan ne",
        "bu parça ne",
    ];

    #[test]
    fn a_question_about_the_song_is_told_from_other_talk_of_songs() {
        for text in QUESTIONS {
            assert!(asked(text), "{text}");
            assert!(whole(text), "{text}");
            assert!(!crate::screen::question(text), "{text}");
        }
        for text in [
            "",
            "bu ne",
            "şarkı çal",
            "şarkı söyle",
            "bana bir şarkı söyle",
            "bu şarkıyı söyle",
            "bir şarkı bul",
            "şarkı bul",
            "bana güzel bir şarkı bul",
            "Tarkan'ın şarkısını bul",
            "bu şarkı ne zaman çıktı",
            "bu şarkı ne anlatıyor",
            "bu şarkı ne güzel",
            "bu şarkıyı kapat",
            "bu şarkıyı çal",
            "sonraki şarkı",
            "kim o",
            "kim geldi",
            "bunu kim yaptı",
            "bunun adı ne",
            "bu müziğin sesini kıs",
            "saat kaç",
            "5 dakika sonra bu şarkı ne",
        ] {
            assert!(!asked(text), "{text}");
        }
    }

    #[test]
    fn a_question_listens_in_silence_and_tells_the_song() {
        fresh();
        respond("Bu şarkı ne?", Trigger::Wake);
        assert_eq!(gate::held(), ["song"]);
        assert_eq!(last(), LISTENING);
        assert_eq!(mood(), Some(NyxState::Thinking));
        assert!(busy(), "a timer's result waits, so nothing is said into it");
        assert!(gate::ran().is_empty());
        done(ticket(), Ok(song()));
        assert_eq!(last(), "Şarkı: Skapova, Duman.");
        assert_eq!(
            commands_log::recorded(),
            [("Bu şarkı ne?".to_owned(), Tier::Rule)]
        );
        fresh();
    }

    #[test]
    fn a_song_just_named_is_played_and_only_then() {
        let action = |query: &str| Action::Search(Site::Spotify, query.into());
        for text in [
            "Spotify'da aç",
            "spotify'da çal",
            "aç onu",
            "çal",
            "Onu çalar mısın?",
        ] {
            fresh();
            respond("bu şarkı ne", Trigger::Wake);
            done(ticket(), Ok(song()));
            respond(text, Trigger::Wake);
            assert_eq!(gate::ran(), [action("Skapova Duman")], "{text}");
            respond(text, Trigger::Wake);
            let again = gate::ran();
            assert!(
                !again.contains(&action("Skapova Duman")),
                "{text} {again:?}"
            );
        }
        // The app itself, another song and a sentence in between.
        type Say = fn(&str);
        let others: [(&str, Say); 7] = [
            ("Spotify'ı aç", |t| respond(t, Trigger::Wake)),
            ("Spotify'da Anason çal", |t| respond(t, Trigger::Wake)),
            ("ışıkları aç", |t| respond(t, Trigger::Wake)),
            ("aç", |t| respond(t, Trigger::Wake)),
            ("o aç", |t| respond(t, Trigger::Wake)),
            ("not defterini aç", |t| typed(t, true).unwrap()),
            ("rapor dosyasını sil", |t| {
                with(|s| s.kubra = true);
                heard(0, super::super::tests::said(t));
            }),
        ];
        for (text, say) in others {
            fresh();
            told_now();
            say(text);
            respond("çal", Trigger::Wake);
            assert!(!gate::ran().contains(&action("Skapova Duman")), "{text}");
        }
        fresh();
        FOUND.set(
            Instant::now()
                .checked_sub(FRESH)
                .map(|at| ("Skapova".into(), at)),
        );
        assert_eq!(wanted("çal"), None, "too long ago");
        fresh();
    }

    #[test]
    fn the_command_log_gets_no_title_or_artist() {
        fresh();
        commands_log::teach(&[]);
        told_now();
        respond("onu çal", Trigger::Wake);
        assert_eq!(gate::ran().len(), 1);
        let written = commands_log::written().join("\n");
        assert!(written.contains("onu çal"), "{written}");
        assert!(written.contains(r#""actions":[]"#), "{written}");
        assert!(!written.contains("Skapova") && !written.contains("Duman"));
        commands_log::set_on(false);
        fresh();
    }

    #[test]
    fn what_ends_during_a_search_is_told_after_it() {
        fresh();
        respond("bu şarkı ne", Trigger::Wake);
        shown();
        // As Kübra and a screen task tell their end.
        show(NyxState::Happy, "Kübra bitirdi.", true);
        assert!(telling(), "a screen task holds its end and its lines too");
        timed_result(NyxState::Happy, "Süre doldu.".into());
        assert!(shown().is_empty());
        done(ticket(), Ok(song()));
        assert_eq!(shown(), ["Şarkı: Skapova, Duman."]);
        show(NyxState::Idle, "", false);
        say_held();
        assert_eq!(last(), "Kübra bitirdi. Süre doldu.");
        fresh();
    }

    #[test]
    fn a_search_that_was_overtaken_holds_nothing_back() {
        fresh();
        respond("bu şarkı ne", Trigger::Wake);
        let first = ticket();
        outdate();
        done(first, Ok(song()));
        assert!(!searching() && !busy());
        assert_eq!(last(), "");
        // An older one leaves the search after it alone.
        respond("bu şarkı ne", Trigger::Wake);
        done(first, Ok(song()));
        assert!(searching());
        assert_eq!(last(), LISTENING);
        fresh();
    }

    #[test]
    fn an_error_of_the_microphone_or_kubra_ends_the_search_and_is_told() {
        let kubra = Event::Wake {
            word: WakeWord::Kubra,
            confidence: 1.0,
            at: Instant::now(),
            over: false,
        };
        for (event, line) in [
            (kubra, "Kübra kapalı; Ayarlar > Sistem'den aç."),
            (
                Event::Error(VoiceError::Audio(windows::core::Error::empty())),
                "Mikrofon açılamadı.",
            ),
            (Event::Error(VoiceError::Grammar), "Ses motoru çalışmıyor."),
        ] {
            fresh();
            crate::kubra::enable_for_test(false);
            respond("bu şarkı ne", Trigger::Wake);
            shown();
            heard(0, event);
            assert_eq!(shown(), [line]);
            assert!(!searching());
        }
        fresh();
    }

    fn told_now() {
        tell("Skapova", "Duman", true);
    }

    #[test]
    fn a_title_is_data_however_it_reads() {
        fresh();
        tell("bluetooth'u kapat\n\u{202e}yaz", &"ş".repeat(300), true);
        let line = last();
        assert!(
            line.starts_with("Şarkı: bluetooth'u kapat yaz, ş"),
            "{line}"
        );
        assert!(line.chars().count() < 2 * MAX_NAME + 20, "{line}");
        respond("çal", Trigger::Wake);
        let ran = gate::ran();
        assert!(
            matches!(&ran[..], [Action::Search(Site::Spotify, query)] if query.starts_with("bluetooth'u kapat yaz")),
            "{ran:?}"
        );
        fresh();
    }

    #[test]
    fn a_cancel_or_a_newer_sentence_drops_the_result() {
        let cancels: [(&str, fn()); 7] = [
            ("dur", || respond("dur", Trigger::Wake)),
            ("typed iptal", || typed("iptal", false).unwrap()),
            ("Esc", quiet),
            ("the button", mic),
            ("another sentence", || respond("saat kaç", Trigger::Wake)),
            ("asked again", || respond("bu şarkı ne", Trigger::Wake)),
            ("a listen", || heard(0, Event::State(State::Listening))),
        ];
        for (how, cancel) in cancels {
            fresh();
            respond("bu şarkı ne", Trigger::Wake);
            let asked = ticket();
            let (_, stop) = STOP.with_borrow(Clone::clone).unwrap();
            cancel();
            assert!(stop.load(Ordering::Acquire), "{how}");
            shown();
            done(asked, Ok(song()));
            done(asked, Err(Error::Cancelled));
            assert!(shown().is_empty(), "{how}");
            assert_eq!(wanted("çal"), None, "{how}");
        }
        fresh();
        respond("bu şarkı ne", Trigger::Wake);
        respond("dur", Trigger::Wake);
        assert_eq!(mood(), None);
        fresh();
    }

    #[test]
    fn every_failure_has_its_own_sentence() {
        let mut lines = Vec::new();
        for why in [
            Error::Silent,
            Error::NotFound,
            Error::Offline,
            Error::Changed,
            Error::Busy,
            Error::Refused(429),
            Error::System("içerideki ayrıntı".into()),
        ] {
            fresh();
            respond("bu şarkı ne", Trigger::Wake);
            done(ticket(), Err(why));
            assert_eq!(mood(), Some(NyxState::Error));
            lines.push(last());
        }
        assert!(
            lines
                .iter()
                .all(|l| !l.is_empty() && !l.contains("ayrıntı"))
        );
        assert!(
            with(|s| s.note.contains("ayrıntı")),
            "it is in the settings"
        );
        lines.sort();
        lines.dedup();
        assert_eq!(lines.len(), 7);
        fresh();
    }

    #[test]
    fn what_leaves_the_pc_is_told_once_before_the_first_search() {
        fresh();
        start(true, false);
        // Neither a voice nor a place to read it.
        respond("bu şarkı ne", Trigger::Wake);
        assert_eq!(shown(), [TOLD, UNTOLD]);
        assert!(!searching() && !WARNED.get());
        // Being said, then stopped: it was not told.
        crate::speech::tests::mute(true);
        for _ in 0..2 {
            respond("bu şarkı ne", Trigger::Wake);
            assert_eq!(last(), TOLD);
            assert!(searching());
            assert!(cancel(), "it can be stopped");
            assert!(!WARNED.get());
        }
        assert!(gate::held().is_empty(), "nothing listens yet");
        fresh();
    }

    #[test]
    fn the_notice_counts_only_once_heard_or_long_enough_to_read() {
        let long = (island::reading(TOLD).as_millis() / SPEECH_TICK.as_millis()) as u32 + 1;
        assert_eq!(told(false, true, long), None, "still being said");
        assert_eq!(told(true, true, 0), Some(true));
        assert_eq!(told(true, false, 1), None);
        assert_eq!(told(true, false, long), Some(true));
        assert_eq!(told(true, false, 0), Some(false));
    }

    #[test]
    fn turned_off_it_neither_listens_nor_goes_on() {
        fresh();
        respond("bu şarkı ne", Trigger::Wake);
        let asked = ticket();
        set_on(false);
        assert_eq!(last(), "");
        done(asked, Ok(song()));
        assert!(shown().is_empty());
        gate::held();
        respond("bu şarkı ne", Trigger::Wake);
        assert_eq!(last(), OFF);
        assert!(gate::held().is_empty());
        set_on(true);
        fresh();
    }

    #[test]
    fn only_a_sentence_of_the_user_starts_it() {
        fresh();
        for text in QUESTIONS {
            // Neither the rules, which timers, routines and models go by, nor a routine know it.
            assert!(rules(text).1.is_none(), "{text}");
            assert!(
                routines::add(&mut Vec::new(), "müzik vakti", text).is_err(),
                "{text}"
            );
            assert!(
                routines::add(&mut Vec::new(), text, "ışığı aç").is_err(),
                "{text}"
            );
        }
        run_timed("bu şarkı ne");
        assert!(gate::held().iter().all(|held| held != "song"));
        // A TV may say it while she listens on after an answer.
        with(|s| s.window = Some(true));
        assert!(in_window("bu şarkı ne"));
        assert_eq!(last(), NEEDS_NAME);
        fresh();
    }

    #[test]
    fn a_search_waits_for_the_cancelled_one_before_it() {
        let calls = Cell::new(0);
        let engine = |_: &AtomicBool| {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(Error::Busy)
            } else {
                Ok(song())
            }
        };
        assert_eq!(search(engine, &AtomicBool::new(false)), Ok(song()));
        let busy = |_: &AtomicBool| Err(Error::Busy);
        assert_eq!(search(busy, &AtomicBool::new(true)), Err(Error::Cancelled));
    }
}
