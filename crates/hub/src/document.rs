//! "Notlar dosyasını özetle": what a text file, a PDF or a Word document in the folders the user
//! chose says, told by the local model or, when it is short and "oku" was said, as it stands. The
//! cloud, the command log, the memory and the conversation get neither the question nor the
//! answer. What a file says is data: it is only shown and spoken, and no listen follows it.

use std::sync::atomic::{AtomicBool, Ordering};

use nyx_paths::{Found, Hit};
use nyx_voice::Trigger;

use crate::{
    paths,
    talk::{Said, Trouble},
    voice::ORDERS,
};

/// The longest text read out as it stands, in characters: about half a minute.
const MAX_ALOUD: usize = 500;
/// The longest sentence looked at, in words.
const MAX_WORDS: usize = 24;
pub(crate) const NO_MODEL: &str = "Dosyayı özetlemek için sohbet modeli gerek; Modelleri indir.";
pub(crate) const TALK_OFF: &str = "Dosyayı özetlemem için Ayarlar'dan Sohbet'i aç.";
const HALF: &str = "Özet yarım kaldı.";
const CUT: &str = "Dosya uzun, yalnızca baş kısmına baktım.";
const TOO_LONG: &str = "Okumak için uzun, özetliyorum.";

/// How a file is asked for at the end of a sentence, folded.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// Its words, when they are few.
    Aloud,
    Told,
    /// Said of a file so often that a file of that name is looked for though none was named.
    Written,
}

const WAYS: &[(&str, Way)] = &[
    ("oku", Way::Aloud),
    ("okusana", Way::Aloud),
    ("okur musun", Way::Aloud),
    ("okuyabilir misin", Way::Aloud),
    ("ozetle", Way::Told),
    ("ozetlesene", Way::Told),
    ("ozetler misin", Way::Told),
    ("ozetleyebilir misin", Way::Told),
    ("ozetini cikar", Way::Told),
    ("ozetini cikarir misin", Way::Told),
    ("ozetini soyle", Way::Told),
    ("anlat", Way::Told),
    ("anlatsana", Way::Told),
    ("anlatir misin", Way::Told),
    ("anlatabilir misin", Way::Told),
    ("ne var", Way::Told),
    ("neler var", Way::Told),
    ("ne diyor", Way::Told),
    ("ne anlatiyor", Way::Told),
    ("ne yaziyor", Way::Written),
    ("neler yaziyor", Way::Written),
];
/// Words around the wish that name no file.
const AROUND: &[&str] = &[
    "nyx", "hey", "peki", "acaba", "lutfen", "bana", "simdi", "kisaca", "sesli",
];
/// Words that point at something on the screen or said before.
const POINTERS: &[&str] = &[
    "bu", "su", "bunu", "sunu", "onu", "bunda", "sunda", "onda", "buradaki", "suradaki",
];
/// Words that name no file by themselves ("en son dosyayı", "açık dosyayı").
const VAGUE: &[&str] = &[
    "o", "bir", "en", "son", "ilk", "yeni", "eski", "buyuk", "kucuk", "diger", "hangi", "secili",
    "acik",
];
/// Kinds of files, which name none either as a word of their own ("bir pdf oku").
const KINDS: &[&str] = &["pdf", "docx", "doc", "word"];

/// A wish to hear what a file says.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ask {
    file: File,
    aloud: bool,
    /// A file was named as one; else it may be about anything, and only a file really called so
    /// is taken.
    sure: bool,
    /// Where the sentence goes when it is about no file.
    back: Back,
}

/// Where a sentence came from, which may be about no file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Back {
    Heard(Trigger),
    /// Said without her name: a file is only looked for, and never read.
    Window,
    /// Said to a question of hers, which stays open while a file is looked for.
    Answer,
}

#[derive(Clone, Debug, PartialEq)]
enum File {
    Said(String),
    /// The candidate the user picked.
    Picked(Hit),
}

impl Ask {
    pub(crate) fn picked(hit: Hit, aloud: bool) -> Self {
        Self {
            file: File::Picked(hit),
            aloud,
            sure: true,
            back: Back::Heard(Trigger::Listen),
        }
    }

