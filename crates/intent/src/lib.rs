use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    error::Error,
    path::Path,
};

mod slots;
mod sound;
mod text;

pub use slots::{Slot, color, level};
pub use sound::Repair;
pub use text::{fold, key, normalize};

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

// "bir şey çal" and the like name no song, and a door or an alarm is not played on Spotify
const NO_SONG: &[&str] = &[
    "alarm", "bir", "bun", "bunu", "hep", "islik", "kapi", "kapiyi", "korna", "liste", "muzik",
    "o", "on", "onu", "parca", "sarki", "sarkilar", "sey", "seyi", "seyler", "son", "sun", "sunu",
    "video", "zil",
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
        for (toks, e, m) in &self.cands {
            if screen_said && !screen(toks) {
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
    bigrams: HashSet<String>,
    vocab: HashSet<String>,
    phrases: usize,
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
            bigrams: HashSet::new(),
            vocab: HashSet::new(),
            phrases: 0,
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
            ));
        }
        for (e, ps) in prepared {
            let id = self.entries.len() as u32;
            self.entries.push(e);
            for p in ps {
                self.phrases += 1;
                match &p {
                    Prep::Plain(k) | Prep::Slotted(k, _) => {
                        self.vocab
                            .extend(k.iter().filter(|t| !t.starts_with('{')).cloned());
                        self.roots.extend(k.last().cloned());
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

    /// A word that may precede a device noun without owning it: table vocabulary, filler, a slot, or a
    /// conjugated verb that ends the previous clause ("yatıyorum, ışıkları söndür").
    fn known_word(&self, k: &str) -> bool {
        k.starts_with('{')
            || self.vocab.contains(k)
            || NEUTRAL.contains(&k)
            || ["yor", "yorum", "yoruz"].iter().any(|s| k.ends_with(s))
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
        let toks: Vec<Tok> = words
            .into_iter()
            .enumerate()
            .map(|(n, (raw, cmd))| {
                let neg = self.is_negative(&text::collapse(&text::fold_str(&cmd)))
                    && !keys_of.get(n + 1).is_some_and(|k| {
                        k.starts_with("list") || ["mod", "yap", "et"].contains(&k.as_str())
                    });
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
        let compound = toks.iter().any(|t| t.raw == "ve" || t.raw == "ama")
            || slots::find_color(&sub).is_some()
            || slots::find_level(&sub).is_some();
        let neg_any = toks.iter().any(|t| t.neg);
        if !neg_any && !compound {
            if let Some((e, s)) = self.plain.exact(&keys) {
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
        // "spotify sesini kıs", "bebek ışığı kapat": an owner or app word before the noun means another thing
        if sub.windows(2).any(|w| {
            HEADS.contains(&w[1].as_str())
                && !self.bigrams.contains(&w.join(" "))
                && !self.known_word(&w[0])
        }) {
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
        if input.len() > MAX_INPUT {
            return None;
        }
        let words = text::split(input, false);
        let keys: Vec<String> = words.iter().map(|w| text::fold(&w.1)).collect();
        let asked = keys.last().is_some_and(|k| k == "misin");
        let (verb, rest) = keys[..keys.len() - usize::from(asked)].split_last()?;
        let plays = if asked { "calar" } else { "cal" };
        if (verb != plays && (asked || verb != "calsana"))
            || keys
                .iter()
                .any(|k| self.is_negative(k) || text::is_other_device(k))
        {
            return None;
        }
        let filler =
            |k: &String| ["bana", "bize", "biraz", "hadi", "lutfen", "simdi"].contains(&k.as_str());
        let from = rest.iter().take_while(|k| filler(k)).count();
        let kind = |k: &String| {
            ["sarkisini", "parcasini", "sarkilarini", "albumunu"].contains(&k.as_str())
        };
        let to = rest.len() - usize::from(rest.last().is_some_and(kind));
        let title = words.get(from..to).filter(|t| t.len() <= MAX_QUERY_WORDS)?;
        let named = keys[from..to]
            .iter()
            .any(|k| !NO_SONG.contains(&k.as_str()) && !NO_SONG.contains(&text::stem(k).as_str()));
        // "müzik listemi çal", "ışıkları çal": a half-understood command is no title
        let ours = keys[from..to]
            .iter()
            .any(|k| k.starts_with("listem") || HEADS.iter().any(|h| text::stem(k) == *h));
        // "spıt fayda çal" is Spotify misheard, not a title
        if self.repairs(input, &[]).iter().any(|r| r.sure) {
            return None;
        }
        let title: Vec<&str> = title.iter().map(|w| w.0.as_str()).collect();
        let title = title.join(" ");
        (named && !ours && title.chars().count() <= MAX_QUERY_CHARS).then_some(title)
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
    pub fn repairs(&self, input: &str, names: &[String]) -> Vec<Repair> {
        let known = |word: &str| {
            let key = text::key_token(word);
            key.is_empty() || self.vocab.contains(&key)
        };
        sound::repairs(input, names, known)
    }
}
