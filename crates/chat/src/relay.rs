//! The output of the Claude CLI in its streaming JSON format, a line for each event.

use serde_json::Value;

/// The longest line; the closing one repeats the whole answer.
const MAX_LINE: usize = 4 << 20;

#[derive(Default)]
pub struct Lines {
    line: Vec<u8>,
    /// The line being read is over [`MAX_LINE`] and is left out.
    over: bool,
}

/// What one event says of the answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Text(String),
    /// The whole answer, at the end.
    Whole(String),
    /// The run failed.
    Failed,
}

impl Lines {
    /// The events that `bytes` complete.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                let line = std::mem::take(&mut self.line);
                if !std::mem::take(&mut self.over) {
                    events.extend(event(&line));
                }
            } else if self.line.len() < MAX_LINE {
                self.line.push(byte);
            } else {
                self.over = true;
            }
        }
        events
    }
}

fn event(line: &[u8]) -> Option<Event> {
    let value: Value = serde_json::from_slice(line).ok()?;
    match value["type"].as_str()? {
        "stream_event" => {
            let delta = &value["event"]["delta"];
            (delta["type"] == "text_delta")
                .then(|| delta["text"].as_str().map(|text| Event::Text(text.into())))
                .flatten()
        }
        "result" if value["is_error"] == true => Some(Event::Failed),
        "result" => value["result"]
            .as_str()
            .map(|text| Event::Whole(text.into())),
        _ => None,
    }
}

/// The whole answer in `output`; `None` when the run told of none or failed.
pub fn answer(output: &str) -> Option<String> {
    let mut lines = Lines::default();
    let mut events = lines.push(output.as_bytes());
    events.extend(lines.push(b"\n"));
    match events.pop()? {
        Event::Whole(text) => Some(text).filter(|text| !text.trim().is_empty()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = r#"{"type":"system","subtype":"init"}
{"type":"stream_event","event":{"type":"message_start"}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hm"}}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Mer"}}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"haba"}}}
not json
{"type":"result","subtype":"success","is_error":false,"result":"Merhaba"}"#;

    #[test]
    fn the_text_comes_in_pieces_and_whole_at_the_end() {
        for size in [1, 10, 4096] {
            let mut lines = Lines::default();
            let mut events = Vec::new();
            for piece in OUTPUT.as_bytes().chunks(size) {
                events.extend(lines.push(piece));
            }
            assert_eq!(
                events,
                [Event::Text("Mer".into()), Event::Text("haba".into())]
            );
        }
        assert_eq!(answer(OUTPUT).as_deref(), Some("Merhaba"));
    }

    #[test]
    fn a_failed_or_empty_run_has_no_answer() {
        assert_eq!(
            answer(r#"{"type":"result","is_error":true,"result":"x"}"#),
            None
        );
        assert_eq!(
            answer(r#"{"type":"result","is_error":false,"result":" "}"#),
            None
        );
        assert_eq!(answer(""), None);
    }
}