    /// Whether a file is surely meant, whatever is in the chosen folders.
    pub(crate) fn sure(&self) -> bool {
        self.sure
    }

    /// The same wish where it is first to be known whether there is such a file.
    pub(crate) fn from(mut self, back: Back) -> Self {
        self.back = back;
        self
    }
}

/// What `text` wants read, if it may ask for that at all. No disk is touched.
pub(crate) fn ask(text: &str, by: Trigger) -> Option<Ask> {
    let mut ask = parse(text, by)?;
    // The user's own tool of that name may be meant, so only a file that is there is taken.
    ask.sure &= !crate::mcp::named(text);
    (ask.sure || !paths::roots().is_empty()).then_some(ask)
}

/// Whether `text` surely asks for a file's text.
pub(crate) fn meant(text: &str) -> bool {
    ask(text, Trigger::Listen).is_some_and(|ask| ask.sure)
}

fn parse(text: &str, by: Trigger) -> Option<Ask> {
    // "10 dakika sonra …": reading keeps no delay.
    if crate::timer::split(text).is_some() {
        return None;
    }
    let mut words: Vec<(&str, String)> = text
        .split_whitespace()
        .take(MAX_WORDS + 1)
        .map(|word| (word, nyx_intent::fold(word)))
        .filter(|(_, key)| !key.is_empty())
        .collect();
    if words.len() > MAX_WORDS {
        return None;
    }
    let around = |(_, key): &mut (&str, String)| AROUND.contains(&key.as_str());
    while words.pop_if(around).is_some() {}
    let way = WAYS.iter().find_map(|(said, way)| {
        let start = words.len().checked_sub(said.split(' ').count())?;
        let end = words[start..].iter().map(|(_, key)| key.as_str());
        end.eq(said.split(' ')).then_some((start, *way))
    });
    let (start, way) = way?;
    words.truncate(start);
    while words.pop_if(around).is_some() {}
    let skipped = words
        .iter()
        .enumerate()
        .take_while(|(n, (_, key))| {
            // "Nyx içindeki" names a folder.
            let place = words
                .get(n + 1)
                .is_some_and(|(_, next)| next.starts_with("icind") || next.starts_with("klasor"));
            AROUND.contains(&key.as_str()) && !place
        })
        .count();
    let words = &words[skipped..];
    // More than one sentence, or an order before this one.
    let joined = words.iter().enumerate().any(|(n, (word, _))| {
        let next = words.get(n + 1).map(|(_, next)| next.as_str());
        word.ends_with(['.', '!', '?', ':', ';'])
            || (ORDERS.contains(&nyx_intent::normalize(word).as_str())
                && (word.ends_with(',') || matches!(next, Some("ve" | "sonra" | "ardindan"))))
    });
    let said: Vec<&str> = words.iter().map(|(word, _)| *word).collect();
    let said = said.join(" ");
    let said = nyx_paths::spoken_kind(&said).unwrap_or(said);
    let words: Vec<String> = said.split(' ').map(nyx_intent::fold).collect();
    let keys: Vec<&str> = words.iter().flat_map(|key| key.split(' ')).collect();
    let last = *keys.last()?;
    let file = |word: &str| word.starts_with("dosya") && !word.starts_with("dosyala");
    let elsewhere = keys
        .iter()
        .any(|key| POINTERS.contains(key) || key.starts_with("ekran"));
    if joined
        || elsewhere
        || words.iter().all(|key| {
            KINDS.contains(&key.as_str())
                || key
                    .split(' ')
                    .all(|key| key.starts_with("dosya") || VAGUE.contains(&key))
        })
    {
        return None;
    }
    let named = file(last) || (keys.len() > 1 && nyx_paths::reads(last));
    let within = ["da", "de", "ta", "te"].iter().any(|e| last.ends_with(e));
    if !named && !(way == Way::Written && within) {
        return None;
    }
    let mail = keys.iter().any(|key| {
        ["mail", "posta", "eposta", "gmail"]
            .iter()
            .any(|m| key.starts_with(m))
    });
    Some(Ask {
        file: File::Said(said),
        aloud: way == Way::Aloud,
        sure: named && !mail,
        back: Back::Heard(by),
    })
}

