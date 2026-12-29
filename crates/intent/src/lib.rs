use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    error::Error,
    path::Path,
    sync::{Mutex, OnceLock},
};

mod guess;
mod slots;
mod sound;
mod text;
mod unfinished;

pub use guess::Guess;
pub use slots::{Slot, color, level};
pub use sound::{Repair, Voiced};
pub use text::{fold, key, normalize};
pub use unfinished::unfinished;

/// Whether the word of key `next` makes a "-ma" word before it a name and no "don't": "oynatma
/// listesi", "uyutma modu", "arama yap".
pub fn names_with(next: &str) -> bool {
    next.starts_with("list") || ["mod", "yap", "et"].contains(&next)
}

/// Whether the last word of `input` is a name with something other than a case ending glued to it
/// ("Spotify'açi"): it hides its verb, so naming the thing is no order to open it.
pub fn glued(input: &str) -> bool {
    text::said(input)
        .last()
        .is_some_and(|(raw, _)| !text::is_cased(raw))
}

type BoxErr = Box<dyn Error>;

const DEFAULT: &str = include_str!("../data/phrases.tr.json");
const MAX_INPUT: usize = 256;
const MAX_FILE: u64 = 1 << 20;
const MAX_PHRASES: usize = 20_000;
const MAX_TOKENS: usize = 32;
const MIN_SCORE: f32 = 0.7;
const EXTRA_COST: f32 = 0.15;
const SHORT_EXTRA: usize = 2;
const MAX_VALUES: usize = 512;
// nouns a leading owner word turns into someone else's thing ("bebeğin sesini", "komşu ışığını")
const HEADS: &[&str] = &["ses", "isik", "led", "lamb"];
// a phrase may end in one of these without a verb ("bir sonraki şarkı")
const SONGS: &[&str] = &["sark", "parc"];
// what makes the words after a song a question about it, or a remark
const ASKS: &[&str] = &[
    "ne", "hangi", "hangisi", "kim", "kimin", "nasıl", "kaç", "neden", "niye",
];
const REMARKS: &[&str] = &[
    "neymiş",
    "güzel",
    "güzelmiş",
    "harika",
    "kötü",
    "berbat",
    "başlıyor",
    "çalıyor",
    "söylüyor",
    "seviyorum",
    "sevmiyorum",
    "beğenmiyorum",
];
// makes or opens files: "sakın" before the name in these forbids it
const FORBIDDEN: &[&str] = &["file.create", "file.open", "folder.create", "folder.open"];
const MARGIN: f32 = 0.1;
const MAX_QUERY_WORDS: usize = 8;
const MAX_QUERY_CHARS: usize = 64;
const GENERIC: &[&str] = &["yap", "et", "olsun"];
// common words that carry no device meaning, so they may precede a short command
const NEUTRAL: &[&str] = &["yap", "et", "olsun", "old", "kac", "cok"];
// keys after which a heard "kız", "kısım" or "kısmı" is the verb "kıs"
const DIMMABLE: &[&str] = &["ses", "isik", "led", "parlak", "ekran"];
// a screen named in the input is only matched by a phrase that names it too, never by the light's
const SCREEN: &[&str] = &["ekran", "monitor"];
// cutting a radio must be said as written: a fuzzy "wifi kapalı mı" is a question, not a command
const EXACT_ONLY: &[&str] = &["wifi.off", "bluetooth.off"];

// what plays anyway, and how: words that ask for playback and name no song ("güzel bir şeyler çal")
const PLAYBACK: &[&str] = &[
    "album",
    "arka",
    "ayni",
    "aynisini",
    "bana",
    "baska",
    "bir",
    "biraz",
    "bize",
    "bu",
    "bunu",
    "cok",
    "daha",
    "devam",
    "eglenceli",
    "en",
    "et",
    "geri",
    "guzel",
    "hadi",
    "hep",
    "hepsi",
    "hizli",
    "iyi",
    "karisik",
    "karma",
    "kisik",
    "liste",
    "lutfen",
    "muzik",
    "o",
    "onu",
    "parca",
    "parcalari",
    "planda",
    "rastgele",
    "sarki",
    "sarkilari",
    "sesle",
    "sesli",
    "sessiz",
    "sey",
    "seyler",
    "simdi",
    "sirayla",
    "su",
    "sunu",
    "surekli",
    "tekrar",
    "video",
    "yavas",
    "yeni",
    "yine",
    "yuksek",
];
// what "çal" rings or strikes, with nothing to do with music that plays
const RINGS: &[&str] = &[
    "alarm", "davul", "duduk", "gitar", "islik", "kapi", "keman", "korna", "piyano", "telefon",
    "zil",
];
// what a sentence put right by ear may do: nothing that cuts a radio, stops, cancels or makes files
const REPAIRABLE: &[&str] = &[
    "app.open",
    "bluetooth.on",
    "google.search",
    "wifi.on",
    "light.on",
    "light.off",
    "light.color",
    "light.brightness",
    "light.up",
    "light.down",
    "scene.apply",
    "screen.brightness",
    "screen.up",
    "screen.down",
    "spotify.play",
    "youtube.search",
];

