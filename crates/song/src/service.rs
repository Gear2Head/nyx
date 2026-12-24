//! One question to Shazam's service, which has no public interface: it may change or refuse at any
//! time. Only the signature, its length, the clock and random numbers go there.

use std::time::{SystemTime, UNIX_EPOCH};

use nyx_http::Response;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

use crate::{Error, Song};

const HOST: &str = "amp.shazam.com";
const MAX_ANSWER: usize = 512 * 1024;
const MAX_NAME: usize = 200;

#[derive(Deserialize)]
struct Answer {
    /// Always there, and empty when the song is not known.
    matches: Vec<IgnoredAny>,
    track: Option<Track>,
}

#[derive(Deserialize)]
struct Track {
    title: String,
    /// The artist.
    subtitle: String,
    key: Option<String>,
}

/// `None` when the service does not know the sound.
pub fn ask(signature: &[u8], millis: u32) -> Result<Option<Song>, Error> {
    // Both would name the installation and the question; new ones each time tie nothing together.
    let path = format!(
        "/discovery/v5/en/US/mac/-/tag/{}/{}?sync=true&webv3=true&sampling=true&connected=&sharehub=false&hidelb=true",
        uuid()?,
        uuid()?
    );
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_millis() as u64);
    let body = json!({
        "signature": {
            "uri": format!("data:audio/vnd.shazam.sig;base64,{}", base64(signature)),
            "samplems": millis,
        },
        "timestamp": now,
        "timezone": "Etc/UTC",
        "context": {},
        "geolocation": {},
    })
    .to_string();
    let headers = "Content-Type: application/json\r\nAccept: application/json\r\n";
    match nyx_http::https("POST", HOST, &path, headers, body.as_bytes(), MAX_ANSWER) {
        Ok(response) => read(&response),
        Err(why) if why == nyx_http::TOO_BIG => Err(Error::Changed),
        Err(_) => Err(Error::Offline),
    }
}

fn read(response: &Response) -> Result<Option<Song>, Error> {
    if response.status != 200 {
        return Err(Error::Refused(response.status));
    }
    let answer: Answer = serde_json::from_slice(&response.body).map_err(|_| Error::Changed)?;
    let Some(track) = answer.track else {
        // A match without its track is an answer this code does not know.
        return if answer.matches.is_empty() {
            Ok(None)
        } else {
            Err(Error::Changed)
        };
    };
    let (title, artist) = (clean(&track.title), clean(&track.subtitle));
    if title.is_empty() || artist.is_empty() {
        return Err(Error::Changed);
    }
    // Built here, so the answer cannot name another site.
    let link = track
        .key
        .filter(|key| (1..=20).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_digit()))
        .map(|key| format!("https://www.shazam.com/track/{key}"));
    Ok(Some(Song {
        title,
        artist,
        link,
    }))
}

/// One line of at most [`MAX_NAME`] characters, without the invisible ones that reorder text.
fn clean(text: &str) -> String {
    let shown: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{61C}' | '\u{FEFF}'))
        .take(MAX_NAME)
        .collect();
    shown.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn uuid() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    // SAFETY: the buffer lives through the call.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|e| Error::System(e.message()))?;
    // Version 4, variant 1.
    let n = u128::from_be_bytes(bytes) & !(0xF << 76 | 0b11 << 62) | 4 << 76 | 0b10 << 62;
    Ok(format!(
        "{:08X}-{:04X}-{:04X}-{:04X}-{:012X}",
        n >> 96,
        n >> 80 & 0xFFFF,
        n >> 64 & 0xFFFF,
        n >> 48 & 0xFFFF,
        n & 0xFFFF_FFFF_FFFF
    ))
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                TABLE[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, body: &str) -> Result<Option<Song>, Error> {
        read(&Response {
            status,
            retry_after: None,
            body: body.into(),
        })
    }

    fn track(track: serde_json::Value) -> Result<Option<Song>, Error> {
        answer(
            200,
            &json!({"matches": [{"id": "1"}], "track": track}).to_string(),
        )
    }

    #[test]
    fn a_good_answer_gives_the_song() {
        let song = track(
            json!({"key": "4711", "title": "Gülpembe", "subtitle": "Barış Manço", "hub": {}}),
        );
        let expected = Song {
            title: "Gülpembe".into(),
            artist: "Barış Manço".into(),
            link: Some("https://www.shazam.com/track/4711".into()),
        };
        assert_eq!(song, Ok(Some(expected)));
    }

    #[test]
    fn an_unknown_song_is_not_an_error() {
        assert_eq!(answer(200, r#"{"matches": [], "tagid": "X"}"#), Ok(None));
    }

    #[test]
    fn refusals_and_strange_answers_are_told_apart() {
        for status in [204, 302, 401, 403, 429, 500] {
            assert_eq!(answer(status, "{}"), Err(Error::Refused(status)));
        }
        for body in [
            "",
            "{}",
            "[]",
            "<html>",
            r#"{"matches": [{"id": "1"}]}"#,
            r#"{"matches": 3}"#,
            r#"{"matches": [], "track": {"title": 1, "subtitle": "a"}}"#,
            r#"{"matches": [], "track": {"title": "a"}}"#,
            r#"{"matches": [], "track": {"title": "\n\u202e", "subtitle": "a"}}"#,
        ] {
            assert_eq!(answer(200, body), Err(Error::Changed), "{body}");
        }
        let deep = "[".repeat(100_000);
        assert_eq!(answer(200, &deep), Err(Error::Changed));
    }

    #[test]
    fn hostile_text_and_links_are_disarmed() {
        for key in ["", "1/../../x", "1?x=1", "@evil.com", "１", &"1".repeat(21)] {
            let song = track(json!({"key": key, "title": "a", "subtitle": "b"}));
            assert_eq!(song.unwrap().unwrap().link, None, "{key}");
        }
        let song = track(json!({
            "title": format!(" a\r\n\tb\u{0}\u{202E}c\u{1b}[31m {}", "x".repeat(100_000)),
            "subtitle": "ş".repeat(1000),
        }));
        let song = song.unwrap().unwrap();
        assert!(song.title.starts_with("a b c [31m xx") && song.title.len() <= MAX_NAME);
        assert_eq!(song.artist, "ş".repeat(MAX_NAME));
    }

    #[test]
    fn ids_are_random_and_well_formed() {
        let id = uuid().unwrap();
        assert_ne!(id, uuid().unwrap());
        let parts: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(parts, [8, 4, 4, 4, 12]);
        assert_eq!(id.as_bytes()[14], b'4');
        assert!(b"89AB".contains(&id.as_bytes()[19]));
    }

    #[test]
    fn base64_matches_the_standard() {
        for (raw, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
            assert_eq!(base64(raw.as_bytes()), encoded);
        }
    }
}
