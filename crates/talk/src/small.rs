//! What needs no model: greetings and thanks, the end of a conversation and the short word after a
//! finished command. The lines avoid "sen" and "siz", so they fit however the user is addressed.

use std::collections::HashMap;

use nyx_intent::fold;

/// A longer sentence is never small talk alone.
const MAX_TEXT: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Hello,
    Morning,
    Night,
    HowAreYou,
    Name,
    Who,
    Thanks,
    Bye,
}

/// Phrases as [`fold`] writes them.
const PHRASES: &[(Kind, &[&str])] = &[
    (
        Kind::Hello,
        &[
            "merhaba",
            "merhabalar",
            "selam",
            "selamlar",
            "hey",
            "iyi gunler",
            "iyi aksamlar",
        ],
    ),
    (Kind::Morning, &["gunaydin"]),
    (Kind::Night, &["iyi geceler", "iyi uykular"]),
    (
        Kind::HowAreYou,
        &[
            "nasilsin",
            "nasilsiniz",
            "naber",
            "ne haber",
            "nasil gidiyor",
            "ne var ne yok",
            "keyfin nasil",
            "keyifler nasil",
            "iyi misin",
        ],
    ),
    (
        Kind::Name,
        &["adin ne", "adin nedir", "ismin ne", "ismin nedir"],
    ),
    (
        Kind::Who,
        &[
            "kimsin",
            "nesin",
            "kendini tanit",
            "kendini tanitsana",
            "insan misin",
            "robot musun",
            "yapay zeka misin",
        ],
    ),
    (
        Kind::Thanks,
        &[
            "tesekkurler",
            "tesekkur ederim",
            "sag ol",
            "sagol",
            "sag olun",
            "eyvallah",
            "eline saglik",
        ],
    ),
    (
        Kind::Bye,
        &[
            "gorusuruz",
            "gorusmek uzere",
            "hosca kal",
            "hoscakal",
            "kendine iyi bak",
            "bay bay",
            "gule gule",
        ],
    ),
];
/// Words that change nothing around such a phrase.
const FILLERS: &[&str] = &[
    "nyx", "sen", "senin", "peki", "ya", "ee", "canim", "tamam", "cok", "bugun", "iyiyim", "yarin",
    "sonra", "o", "zaman", "hadi",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Morning,
    Day,
    Evening,
    Night,
}

/// None of them may state anything about the PC: nobody measured it.
fn lines(kind: Kind, part: Part) -> &'static [&'static str] {
    use Part::{Day, Evening, Morning, Night};
    match (kind, part) {
        (Kind::Hello, Morning) => &[
            "Merhaba, erken başlamışız.",
            "Selam! Sabah sabah iyi enerji.",
            "Merhaba. Kahve hazırsa ben de hazırım.",
        ],
        (Kind::Hello, Day) => &[
            "Merhaba! Buradayım.",
            "Selam, dinliyorum.",
            "Merhaba. Tam zamanında, ben de sıkılmaya başlamıştım.",
        ],
        (Kind::Hello, Evening) => &[
            "İyi akşamlar! Gün nasıl geçti?",
            "Selam, akşam mesaisine hazırım.",
            "Merhaba, buradayım.",
        ],
        (Kind::Hello, Night) => &[
            "Selam. Bu saatte uyanık olan bir ben sanıyordum.",
            "Merhaba, gece vardiyası burada.",
            "Selam, sessizce dinliyorum.",
        ],
        (Kind::Morning, Morning) => &[
            "Günaydın! Kahve hazırsa başlayalım.",
            "Günaydın. Ben hazırım, sıra insanlarda.",
            "Günaydın, güzel bir gün olsun.",
        ],
        (Kind::Morning, _) => &[
            "Günaydın! Saat pek öyle demiyor ama olsun.",
            "Günaydın. Bugün sabah biraz geç gelmiş.",
        ],
        (Kind::Night, Morning | Day) => &[
            "İyi geceler. Güneş aksini söylüyor ama karışmam.",
            "İyi uykular, perdeyi çekmek iyi fikir.",
        ],
        (Kind::Night, _) => &[
            "İyi geceler, tatlı rüyalar.",
            "İyi geceler. Nöbet bende.",
            "İyi uykular, sabaha görüşürüz.",
        ],
        (Kind::HowAreYou, Night) => &[
            "İyiyim, gece sessizliği bana yarıyor. Orada durumlar nasıl?",
            "Fena değil, gece vardiyasını severim.",
            "İyiyim. Bu saatte asıl soru, uyku ne durumda?",
        ],
        (Kind::HowAreYou, _) => &[
            "İyiyim, keyfim yerinde. Orada durumlar nasıl?",
            "Gayet iyi, şikâyetim yok.",
            "İyiyim, teşekkürler. Gün nasıl gidiyor?",
            "Keyfim yerinde, dinliyorum.",
        ],
        (Kind::Name, _) => &[
            "Nyx.",
            "Adım Nyx. Kısa, seslenmesi kolay.",
            "Nyx, gece tanrıçasından geliyor.",
        ],
        (Kind::Who, _) => &[
            "Ben Nyx, bu bilgisayarda yaşayan bir yapay zekâyım.",
            "Nyx. İnsan değilim, yapay zekâyım; yarı kâhya, yarı mühendis sayılırım.",
            "Adım Nyx. Bir yapay zekâyım, kahve içemem ama eşlik ederim.",
        ],
        (Kind::Thanks, _) => &[
            "Rica ederim.",
            "Ne demek, her zaman.",
            "Lafı bile olmaz.",
            "Rica ederim, buradayım.",
        ],
        (Kind::Bye, Night) => &["Görüşürüz, iyi geceler.", "Hoşça kal, nöbet bende."],
        (Kind::Bye, _) => &[
            "Görüşürüz.",
            "Hoşça kal, buralardayım.",
            "Görüşürüz, kolay gelsin.",
        ],
    }
}