// what takes an amount, as its "level"; without one the hub's own step counts
const STEPS: &[&str] = &[
    "light.up",
    "light.down",
    "screen.up",
    "screen.down",
    "volume.up",
    "volume.down",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub intent: String,
    pub slots: BTreeMap<String, Slot>,
    pub score: f32,
    pub reply: Option<String>,
}

#[derive(Deserialize)]
struct Raw {
    intent: String,
    phrases: Vec<String>,
    reply: Option<String>,
    slots: Option<HashMap<String, Vec<String>>>,
}

struct Entry {
    intent: String,
    reply: Option<String>,
    allowed: Option<Allowed>,
}

struct Pattern {
    prefix: Vec<String>,
    suffix: Vec<String>,
    entry: u32,
}

struct Tok {
    raw: String,
    key: String,
    neg: bool,
}

/// The key of a verb of the past the table does not know.
const TOLD: &str = "{told}";

/// What [`Intents::told`] finds.
#[derive(Default)]
struct Told {
    /// The word that makes it no order at all, unless it is inside a name.
    verb: Option<usize>,
    /// The sentence ends in "mı", which still may be a wish: "müziği açalım mı".
    asked: bool,
}

struct Allowed {
    free: bool,
    map: HashMap<String, String>,
}

fn allowed_list(values: &[String]) -> Result<Allowed, BoxErr> {
    if values.len() > MAX_VALUES {
        return Err("too many query values".into());
    }
    let mut al = Allowed {
        free: false,
        map: HashMap::new(),
    };
    for a in values {
        if a == "*" {
            al.free = true;
            continue;
        }
        let (alias, canon) = a.split_once(':').unwrap_or((a, a));
        al.map.insert(key(alias), canon.to_string());
        al.map.insert(key(canon), canon.to_string());
    }
    Ok(al)
}

enum Prep {
    Plain(Vec<String>),
    Slotted(Vec<String>, u8),
    Pattern(Vec<String>, Vec<String>),
}

#[derive(Default)]
struct Index {
    ordered: HashMap<String, u32>,
    sorted: HashMap<String, usize>,
    cands: Vec<(Vec<String>, u32, u8)>,
}

/// Whether the words after a song make a sentence about it: "bir sonraki şarkı ne", "… çok güzel".
fn about_song(input: &[String], vocab: &HashSet<String>) -> bool {
    static KEYS: OnceLock<[Vec<String>; 2]> = OnceLock::new();
    let [asks, remarks] = KEYS
        .get_or_init(|| [ASKS, REMARKS].map(|w| w.iter().map(|w| text::key_token(w)).collect()));
    let song = input.iter().rposition(|t| SONGS.contains(&t.as_str()));
    let Some([said @ .., last]) = song.map(|at| &input[at + 1..]) else {
        return false;
    };
    let order = |t: &String| vocab.contains(t) && !NEUTRAL.contains(&t.as_str());
    // "Ne olur" only begs.
    let begs = said == [text::key_token("ne")] && *last == text::key_token("olur");
    !begs && asks.contains(said.first().unwrap_or(last))
        || (last == TOLD || remarks.contains(last)) && !said.iter().any(order)
}

fn sorted_key(keys: &[String]) -> String {
    let mut s = keys.to_vec();
    s.sort();
    s.join(" ")
}

impl Index {
    fn add(&mut self, keys: &[String], entry: u32, mask: u8) {
        self.ordered.insert(keys.join(" "), entry);
        let sk = sorted_key(keys);
        match self.sorted.get(&sk) {
            Some(&i) => self.cands[i].1 = entry,
            None => {
                self.sorted.insert(sk.clone(), self.cands.len());
                self.cands.push((keys.to_vec(), entry, mask));
            }
        }
    }

    fn exact(&self, keys: &[String]) -> Option<(u32, f32)> {
        if let Some(&e) = self.ordered.get(&keys.join(" ")) {
            return Some((e, 1.0));
        }
        let i = *self.sorted.get(&sorted_key(keys))?;
        Some((self.cands[i].1, 0.98))
    }

