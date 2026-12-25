//! Which installed program a spoken name means. A name counts as it is written, as a Turkish
//! speller hears it, without its maker, by its first words, or by its first letters and number
//! ("GTA 5"); anything less near is no answer, so the sentence goes on as if nothing was found.

use std::collections::HashSet;

use nyx_intent::Voiced;

use crate::{App, MAX_APPS, MAX_NAME, order::Order, order::spelled};

/// The most programs asked about in one question.
const MAX_ASKED: usize = 3;
/// How far a name may be from what was heard, a sound: a whole one, a short one, and the beginning
/// of a longer one.
const NEAR: f32 = 0.15;
const NEAR_SHORT: f32 = 0.1;
/// Fewer sounds than these count only as they are written, or are a short name.
const MIN_SOUNDS: usize = 4;
const FEW_SOUNDS: usize = 6;
/// What a name costs beside its distance, so that the whole one goes first: one without its maker
/// or by its first letters, only its first words, and an ending taken off what was said.
const ALIAS: f32 = 0.02;
const PART: f32 = 0.08;
const ENDING: f32 = 0.01;
/// Two programs nearer to each other than this are asked about.
const APART: f32 = 0.05;
/// The most words of a name looked at.
const MAX_WORDS: usize = 12;
/// The fewest letters and digits of a name's first words that may stand for it.
const MIN_PART: usize = 4;
const MIN_INITIALS: usize = 3;

/// What comes before the name people say.
const MAKERS: &[&str] = &[
    "the ",
    "microsoft ",
    "adobe ",
    "jetbrains ",
    "autodesk ",
    "google ",
    "marvels ",
    "tom clancys ",
    "sid meiers ",
];
/// Words that alone say too little to stand for a program, or are said of other things: "ekranı aç"
/// is no "Ekran Alıntısı Aracı", nor a game called "Ekran".
const VAGUE: &[&str] = &[
    "microsoft",
    "adobe",
    "jetbrains",
    "autodesk",
    "google",
    "windows",
    "nvidia",
    "intel",
    "marvels",
    "game",
    "games",
    "music",
    "video",
    "videolar",
    "photo",
    "photos",
    "media",
    "open",
    "start",
    "free",
    "super",
    "auto",
    "bilgisayar",
    "bilgisayari",
    "dosya",
    "ekran",
    "foto",
    "fotograf",
    "gorev",
    "hava",
    "hesap",
    "hizli",
    "kapi",
    "isik",
    "kamera",
    "kitap",
    "klasor",
    "liste",
    "mesaj",
    "mikrofon",
    "muzik",
    "oyun",
    "pencere",
    "perde",
    "program",
    "radyo",
    "resim",
    "saat",
    "sayfa",
    "sistem",
    "site",
    "takvim",
    "telefon",
    "televizyon",
    "uygulama",
    "uzak",
    "yeni",
];

/// One way a program's name may be said.
struct Form {
    joined: String,
    numbers: Vec<String>,
    voiced: Voiced,
    cost: f32,
    part: bool,
    /// Only as it is written: first letters are too few to be heard wrongly.
    exact: bool,
}

/// The installed programs, ready to be asked for by name.
#[derive(Default)]
pub struct Index(Vec<(App, Vec<Form>)>);

impl Index {
    /// One of several with the same name is kept, the first.
    pub fn new(apps: Vec<App>) -> Self {
        let mut seen = HashSet::new();
        let kept = apps.into_iter().filter_map(|app| {
            if app.name.chars().count() > MAX_NAME {
                return None;
            }
            let forms = forms(&app.name);
            seen.insert(forms.first()?.joined.clone())
                .then_some((app, forms))
        });
        Self(kept.take(MAX_APPS).collect())
    }

