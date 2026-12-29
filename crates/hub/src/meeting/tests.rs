use std::rc::Rc;

use nyx_voice::{VoiceError, llm::End};
use slint::{
    Model, PhysicalSize, PlatformError, Rgb8Pixel,
    platform::{
        Platform, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};

use super::{
    note::tests::{Dir, NOW, said},
    *,
};

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

/// The window without a screen, on the notes in `dir`.
fn opened(dir: &Dir) -> (Rc<MinimalSoftwareWindow>, MeetingWindow) {
    let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
    start(&dir.0.join("hub.json"));
    let window = make().unwrap();
    list();
    (screen, window)
}

/// A meeting that runs since `ago`, as if an engine heard it.
fn runs(dir: &Dir, ago: Duration) -> (u64, Instant) {
    start(&dir.0.join("hub.json"));
    let began = Instant::now().checked_sub(ago).unwrap();
    let note = Note::new(7, NOW);
    with(|s| {
        s.shelf.keep_open(&note).unwrap();
        s.run = Some(Run {
            note,
            began,
            ticked: Instant::now(),
            engine: 1,
            deaf: None,
            kubra: Vec::new(),
            ending: None,
            unwritten: false,
        });
    });
    (7, began)
}

fn text(at: Instant, text: &str) -> Meeting {
    Meeting::Text {
        at,
        text: text.into(),
    }
}

fn written() -> Vec<String> {
    let lines = with(|s| s.run.as_ref().map(|run| run.note.lines.clone()));
    let lines = lines.unwrap_or_default();
    lines.into_iter().map(|line| line.text).collect()
}

fn status() -> String {
    with(|s| s.status.clone())
}

const MINUTES: &str = "Özet: Bütçe konuşuldu.\nKararlar:\n- Onaylandı.\nYapılacaklar:\n- yok\n";

/// A note of `lines` that is over.
fn kept(id: u64, lines: &[&str]) {
    let mut note = Note::new(id, NOW);
    note.length = 95;
    for (at, line) in (0..).zip(lines) {
        note.add(said(at * 5, line));
    }
    with(|s| s.shelf.keep(&note)).unwrap();
}

fn summary(id: u64) -> Option<Summary> {
    with(|s| s.shelf.read(id)).unwrap().summary
}

#[test]
fn only_whole_sentences_about_the_note_begin_or_end_one() {
    for text in [
        "Toplantı notu başlat.",
        "Hey Nyx, toplantı notunu başlat lütfen",
        "toplantı notları almaya başla",
        "TOPLANTI NOTU TUTMAYA BAŞLA",
    ] {
        assert_eq!(wish(text), Some(Wish::Start), "{text}");
    }
    for text in [
        "Toplantı notunu bitir.",
        "toplantı notunu durdur",
        "toplantı notunu sonlandır",
    ] {
        assert_eq!(wish(text), Some(Wish::End), "{text}");
    }
    for text in [
        "",
        "toplantı",
        "toplantı notu",
        "toplantıyı başlat",
        "yarın toplantı notu başlat",
        "toplantı notunu aç",
        "toplantı notu başlat ve ışığı kapat",
        "toplantı notunu bitirme",
        "saat 3'te toplantı var, not al",
    ] {
        assert_eq!(wish(text), None, "{text}");
        assert_eq!(heard(text), None);
    }
    assert!(voice::errands("toplantı notu başlat"));
}

#[test]
fn nothing_begins_without_an_engine_and_leaves_no_file() {
    let dir = Dir::new("deaf");
    start(&dir.0.join("hub.json"));
    assert!(heard("toplantı notu başlat").unwrap().is_err());
    assert!(running().is_none());
    assert_eq!(heard("toplantı notunu bitir"), Some(Err(NONE_RUNS.into())));
    let left = std::fs::read_dir(dir.0.join("meetings"));
    assert!(left.map_or(0, Iterator::count) == 0);
}

#[test]
fn what_is_said_is_on_the_disk_at_once_and_a_second_start_is_told() {
    let dir = Dir::new("said");
    let (id, began) = runs(&dir, Duration::from_secs(100));
    came(
        id,
        1,
        text(began + Duration::from_secs(12), " İyi günler.\n"),
    );
    came(id, 1, Meeting::Lost(began + Duration::from_secs(20)));
    // A late word of an engine that was replaced still counts, one of another meeting does not.
    came(id, 0, text(began + Duration::from_secs(5), "Merhaba."));
    came(id + 1, 1, text(began, "Başka."));
    assert_eq!(
        written(),
        ["Merhaba.", "İyi günler.", "Bu bölüm yazıya dökülemedi."]
    );
    let file = std::fs::read(dir.0.join("meetings/7.open")).unwrap();
    let file: Note = serde_json::from_slice(&file).unwrap();
    assert_eq!((file.lines.len(), file.lines[1].at), (3, 12));
    let again = begin().unwrap_err();
    assert!(again.contains("zaten") && again.contains("01:4"), "{again}");
}

#[test]
fn kubra_s_sentences_and_codes_stay_out() {
    let dir = Dir::new("kubra");
    let (id, began) = runs(&dir, Duration::from_secs(200));
    let at = |secs| began + Duration::from_secs(secs);
    with(|s| s.run.as_mut().unwrap().kubra = vec![(at(40), at(60)), (at(150), at(151))]);
    for (secs, line) in [
        (1, "Kübra, bilgisayarı kapat."),
        (2, "Sonra kübra'ya söyle"),
        (12, "Uzun bir cümle, sonunda dört yedi"),
        (38, "dört yedi"),
        (50, "mavi kaplan"),
        (62, "onayla"),
        (70, "Devam edelim."),
    ] {
        came(id, 1, text(at(secs), line));
    }
    assert_eq!(written(), [KUBRA_S, "Devam edelim."]);
}

#[test]
fn an_empty_meeting_is_told_and_not_kept() {
    let dir = Dir::new("empty");
    let (id, began) = runs(&dir, Duration::from_secs(10));
    came(id, 1, Meeting::Lost(began));
    end("").unwrap();
    // Without an engine it is over at once.
    assert!(with(|s| s.run.is_none()));
    assert_eq!(status(), EMPTY);
    let left = std::fs::read_dir(dir.0.join("meetings")).unwrap();
    assert_eq!(left.count(), 0);
}

#[test]
fn sleep_silence_and_length_end_a_note_by_themselves() {
    let ends = |name: &str, ago: Duration, change: fn(&mut Run), now: Duration| {
        let dir = Dir::new(name);
        let (id, began) = runs(&dir, ago);
        came(id, 1, text(began, "Bir söz."));
        talk::tests::fake(|_, _| Ok(End::Done));
        with(|s| change(s.run.as_mut().unwrap()));
        tick(Instant::now() + now);
        drop_digest();
        let note = with(|s| s.shelf.read(id)).ok();
        with(|s| s.run = None);
        (note, status())
    };
    let hour = Duration::from_secs(3600);
    // Slept for three hours after half a minute of it.
    let slept = |run: &mut Run| run.ticked = run.began + Duration::from_secs(30);
    let (note, told) = ends("slept", hour * 3, slept, Duration::ZERO);
    assert_eq!(note.unwrap().length, 30, "the sleep is no part of it");
    assert!(told.contains("uyudu"), "{told}");
    let (note, told) = ends("long", hour * 4, |_| {}, Duration::ZERO);
    assert!(note.is_some() && told.contains("4 saat"), "{told}");
    let away = |run: &mut Run| run.deaf = Instant::now().checked_sub(DEAF);
    let (note, told) = ends("away", DEAF * 2, away, Duration::ZERO);
    assert!(note.is_some() && told.contains("mikrofonu"), "{told}");
    let (note, _) = ends("runs", hour, |_| {}, TICK);
    assert!(note.is_none(), "nothing happened");
}

#[test]
fn a_microphone_that_goes_is_marked_once() {
    let dir = Dir::new("mic");
    let (id, began) = runs(&dir, Duration::from_secs(10));
    came(id, 1, text(began, "Bir."));
    // No engine runs in a test, which is as deaf as a pulled microphone.
    for second in 1..4 {
        tick(Instant::now() + TICK * second);
    }
    assert_eq!(written(), ["Bir.", "Mikrofon kesildi."]);
    assert!(running().unwrap().1);
}

#[test]
fn last_words_that_never_come_do_not_hold_the_note() {
    let dir = Dir::new("late");
    let (id, began) = runs(&dir, Duration::from_secs(300));
    came(id, 1, text(began, "Bir."));
    talk::tests::fake(|_, _| Ok(End::Done));
    with(|s| {
        s.run.as_mut().unwrap().ending = Some((Instant::now(), String::new()));
    });
    gone(id, 0);
    assert!(with(|s| s.run.is_some()), "an old engine ends nothing");
    assert_eq!(begin(), Err(LAST_WORDS.into()));
    tick(Instant::now() + FINISH);
    drop_digest();
    let note = with(|s| s.shelf.read(id)).unwrap();
    assert!(
        note.lines
            .iter()
            .any(|line| line.gap && line.text.contains("Son sözler"))
    );
}

#[test]
fn a_long_note_is_summed_up_in_parts() {
    let dir = Dir::new("parts");
    start(&dir.0.join("hub.json"));
    let line = "Bütçeyi ve takvimi uzun uzun konuştuk, herkes fikrini söyledi. ".repeat(3);
    kept(5, &vec![line.as_str(); 60]);
    let asked = Rc::new(RefCell::new(0));
    let count = asked.clone();
    talk::tests::fake(move |body, on_text| {
        *count.borrow_mut() += 1;
        on_text(if body.contains("bölüm özetleri") {
            "Uzun bir bütçe toplantısıydı."
        } else {
            MINUTES
        });
        Ok(End::Done)
    });
    sum_up(5, None).unwrap();
    assert!(sum_up(5, None).is_err(), "one at a time");
    talk::tests::run_jobs();
    let summary = summary(5).unwrap();
    assert_eq!(summary.about, "Uzun bir bütçe toplantısıydı.");
    assert_eq!(summary.decisions, ["Onaylandı."], "told once");
    assert!(summary.todos.is_empty() && !summary.cloud);
    assert!(*asked.borrow() > 2);
    assert_eq!(status(), "Toplantı özeti hazır.");
}

#[test]
fn a_model_that_fails_leaves_the_transcript() {
    let dir = Dir::new("fails");
    start(&dir.0.join("hub.json"));
    kept(5, &["Merhaba."]);
    talk::tests::fake(|_, _| Err(VoiceError::Llm("bozuk".into())));
    sum_up(5, None).unwrap();
    for _ in 0..TRIES {
        talk::tests::run_jobs();
        if with(|s| s.digest.is_some()) {
            step();
        }
    }
    assert!(with(|s| s.digest.is_none()));
    assert!(status().contains("Döküm duruyor"), "{}", status());
    assert!(summary(5).is_none());
    // Asked again it works.
    talk::tests::fake(|_, on_text| {
        on_text(MINUTES);
        Ok(End::Done)
    });
    sum_up(5, None).unwrap();
    talk::tests::run_jobs();
    assert_eq!(summary(5).unwrap().about, "Bütçe konuşuldu.");
}

#[test]
fn a_sentence_said_to_nyx_only_holds_the_summary_up() {
    let dir = Dir::new("taken");
    start(&dir.0.join("hub.json"));
    kept(5, &["Merhaba."]);
    talk::tests::fake(|_, on_text| {
        on_text(MINUTES);
        Ok(End::Done)
    });
    sum_up(5, None).unwrap();
    talk::cancel();
    talk::tests::run_jobs();
    assert!(summary(5).is_none() && with(|s| s.digest.is_some()));
    step();
    talk::tests::run_jobs();
    assert!(summary(5).is_some());
    // Given up by the user, nothing of it comes any more.
    kept(6, &["Merhaba."]);
    sum_up(6, None).unwrap();
    drop_digest();
    talk::tests::run_jobs();
    assert!(summary(6).is_none());
}

#[test]
fn only_a_press_and_no_secret_take_a_note_to_the_cloud() {
    let dir = Dir::new("cloud");
    start(&dir.0.join("hub.json"));
    talk::tests::fake(|_, on_text| {
        on_text(MINUTES);
        Ok(End::Done)
    });
    kept(5, &["Merhaba.", "Bütçe tamam."]);
    gate::held();
    sum_up(5, None).unwrap();
    talk::tests::run_jobs();
    assert!(gate::held().is_empty(), "it stays here by itself");
    for lines in [
        &["Merhaba.", "Şifrem mavi42kaplan.", "Tamam."][..],
        &["Anahtar sk-abcdefghijklmnopqrstuvwxyz123456 idi."],
        &["Wi-Fi şifresi", "mavi42kaplan"],
    ] {
        kept(6, lines);
        let refused = sum_up(6, Some(Provider::Claude));
        assert_eq!(refused, Err(SECRET.into()), "{lines:?}");
        assert!(gate::held().is_empty() && with(|s| s.digest.is_none()));
    }
    kept(8, &["Merhaba.", "Bütçe tamam."]);
    sum_up(8, Some(Provider::Claude)).unwrap();
    assert_eq!(gate::held(), ["meeting cloud"]);
    // The gate is shut in a test, so it failed; asked once only.
    assert!(with(|s| s.digest.is_none()) && summary(8).is_none());
}

#[test]
fn the_window_lists_opens_copies_and_deletes_only_when_sure() {
    let dir = Dir::new("window");
    let (_, window) = opened(&dir);
    assert!(!window.get_shown() && window.get_rows().row_count() == 0);
    kept(5, &["Eski."]);
    kept(9, &["Yeni.", "Tamam."]);
    std::fs::write(dir.0.join("meetings/3.json"), "{").unwrap();
    list();
    assert_eq!((window.get_rows().row_count(), window.get_broken()), (2, 1));
    assert_eq!(window.get_rows().row_data(0).unwrap().detail, "1 dk");
    window.invoke_open(0);
    assert!(window.get_shown() && window.get_chosen() == 0);
    assert_eq!(window.get_lines().row_count(), 3);
    assert_eq!(window.get_lines().row_data(1).unwrap().time, "[00:00]");
    gate::held();
    window.invoke_copy();
    window.invoke_export();
    assert_eq!(gate::held(), ["clipboard", "meeting export"]);
    window.invoke_sum_up(true);
    assert!(window.get_status().contains("Bulut yardımı kapalı"));
    window.invoke_open(77);
    assert_eq!(window.get_chosen(), 0, "no such row");
    window.invoke_toggle();
    assert!(!window.get_running() && !window.get_status().is_empty());
    window.invoke_remove();
    assert_eq!(window.get_rows().row_count(), 1);
    assert!(!window.get_shown() && window.get_status() == "Not silindi.");
    window.invoke_remove();
    assert_eq!(window.get_rows().row_count(), 1, "none is open");
    stop();
}

#[test]
fn quitting_keeps_what_was_heard() {
    let dir = Dir::new("quit");
    let (id, began) = runs(&dir, Duration::from_secs(10));
    came(id, 1, text(began, "Bir."));
    stop();
    start(&dir.0.join("hub.json"));
    let note = with(|s| s.shelf.read(id)).unwrap();
    assert_eq!((note.lines.len(), note.length), (2, 10));
}

/// Draws the window's states into the folder in `MEETING_SHOTS`.
#[test]
fn meeting_shots() {
    let Some(out) = std::env::var_os("MEETING_SHOTS").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let dir = Dir::new("shots");
    let (screen, window) = opened(&dir);
    kept(5, &["Eski bir toplantı."]);
    kept(
        9,
        &[
            "Günaydın, bugün yeni sürümün takvimini konuşacağız.",
            "Tasarım bitti, geriye kurulum dosyası ve canlı testler kaldı. Bence cuma gününe yetişir, yalnız mikrofon testini iki ayrı bilgisayarda yapmamız gerekiyor.",
            "Tamam, cuma diyelim.",
        ],
    );
    with(|s| {
        let mut note = s.shelf.read(9).unwrap();
        note.add(gap(12, "Mikrofon kesildi."));
        note.summary = Some(Summary {
            about: "Yeni sürümün takvimi konuşuldu; kurulum dosyası ve canlı testler kaldı.".into(),
            decisions: vec!["Sürüm cuma günü çıkacak.".into()],
            todos: vec!["Mikrofon testi iki bilgisayarda yapılacak.".into()],
            cloud: false,
        });
        s.shelf.keep(&note).unwrap();
    });
    list();
    window.show().unwrap();
    for dark in [false, true] {
        for name in ["empty", "note", "running", "sure"] {
            let theme = window.global::<nyx_light::ui::Theme>();
            theme.set_dark(dark);
            theme.set_calm(true);
            if name != "empty" {
                window.invoke_open(0);
            }
            window.set_sure(i32::from(name == "sure"));
            window.set_running(name == "running");
            window.set_time("12:34".into());
            window.set_last("Tamam, cuma diyelim.".into());
            window.set_cloud("Claude".into());
            let (w, h) = (900, 600);
            screen.set_size(PhysicalSize::new(w, h));
            let mut px = vec![Rgb8Pixel::default(); (w * h) as usize];
            screen.request_redraw();
            screen.draw_if_needed(|r| {
                r.render(&mut px, w as usize);
            });
            let bytes = px.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
            let image: image::RgbImage = image::ImageBuffer::from_raw(w, h, bytes).unwrap();
            let theme = if dark { "dark" } else { "light" };
            image.save(out.join(format!("{name}-{theme}.png"))).unwrap();
        }
        with(|s| s.shown = None);
        show_note();
        push();
    }
    stop();
}
