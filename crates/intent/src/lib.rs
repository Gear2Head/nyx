use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    error::Error,
    path::Path,
};

mod slots;
mod text;

pub use slots::{Slot, color, level};
pub use text::{fold, key, normalize};

type BoxErr = Box<dyn Error>;

const DEFAULT: &str = include_str!("../data/phrases.tr.json");
const MAX_INPUT: usize = 256;
const MAX_FILE: u64 = 1 << 20;
const MAX_PHRASES: usize = 20_000;
const MAX_TOKENS: usize = 32;
const MIN_SCORE: f32 = 0.7;
const EXTRA_COST: f32 = 0.15;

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
    allowed: Option<Vec<(String, String)>>,
}

struct Pattern {
    prefix: Vec<String>,
    suffix: Vec<String>,
    entry: u32,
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

    /// Phrase-token coverage with typo-tolerant tokens, lightly penalised for unmatched input; order does not matter.
    fn fuzzy(&self, input: &[String], mask: u8, row: &mut Vec<usize>) -> Option<(u32, f32)> {
        let il: usize = input.iter().map(String::len).sum();
        let mut best: Option<(u32, f32)> = None;
        for (toks, e, m) in &self.cands {
            let pl: usize = toks.iter().map(String::len).sum();
            if *m != mask || (il as f32) < MIN_SCORE * pl as f32 {
                continue;
            }
            let mut used = [false; MAX_TOKENS];
            let (mut got, mut used_len) = (0.0, 0);
            for p in toks {
                let pick = input
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| !used[*j])
                    .map(|(j, t)| (j, text::similar(p, t, row)))
                    .filter(|x| x.1 > 0.0 && (toks.len() > 1 || x.1 == 1.0))
                    .max_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((j, s)) = pick {
                    used[j] = true;
                    used_len += input[j].len();
                    got += s * p.len() as f32;
                }
            }
            let score = got / (pl as f32 + EXTRA_COST * (il - used_len) as f32);
            if score >= MIN_SCORE && best.is_none_or(|b| score >= b.1) {
                best = Some((*e, score));
            }
        }
        best
    }
}

pub struct Intents {
    entries: Vec<Entry>,
    plain: Index,
    slotted: Index,
    patterns: Vec<Pattern>,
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
        let Ok(meta) = std::fs::metadata(path) else {
            return Ok(());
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
            let allowed = r.slots.and_then(|mut s| s.remove("query")).map(|v| {
                v.iter()
                    .flat_map(|a| {
                        let (alias, canon) = a.split_once(':').unwrap_or((a, a));
                        [
                            (key(alias), canon.to_string()),
                            (key(canon), canon.to_string()),
                        ]
                    })
                    .collect()
            });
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

    fn pattern(&self, toks: &[(String, String)]) -> Option<(u32, String, f32)> {
        let mut best: Option<(u32, String, f32)> = None;
        let mut row = Vec::new();
        for p in &self.patterns {
            let n = toks.len();
            let (mut i, mut j) = (0, n);
            let mut ok = true;
            for k in &p.prefix {
                while i < n && toks[i].1.is_empty() {
                    i += 1;
                }
                if i < n && text::similar(&toks[i].1, k, &mut row) > 0.0 {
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
                while j > i && toks[j - 1].1.is_empty() {
                    j -= 1;
                }
                if j > i && text::similar(&toks[j - 1].1, k, &mut row) > 0.0 {
                    j -= 1;
                } else {
                    ok = false;
                }
            }
            if !ok {
                continue;
            }
            let mut q = toks[i..j]
                .iter()
                .map(|t| t.0.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if let Some(a) = &self.entries[p.entry as usize].allowed {
                let qk = key(&q);
                match a.iter().find(|(k, _)| *k == qk) {
                    Some((_, c)) => q = c.clone(),
                    None => continue,
                }
            }
            let score = 0.9 + 0.01 * (p.prefix.len() + p.suffix.len()).min(5) as f32;
            if q.is_empty() || best.as_ref().is_some_and(|b| b.2 > score) {
                continue;
            }
            best = Some((p.entry, q, score));
        }
        best
    }

    /// Exact folded-key lookup, then slot patterns, then a bounded fuzzy pass; `None` means ask the LLM.
    pub fn match_text(&self, input: &str) -> Option<Match> {
        if input.len() > MAX_INPUT {
            return None;
        }
        let toks: Vec<(String, String)> = text::words(input, false)
            .into_iter()
            .map(|w| {
                let k = text::key_token(&w);
                (w, k)
            })
            .collect();
        let keys: Vec<String> = toks
            .iter()
            .filter(|t| !t.1.is_empty())
            .map(|t| t.1.clone())
            .collect();
        if keys.is_empty() || toks.len() > MAX_TOKENS {
            return None;
        }
        let (sub, slots, mask) = slots::substitute(&keys);
        if let Some((e, s)) = self.plain.exact(&keys) {
            return Some(self.hit(e, s, BTreeMap::new()));
        }
        if mask != 0
            && let Some((e, s)) = self.slotted.exact(&sub)
        {
            return Some(self.hit(e, s, slots));
        }
        if let Some((e, q, s)) = self.pattern(&toks) {
            return Some(self.hit(e, s, BTreeMap::from([("query".to_string(), Slot::Text(q))])));
        }
        let mut row = Vec::new();
        let a = self.plain.fuzzy(&keys, 0, &mut row);
        let b = if mask != 0 {
            self.slotted.fuzzy(&sub, mask, &mut row)
        } else {
            None
        };
        match (a, b) {
            (Some(x), Some(y)) if y.1 > x.1 => Some(self.hit(y.0, y.1, slots)),
            (Some(x), _) => Some(self.hit(x.0, x.1, BTreeMap::new())),
            (None, Some(y)) => Some(self.hit(y.0, y.1, slots)),
            _ => None,
        }
    }
}