    /// Phrase-token coverage with substitution-only typos, lightly penalised for unmatched input.
    fn fuzzy(
        &self,
        input: &[String],
        mask: u8,
        vocab: &HashSet<String>,
        row: &mut Vec<usize>,
        out: &mut Vec<(u32, f32, bool)>,
    ) {
        let il: usize = input.iter().map(String::len).sum();
        let screen = |ts: &[String]| ts.iter().any(|t| SCREEN.iter().any(|s| t.starts_with(s)));
        let screen_said = screen(input);
        let about = about_song(input, vocab);
        for (toks, e, m) in &self.cands {
            if screen_said && !screen(toks)
                || about && toks.last().is_some_and(|t| SONGS.contains(&t.as_str()))
            {
                continue;
            }
            let pl: usize = toks.iter().map(String::len).sum();
            // one-word phrases are exact-only; a two-word phrase tolerates up to two leading unknown words (verb-final commands)
            let short = toks.len() <= 2;
            if *m != mask
                || (il as f32) < MIN_SCORE * pl as f32
                || toks.len() < 2
                || (short && input.len() > toks.len() + SHORT_EXTRA)
            {
                continue;
            }
            let mut used = [false; MAX_TOKENS];
            let (mut got, mut used_len, mut content, mut last, mut hit) = (0.0, 0, 0, false, 0);
            for (n, p) in toks.iter().enumerate() {
                let pick = input
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| !used[*j])
                    .map(|(j, t)| (j, text::similar(p, t, row)))
                    .filter(|x| x.1 > 0.0)
                    .max_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((j, s)) = pick {
                    used[j] = true;
                    last = n + 1 == toks.len();
                    hit += 1;
                    used_len += input[j].len();
                    got += s * p.len() as f32;
                    content += usize::from(!p.starts_with('{') && !GENERIC.contains(&p.as_str()));
                }
            }
            let extra = input.len().saturating_sub(toks.len());
            if short
                && extra > 0
                && (hit < toks.len()
                    || used[..extra].iter().any(|u| *u)
                    || input[..extra]
                        .iter()
                        .any(|t| vocab.contains(t) && !NEUTRAL.contains(&t.as_str())))
            {
                continue;
            }
            let score = got / (pl as f32 + EXTRA_COST * (il - used_len) as f32);
            // a slotted phrase must match a real word, not just the slot and "yap"
            // the phrase's last word is its verb: it must be matched, or "ışık söndür" would turn the light on
            if score >= MIN_SCORE
                && last
                && toks.len() - hit <= (toks.len() - 1) / 3
                && (mask == 0 || content > 0)
            {
                out.push((*e, score, mask != 0));
            }
        }
    }
}

pub struct Intents {
    entries: Vec<Entry>,
    plain: Index,
    slotted: Index,
    patterns: Vec<Pattern>,
    roots: HashSet<String>,
    /// The words of the plain phrases that stand before the last one.
    inner: HashSet<String>,
    bigrams: HashSet<String>,
    vocab: HashSet<String>,
    phrases: usize,
    /// Every phrase as the table writes it, with its entry, for [`Intents::guesses`].
    written: Vec<(String, u32)>,
    /// The sounds of the plain ones, made on first use.
    forms: OnceLock<Vec<guess::Form>>,
    /// The sounds of the sentences in the history a guess was made from.
    recalled: Mutex<HashMap<String, Vec<char>>>,
}

/// The words before "çal" as (raw, folded), or `None` for another verb.
fn played(input: &str) -> Option<Vec<(String, String)>> {
    if input.len() > MAX_INPUT {
        return None;
    }
    let words = text::said(input);
    let mut words: Vec<_> = words.into_iter().map(|w| (w.0, text::fold(&w.1))).collect();
    let asked = words.pop_if(|w| w.1 == "misin").is_some();
    let verb = words.pop()?.1;
    (verb == if asked { "calar" } else { "cal" } || (!asked && verb == "calsana")).then_some(words)
}

/// Whether a sentence that ends in "çal" asks only for playback: "biraz müzik çal", "baştan
/// çal", but not "kapıyı çal". `None` for any other sentence.
pub fn playback(input: &str) -> Option<bool> {
    let words = played(input)?;
    Some((0..words.len()).all(|i| {
        let word = &words[i].1;
        playback_word(word) || placed(word) || in_room(&words, i)
    }))
}

/// "Işığı yüzde 20 azalt": the sentence without its amount, and the amount. "20'ye düşür" names a
/// level to go to, so it has none.
fn step(words: &[(String, String)]) -> Option<(String, u8)> {
    const VERBS: [&str; 7] = [
        "artir", "arttir", "yukselt", "azalt", "alcalt", "dusur", "kis",
    ];
    let keys: Vec<String> = words.iter().map(|w| text::key_token(&w.1)).collect();
    let (at, len, by) = slots::find_level(&keys)?;
    let end = at + len;
    let verb = text::fold_str(&words.get(end)?.1);
    if by == 0
        || !slots::bare(&text::fold_str(&words[end - 1].0))
        || !VERBS.iter().any(|v| verb.starts_with(v))
    {
        return None;
    }
    let rest: Vec<&str> = words[..at]
        .iter()
        .chain(&words[end..])
        .map(|w| w.0.as_str())
        .collect();
    Some((rest.join(" "), by))
}