/// The phrases `words` is made of, or `None` when any word is neither a phrase nor a filler.
fn only<T: Copy>(words: &[&str], phrases: &[(T, &[&str])], fillers: &[&str]) -> Option<Vec<T>> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let rest = &words[at..];
        let phrase = phrases
            .iter()
            .flat_map(|(kind, texts)| texts.iter().map(move |text| (*kind, text)))
            .map(|(kind, text)| (kind, text.split(' ').count(), text))
            .filter(|(_, count, text)| {
                rest.len() >= *count && text.split(' ').eq(rest[..*count].iter().copied())
            })
            .max_by_key(|(_, count, _)| *count);
        at += match phrase {
            Some((kind, count, _)) => {
                found.push(kind);
                count
            }
            None if fillers.contains(&rest[0]) => 1,
            None => return None,
        };
    }
    (!found.is_empty()).then_some(found)
}

fn short(text: &str) -> Option<String> {
    (text.chars().count() <= MAX_TEXT).then(|| fold(text))
}

/// Answers small talk at once, never with the same line twice in a row.
pub struct Reactions {
    last: HashMap<Kind, &'static str>,
    seed: u64,
}

impl Reactions {
    /// `seed` is anything that differs from start to start, such as the time.
    pub fn new(seed: u64) -> Self {
        Self {
            last: HashMap::new(),
            // Zero would stay zero for ever.
            seed: seed | 1,
        }
    }

    /// The reply to a sentence that is small talk and nothing else at `hour` (0 to 23); `None` for
    /// any other, such as "günaydın, ışıkları aç". A `title` such as "efendim" is woven in; "sen"
    /// and "siz" are none.
    pub fn react(&mut self, text: &str, hour: u8, title: &str) -> Option<String> {
        let folded = short(text)?;
        let words: Vec<&str> = folded.split_whitespace().collect();
        // "Merhaba, nasılsın" wants the answer to its last part.
        let kind = *only(&words, PHRASES, FILLERS)?.last()?;
        let part = match hour {
            5..=11 => Part::Morning,
            12..=17 => Part::Day,
            18..=22 => Part::Evening,
            _ => Part::Night,
        };
        let last = self.last.get(&kind).copied();
        let lines: Vec<_> = lines(kind, part)
            .iter()
            .copied()
            .filter(|line| Some(*line) != last)
            .collect();
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        let line = *lines.get((self.seed % lines.len().max(1) as u64) as usize)?;
        self.last.insert(kind, line);
        let titled = !matches!(kind, Kind::Name | Kind::Who) && crate::persona::titled(title);
        Some(match line.find(['.', '!', ',']) {
            Some(at) if titled => format!("{}, {}{}", &line[..at], title.trim(), &line[at..]),
            _ => line.to_owned(),
        })
    }
}

/// How the user closes a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// A goodbye; [`Reactions::react`] may have a word for it.
    Bye,
    /// She is told to be quiet, so she says nothing more.
    Quiet,
}