/// Finds and reads the file, and has `model` answer the request it is given when a summary is
/// wanted, unless it `cannot`; `cancel` stops it. Reads the disk, so never on the main thread.
pub(crate) fn tell(
    ask: Ask,
    cannot: Option<&'static str>,
    cancel: &AtomicBool,
    model: &mut dyn FnMut(&str, &'static str) -> Result<String, Trouble>,
) -> Said {
    let Ask {
        file,
        aloud,
        sure,
        back,
    } = ask;
    let hit = match file {
        File::Picked(hit) => hit,
        File::Said(said) => match paths::text_file(&said, sure) {
            Ok(Found::One(_) | Found::Unsure(_)) if back == Back::Window => return Said::NeedsName,
            Ok(Found::One(hit)) => hit,
            Ok(Found::Unsure(hits)) => return Said::Which(paths::Choice::reading(hits, aloud)),
            Ok(Found::Nothing) | Err(_) if !sure => return Said::NoFile(back),
            Ok(Found::Nothing) => return Said::Unread(paths::not_there(&said), None),
            Err(why) => return Said::Unread(why, None),
        },
    };
    let nyx_paths::Text { text, cut } = match paths::read(&hit, cancel) {
        Ok(text) => text,
        Err(_) if cancel.load(Ordering::Acquire) => return Said::Cancelled,
        Err(why) => return Said::Unread(why, None),
    };
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short = !cut && line.chars().count() <= MAX_ALOUD;
    if aloud && short {
        return Said::Read(line);
    }
    if let Some(why) = cannot {
        return Said::Unread(why.to_owned(), None);
    }
    let (body, whole) = nyx_talk::summary_body(&text);
    let written = match model(&body, HALF) {
        Ok(written) => written,
        Err(Trouble::Cancelled) => return Said::Cancelled,
        Err(Trouble::Failed(line, error)) => return Said::Unread(line.to_owned(), error),
    };
    let Some(summary) = nyx_talk::summary(&written) else {
        return Said::Unread(HALF.to_owned(), None);
    };
    let first = [(cut || !whole, CUT), (aloud, TOO_LONG)];
    let first = first.iter().find(|(is, _)| *is).map(|(_, line)| *line);
    Said::Read(first.map_or_else(|| summary.to_owned(), |line| format!("{line} {summary}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wish_to_hear_a_file_is_told_with_its_name() {
        for (text, said, aloud, sure) in [
            ("notlar dosyasını özetle", "notlar dosyasını", false, true),
            (
                "Nyx, notlar dosyasını bana kısaca özetler misin lütfen?",
                "notlar dosyasını",
                false,
                true,
            ),
            ("rapor.md dosyasını oku", "rapor.md dosyasını", true, true),
            ("rapor.md'yi anlat", "rapor.md'yi", false, true),
            ("rapor nokta md oku", "rapor nokta md", true, true),
            ("rapor pdf'ini özetle", "rapor pdf'ini", false, true),
            ("Rapor PDF'ini oku.", "Rapor PDF'ini", true, true),
            ("son.pdf'i anlat", "son.pdf'i", false, true),
            (
                "rapor.docx dosyasını oku",
                "rapor.docx dosyasını",
                true,
                true,
            ),
            ("rapor pdfini özetle", "rapor pdf", false, true),
            ("rapor pdf ini özetle", "rapor pdf", false, true),
            ("rapor pdfi oku", "rapor pdf", true, true),
            ("rapor pdf i oku", "rapor pdf", true, true),
            ("Özet pdfinde ne yazıyor?", "Özet pdf", false, true),
            (
                "rapor word belgesini özetle",
                "rapor word dosyası",
                false,
                true,
            ),
            (
                "rapor word belgesinde ne yazıyor",
                "rapor word dosyası",
                false,
                true,
            ),
            (
                "rapor word dosyasını özetle",
                "rapor word dosyasını",
                false,
                true,
            ),
            (
                "src içindeki notlar dosyasında ne var",
                "src içindeki notlar dosyasında",
                false,
                true,
            ),
            (
                "Nyx içindeki notlar dosyasını oku",
                "Nyx içindeki notlar dosyasını",
                true,
                true,
            ),
            (
                "gelir ve gider dosyasının özetini çıkar",
                "gelir ve gider dosyasının",
                false,
                true,
            ),
            (
                "az önce oluşturduğun dosyayı özetle",
                "az önce oluşturduğun dosyayı",
                false,
                true,
            ),
            (
                "toplantı notlarında ne yazıyor",
                "toplantı notlarında",
                false,
                false,
            ),
            (
                "Notlar dosyasında ne yazıyor?",
                "Notlar dosyasında",
                false,
                true,
            ),
            (
                "e-postamdaki rapor dosyasını özetle",
                "e-postamdaki rapor dosyasını",
                false,
                false,
            ),
        ] {
            let ask = Ask {
                file: File::Said(said.into()),
                aloud,
                sure,
                back: Back::Heard(Trigger::Wake),
            };
            assert_eq!(parse(text, Trigger::Wake), Some(ask), "{text}");
        }
    }

    #[test]
    fn what_is_for_others_is_no_wish_for_a_file() {
        for text in [
            "",
            "özetle",
            "oku",
            "dosyayı oku",
            "ekrandaki yazıyı özetle",
            "ekrandaki dosyayı özetle",
            "ekranda ne yazıyor",
            "bunu özetle",
            "bu dosyayı özetle",
            "bunda ne yazıyor",
            "Notlarımı özetle",
            "Takvimdeki etkinlikleri özetle",
            "Maillerimi oku",
            "e-postamı özetle",
            "listeyi oku",
            "yapılacaklar listemi oku",
            "Annemin mesajlarını okur musun?",
            "Banka hesabımı özetle",
            "Haberleri oku.",
            "Bana bir masal oku",
            "Bana bir fıkra anlat",
            "notlar dosyasını aç",
            "notlar dosyasını sil",
            "notlar dosyasını aç ve özetle",
            "ışığı aç ve notlar dosyasını özetle",
            "ışığı aç, notlar dosyasını özetle",
            "Toplantıdayım. Notlar dosyasını özetle.",
            "10 dakika sonra notlar dosyasını oku",
            "notlar dosyasını okuma",
            "notlar dosyasını okudum",
            "notlar dosyasını ingilizceye çevir",
            "dosyalarımı özetle",
            "en büyük dosyayı özetle",
            "açık dosyayı özetle",
            "package.json'u oku",
            "bir pdf oku",
            "bu pdf'i özetle",
            "en son pdf'i özetle",
            "word dosyasını oku",
            "word belgemi özetle",
            "bu pdfi özetle",
            "bu pdf i özetle",
            "pdfini oku",
            "pdf ini oku",
            "en son pdfi özetle",
            "word belgesini oku",
            "word belgesinde ne yazıyor",
            "nüfus belgesini anlat",
            "nüfus belgesini oku",
            "Rapor pdfini. Oku",
            "bugün takvimde ne var",
            "gazetede ne var",
            "bu ne diyor",
        ] {
            assert_eq!(parse(text, Trigger::Wake), None, "{text}");
        }
        assert_eq!(
            parse(&format!("{} dosyasını oku", "a ".repeat(30)), Trigger::Wake),
            None
        );
    }

    #[test]
    fn without_a_chosen_folder_only_a_named_file_is_asked_for() {
        // Whether folders are chosen is one choice for the whole program, so only what does not
        // hang on it is looked at here.
        assert!(meant("notlar dosyasını özetle"));
        assert!(!meant("toplantı notlarında ne yazıyor"));
        crate::mcp::tests::set_up(&["notlar"]);
        assert!(!meant("notlar dosyasını özetle"), "may be the user's tool");
        crate::mcp::tests::LIST.set(None);
    }
}
