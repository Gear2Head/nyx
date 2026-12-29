//! The patterns of `data/*.txt` and how a sentence is matched against them. A line that starts with
//! `>` is a Turkish sentence; the lines after it are what is said in English for it. In a pattern
//! `(a|b)` is one of several, with nothing between two bars for a part that may be left out, `@name`
//! is one of the lists at the top, and `<kind>` is a part that is read by itself ([`crate::parts`]).
//! Every word of a sentence has to have its place in the pattern: there is no "nearly", so a word
//! that changes what is meant ("don't", "my neighbour's") is never passed over.

use std::collections::{HashMap, HashSet};

use crate::{
    parts::{self, Kind},
    tokens::Token,
};

enum Node {
    Word(String),
    Part(Kind, String),
    Any(Vec<Vec<Node>>),
}

pub struct Rule {
    pub turkish: String,
    /// Each way to say it, and as it is written.
    patterns: Vec<(Vec<Node>, bool)>,
    /// The ways without a part to fill, for "did you mean".
    pub examples: Vec<String>,
}

pub struct Grammar {
    pub rules: Vec<Rule>,
    /// Every word the patterns are made of.
    pub words: HashSet<String>,
}

/// What is left to match: a pattern's rest, and what comes after the list it stands in.
struct Rest<'a> {
    nodes: &'a [Node],
    next: Option<&'a Rest<'a>>,
}

/// A part's name and what was read for it.
pub type Found = Vec<(String, String)>;

/// The most sentences one pattern is written out to, for [`Rule::examples`].
const MAX_EXAMPLES: usize = 400;

impl Grammar {
    /// Reads a file of rules. They are part of the program, so a mistake in one stops the tests.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lists: HashMap<&str, &str> = HashMap::new();
        let mut rules: Vec<Rule> = Vec::new();
        let mut words = HashSet::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((name, list)) = line.strip_prefix('@').and_then(|l| l.split_once('=')) {
                lists.insert(name.trim(), list.trim());
            } else if let Some(turkish) = line.strip_prefix('>') {
                rules.push(Rule {
                    turkish: turkish.trim().to_owned(),
                    patterns: Vec::new(),
                    examples: Vec::new(),
                });
            } else {
                let rule = rules.last_mut().ok_or("a pattern before any sentence")?;
                let mut full = line.to_owned();
                // A list may name another one.
                for _ in 0..4 {
                    for (name, list) in &lists {
                        full = full.replace(&format!("@{name} "), &format!("({list}) "));
                        full = full.replace(&format!("@{name})"), &format!("({list}))"));
                        full = full.replace(&format!("@{name}|"), &format!("({list})|"));
                        if full.ends_with(&format!("@{name}")) {
                            let at = full.len() - name.len() - 1;
                            full.replace_range(at.., &format!("({list})"));
                        }
                    }
                }
                if full.contains('@') {
                    return Err(format!("no such list: {line}"));
                }
                let spaced = full
                    .replace('(', " ( ")
                    .replace(')', " ) ")
                    .replace('|', " | ");
                let mut parts = spaced.split_whitespace();
                let (mut lines, end) = sequence(&mut parts, &mut words)?;
                if end.is_some() || lines.len() != 1 {
                    return Err(format!("a bracket too many: {line}"));
                }
                let nodes = lines.remove(0);
                let mut said = Vec::new();
                expand(&nodes, &mut vec![String::new()], &mut said);
                rule.examples.extend(said);
                rule.patterns.push((nodes, line.contains('<')));
            }
        }
        Ok(Self { rules, words })
    }

    /// The first rule that `tokens` is a way to say, and its parts. A pattern without a part goes
    /// before every one that has one.
    pub fn find(&self, tokens: &[Token]) -> Option<(&Rule, Found)> {
        [false, true].into_iter().find_map(|open| {
            self.rules.iter().find_map(|rule| {
                rule.patterns
                    .iter()
                    .filter(|(_, has_part)| *has_part == open)
                    .find_map(|(nodes, _)| {
                        let mut found = Found::new();
                        fits(&Rest { nodes, next: None }, tokens, 0, &mut found)
                            .then_some((rule, found))
                    })
            })
        })
    }
}

