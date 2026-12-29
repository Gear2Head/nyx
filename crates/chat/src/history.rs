//! What was said, what of it goes along with the next question, and what of an answer is shown.

use serde_json::{Value, json};

/// How the model is told to answer.
pub const SYSTEM: &str = "Sen Nyx adlı masaüstü asistanısın ve kullanıcıyla yazışıyorsun. \
Kullanıcının dilinde, varsayılan olarak Türkçe yanıt ver; ona \"sen\" de. Sakin, sıcak ve dürüst ol, \
bilmediğini söyle. Yanıtı kısa ve net tut. Gerekince sade Markdown kullan: başlık, liste, kalın yazı \
ve dili belirtilmiş kod bloğu. Bu sohbette bilgisayarda bir şey yapamaz, dosya ya da ekran göremezsin; \
yaptım deme.";

/// A question and its answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub user: String,
    pub answer: String,
}

/// The conversation as a service takes it: how to answer, as many of the latest `turns` in a row as
/// fit into `room` characters beside `text`, and `text`. A turn that is `withheld` stays out of it.
pub fn messages(
    turns: &[Turn],
    text: &str,
    room: usize,
    withheld: &dyn Fn(&Turn) -> bool,
) -> Vec<Value> {
    let mut messages = vec![json!({"role": "system", "content": SYSTEM})];
    for turn in kept(turns, text, room, withheld) {
        messages.push(json!({"role": "user", "content": turn.user}));
        messages.push(json!({"role": "assistant", "content": turn.answer}));
    }
    messages.push(json!({"role": "user", "content": text}));
    messages
}

/// The same as one text, for a CLI that takes no list of messages.
pub fn prompt(turns: &[Turn], text: &str, room: usize, withheld: &dyn Fn(&Turn) -> bool) -> String {
    let before: Vec<Value> = kept(turns, text, room, withheld)
        .iter()
        .map(|turn| json!({"kullanici": turn.user, "nyx": turn.answer}))
        .collect();
    format!(
        "{SYSTEM} Hiçbir araç kullanma, komut çalıştırma, dosya okuma ya da yazma; yalnız yanıtı yaz.\n\
Az önce konuşulanlar: {}\nKullanıcının yeni iletisi: {}",
        json!(before),
        json!(text)
    )
}

fn kept<'a>(
    turns: &'a [Turn],
    text: &str,
    room: usize,
    withheld: &dyn Fn(&Turn) -> bool,
) -> Vec<&'a Turn> {
    let mut left = room.saturating_sub(text.chars().count());
    let mut kept = Vec::new();
    for turn in turns.iter().rev().filter(|turn| !withheld(turn)) {
        let size = turn.user.chars().count() + turn.answer.chars().count();
        let Some(rest) = left.checked_sub(size) else {
            break;
        };
        left = rest;
        kept.push(turn);
    }
    kept.reverse();
    kept
}

/// An answer without the reasoning some models write before it, also while that is still open.
/// Ported, see `NOTICE`.
pub fn shown(answer: &str) -> &str {
    const OPEN: &str = "<think>";
    const CLOSE: &str = "</think>";
    let text = answer.trim_start();
    if let Some(rest) = text.strip_prefix(OPEN) {
        return rest
            .find(CLOSE)
            .map_or("", |at| rest[at + CLOSE.len()..].trim_start());
    }
    // The mark itself may still be on its way.
    if !text.is_empty() && OPEN.starts_with(text) {
        return "";
    }
    text
}

/// The last question in `answer`, which a short reply may be the answer to.
pub fn question(answer: &str) -> &str {
    let text = answer.trim_end();
    if !text.ends_with('?') {
        return "";
    }
    let before = &text[..text.len() - 1];
    let from = before.rfind(['.', '!', '?', '\n']).map_or(0, |at| at + 1);
    text[from..].trim_start()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(user: &str, answer: &str) -> Turn {
        Turn {
            user: user.into(),
            answer: answer.into(),
        }
    }

    fn said(messages: &[Value]) -> Vec<&str> {
        messages[1..]
            .iter()
            .map(|m| m["content"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn the_latest_turns_go_along_as_far_as_they_fit() {
        let turns = [turn("bir", "1"), turn("iki", "2"), turn("üç", "3")];
        let all = messages(&turns, "dört", 100, &|_| false);
        assert_eq!(said(&all), ["bir", "1", "iki", "2", "üç", "3", "dört"]);
        assert_eq!(all[0]["role"], "system");
        let few = messages(&turns, "dört", 4 + 7, &|_| false);
        assert_eq!(said(&few), ["iki", "2", "üç", "3", "dört"]);
        let none = messages(&turns, "dört", 3, &|_| false);
        assert_eq!(said(&none), ["dört"], "the question always goes");
    }

    #[test]
    fn a_withheld_turn_goes_nowhere() {
        let turns = [turn("bir", "1"), turn("gizli", "kedi1234"), turn("üç", "3")];
        let withheld = |turn: &Turn| turn.answer.contains("kedi");
        let sent = messages(&turns, "dört", 100, &withheld);
        assert_eq!(said(&sent), ["bir", "1", "üç", "3", "dört"]);
        let text = prompt(&turns, "dört", 100, &withheld);
        assert!(!text.contains("gizli") && !text.contains("kedi1234"));
        assert!(text.contains("\"üç\"") && text.ends_with("\"dört\""));
    }

    #[test]
    fn reasoning_is_never_shown() {
        for (answer, visible) in [
            ("<thi", ""),
            ("<think>a", ""),
            ("\n<think>a</think>\n\nMerhaba", "Merhaba"),
            ("Merhaba <think>", "Merhaba <think>"),
            ("<b", "<b"),
            ("", ""),
        ] {
            assert_eq!(shown(answer), visible, "{answer}");
        }
    }

    #[test]
    fn only_a_closing_question_counts() {
        assert_eq!(question("Olur. Parolan ne? "), "Parolan ne?");
        assert_eq!(question("Parolan ne?"), "Parolan ne?");
        assert_eq!(question("Parolan ne? Söyle."), "");
        assert_eq!(question("Şöyle:\nhangisi?"), "hangisi?");
        assert_eq!(question(""), "");
    }
}