const ENDINGS: &[(Option<Ending>, &[&str])] = &[
    (
        Some(Ending::Bye),
        &[
            "bu kadar",
            "bu kadardi",
            "bu kadar yeter",
            "hepsi bu",
            "gorusuruz",
            "gorusmek uzere",
            "sonra konusuruz",
            "hosca kal",
            "hoscakal",
            "kendine iyi bak",
            "bay bay",
            "gule gule",
            "iyi geceler",
            "iyi uykular",
            "baska bir sey yok",
        ],
    ),
    (
        Some(Ending::Quiet),
        &[
            "sus",
            "sussana",
            "yeter",
            "sessiz ol",
            "konusma",
            "kes sesini",
            "kapa ceneni",
        ],
    ),
    (
        None,
        &[
            "tesekkurler",
            "tesekkur ederim",
            "sag ol",
            "sagol",
            "eyvallah",
            "eline saglik",
        ],
    ),
];
const AROUND: &[&str] = &[
    "nyx", "tamam", "tamamdir", "peki", "oldu", "hadi", "artik", "simdilik", "bugunluk", "yarin",
    "sonra", "aksama", "cok", "canim", "ya", "o", "zaman", "benden", "lutfen",
];

/// Whether the sentence does nothing but close the conversation. "Teşekkürler" alone does not; see
/// [`ends`].
pub fn closes(text: &str) -> Option<Ending> {
    let folded = short(text)?;
    let words: Vec<&str> = folded.split_whitespace().collect();
    let found = only(&words, ENDINGS, AROUND)?;
    let quiet = found.contains(&Some(Ending::Quiet));
    found
        .into_iter()
        .flatten()
        .next()
        .map(|ending| if quiet { Ending::Quiet } else { ending })
}

/// Whether the sentence ends a talk that is under way: a closing, a word of thanks or a bare
/// "tamam", which open none.
pub fn ends(text: &str) -> bool {
    let Some(folded) = short(text) else {
        return false;
    };
    let words: Vec<&str> = folded.split_whitespace().collect();
    let agrees = |word: &&str| ["tamam", "tamamdir", "peki", "oldu"].contains(word);
    let agreed = words.iter().any(agrees);
    // "Peki ya yarın?" goes on.
    let asks = text.trim_end().ends_with('?')
        || words
            .windows(2)
            .position(|pair| pair == ["peki", "ya"])
            .is_some_and(|at| {
                let rest = &words[at + 2..];
                !rest.is_empty() && !rest.iter().any(agrees)
            });
    only(&words, ENDINGS, AROUND).is_some()
        || (agreed && !asks && words.iter().all(|word| AROUND.contains(word)))
}

/// Whether the sentence is small talk and nothing else.
pub(crate) fn small(text: &str) -> bool {
    short(text).is_some_and(|folded| {
        let words: Vec<&str> = folded.split_whitespace().collect();
        only(&words, PHRASES, FILLERS).is_some()
    })
}