/// The alternatives up to a closing bracket or the end, and the bracket.
fn sequence<'a>(
    parts: &mut impl Iterator<Item = &'a str>,
    words: &mut HashSet<String>,
) -> Result<(Vec<Vec<Node>>, Option<char>), String> {
    let mut lines = vec![Vec::new()];
    while let Some(part) = parts.next() {
        let node = match part {
            "(" => {
                let (inner, end) = sequence(parts, words)?;
                if end.is_none() {
                    return Err("a bracket that does not end".to_owned());
                }
                Node::Any(inner)
            }
            ")" => return Ok((lines, Some(')'))),
            "|" => {
                lines.push(Vec::new());
                continue;
            }
            _ => match part.strip_prefix('<').and_then(|p| p.strip_suffix('>')) {
                Some(name) => {
                    let kind = Kind::of(name.trim_end_matches(|c: char| c.is_ascii_digit()));
                    Node::Part(
                        kind.ok_or(format!("no such part: {part}"))?,
                        name.to_owned(),
                    )
                }
                None => {
                    words.insert(part.to_owned());
                    Node::Word(part.to_owned())
                }
            },
        };
        if let Some(line) = lines.last_mut() {
            line.push(node);
        }
    }
    Ok((lines, None))
}

/// Writes out what `nodes` stands for after each of `heads`, unless it has a part to fill.
fn expand(nodes: &[Node], heads: &mut Vec<String>, out: &mut Vec<String>) {
    fn grow(nodes: &[Node], heads: Vec<String>) -> Option<Vec<String>> {
        let mut heads = heads;
        for node in nodes {
            heads = match node {
                Node::Word(word) => heads.into_iter().map(|h| format!("{h} {word}")).collect(),
                Node::Part(..) => return None,
                Node::Any(lines) => {
                    let mut all = Vec::new();
                    for line in lines {
                        all.extend(grow(line, heads.clone()).unwrap_or_default());
                        all.truncate(MAX_EXAMPLES);
                    }
                    all
                }
            };
        }
        Some(heads)
    }
    let said = grow(nodes, std::mem::take(heads)).unwrap_or_default();
    out.extend(said.into_iter().map(|s| s.trim().to_owned()));
}

fn fits(rest: &Rest<'_>, tokens: &[Token], at: usize, found: &mut Found) -> bool {
    let Some((node, after)) = rest.nodes.split_first() else {
        return match rest.next {
            Some(next) => fits(next, tokens, at, found),
            None => at == tokens.len(),
        };
    };
    let after = Rest {
        nodes: after,
        next: rest.next,
    };
    match node {
        Node::Word(word) => {
            tokens.get(at).is_some_and(|t| t.word == *word) && fits(&after, tokens, at + 1, found)
        }
        Node::Any(lines) => lines.iter().any(|line| {
            let line = Rest {
                nodes: line,
                next: Some(&after),
            };
            fits(&line, tokens, at, found)
        }),
        Node::Part(kind, name) => parts::read(*kind, tokens, at)
            .into_iter()
            .any(|(len, value)| {
                found.push((name.clone(), value));
                if fits(&after, tokens, at + len, found) {
                    return true;
                }
                found.pop();
                false
            }),
    }
}

/// `turkish` with its parts filled in; one that was not said leaves nothing.
pub fn fill(turkish: &str, found: &Found) -> String {
    let mut out = String::new();
    let mut rest = turkish;
    while let Some((before, more)) = rest.split_once('{') {
        out.push_str(before);
        let Some((name, after)) = more.split_once('}') else {
            break;
        };
        let (name, ending) = name.split_once(':').unwrap_or((name, ""));
        if let Some((_, value)) = found.iter().find(|(n, _)| n == name) {
            out.push_str(&parts::with_ending(value, ending));
        }
        rest = after;
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::tokens;

    #[test]
    fn a_pattern_takes_every_word_or_none() {
        let grammar = Grammar::parse(
            "@light = the light|the lights|lights
             > ışığı kapat
             (turn|switch) (off @light|@light off)
             > ışığı {color} yap
             make (@light|it) <color>",
        )
        .unwrap();
        let read = |text: &str| {
            let tokens = tokens(text).unwrap();
            grammar
                .find(&tokens)
                .map(|(rule, found)| fill(&rule.turkish, &found))
        };
        assert_eq!(read("Turn off the light.").as_deref(), Some("ışığı kapat"));
        assert_eq!(read("switch lights off").as_deref(), Some("ışığı kapat"));
        assert_eq!(
            read("make it warm white").as_deref(),
            Some("ışığı sıcak beyaz yap")
        );
        for text in [
            "do not turn off the light",
            "turn off the light now or never",
            "turn off",
            "make it nice",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        assert_eq!(grammar.rules[0].examples[0], "turn off the light");
        for broken in [
            "a b",
            "> x\n(a|b",
            "> x\na)",
            "> x\n<nothing>",
            "> x\n@none",
        ] {
            assert!(Grammar::parse(broken).is_err(), "{broken}");
        }
    }
}