/// Whether word `i` says in which room: "mutfakta", "yatak odasında".
fn in_room(words: &[(String, String)], i: usize) -> bool {
    const ROOMS: [&str; 12] = [
        "bahcede",
        "balkonda",
        "banyoda",
        "evde",
        "garajda",
        "iceride",
        "koridorda",
        "mutfakta",
        "odada",
        "odamda",
        "ofiste",
        "salonda",
    ];
    let word = words[i].1.as_str();
    ROOMS.contains(&word)
        || word == "odasinda" && i > 0
        || ["calisma", "cocuk", "oturma", "yatak"].contains(&word)
            && words.get(i + 1).is_some_and(|next| next.1 == "odasinda")
}

fn playback_word(folded: &str) -> bool {
    PLAYBACK.contains(&folded) || PLAYBACK.contains(&text::stem(folded).as_str())
}

/// A definite object: "zilini", "favorilerimi", "diziyi".
fn pointed(folded: &str) -> bool {
    folded.len() > 5
        && ["ini", "unu", "imi", "umu", "yi", "yu"]
            .iter()
            .any(|end| folded.ends_with(end))
}

/// From where: "hoparlörden", "baştan". A locative is no sign of it, as titles end so too
/// ("Elveda", "Yıldızların Altında"); rooms are told apart by [`in_room`].
fn placed(folded: &str) -> bool {
    folded.len() > 4
        && ["dan", "den", "tan", "ten"]
            .iter()
            .any(|end| folded.ends_with(end))
}

fn prep(p: &str) -> Result<Prep, BoxErr> {
    if p.len() > 120 {
        return Err("phrase too long".into());
    }
    let (mut keys, mut mask, mut q) = (Vec::new(), 0u8, None);
    for t in text::words(p, true) {
        match t.as_str() {
            "{color}" => mask |= 1,
            "{level}" => mask |= 2,
            "{query}" if q.is_none() => {
                q = Some(keys.len());
                continue;
            }
            s if s.contains(['{', '}']) => return Err(format!("bad placeholder in {p:?}").into()),
            _ => {}
        }
        let k = text::key_token(&t);
        if !k.is_empty() {
            keys.push(k);
        }
    }
    if keys.is_empty() {
        return Err(format!("phrase without words: {p:?}").into());
    }
    Ok(match q {
        Some(_) if mask != 0 => return Err(format!("query mixed with slots: {p:?}").into()),
        Some(i) => Prep::Pattern(keys[..i].to_vec(), keys[i..].to_vec()),
        None if mask != 0 => Prep::Slotted(keys, mask),
        None => Prep::Plain(keys),
    })
}