    /// The program `order` names; several when it may be any of them, none when it is not surely
    /// one.
    pub fn find(&self, order: &Order) -> Vec<App> {
        let said = said(&order.name);
        let mut near: Vec<(f32, &App)> = self
            .0
            .iter()
            .filter(|(app, _)| app.game() || !order.game)
            .filter_map(|(app, forms)| {
                let costs = forms
                    .iter()
                    .flat_map(|form| said.iter().filter_map(|said| form.cost(said)));
                Some((costs.min_by(f32::total_cmp)?, app))
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let Some(&(best, _)) = near.first() else {
            return Vec::new();
        };
        // A whole name said right needs no question, whatever else begins with it.
        let within = if best <= ENDING { best } else { best + APART };
        let mut found: Vec<App> = Vec::new();
        for (_, app) in near.into_iter().take_while(|(cost, _)| *cost <= within) {
            if !found.iter().any(|other| other.start == app.start) {
                found.push(app.clone());
            }
        }
        // A word many names begin with names none of them.
        if found.len() > MAX_ASKED {
            found.clear();
        }
        found
    }
}

/// A name as it was said, also without a case ending no apostrophe parts from it ("Blenderı").
struct Said {
    joined: String,
    numbers: Vec<String>,
    voiced: Voiced,
    cost: f32,
}

fn said(name: &str) -> Vec<Said> {
    let one = |name: &str, cost| {
        let words = words(name);
        Said {
            joined: words.concat(),
            numbers: numbers(&words),
            voiced: Voiced::heard(&words.concat()),
            cost,
        }
    };
    let last = name.rsplit(' ').next().unwrap_or_default();
    let mut all = vec![one(name, 0.0)];
    for end in ["i", "u", "yi", "yu"] {
        if let Some(stem) = name.strip_suffix(end)
            && last.chars().count() >= end.len() + 3
        {
            all.push(one(stem, ENDING));
        }
    }
    all.retain(|said| said.joined.len() > 1 && !is_number(&said.joined));
    all
}

impl Form {
    fn new(words: &[String], cost: f32, part: bool, exact: bool) -> Self {
        Self {
            joined: words.concat(),
            numbers: numbers(words),
            // By words, as an English ending is one only at the end of its word.
            voiced: Voiced::name(&words.join(" ")),
            cost,
            part,
            exact,
        }
    }

    /// What `said` costs as this name; `None` when it is another. A number is never near another
    /// one: "Far Cry 5" is not "Far Cry 3".
    fn cost(&self, said: &Said) -> Option<f32> {
        if self.numbers != said.numbers {
            return None;
        }
        let cost = self.cost + said.cost;
        if self.joined == said.joined {
            return Some(cost);
        }
        let limit = match self.voiced.len() {
            _ if self.exact => return None,
            0..MIN_SOUNDS => return None,
            MIN_SOUNDS..FEW_SOUNDS if self.part => return None,
            MIN_SOUNDS..FEW_SOUNDS => NEAR_SHORT,
            _ if self.part => NEAR_SHORT,
            _ => NEAR,
        };
        let far = self.voiced.far(&said.voiced)?;
        (far <= limit).then_some(cost + far)
    }
}

/// Every way `name` may be said, the whole name first; none for a name without letters.
fn forms(name: &str) -> Vec<Form> {
    let whole = nyx_intent::fold(&spelled(name));
    let mut forms: Vec<Form> = Vec::new();
    let mut add = |words: &[String], cost: f32, exact: bool| {
        for end in (1..=words.len().min(MAX_WORDS)).rev() {
            let begin = &words[..end];
            let part = end < words.len();
            let joined = begin.concat();
            // "GTA" alone is said too, but "CS" is as short as any word.
            let least = if exact { MIN_INITIALS } else { MIN_PART };
            if part && joined.chars().count() < least
                || VAGUE.contains(&joined.as_str())
                || is_number(&joined)
                || forms.iter().any(|form| form.joined == joined)
            {
                continue;
            }
            let cost = if part { cost + PART } else { cost };
            forms.push(Form::new(begin, cost, part, exact));
        }
    };
    let all = words(&whole);
    add(&all, 0.0, false);
    let known = MAKERS.iter().find_map(|maker| whole.strip_prefix(maker));
    if let Some(known) = known.map(words)
        && known.concat().chars().count() >= MIN_PART
    {
        add(&known, ALIAS, false);
    }
    if let Some(short) = initials(&all) {
        add(&short, ALIAS, true);
    }
    forms
}

/// "Grand Theft Auto V Legacy" as "gta 5 legacy": the first letters of the words before a number,
/// and the rest. Without a number they would be any short word, so there are none.
fn initials(words: &[String]) -> Option<Vec<String>> {
    let number = words.iter().position(|word| is_number(word))?;
    if number < 2 {
        return None;
    }
    let first = words[..number]
        .iter()
        .filter_map(|word| word.chars().next());
    let mut short = vec![first.collect::<String>()];
    short.extend_from_slice(&words[number..]);
    Some(short)
}

fn is_number(word: &str) -> bool {
    word.bytes().all(|b| b.is_ascii_digit())
}

fn numbers(words: &[String]) -> Vec<String> {
    words.iter().filter(|w| is_number(w)).cloned().collect()
}

/// The words of a folded name, with letters and digits apart ("cs2") and every number in digits,
/// however it was written: "V", "beş" and "five" are 5.
fn words(folded: &str) -> Vec<String> {
    const NUMBERS: &[&[&str]] = &[
        &["ii", "iki", "two"],
        &["iii", "uc", "three"],
        &["iv", "dort", "four"],
        &["v", "bes", "five"],
        &["vi", "alti", "six"],
        &["vii", "yedi", "seven"],
        &["viii", "sekiz", "eight"],
        &["ix", "dokuz", "nine"],
    ];
    let mut words: Vec<String> = Vec::new();
    for word in folded.split_whitespace() {
        let mut digits = None;
        for c in word.chars() {
            if digits != Some(c.is_ascii_digit()) {
                digits = Some(c.is_ascii_digit());
                words.push(String::new());
            }
            if let Some(last) = words.last_mut() {
                last.push(c);
            }
        }
    }
    for (at, word) in words.iter_mut().enumerate() {
        let number = NUMBERS.iter().position(|all| all.contains(&word.as_str()));
        match number {
            Some(n) => *word = (n + 2).to_string(),
            // "Battlefield bir", but not "bir oyun".
            None if at > 0 && word == "bir" => *word = "1".into(),
            None => {}
        }
    }
    words
}

/// Which of `apps` the `answer` to "Hangisi?" names: by its place in the question, or by the words
/// only it has.
pub fn pick(answer: &str, apps: &[App]) -> Option<usize> {
    let said = nyx_intent::fold(&spelled(answer));
    let has = |list: &[&str]| said.split(' ').any(|word| list.contains(&word));
    if has(&["hayir", "hicbiri", "degil"]) {
        return None;
    }
    let places: [&[&str]; MAX_ASKED] = [
        &["birinci", "birincisi", "birinciyi", "ilk", "ilki", "ilkini"],
        &["ikinci", "ikincisi", "ikinciyi"],
        &["ucuncu", "ucuncusu", "ucuncuyu"],
    ];
    let mut placed = (0..apps.len().min(MAX_ASKED)).filter(|n| has(places[*n]));
    if let (Some(only), None) = (placed.next(), placed.next()) {
        return Some(only);
    }
    let said = words(&said);
    let fits: Vec<usize> = apps
        .iter()
        .map(|app| {
            let mut name = words(&nyx_intent::fold(&spelled(&app.name)));
            // Each word of the answer takes one: "4.2" is not "2.2".
            said.iter()
                .filter(|word| {
                    let at = name.iter().position(|own| same(own, word));
                    at.map(|at| name.swap_remove(at)).is_some()
                })
                .count()
        })
        .collect();
    let best = *fits.iter().max().filter(|best| **best > 0)?;
    let mut top = (0..apps.len()).filter(|n| fits[*n] == best);
    match (top.next(), top.next()) {
        (Some(only), None) => Some(only),
        // "Visual Studio Code" and the longer "Visual Studio Code Insiders": all words, no more.
        (Some(_), Some(_)) => {
            let mut whole = (0..apps.len()).filter(|n| {
                fits[*n] == best && words(&nyx_intent::fold(&spelled(&apps[*n].name))).len() == best
            });
            whole.next().filter(|_| whole.next().is_none())
        }
        _ => None,
    }
}

/// The same word, a letter's slip or its ending aside.
fn same(own: &str, said: &str) -> bool {
    own == said
        || !is_number(own)
            && !is_number(said)
            && Voiced::name(own)
                .far(&Voiced::heard(said))
                .is_some_and(|far| own.chars().count() >= MIN_PART && far <= NEAR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order::order;

    /// What a player's and developer's computer has, as the sources name it.
    const INSTALLED: &[&str] = &[
        "Rocket League®",
        "Counter-Strike 2",
        "Grand Theft Auto V Legacy",
        "The Witcher® 3: Wild Hunt",
        "ELDEN RING",
        "Far Cry 3",
        "Far Cry® 5",
        "Half-Life",
        "Half-Life 2",
        "PUBG: BATTLEGROUNDS",
        "Baldur's Gate 3",
        "Tom Clancy's Rainbow Six® Siege",
        "Sid Meier's Civilization VI",
        "Red Dead Redemption 2",
        "Assassin's Creed Valhalla",
        "Deep Rock Galactic",
        "Dota 2",
        "Portal",
        "Wallpaper Engine",
        "Among Us",
        "Fortnite",
        "Minecraft Launcher",
        "Minecraft Dungeons",
        "VALORANT",
        "Riot Client",
        "League of Legends",
        "Blender 4.2",
        "Blender 3.6",
        "Visual Studio 2022",
        "Visual Studio Code",
        "Visual Studio Installer",
        "Adobe Photoshop 2024",
        "Adobe Premiere Pro 2024",
        "Adobe Illustrator 2024",
        "Adobe After Effects 2024",
        "Microsoft Edge",
        "Word",
        "Excel",
        "GIMP 2.10.38",
        "7-Zip File Manager",
        "Notepad++",
        "Docker Desktop",
        "GitHub Desktop",
        "Unity Hub",
        "Unreal Engine",
        "Audacity",
        "VLC media player",
        "HWiNFO® 64",
        "OBS Studio",
        "Figma",
        "Postman",
        "Paint",
        "Ekran Alıntısı Aracı",
        "Ses Kaydedici",
        "Hava Durumu",
        "Calibre",
        "qBittorrent",
        "WinRAR",
        "Zoom Workplace",
        "Obsidian",
    ];

    fn index() -> Index {
        let apps = (1..).zip(INSTALLED).map(|(id, name)| App::sample(name, id));
        Index::new(apps.collect())
    }

    fn found(index: &Index, text: &str) -> Vec<String> {
        let order = order(text).unwrap_or_else(|| panic!("{text}"));
        index.find(&order).into_iter().map(|app| app.name).collect()
    }

    #[test]
    fn a_name_opens_what_it_names_however_it_was_written() {
        let index = index();
        for (text, name) in [
            ("Rocket League aç", "Rocket League"),
            ("Rocket League'i başlat", "Rocket League"),
            ("rokit lig aç", "Rocket League"),
            ("roket ligi aç", "Rocket League"),
            ("Counter Strike 2 aç", "Counter-Strike 2"),
            ("kauntır strayk iki aç", "Counter-Strike 2"),
            ("CS2'yi aç", "Counter-Strike 2"),
            ("GTA 5 aç", "Grand Theft Auto V Legacy"),
            ("GTA beş'i aç", "Grand Theft Auto V Legacy"),
            ("GTA'yı aç", "Grand Theft Auto V Legacy"),
            ("Grand Theft Auto 5 aç", "Grand Theft Auto V Legacy"),
            ("Witcher 3 aç", "The Witcher 3: Wild Hunt"),
            ("Witcher'ı aç", "The Witcher 3: Wild Hunt"),
            ("eldın ringi aç", "ELDEN RING"),
            ("Far Cry 5'i aç", "Far Cry 5"),
            ("Far Cry üç aç", "Far Cry 3"),
            ("Half Life aç", "Half-Life"),
            ("Half Life 2 aç", "Half-Life 2"),
            ("pubg aç", "PUBG: BATTLEGROUNDS"),
            ("Rainbow Six oyununu aç", "Tom Clancy's Rainbow Six Siege"),
            ("Civilization 6 aç", "Sid Meier's Civilization VI"),
            ("fortnayt aç", "Fortnite"),
            ("dota oynat", "Dota 2"),
            ("Blender 4.2'yi aç", "Blender 4.2"),
            ("Blender üç nokta altı aç", ""),
            ("Visual Studio 2022 aç", "Visual Studio 2022"),
            ("Photoshop'u aç", "Adobe Photoshop 2024"),
            ("fotoşopu aç", "Adobe Photoshop 2024"),
            ("Premiere Pro aç", "Adobe Premiere Pro 2024"),
            ("Vord'u aç", "Word"),
            ("gimp'i aç", "GIMP 2.10.38"),
            ("7 zip aç", "7-Zip File Manager"),
            ("yedi zip aç", "7-Zip File Manager"),
            ("notepad plus plus aç", "Notepad++"),
            ("Dockerı aç", "Docker Desktop"),
            ("Unity'yi aç", "Unity Hub"),
            ("Paint'i aç", "Paint"),
            ("ekran alıntısı aracını aç", "Ekran Alıntısı Aracı"),
            ("figmayı aç", "Figma"),
        ] {
            let names = found(&index, text);
            let want: &[&str] = if name.is_empty() { &[] } else { &[name] };
            assert_eq!(names, want, "{text}");
        }
    }

    #[test]
    fn two_near_names_are_both_given_and_a_word_of_many_none() {
        let index = index();
        for (text, names) in [
            ("Blender aç", &["Blender 4.2", "Blender 3.6"][..]),
            (
                "Minecraft'ı aç",
                &["Minecraft Launcher", "Minecraft Dungeons"],
            ),
            (
                "Visual Studio aç",
                &[
                    "Visual Studio 2022",
                    "Visual Studio Code",
                    "Visual Studio Installer",
                ],
            ),
            ("Far Cry aç", &["Far Cry 3", "Far Cry 5"]),
            ("Adobe aç", &[]),
        ] {
            assert_eq!(found(&index, text), names, "{text}");
        }
    }

    #[test]
    fn what_is_not_surely_a_program_is_none() {
        let index = index();
        for text in [
            "Far Cry 4 aç",
            "Half Life 3 aç",
            "Word 2 aç",
            "Legends aç",
            "kitabı aç",
            "bu kitabı aç",
            "kapıyı aç",
            "camı aç",
            "pencereyi aç",
            "perdeyi aç",
            "kutuyu aç",
            "bütün kutuları aç",
            "sistemi aç",
            "stili aç",
            "kremi aç",
            "hesabı aç",
            "mesajı aç",
            "vitesi aç",
            "vanayı aç",
            "sayfayı aç",
            "ekranı aç",
            "yeni ekran aç",
            "görevi aç",
            "havayı aç",
            "zili aç",
            "tivi aç",
            "radyoyu aç",
            "motoru çalıştır",
            "arabayı çalıştır",
            "makineyi çalıştır",
            "bulaşık makinesini çalıştır",
            "bilgisayarı yeniden başlat",
            "toplantıyı başlat",
            "dersi başlat",
            "sayacı başlat",
            "videoyu oynat",
            "filmi oynat",
            "konuyu aç",
            "ışık aç",
            "sesi aç",
            "müzik aç",
            "oyun aç",
            "bir oyun aç",
            "yeni bir oyun aç",
            "projeyi aç",
            "portalı kapat ve ışığı aç",
            "rocket league ve blender aç",
            "Blender dosyasını aç",
            "cs aç",
            "5 aç",
            "beşi aç",
        ] {
            assert_eq!(found(&index, text), <[String; 0]>::default(), "{text}");
        }
    }

    #[test]
    fn a_name_that_is_an_everyday_word_is_no_program() {
        let index = Index::new(vec![App::sample("Ekran", 1), App::sample("Müzik", 2)]);
        assert!(found(&index, "ekranı aç").is_empty());
        assert!(found(&index, "müzik aç").is_empty());
    }

    #[test]
    fn a_game_is_played_and_a_program_is_not() {
        let program = App::new("Figma", crate::Start::Shortcut("Figma.lnk".into()));
        let index = Index::new(vec![program, App::sample("Portal", 400)]);
        assert_eq!(found(&index, "Portal oynat"), ["Portal"]);
        assert!(found(&index, "Figma oynat").is_empty());
        assert_eq!(found(&index, "Figma aç"), ["Figma"]);
    }

    #[test]
    fn a_program_found_twice_is_one() {
        let shortcut = |name: &str| App::new(name, crate::Start::Shortcut("x.lnk".into()));
        let index = Index::new(vec![
            App::sample("Rocket League®", 252950),
            shortcut("Rocket League"),
            shortcut("???"),
            shortcut(&"a".repeat(MAX_NAME + 1)),
        ]);
        assert_eq!(index.0.len(), 1);
        assert_eq!(
            index.0[0].0,
            App::sample("Rocket League", 252950),
            "the first"
        );
    }

    #[test]
    fn an_answer_picks_by_number_word_or_place() {
        let apps = |names: &[&str]| -> Vec<App> {
            (1..)
                .zip(names)
                .map(|(id, name)| App::sample(name, id))
                .collect()
        };
        let blender = apps(&["Blender 4.2", "Blender 3.6"]);
        for (answer, at) in [
            ("4.2 olan", Some(0)),
            ("dört nokta iki", Some(0)),
            ("Blender 3.6", Some(1)),
            ("ikincisi", Some(1)),
            ("ilki", Some(0)),
            ("hayır", None),
            ("Blender", None),
            ("bilmem", None),
            ("", None),
        ] {
            assert_eq!(pick(answer, &blender), at, "{answer}");
        }
        let studio = apps(&["Visual Studio 2022", "Visual Studio Code", "Visual Studio"]);
        assert_eq!(pick("kod", &studio), Some(1));
        assert_eq!(pick("Visual Studio Code'u", &studio), Some(1));
        assert_eq!(pick("Visual Studio", &studio), Some(2), "no more, no less");
    }

    #[test]
    fn a_full_index_is_searched_in_a_moment() {
        let apps = (1..=2 * MAX_APPS as u32)
            .map(|id| App::sample(&format!("Some Rocket Program of Level {id}"), id))
            .collect();
        let index = Index::new(apps);
        assert_eq!(index.0.len(), MAX_APPS);
        let order = order("some rokit program ov level aç").unwrap();
        let start = std::time::Instant::now();
        assert!(index.find(&order).is_empty());
        let took = start.elapsed();
        assert!(took.as_millis() < 1500, "{took:?}, unoptimised");
        println!("{took:?}");
    }
}
