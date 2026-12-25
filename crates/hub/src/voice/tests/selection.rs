//! How a sentence about a selected text goes through [`take`], and which ones do not.

use super::*;
use crate::selected::tests::{board, select};

const LOOKING_AT_IT: &str = "Seçilene bakıyorum…";

/// Sentences that were understood before; each keeps its way.
const OTHERS: &[&str] = &[
    "ışığı kapat",
    "ışığı maviye çevir",
    "sesi yüzde yirmi yap",
    "sesi çevir",
    "müziği durdur",
    "sıradaki şarkıya geç",
    "saat kaç",
    "yarın hava nasıl",
    "100 doları liraya çevir",
    "5 mili kilometreye çevir",
    "sayfayı ingilizceye çevir",
    "yarın gelememi ingilizceye çevir",
    "şunu almancaya çevir: nasılsın",
    "bunu ingilizceye çevir",
    "bunu çevir",
    "bunu özetle",
    "günaydın ingilizce ne demek",
    "serendipity ne demek",
    "notlar dosyasını özetle",
    "notlar dosyasını oku",
    "Notlarımı özetle",
    "listemi oku",
    "bu hatayı açıkla",
    "ekranı oku",
    "ekrandaki yazıyı oku",
    "ekranda ne yazıyor",
    "ekran görüntüsü al",
    "panodaki yazıyı oku",
    "bu resimde ne var",
    "10 dakika sonra ışığı kapat",
    "yarın 10'da toplantıyı hatırlat",
    "listeme süt ekle",
    "kopya dosyaları bul",
    "bana bir fıkra anlat",
    "seçim ne zaman",
    "seçtiğim şarkıyı çal",
    "nasılsın",
];

#[test]
fn other_sentences_keep_their_way() {
    for text in OTHERS {
        talking_with(|_, _| Ok(End::Done));
        assert!(!selected::asked(text), "{text}");
        respond(text, Trigger::Wake);
        let shown = SHOWN.take();
        assert!(!shown.iter().any(|line| line == LOOKING_AT_IT), "{text}");
    }
    gate::held();
    gate::ran();
    reset();
}

#[test]
fn a_selected_text_is_told_on_this_pc_alone() {
    let bodies = std::rc::Rc::new(RefCell::new(Vec::<String>::new()));
    let seen = bodies.clone();
    talking_with(move |body, on_text| {
        seen.borrow_mut().push(body.to_owned());
        on_text("Toplantı yarın.");
        Ok(End::Done)
    });
    with_cloud();
    gate::ran();
    select("The meeting is tomorrow.");
    for by in [Trigger::Wake, Trigger::Hotkey] {
        for (text, line, copy) in [
            ("seçileni çevir", "Toplantı yarın.", false),
            ("Seçili metni bana özetler misin?", "Toplantı yarın.", false),
            ("seçileni oku", "The meeting is tomorrow.", false),
            (
                "seçileni türkçeye çevir ve kopyala",
                "Panoya kopyaladım: Toplantı yarın.",
                true,
            ),
        ] {
            respond(text, by);
            assert_eq!(last_line(), LOOKING_AT_IT, "{text}");
            assert_eq!(talk::tests::run_jobs(), 1, "{text}");
            assert_eq!(last_line(), line, "{text}");
            assert_eq!(mood(), Some(NyxState::Happy), "{text}");
            assert_eq!(board().is_some(), copy, "{text}");
            // Neither kept nor sent, and nothing it says is run or listened to.
            assert!(with(|s| s.dialog.is_none()
                && s.guess.is_none()
                && s.last.is_none()));
            assert_eq!(commands_log::recorded(), [], "{text}");
            assert_eq!(gate::ran(), [], "{text}");
        }
    }
    assert!(cloud::sent().is_empty());
    respond("seçileni rusçaya çevir", Trigger::Wake);
    assert_eq!(last_line(), NO_LANGUAGE);
    assert_eq!(talk::tests::run_jobs(), 0);
    for (on, brain, line) in [
        (false, true, selected::TALK_OFF),
        (true, false, selected::NO_MODEL),
    ] {
        with(|s| (s.talk, s.brain) = (on, brain));
        respond("seçileni özetle", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(last_line(), line);
        // Reading a few words out needs no model.
        respond("seçileni oku", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(last_line(), "The meeting is tomorrow.");
    }
    // Nothing of it goes along with what is said next.
    with(|s| (s.talk, s.brain) = (true, true));
    bodies.borrow_mut().clear();
    respond("Bugün çok yoruldum.", Trigger::Wake);
    talk::tests::run_jobs();
    assert!(!bodies.borrow().is_empty());
    assert!(
        bodies
            .borrow()
            .iter()
            .all(|body| !body.contains("meeting") && !body.contains("seçil"))
    );
    reset();
}

#[test]
fn the_text_in_a_picture_goes_the_same_way() {
    talking_with(|_, on_text| {
        on_text("Toplantı yarın.");
        Ok(End::Done)
    });
    with_cloud();
    select("The meeting is tomorrow.");
    for (text, line) in [
        (
            "son ekran görüntüsündeki yazıyı oku",
            "The meeting is tomorrow.",
        ),
        ("son ekran görüntüsündeki yazıyı çevir", "Toplantı yarın."),
        (
            "panodaki resimdeki yazıyı kopyala",
            "Panoya kopyaladım: The meeting is tomorrow.",
        ),
    ] {
        respond(text, Trigger::Wake);
        assert_eq!(last_line(), "Resme bakıyorum…", "{text}");
        assert_eq!(talk::tests::run_jobs(), 1, "{text}");
        assert_eq!(last_line(), line, "{text}");
        assert_eq!(commands_log::recorded(), [], "{text}");
    }
    assert!(cloud::sent().is_empty());
    reset();
}

#[test]
fn only_the_user_s_own_sentence_begins_it() {
    for text in [
        "seçileni çevir",
        "seçileni ingilizceye çevir",
        "seçileni oku",
        "panodaki resimdeki yazıyı oku",
    ] {
        talking_with(|_, _| Ok(End::Done));
        select("gizli");
        gate::held();
        assert!(!matches!(rules(text).1, Some(Ok(_))), "{text}");
        let add = |phrase, commands| routines::add(&mut Vec::new(), phrase, commands);
        assert!(add("temizlik vakti", text).is_err(), "{text}");
        assert!(add(text, "ışığı aç").is_err(), "{text}");
        run_timed(text);
        // Without her name, as a TV may say it.
        respond("Merhaba!", Trigger::Wake);
        talk::tests::run_jobs();
        if with(|s| s.dialog.is_some()) {
            goes_on(text);
        } else {
            take(text, Trigger::Listen, true);
        }
        assert_eq!(last_line(), NEEDS_NAME, "{text}");
        assert_eq!(talk::tests::run_jobs(), 0, "{text}");
        assert!(gate::held().is_empty(), "{text}");
        // Said to a question of hers it is a sentence of its own.
        listening_dialog(1);
        follow_up(text);
        assert_eq!(mood(), Some(NyxState::Thinking), "{text}");
        assert_eq!(talk::tests::run_jobs(), 1, "{text}");
        assert!(with(|s| s.dialog.is_none()), "{text}");
    }
    reset();
}