impl Intents {
    pub fn builtin() -> Self {
        let mut t = Self::empty();
        t.merge_json(DEFAULT)
            .expect("embedded phrases.tr.json is valid");
        t
    }

    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            plain: Index::default(),
            slotted: Index::default(),
            patterns: Vec::new(),
            roots: HashSet::new(),
            inner: HashSet::new(),
            bigrams: HashSet::new(),
            vocab: HashSet::new(),
            phrases: 0,
            written: Vec::new(),
            forms: OnceLock::new(),
            recalled: Mutex::default(),
        }
    }

    /// Built-in table plus an optional user file; a missing file is fine, a broken one is an error.
    pub fn load(user: Option<&Path>) -> Result<Self, BoxErr> {
        let mut t = Self::builtin();
        if let Some(p) = user {
            t.merge_file(p)?;
        }
        Ok(t)
    }

    pub fn merge_file(&mut self, path: &Path) -> Result<(), BoxErr> {
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if meta.len() > MAX_FILE {
            return Err("override file too large".into());
        }
        self.merge_json(&std::fs::read_to_string(path)?)
    }

    /// Later entries win on identical phrases, so merge user files last.
    pub fn merge_json(&mut self, json: &str) -> Result<(), BoxErr> {
        let raws: Vec<Raw> = serde_json::from_str(json)?;
        let mut prepared = Vec::new();
        let mut total = self.phrases;
        for r in raws {
            let intent = r.intent.trim().to_string();
            if intent.is_empty() || intent.len() > 64 || r.phrases.is_empty() {
                return Err(format!("invalid entry {intent:?}").into());
            }
            total += r.phrases.len();
            if total > MAX_PHRASES {
                return Err("too many phrases".into());
            }
            let ps = r
                .phrases
                .iter()
                .map(|p| prep(p))
                .collect::<Result<Vec<_>, _>>()?;
            let allowed = r
                .slots
                .and_then(|mut s| s.remove("query"))
                .map(|v| allowed_list(&v))
                .transpose()?;
            prepared.push((
                Entry {
                    intent,
                    reply: r.reply,
                    allowed,
                },
                ps,
                r.phrases,
            ));
        }
        self.forms = OnceLock::new();
        for (e, ps, written) in prepared {
            let id = self.entries.len() as u32;
            self.entries.push(e);
            self.written.extend(written.into_iter().map(|p| (p, id)));
            for p in ps {
                self.phrases += 1;
                match &p {
                    Prep::Plain(k) | Prep::Slotted(k, _) => {
                        self.vocab
                            .extend(k.iter().filter(|t| !t.starts_with('{')).cloned());
                        self.roots.extend(k.last().cloned());
                        self.inner.extend(k.iter().rev().skip(1).cloned());
                        self.bigrams.extend(
                            k.windows(2)
                                .filter(|w| HEADS.contains(&w[1].as_str()))
                                .map(|w| w.join(" ")),
                        );
                    }
                    Prep::Pattern(a, b) => {
                        self.vocab.extend(a.iter().chain(b).cloned());
                        self.roots.extend(b.last().cloned());
                    }
                }
                match p {
                    Prep::Plain(k) => self.plain.add(&k, id, 0),
                    Prep::Slotted(k, m) => self.slotted.add(&k, id, m),
                    Prep::Pattern(prefix, suffix) => self.patterns.push(Pattern {
                        prefix,
                        suffix,
                        entry: id,
                    }),
                }
            }
        }
        Ok(())
    }

    /// Negative form of a known verb root: "kapatma", "kapatmasana", "kapatmıyorum". "kapatmak", the
    /// nominal "-ması" and "-mayı" stay positive, and so do words that merely end in "me" ("ritme").
    fn is_negative(&self, f: &str) -> bool {
        text::is_negative(f)
            || f.char_indices().any(|(p, _)| {
                let rest = &f[p..];
                let after = if rest.starts_with("ma") || rest.starts_with("me") {
                    &rest[2..]
                } else if rest.starts_with("miyor") || rest.starts_with("muyor") {
                    ""
                } else {
                    return false;
                };
                // "-masın/-masınlar/-mesinler" forbid; "-ması(nı)" is a noun
                if after.starts_with("sin")
                    && (after == "sin"
                        || after.starts_with("siniz")
                        || after.starts_with("sinler")
                        || after.starts_with("sinlar"))
                {
                    return p >= 2 && self.roots.contains(&text::stem(&f[..p]));
                }
                let nominal = after.starts_with('k')
                    || after.starts_with("si")
                    || ["yi", "ya", "ye", "yu"].contains(&after);
                // a noun form of a verb ("kapatmaya") only counts when a table phrase itself uses that exact word
                if nominal && !after.starts_with('k') {
                    return p >= 2
                        && self.roots.contains(&text::stem(&f[..p]))
                        && !self.vocab.contains(&text::key_token(f));
                }
                p >= 2 && !nominal && self.roots.contains(&text::stem(&f[..p]))
            })
    }

    /// Whether the sentence tells or asks how something is or went, and so is no order: "kapattın
    /// mı", "kapattı", "ses açık mı". Only its last word and one before "mı" are looked at, as "şarkı
    /// bitti, müziği başlat" ends in an order. In `keys` a verb of the past the table does not know
    /// becomes one nothing is near to: "ses kısıldı" is no misspelt "ses kısılsın".
    fn told(&self, words: &[(String, String)], keys: &mut [String]) -> Told {
        let last = keys.iter().rposition(|k| !k.is_empty());
        let mut told = Told::default();
        // After an order it is only a remark: "sesi kıs, duydun mu", "ışıkları kapat, çıktım".
        let ordered = words
            .iter()
            .zip(&*keys)
            .position(|((_, word), key)| self.orders(&text::fold_str(word), key));
        for (n, (_, word)) in words.iter().enumerate() {
            let asked = words
                .get(n + 1)
                .is_some_and(|w| ["mi", "mu"].contains(&text::fold_str(&w.1).as_str()));
            if !asked && last != Some(n) {
                continue;
            }
            let ends = asked && last == Some(n);
            let remark = last == Some(n) && ordered.is_some_and(|at| at < n);
            told.asked |= ends;
            let key = &keys[n];
            // "Ses açık mı", but "açalım mı" and "olsun mu" want something.
            // "Atlayalım" keeps the "y" that joins its ending.
            let order = |k: &str| self.roots.contains(k);
            let wanted = order(key) || key.strip_suffix('y').is_some_and(|k| order(&text::stem(k)));
            if ends && !remark && !key.is_empty() && !wanted {
                told.verb = Some(n);
            }
            let folded = text::fold_str(word);
            let Some(verb) = text::past(&folded) else {
                continue;
            };
            let root = text::stem(&text::collapse(verb));
            // The table has some itself: "saat kaç oldu".
            let ours = !ends && *key != root && self.vocab.contains(key);
            if ours {
                continue;
            }
            if !remark && self.roots.contains(&root) {
                told.verb = Some(n);
            }
            keys[n] = TOLD.into();
        }
        told
    }

    /// The verb of an order, by its folded word and its key: "kapat", but not "kapattın" or
    /// "kapatıp", nor a noun that ends a phrase ("daha yüksek ses").
    fn orders(&self, folded: &str, key: &str) -> bool {
        self.roots.contains(key)
            && (!self.inner.contains(key) || ["yap", "cal"].contains(&key))
            && text::past(folded).is_none()
            && !["ip", "up"].iter().any(|end| folded.ends_with(end))
    }

    /// A word that may precede a device noun without owning it: table vocabulary, filler, a slot, or a
    /// conjugated verb that ends the previous clause ("yatıyorum, ışıkları söndür").
    fn known_word(&self, k: &str) -> bool {
        k.starts_with('{') && k != TOLD
            || self.vocab.contains(k)
            || NEUTRAL.contains(&k)
            || ["yor", "yorum", "yoruz"].iter().any(|s| k.ends_with(s))
    }

    /// "spotify sesini kıs", "bebek ışığı kapat": an owner or app word before the noun means
    /// another thing.
    fn owned(&self, keys: &[String]) -> bool {
        keys.windows(2).any(|w| {
            HEADS.contains(&w[1].as_str())
                && !self.bigrams.contains(&w.join(" "))
                && !self.known_word(&w[0])
        })
    }

    pub fn intent_count(&self) -> usize {
        self.entries
            .iter()
            .map(|e| &e.intent)
            .collect::<std::collections::HashSet<_>>()
            .len()
    }

    pub fn phrase_count(&self) -> usize {
        self.phrases
    }

    fn hit(&self, e: u32, score: f32, slots: BTreeMap<String, Slot>) -> Match {
        let en = &self.entries[e as usize];
        Match {
            intent: en.intent.clone(),
            slots,
            score,
            reply: en.reply.clone(),
        }
    }

    /// Restricts (or opens, with "*") the `{query}` values of every entry of `intent`; entries without
    /// values never match. The hub passes real scene names here at runtime.
    pub fn set_query_values(&mut self, intent: &str, values: &[String]) -> Result<(), BoxErr> {
        let al = allowed_list(values)?;
        for e in self.entries.iter_mut().filter(|e| e.intent == intent) {
            e.allowed = Some(Allowed {
                free: al.free,
                map: al.map.clone(),
            });
        }
        Ok(())
    }

    fn pattern(&self, toks: &[Tok]) -> Option<(u32, String, f32, usize, usize)> {
        let mut best: Option<(u32, String, f32, usize, usize)> = None;
        for p in &self.patterns {
            let Some(allowed) = &self.entries[p.entry as usize].allowed else {
                continue;
            };
            let n = toks.len();
            let (mut i, mut j) = (0, n);
            let mut ok = true;
            for k in &p.prefix {
                while i < n && toks[i].key.is_empty() {
                    i += 1;
                }
                if i < n && toks[i].key == *k {
                    i += 1;
                } else {
                    ok = false;
                    break;
                }
            }
            for k in p.suffix.iter().rev() {
                if !ok {
                    break;
                }
                while j > i && toks[j - 1].key.is_empty() {
                    j -= 1;
                }
                if j > i && toks[j - 1].key == *k {
                    j -= 1;
                } else {
                    ok = false;
                }
            }
            if !ok || j <= i || j - i > MAX_QUERY_WORDS {
                continue;
            }
            // "sakın notlar dosyası oluştur" names no "sakın notlar", but songs and lists do
            if i == 0
                && text::forbids(&toks[0].raw)
                && FORBIDDEN.contains(&self.entries[p.entry as usize].intent.as_str())
            {
                continue;
            }
            let mut q = toks[i..j]
                .iter()
                .map(|t| t.raw.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if q.chars().count() > MAX_QUERY_CHARS {
                continue;
            }
            if !allowed.free {
                match allowed.map.get(&key(&q)) {
                    Some(c) => q = c.clone(),
                    None => continue,
                }
            }
            let score = 0.9 + 0.01 * (p.prefix.len() + p.suffix.len()).min(5) as f32;
            if best.as_ref().is_none_or(|b| score >= b.2) {
                best = Some((p.entry, q, score, i, j));
            }
        }
        best
    }

    /// Exact folded-key lookup, then slot patterns, then a bounded fuzzy pass; `None` means ask the LLM.
    /// Negative or prohibitive verbs ("kapatma", "sakın") always give `None`.
    pub fn match_text(&self, input: &str) -> Option<Match> {
        if input.len() > MAX_INPUT {
            return None;
        }
        let words = text::said(input);
        let amount = step(&words);
        if let Some((rest, by)) = &amount
            && let Some(mut m) = self.match_text(rest)
            && m.slots.is_empty()
            && STEPS.contains(&m.intent.as_str())
        {
            m.slots.insert("level".into(), Slot::Level(*by));
            return Some(m);
        }
        let mut keys_of: Vec<String> = words.iter().map(|w| text::key_token(&w.1)).collect();
        // speech to text writes "kız" for "kıs" ("sesi kız"); only after a dimmable thing is it the verb
        if let Some(ses) = keys_of
            .iter()
            .position(|k| DIMMABLE.iter().any(|d| k.starts_with(d)))
        {
            keys_of[ses..]
                .iter_mut()
                .filter(|k| ["kiz", "kisim", "kism"].contains(&k.as_str()))
                .for_each(|k| *k = "kis".into());
        }
        let told = self.told(&words, &mut keys_of);
        let last = keys_of.iter().rposition(|k| !k.is_empty());
        let folded: Vec<String> = words.iter().map(|w| text::fold_str(&w.1)).collect();
        // What one does not do oneself: "kalkmam lazım" forbids nothing, "kapatmam lazım" is left
        // alone.
        let own = |v: &str| !self.roots.contains(&text::stem(&text::collapse(v)));
        let must = |n: usize| {
            folded
                .get(n + 1)
                .and_then(|next| text::must(&folded[n], next))
                .filter(|v| own(v))
        };
        // An order for tomorrow is none for now, but "yarın erken kalkacağım, ışıkları kapat" is.
        let tomorrow = folded.iter().rposition(|w| w == "yarin").filter(|&at| {
            let told = (at..folded.len()).find(|&n| {
                text::tells(&folded[n])
                    .filter(|v| own(v))
                    .or(must(n))
                    .is_some()
            });
            told.is_none_or(|n| text::when(&folded[n + 1..]))
        });
        let toks: Vec<Tok> = words
            .into_iter()
            .enumerate()
            .map(|(n, (raw, cmd))| {
                let folded = &folded[n];
                let neg = told.verb == Some(n)
                    || tomorrow == Some(n)
                    || text::forbids(&cmd)
                    || last == Some(n) && text::refuses(folded)
                    || self.is_negative(&text::collapse(folded))
                        && must(n).is_none()
                        && !keys_of.get(n + 1).is_some_and(|k| names_with(k));
                Tok {
                    key: keys_of[n].clone(),
                    raw,
                    neg,
                }
            })
            .collect();
        let keys: Vec<String> = toks
            .iter()
            .filter(|t| !t.key.is_empty())
            .map(|t| t.key.clone())
            .collect();
        if keys.is_empty() || toks.len() > MAX_TOKENS {
            return None;
        }
        let (sub, slots, mask) = slots::substitute(&keys);
        // "X ve Y", "ama", two colours or two levels: a compound request is not one command
        // and an amount of anything else is only words to search for
        let compound = amount.is_some()
            || toks.iter().any(|t| t.raw == "ve" || t.raw == "ama")
            || slots::find_color(&sub).is_some()
            || slots::find_level(&sub).is_some();
        let neg_any = toks.iter().any(|t| t.neg);
        if !neg_any && !compound {
            if let Some((e, s)) = self.plain.exact(&keys) {
                // "İnterneti kapatalım mı" waits for a yes.
                if told.asked && EXACT_ONLY.contains(&self.entries[e as usize].intent.as_str()) {
                    return None;
                }
                return Some(self.hit(e, s, BTreeMap::new()));
            }
            if mask != 0
                && let Some((e, s)) = self.slotted.exact(&sub)
            {
                return Some(self.hit(e, s, slots));
            }
        }
        if let Some((e, q, s, i, j)) = self.pattern(&toks) {
            if toks
                .iter()
                .enumerate()
                .any(|(n, t)| t.neg && !(i..j).contains(&n))
            {
                return None;
            }
            return Some(self.hit(e, s, BTreeMap::from([("query".to_string(), Slot::Text(q))])));
        }
        if neg_any || compound || keys.iter().any(|k| text::is_other_device(k)) {
            return None;
        }
        if self.owned(&sub) {
            return None;
        }
        let mut cands = Vec::new();
        let mut row = Vec::new();
        self.plain
            .fuzzy(&keys, 0, &self.vocab, &mut row, &mut cands);
        if mask != 0 {
            self.slotted
                .fuzzy(&sub, mask, &self.vocab, &mut row, &mut cands);
        }
        let &(e, score, slotted) = cands.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
        let intent = &self.entries[e as usize].intent;
        if EXACT_ONLY.contains(&intent.as_str()) {
            return None;
        }
        let runner = cands
            .iter()
            .filter(|c| self.entries[c.0 as usize].intent != *intent)
            .map(|c| c.1)
            .fold(0.0, f32::max);
        if score - runner < MARGIN {
            return None;
        }
        Some(self.hit(e, score, if slotted { slots } else { BTreeMap::new() }))
    }

    /// "Skapova çal", "bana Duman'ın bir şarkısını çal": what to look for on Spotify when no rule
    /// knows the sentence. `None` when nothing in it could be a title.
    pub fn song(&self, input: &str) -> Option<String> {
        let mut words = played(input)?;
        if words
            .iter()
            .any(|(_, w)| self.is_negative(w) || text::is_other_device(w))
        {
            return None;
        }
        let kinds = ["sarkisini", "parcasini", "sarkilarini", "albumunu"];
        let kind = words.pop_if(|(_, w)| kinds.contains(&w.as_str())).is_some();
        let filler = ["bana", "bize", "biraz", "hadi", "lutfen", "simdi"];
        let from = words
            .iter()
            .take_while(|(_, w)| filler.contains(&w.as_str()))
            .count();
        let title = &words[from..];
        // Turkish marks what "çal" is done to: a title is said bare ("Skapova"), while the thing
        // pointed at ("kapının zilini", "favorilerimi") and the place or start ("hoparlörden",
        // "baştan") carry an ending. "… şarkısını" carries it for the title before it, and after
        // an apostrophe it follows a name ("Affet'ini").
        let (raw, last) = title.last()?;
        let marked = !kind && !raw.contains(['\'', '’']) && (pointed(last) || placed(last));
        let named = title.iter().any(|(_, w)| !playback_word(w));
        let rings = title.iter().any(|(_, w)| {
            let end = RINGS.iter().find_map(|r| w.strip_prefix(r));
            end.is_some_and(|end| ["", "i", "u", "yi"].contains(&end))
        });
        // "müzik listemi çal", "ışıkları çal": a half-understood command is no title
        let ours = title
            .iter()
            .any(|(_, w)| w.starts_with("listem") || HEADS.contains(&text::stem(w).as_str()));
        // "Yarın müziği çal" is for tomorrow, and names no title.
        let tomorrow = !kind
            && title.iter().any(|(_, w)| w == "yarin")
            && title.iter().any(|(_, w)| playback_word(w))
            && title.iter().all(|(_, w)| {
                playback_word(w)
                    || ["yarin", "sabah", "ogle", "aksam", "gece"].contains(&w.as_str())
            });
        // A room is where to play, not what: "mutfakta çal". "Salonda Dans" is a title, and so is
        // "mutfakta" before "şarkısını".
        let where_only = !kind
            && (from..words.len()).any(|i| in_room(&words, i))
            && (from..words.len()).all(|i| in_room(&words, i) || playback_word(&words[i].1));
        if marked
            || !named
            || rings
            || ours
            || tomorrow
            || where_only
            || title.len() > MAX_QUERY_WORDS
        {
            return None;
        }
        // "spıt fayda çal" is Spotify misheard, not a title
        if self.repairs(input, &[]).iter().any(|r| r.sure) {
            return None;
        }
        let title: Vec<&str> = title.iter().map(|w| w.0.as_str()).collect();
        let title = title.join(" ");
        (title.chars().count() <= MAX_QUERY_CHARS).then_some(title)
    }

    /// [`Self::match_text`] for a sentence it misses because a name was written by ear ("bülü
    /// tutaç"), with the sentence as it was put right.
    pub fn match_sound(&self, input: &str) -> Option<(Match, Repair)> {
        if input.len() > MAX_INPUT || key(input).split(' ').any(text::is_other_device) {
            return None;
        }
        let scenes: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.intent == "scene.apply")
            .filter_map(|e| e.allowed.as_ref())
            .flat_map(|a| a.map.keys().cloned())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        self.repairs(input, &scenes)
            .into_iter()
            .find_map(|repair| Some((self.match_text(&repair.text)?, repair)))
            .filter(|(found, _)| REPAIRABLE.contains(&found.intent.as_str()))
    }

    /// `input` with a name of `names`, or one Nyx knows, put right; likeliest first.
    fn repairs(&self, input: &str, names: &[String]) -> Vec<Repair> {
        let known = |word: &str| {
            let key = text::key_token(word);
            key.is_empty() || self.vocab.contains(&key)
        };
        sound::repairs(input, names, known)
    }
}
