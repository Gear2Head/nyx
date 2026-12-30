//! Fails when a text of any window has no English, so that a new one cannot be forgotten.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// What reads the same in every language: names, codes, typefaces and names of keys in the code.
const SAME: &[&str] = &[
    "BGR",
    "BRG",
    "C:\\\\Projects",
    "CPU",
    "Claude",
    "Client ID",
    "Consolas",
    "Counter-Strike 2",
    "Discord",
    "English",
    "GBR",
    "GPU",
    "GRB",
    "GearTech",
    "Geist",
    "Geist Mono",
    "HEX",
    "Hub",
    "KeePass.exe, Bitwarden.exe",
    "Lantern of Magic",
    "Ludusavi",
    "Markdown",
    "Nyx",
    "Press Start 2P",
    "RAM",
    "RBG",
    "RGB",
    "Segoe UI Variable",
    "Spotify",
    "Türkçe",
    "agy",
    "light",
];

#[derive(Debug, PartialEq)]
struct Text {
    context: String,
    source: String,
    plural: String,
}

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .into()
}

/// The end of the text whose quote is at `at`, past the code of a `\{…}` inside it.
fn end_of_text(code: &str, at: usize) -> usize {
    let bytes = code.as_bytes();
    let mut i = at + 1;
    while bytes[i] != b'"' {
        if bytes[i] != b'\\' {
            i += 1;
        } else if bytes[i + 1] != b'{' {
            i += 2;
        } else {
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                match bytes[i] {
                    b'"' => i = end_of_text(code, i) - 1,
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
        }
    }
    i + 1
}

/// Every text of `code` with whether it is one of `@tr`, comments and file names left out.
fn texts(code: &str) -> Vec<(bool, &str)> {
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(next) = code[i..].find(['"', '/', '@', 'i']) {
        i += next;
        let rest = &code[i..];
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("import ") || rest.starts_with("@image-url") {
            i += rest.find(';').unwrap();
        } else if rest.starts_with('"') {
            let end = end_of_text(code, i);
            let before = code[..i].trim_end();
            // A context, the text after it and the one for more than one follow these.
            let translated = ["@tr(", "=>", "|"].iter().any(|b| before.ends_with(b));
            let text = &code[i + 1..end - 1];
            found.push((translated, text));
            // Code inside a text may hold others.
            for part in text.split("\\{").skip(1) {
                found.extend(texts(&part[..part.rfind('}').unwrap()]));
            }
            i = end;
        } else {
            i += 1;
        }
    }
    found
}

/// Whether a reader would read `text`: not a shape, a key, a mark or a name.
fn is_read(text: &str) -> bool {
    let shape = text.strip_prefix('M').is_some_and(|rest| {
        rest.trim_start()
            .starts_with(|c: char| c.is_ascii_digit() || "-\\".contains(c))
    });
    let mut words = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("\\{") {
        words += &rest[..start];
        rest = rest[start..].split_once('}').unwrap().1;
    }
    words += rest;
    let words = words.trim_matches([' ', ':', ',']);
    !shape && words.chars().filter(|c| c.is_alphabetic()).count() > 1 && !SAME.contains(&words)
}

/// The texts of every `@tr` in `code`, as they are written there.
fn translated(code: &str) -> Vec<Text> {
    let mut found = Vec::new();
    for (at, _) in code.match_indices("@tr(") {
        let mut parts = [String::new(), String::new(), String::new()];
        let mut i = at + "@tr(".len();
        let mut part = 1;
        loop {
            i += code[i..].find('"').unwrap();
            let end = end_of_text(code, i);
            parts[part] = code[i + 1..end - 1].into();
            let after = code[end..].trim_start();
            if after.starts_with("=>") {
                parts[0] = std::mem::take(&mut parts[1]);
            } else if after.starts_with('|') {
                part = 2;
            } else {
                break;
            }
            i = end;
        }
        let [context, source, plural] = parts;
        found.push(Text {
            context,
            source,
            plural,
        });
    }
    found
}

/// The entries of a `.po` file: the context and the text, to the text for more than one and the
/// translations.
fn entries(po: &str) -> BTreeMap<(String, String), (String, Vec<String>)> {
    let mut found = BTreeMap::new();
    for block in po.replace('\r', "").split("\n\n").skip(1) {
        let (mut key, mut plural, mut told) = Default::default();
        for line in block.lines().filter(|l| !l.starts_with('#')) {
            let (name, value) = line.split_once(' ').expect(line);
            let value: String = value[1..value.len() - 1].into();
            let (context, source): &mut (String, String) = &mut key;
            match name {
                "msgctxt" => *context = value,
                "msgid" => *source = value,
                "msgid_plural" => plural = value,
                _ => Vec::push(&mut told, value),
            }
        }
        let again = found.insert(key.clone(), (plural, told));
        assert!(again.is_none(), "twice in the translations: {key:?}");
    }
    found
}

/// What stands in for values in `text`, sorted. `{}` counts as the number of its place.
fn values(text: &str) -> Vec<String> {
    let text = text.replace("{{", "").replace("}}", "");
    let mut found = Vec::new();
    for part in text.split('{').skip(1) {
        let name = part.split_once('}').unwrap().0;
        let place = found.len().to_string();
        found.push(if name.is_empty() { place } else { name.into() });
    }
    found.sort();
    found
}

/// The `.slint` files of every crate with the name of its translations.
fn windows() -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    for folder in fs::read_dir(crates()).unwrap() {
        let folder = folder.unwrap().path();
        let Ok(files) = fs::read_dir(folder.join("ui")) else {
            continue;
        };
        let manifest = fs::read_to_string(folder.join("Cargo.toml")).unwrap();
        let name = manifest.split('"').nth(1).unwrap();
        for file in files.map(|file| file.unwrap().path()) {
            if file.extension().is_some_and(|e| e == "slint") {
                found.push((name.into(), file));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn every_text_of_the_windows_can_be_translated() {
    for (_, file) in windows() {
        let code = fs::read_to_string(&file).unwrap();
        for (translated, text) in texts(&code) {
            assert!(
                translated || !is_read(text),
                "{}: \"{text}\" is not in @tr(…)",
                file.display()
            );
        }
    }
}

#[test]
fn every_text_of_the_windows_has_its_english() {
    let folder = crates().join("../translations/en/LC_MESSAGES");
    let mut wanted: BTreeMap<String, Vec<Text>> = BTreeMap::new();
    for (name, file) in windows() {
        let found = translated(&fs::read_to_string(&file).unwrap());
        wanted.entry(name).or_default().extend(found);
    }
    let mut wrong = Vec::new();
    for (name, texts) in wanted.iter().filter(|(_, texts)| !texts.is_empty()) {
        let po = fs::read_to_string(folder.join(format!("{name}.po"))).expect(name);
        let mut entries = entries(&po);
        let known = entries.clone();
        for text in texts {
            let key = (text.context.clone(), text.source.clone());
            entries.remove(&key);
            let forms = if text.plural.is_empty() { 1 } else { 2 };
            let right = known.get(&key).is_some_and(|(plural, told)| {
                *plural == text.plural
                    && told.len() == forms
                    && told.iter().all(|t| !t.is_empty())
                    // One of a thing may do without its number.
                    && values(told.last().unwrap()) == values(&text.source)
            });
            if !right {
                wrong.push(format!("{name}.po lacks the English of {text:?}"));
            }
        }
        wrong.extend(
            entries
                .keys()
                .map(|key| format!("{name}.po has {key:?}, which no window shows")),
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_text_that_was_forgotten_is_found() {
    let code = r#"
import { A } from "a.slint";
// "Yorum"
Text { text: @tr("Aç") + "Kapat \{a ? "Işık" : @tr("power" => "Kıs")}"; }
Text { text: @tr("{n} ses" | "{n} ses" % n); commands: "M1 2L3 4"; font-family: "Geist"; }
"#;
    let forgotten: Vec<_> = texts(code)
        .into_iter()
        .filter(|(translated, text)| !translated && is_read(text))
        .map(|(_, text)| text)
        .collect();
    assert_eq!(
        forgotten,
        [r#"Kapat \{a ? "Işık" : @tr("power" => "Kıs")}"#, "Işık"]
    );
    let text = |context: &str, source: &str, plural: &str| Text {
        context: context.into(),
        source: source.into(),
        plural: plural.into(),
    };
    assert_eq!(
        translated(code),
        [
            text("", "Aç", ""),
            text("power", "Kıs", ""),
            text("", "{n} ses", "{n} ses")
        ]
    );
    assert_eq!(values("{} için {}"), values("{1} for {0}"));
    assert_ne!(values("{} için {}"), values("for {}"));
}
