//! A streamed chat completion, read as its bytes arrive in pieces of any size. At most one line of
//! it is held.

use serde_json::Value;

/// The longest line of a streamed answer, and the whole of it with its framing.
const MAX_LINE: usize = 1 << 20;
pub const MAX_STREAM: usize = 8 << 20;

/// How an answer ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    /// A limit cut it.
    Cut,
    /// The user or a newer question stopped it.
    Stopped,
}

#[derive(Default)]
pub struct Events {
    line: Vec<u8>,
    total: usize,
    /// The model said how it ended; only the closing mark is missing.
    finished: Option<End>,
}

impl Events {
    /// Takes the next bytes of the body and hands each piece of the answer to `on_text`, until that
    /// answers `false`. How the answer ended, once it has.
    pub fn push(
        &mut self,
        bytes: &[u8],
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Option<End>, String> {
        self.total += bytes.len();
        if self.total > MAX_STREAM {
            return Err("Yanıt çok büyük.".into());
        }
        for &byte in bytes {
            if byte != b'\n' {
                if self.line.len() >= MAX_LINE {
                    return Err("Yanıtta çok uzun bir satır var.".into());
                }
                self.line.push(byte);
                continue;
            }
            let line = std::mem::take(&mut self.line);
            if let Some(end) = self.event(&line, on_text)? {
                return Ok(Some(end));
            }
        }
        Ok(None)
    }

    fn event(
        &mut self,
        line: &[u8],
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Option<End>, String> {
        const BROKEN: &str = "Sunucunun yanıtı okunamadı.";
        let line = std::str::from_utf8(line).map_err(|_| BROKEN)?;
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            // Blank lines between events, comments that keep the line open, and other fields.
            return Ok(None);
        };
        if data == "[DONE]" {
            return Ok(Some(self.finished.unwrap_or(End::Done)));
        }
        let value: Value = serde_json::from_str(data).map_err(|_| BROKEN)?;
        if !value["error"].is_null() {
            // What it says is the server's own text and may repeat the key.
            return Err("Sunucu yanıtın ortasında hata verdi.".into());
        }
        let choice = &value["choices"][0];
        if let Some(text) = choice["delta"]["content"].as_str()
            && !text.is_empty()
            && !on_text(text)
        {
            return Ok(Some(End::Stopped));
        }
        match choice["finish_reason"].as_str() {
            Some("length") => self.finished = Some(End::Cut),
            Some(_) => self.finished = Some(End::Done),
            None => {}
        }
        Ok(None)
    }

    /// The connection ended: well, if the model had said that it was finished.
    /// A last line without its line end still counts.
    pub fn closed(&mut self, on_text: &mut dyn FnMut(&str) -> bool) -> Result<End, String> {
        let line = std::mem::take(&mut self.line);
        match self.event(&line, on_text) {
            Ok(Some(end)) => return Ok(end),
            Err(why) if self.finished.is_none() => return Err(why),
            _ => {}
        }
        self.finished
            .ok_or_else(|| "Bağlantı yanıt bitmeden koptu.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `body` in pieces of `size` bytes: the text and how it ended.
    fn read(body: &str, size: usize) -> (String, Result<Option<End>, String>) {
        let mut events = Events::default();
        let mut text = String::new();
        for piece in body.as_bytes().chunks(size) {
            match events.push(piece, &mut |part| {
                text.push_str(part);
                true
            }) {
                Ok(None) => {}
                end => return (text, end),
            }
        }
        (text, Ok(None))
    }

    const BODY: &str = ": keep\r\n\r\ndata: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"Işı\"}}]}\r\n\r\ndata:{\"choices\":[{\"delta\":{\"content\":\"ğım\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

    #[test]
    fn pieces_of_any_size_give_the_same_text() {
        for size in [1, 2, 3, 7, 4096] {
            assert_eq!(read(BODY, size), ("Işığım".into(), Ok(Some(End::Done))));
        }
    }

    #[test]
    fn a_cut_answer_says_so() {
        let body = BODY.replace("\"stop\"", "\"length\"");
        assert_eq!(read(&body, 9).1, Ok(Some(End::Cut)));
    }

    #[test]
    fn an_error_is_told_without_the_words_of_the_server() {
        let body = "data: {\"error\":{\"message\":\"bad key sk-123\"}}\n";
        let why = read(body, 5).1.unwrap_err();
        assert!(!why.contains("sk-123"), "{why}");
        assert!(read("data: {broken\n", 5).1.is_err());
        assert!(read("data: \u{0}\n", 5).1.is_err());
    }

    #[test]
    fn a_connection_that_ends_early_is_no_whole_answer() {
        let mut events = Events::default();
        let half = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n";
        assert_eq!(events.push(half.as_bytes(), &mut |_| true), Ok(None));
        assert!(events.closed(&mut |_| true).is_err());
        let end = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n";
        assert_eq!(events.push(end.as_bytes(), &mut |_| true), Ok(None));
        assert_eq!(
            events.closed(&mut |_| true),
            Ok(End::Done),
            "some leave [DONE] out"
        );
    }

    #[test]
    fn a_last_line_without_its_end_is_not_lost() {
        let mut events = Events::default();
        let last =
            "data: {\"choices\":[{\"delta\":{\"content\":\"son\"},\"finish_reason\":\"stop\"}]}";
        assert_eq!(events.push(last.as_bytes(), &mut |_| true), Ok(None));
        let mut text = String::new();
        let end = events.closed(&mut |part| {
            text.push_str(part);
            true
        });
        assert_eq!((text.as_str(), end), ("son", Ok(End::Done)));
    }

    #[test]
    fn the_reader_can_stop_it_and_an_endless_line_ends() {
        let mut events = Events::default();
        assert_eq!(
            events.push(BODY.as_bytes(), &mut |_| false),
            Ok(Some(End::Stopped))
        );
        let mut events = Events::default();
        assert!(
            events
                .push(&vec![b'a'; MAX_LINE + 1], &mut |_| true)
                .is_err()
        );
    }
}