/// What is said after a command: a bare "Tamam." becomes one of a few short words, the next one with
/// every `count`, or "Olmadı." when it did not work. A reply that tells something stays as it is.
pub fn command_reply(reply: &str, worked: bool, count: u64) -> &str {
    const DONE: [&str; 7] = [
        "Tamam.",
        "Oldu.",
        "Hallettim.",
        "Bitti.",
        "Tamamdır.",
        "Hazır.",
        "İşte oldu.",
    ];
    match reply.trim() {
        "Tamam." | "Tamam" if worked => DONE[(count % DONE.len() as u64) as usize],
        "Tamam." | "Tamam" => "Olmadı.",
        _ => reply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(text: &str) -> Option<Kind> {
        let folded = short(text)?;
        let words: Vec<&str> = folded.split_whitespace().collect();
        only(&words, PHRASES, FILLERS)?.last().copied()
    }

    #[test]
    fn small_talk_is_known_only_when_it_is_the_whole_sentence() {
        for (text, expected) in [
            ("Merhaba!", Kind::Hello),
            ("Selam Nyx", Kind::Hello),
            ("Günaydın.", Kind::Morning),
            ("İyi geceler Nyx", Kind::Night),
            ("Merhaba, nasılsın?", Kind::HowAreYou),
            ("İyiyim, sen nasılsın?", Kind::HowAreYou),
            ("Senin adın ne?", Kind::Name),
            ("Sen kimsin?", Kind::Who),
            ("Çok teşekkür ederim.", Kind::Thanks),
            ("Sağ ol.", Kind::Thanks),
            ("Teşekkürler, görüşürüz.", Kind::Bye),
        ] {
            assert_eq!(kind(text), Some(expected), "{text}");
        }
        for text in [
            "",
            "Nyx",
            "Tamam",
            "?!",
            "Günaydın, ışıkları aç",
            "Merhaba de bakalım Ali'ye",
            "Selam, bugün hava nasıl?",
            "Teşekkürler ama yanlış şarkı",
            "Kardeşimin adı ne?",
            "Nasılsın dedi bana, ne diyeyim?",
            "Bu adam kimsin sorusuna kızdı",
        ] {
            assert_eq!(kind(text), None, "{text}");
        }
        assert_eq!(kind(&"selam ".repeat(5000)), None);
    }

    #[test]
    fn a_talk_ends_with_thanks_a_goodbye_or_a_bare_tamam() {
        for text in [
            "Tamam.",
            "Tamamdır, teşekkürler.",
            "Teşekkürler Nyx!",
            "Peki, sağ ol.",
            "Peki ya tamam",
            "Görüşürüz.",
            "Bu kadar yeter.",
            "Sus.",
        ] {
            assert!(ends(text), "{text}");
        }
        for text in [
            "",
            "Yarın",
            "Tamam, sesi kıs.",
            "Teşekkürler ama yanlış şarkı",
            "Tamam mı?",
            "Peki yarın?",
            "Peki ya yarın",
            "Nyx peki ya yarın",
            "Peki ya sonra?",
            "Olur.",
        ] {
            assert!(!ends(text), "{text}");
        }
    }

    #[test]
    fn lines_vary_fit_the_hour_and_take_a_title() {
        let mut reactions = Reactions::new(0);
        for text in [
            "merhaba",
            "günaydın",
            "iyi geceler",
            "nasılsın",
            "adın ne",
            "kimsin",
            "sağ ol",
            "görüşürüz",
        ] {
            for hour in 0..=255 {
                let mut last = String::new();
                for _ in 0..6 {
                    let line = reactions.react(text, hour, "sen").unwrap();
                    assert_ne!(line, last, "{text}");
                    last = line;
                }
            }
        }
        assert!(
            reactions
                .react("iyi akşamlar", 23, "sen")
                .unwrap()
                .chars()
                .count()
                > 5
        );
        let titled = reactions.react("günaydın", 8, "efendim").unwrap();
        assert!(titled.starts_with("Günaydın, efendim"), "{titled}");
        assert!(
            !reactions
                .react("günaydın", 8, "siz")
                .unwrap()
                .contains("siz")
        );
        assert!(
            reactions
                .react("insan mısın?", 8, "sen")
                .unwrap()
                .contains("yapay zekâ")
        );
    }

    #[test]
    fn no_line_reports_on_the_pc() {
        for (kind, _) in PHRASES {
            for part in [Part::Morning, Part::Day, Part::Evening, Part::Night] {
                for line in lines(*kind, part) {
                    let line = fold(line);
                    for word in [
                        "sicaklik", "fan", "sistem", "islemci", "bellek", "disk", "pil", "yolunda",
                        "derece",
                    ] {
                        assert!(!line.split(' ').any(|w| w.starts_with(word)), "{line}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_conversation_ends_only_when_told_to() {
        for (text, expected) in [
            ("Tamam bu kadar.", Ending::Bye),
            ("Teşekkürler, görüşürüz.", Ending::Bye),
            ("İyi geceler Nyx.", Ending::Bye),
            ("Şimdilik bu kadar, sağ ol.", Ending::Bye),
            ("Yarın görüşürüz.", Ending::Bye),
            ("Sus artık.", Ending::Quiet),
            ("Tamam, yeter.", Ending::Quiet),
            ("Bu kadar yeter, sus.", Ending::Quiet),
        ] {
            assert_eq!(closes(text), Some(expected), "{text}");
        }
        for text in [
            "",
            "Tamam.",
            "Teşekkürler.",
            "Bu kadar mı?",
            "Bu kadar iyi olacağını sanmıyordum",
            "Yeter ki gelsin",
            "Annemle görüşürüz belki",
            "Ali'ye sus dedim",
        ] {
            assert_eq!(closes(text), None, "{text}");
        }
    }

    #[test]
    fn a_finished_command_varies_and_a_failure_is_never_dressed_up() {
        for count in 0..20 {
            let (a, b) = (
                command_reply("Tamam.", true, count),
                command_reply("Tamam.", true, count + 1),
            );
            assert_ne!(a, b);
            assert!(a.chars().count() <= 12);
        }
        assert_eq!(
            command_reply("Tamam.", true, u64::MAX),
            command_reply("Tamam.", true, u64::MAX % 7)
        );
        assert_eq!(command_reply("Işıklar açıldı.", true, 3), "Işıklar açıldı.");
        assert_eq!(
            command_reply("Işığa ulaşamadım.", false, 3),
            "Işığa ulaşamadım."
        );
        assert_eq!(command_reply("Tamam.", false, 3), "Olmadı.");
        assert_eq!(command_reply("", true, 3), "");
    }
}
