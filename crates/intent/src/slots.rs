use crate::text::{fold_str, key};
use std::{
    collections::{BTreeMap, HashMap},
    sync::OnceLock,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Slot {
    Color([u8; 3]),
    Level(u8),
    Text(String),
}

pub(crate) const COLORS: &[(&str, [u8; 3])] = &[
    ("kırmızı", [255, 0, 0]),
    ("mavi", [0, 0, 255]),
    ("yeşil", [0, 255, 0]),
    ("sarı", [255, 255, 0]),
    ("turuncu", [255, 128, 0]),
    ("mor", [128, 0, 255]),
    ("pembe", [255, 105, 180]),
    ("beyaz", [255, 255, 255]),
    ("sıcak beyaz", [255, 180, 107]),
    ("soğuk beyaz", [200, 220, 255]),
    ("turkuaz", [0, 229, 238]),
    ("lacivert", [0, 0, 128]),
    ("bordo", [128, 0, 32]),
    ("lila", [200, 162, 200]),
];

#[derive(Clone, Copy)]
enum W {
    Tens(u8),
    Unit(u8),
    Abs(u8),
}

const NUMBERS: &[(&str, W)] = &[
    ("sıfır", W::Abs(0)),
    ("yüz", W::Abs(100)),
    ("yüze", W::Abs(100)),
    ("yarı", W::Abs(50)),
    ("yarım", W::Abs(50)),
    ("full", W::Abs(100)),
    ("tam", W::Abs(100)),
    ("maksimum", W::Abs(100)),
    ("on", W::Tens(10)),
    ("yirmi", W::Tens(20)),
    ("otuz", W::Tens(30)),
    ("kırk", W::Tens(40)),
    ("elli", W::Tens(50)),
    ("altmış", W::Tens(60)),
    ("yetmiş", W::Tens(70)),
    ("seksen", W::Tens(80)),
    ("doksan", W::Tens(90)),
    ("bir", W::Unit(1)),
    ("iki", W::Unit(2)),
    ("üç", W::Unit(3)),
    ("dört", W::Unit(4)),
    ("beş", W::Unit(5)),
    ("altı", W::Unit(6)),
    ("yedi", W::Unit(7)),
    ("sekiz", W::Unit(8)),
    ("dokuz", W::Unit(9)),
];

fn colors() -> &'static [(Vec<String>, [u8; 3])] {
    static T: OnceLock<Vec<(Vec<String>, [u8; 3])>> = OnceLock::new();
    T.get_or_init(|| {
        let mut v: Vec<_> = COLORS
            .iter()
            // The stem keeps the ending of this one, as it is short.
            .chain(&[("mora", [128, 0, 255])])
            .map(|&(n, c)| (key(n).split(' ').map(String::from).collect::<Vec<_>>(), c))
            .collect();
        v.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
        v
    })
}

/// Short forms whose ending [`crate::text::stem`] leaves on. They are plain words as well ("ona",
/// "bire bir"), so they are numbers only where one must stand: after tens or "yüzde".
const FORMS: &[(&str, W)] = &[
    ("bire", W::Unit(1)),
    ("üçe", W::Unit(3)),
    ("dörde", W::Unit(4)),
    ("beşe", W::Unit(5)),
    ("ona", W::Tens(10)),
];

fn numbers() -> &'static HashMap<String, W> {
    static T: OnceLock<HashMap<String, W>> = OnceLock::new();
    T.get_or_init(|| NUMBERS.iter().map(|&(n, w)| (key(n), w)).collect())
}

/// The number word `k` is where one must stand.
fn expected(k: &str) -> Option<W> {
    static T: OnceLock<HashMap<String, W>> = OnceLock::new();
    let forms = T.get_or_init(|| FORMS.iter().map(|&(n, w)| (key(n), w)).collect());
    numbers().get(k).or_else(|| forms.get(k)).copied()
}

pub fn find_color(keys: &[String]) -> Option<(usize, usize, [u8; 3])> {
    (0..keys.len()).find_map(|i| {
        colors()
            .iter()
            .find(|(k, _)| keys[i..].starts_with(k))
            .map(|(k, c)| (i, k.len(), *c))
    })
}

/// The number at `j` and how many words it takes; `percent` when "yüzde" is right before it.
fn number(keys: &[String], j: usize, percent: bool) -> Option<(usize, u8)> {
    let k = keys.get(j)?;
    if k.len() <= 3 && !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()) {
        return k.parse::<u8>().ok().filter(|v| *v <= 100).map(|v| (1, v));
    }
    let word = if percent {
        expected(k)
    } else {
        numbers().get(k).copied()
    };
    match word? {
        W::Abs(v) => Some((1, v)),
        // "bir" alone is mostly no number.
        W::Unit(v) => percent.then_some((1, v)),
        W::Tens(t) => match keys.get(j + 1).and_then(|n| expected(n)) {
            Some(W::Unit(u)) => Some((2, t + u)),
            _ => Some((1, t)),
        },
    }
}

pub fn find_level(keys: &[String]) -> Option<(usize, usize, u8)> {
    (0..keys.len()).find_map(|i| {
        let lead = usize::from(keys[i] == "yuzd");
        let (n, v) = number(keys, i + lead, lead > 0)?;
        let end = i + lead + n;
        let trail = usize::from(keys.get(end).is_some_and(|k| k == "yuzd"));
        Some((i, lead + n + trail, v))
    })
}

/// Whether the folded word `w` is a number without an ending: "20" and "yirmi", not "20'ye".
pub(crate) fn bare(w: &str) -> bool {
    !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit())
        || NUMBERS
            .iter()
            .any(|&(n, kind)| !matches!(kind, W::Abs(_)) && fold_str(n) == w)
}

/// Swaps colour/level spans for `{color}`/`{level}`; returns keys, slots and a bitmask (1 colour, 2 level).
pub fn substitute(keys: &[String]) -> (Vec<String>, BTreeMap<String, Slot>, u8) {
    let mut v = keys.to_vec();
    let mut slots = BTreeMap::new();
    let mut mask = 0;
    if let Some((i, n, c)) = find_color(&v) {
        v.splice(i..i + n, ["{color}".to_string()]);
        slots.insert("color".to_string(), Slot::Color(c));
        mask |= 1;
    }
    if let Some((i, n, l)) = find_level(&v) {
        v.splice(i..i + n, ["{level}".to_string()]);
        slots.insert("level".to_string(), Slot::Level(l));
        mask |= 2;
    }
    (v, slots, mask)
}

fn keys_of(s: &str) -> Vec<String> {
    key(s)
        .split(' ')
        .filter(|k| !k.is_empty())
        .map(String::from)
        .collect()
}

pub fn color(s: &str) -> Option<[u8; 3]> {
    find_color(&keys_of(s)).map(|r| r.2)
}

pub fn level(s: &str) -> Option<u8> {
    find_level(&keys_of(s)).map(|r| r.2)
}
