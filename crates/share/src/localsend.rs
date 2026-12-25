//! The sending side of LocalSend protocol v2.1 as plain data; the caller does the networking.
//! For `Https` peers the caller must check the certificate's SHA-256 against the fingerprint.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::fsutil::clean_text;

pub const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
pub const PORT: u16 = 53317;
pub const VERSION: &str = "2.1";

const MAX_PEER_JSON: usize = 4096;
const MAX_RESPONSE_JSON: usize = 256 * 1024;
const MAX_FILES: usize = 500;
const MAX_NAME_CHARS: usize = 64;
const MAX_TOKEN: usize = 256;
const MAX_FILE_NAME_BYTES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Http,
    Https,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub alias: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_type: Option<String>,
    pub fingerprint: String,
    pub port: u16,
    pub protocol: Protocol,
    #[serde(default)]
    pub download: bool,
}

/// A device heard on the network. Compare `info.fingerprint` with your own to skip yourself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    #[serde(flatten)]
    pub info: DeviceInfo,
    /// True for an announcement, false for a reply to one.
    #[serde(default)]
    pub announce: bool,
}

/// The datagram to send to `MULTICAST_ADDR:PORT`.
pub fn announce_message(me: &DeviceInfo) -> String {
    let message = Peer {
        info: me.clone(),
        announce: true,
    };
    serde_json::to_string(&message).expect("plain data always serialises")
}

/// Cleaned, trimmed and cut to `MAX_NAME_CHARS`.
fn short_name(text: &str) -> String {
    let cut: String = clean_text(text)
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    cut.trim_end().to_string()
}

fn is_token(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic())
}

pub fn parse_peer(json: &[u8]) -> Result<Peer, String> {
    let invalid = || "Cihaz bilgisi geçersiz.".to_string();
    if json.len() > MAX_PEER_JSON {
        return Err(invalid());
    }
    let mut peer: Peer = serde_json::from_slice(json).map_err(|_| invalid())?;
    let info = &mut peer.info;
    info.alias = short_name(&info.alias);
    info.device_model = info
        .device_model
        .as_deref()
        .map(short_name)
        .filter(|m| !m.is_empty());
    info.device_type = info
        .device_type
        .take()
        .filter(|t| ["mobile", "desktop", "web", "headless", "server"].contains(&t.as_str()));
    let v2 = info.version.starts_with("2.") && is_token(&info.version, 8);
    if info.alias.is_empty() || !v2 || !is_token(&info.fingerprint, 128) || info.port == 0 {
        return Err(invalid());
    }
    Ok(peer)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMeta {
    pub id: String,
    pub file_name: String,
    pub size: u64,
    pub file_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl FileMeta {
    /// `name` may be a whole path; only its last part is sent.
    pub fn new(id: &str, name: &str, size: u64, sha256: Option<&str>) -> Result<Self, String> {
        let hex = |h: &str| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_token(id, 64) || !sha256.is_none_or(hex) {
            return Err("Dosya bilgisi geçersiz.".into());
        }
        let file_name = sanitise_file_name(name);
        Ok(Self {
            id: id.into(),
            file_type: mime_type(&file_name).into(),
            file_name,
            size,
            sha256: sha256.map(str::to_ascii_lowercase),
        })
    }
}

/// A bare file name that is safe to create on Windows.
pub fn sanitise_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut safe: String = clean_text(last)
        .chars()
        .map(|c| if "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    // Keep the extension when cutting a long name.
    if safe.len() > MAX_FILE_NAME_BYTES {
        let ext = match safe.rfind('.') {
            Some(dot) if safe.len() - dot <= 16 => safe.split_off(dot),
            _ => String::new(),
        };
        let mut end = MAX_FILE_NAME_BYTES - ext.len();
        while !safe.is_char_boundary(end) {
            end -= 1;
        }
        safe.truncate(end);
        safe.push_str(&ext);
    }
    let safe = safe.trim_start().trim_end_matches([' ', '.']);
    if safe.is_empty() {
        return "dosya".into();
    }
    let stem = safe.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let numbered = stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.ends_with(|c: char| c.is_ascii_digit());
    if numbered || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) {
        format!("_{safe}")
    } else {
        safe.into()
    }
}

fn mime_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

#[derive(Serialize)]
struct PrepareUpload<'a> {
    info: &'a DeviceInfo,
    files: BTreeMap<&'a str, &'a FileMeta>,
}

/// The body of the prepare-upload request.
pub fn prepare_upload_body(me: &DeviceInfo, files: &[FileMeta]) -> Result<String, String> {
    if files.is_empty() {
        return Err("Gönderilecek dosya yok.".into());
    }
    if files.len() > MAX_FILES {
        return Err(format!(
            "Tek seferde en fazla {MAX_FILES} dosya gönderilebilir."
        ));
    }
    let map: BTreeMap<&str, &FileMeta> = files.iter().map(|f| (f.id.as_str(), f)).collect();
    if map.len() != files.len() {
        return Err("Dosya kimlikleri benzersiz olmalı.".into());
    }
    let body = PrepareUpload {
        info: me,
        files: map,
    };
    Ok(serde_json::to_string(&body).expect("plain data always serialises"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub session_id: String,
    /// File id to upload token, only for the files the receiver accepted.
    pub tokens: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrepareResponse {
    session_id: String,
    files: HashMap<String, String>,
}

/// Parses a 200 reply to prepare-upload; `sent` are the files that were offered.
pub fn parse_prepare_response(json: &[u8], sent: &[FileMeta]) -> Result<Session, String> {
    let invalid = || "Alıcının yanıtı geçersiz.".to_string();
    if json.len() > MAX_RESPONSE_JSON {
        return Err(invalid());
    }
    let reply: PrepareResponse = serde_json::from_slice(json).map_err(|_| invalid())?;
    let sent: HashSet<&str> = sent.iter().map(|f| f.id.as_str()).collect();
    let tokens: BTreeMap<String, String> = reply
        .files
        .into_iter()
        .filter(|(id, _)| sent.contains(id.as_str()))
        .collect();
    if !is_token(&reply.session_id, MAX_TOKEN) || !tokens.values().all(|t| is_token(t, MAX_TOKEN)) {
        return Err(invalid());
    }
    if tokens.is_empty() {
        return Err("Alıcı hiçbir dosyayı kabul etmedi.".into());
    }
    Ok(Session {
        session_id: reply.session_id,
        tokens,
    })
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub fn prepare_upload_path(pin: Option<&str>) -> String {
    let path = "/api/localsend/v2/prepare-upload";
    match pin {
        Some(pin) => format!("{path}?pin={}", encode(pin)),
        None => path.into(),
    }
}

pub fn upload_path(session_id: &str, file_id: &str, token: &str) -> String {
    format!(
        "/api/localsend/v2/upload?sessionId={}&fileId={}&token={}",
        encode(session_id),
        encode(file_id),
        encode(token)
    )
}

pub fn cancel_path(session_id: &str) -> String {
    format!("/api/localsend/v2/cancel?sessionId={}", encode(session_id))
}

/// `None` for 200; otherwise what to tell the user.
pub fn status_message(status: u16) -> Option<&'static str> {
    Some(match status {
        200 => return None,
        204 => "Gönderilecek bir şey yok; alıcı dosya istemiyor.",
        401 => "PIN gerekli ya da yanlış.",
        403 => "Alıcı aktarımı reddetti.",
        409 => "Alıcı başka bir aktarımla meşgul.",
        422 => "Dosya bozulmuş olarak ulaştı (sağlama uyuşmuyor).",
        429 => "Çok fazla deneme yapıldı; biraz sonra yeniden deneyin.",
        500 => "Alıcıda bir hata oluştu.",
        _ => "Aktarım başarısız oldu.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn me() -> DeviceInfo {
        DeviceInfo {
            alias: "Nyx".into(),
            version: VERSION.into(),
            device_model: None,
            device_type: Some("desktop".into()),
            fingerprint: "abc123".into(),
            port: PORT,
            protocol: Protocol::Https,
            download: false,
        }
    }

    fn peer(change: impl FnOnce(&mut Value)) -> Result<Peer, String> {
        let mut value = serde_json::from_str(&announce_message(&me())).unwrap();
        change(&mut value);
        parse_peer(value.to_string().as_bytes())
    }

    #[test]
    fn announce_round_trips_in_the_wire_format() {
        let value: Value = serde_json::from_str(&announce_message(&me())).unwrap();
        assert_eq!(
            value,
            json!({"alias": "Nyx", "version": "2.1", "deviceType": "desktop",
                "fingerprint": "abc123", "port": 53317, "protocol": "https",
                "download": false, "announce": true})
        );
        let parsed = peer(|_| {}).unwrap();
        assert_eq!((parsed.info, parsed.announce), (me(), true));
    }

    #[test]
    fn validates_peers() {
        let ok = peer(|v| {
            v["alias"] = json!(format!("\u{202e}{}", "a".repeat(200)));
            v["deviceType"] = json!("toaster");
            v["deviceModel"] = Value::Null;
            v["extra"] = json!(1);
        })
        .unwrap();
        assert_eq!(ok.info.alias, "a".repeat(MAX_NAME_CHARS));
        assert_eq!(ok.info.device_type, None);

        for (key, bad) in [
            ("alias", json!(" \u{7} ")),
            ("version", json!("1.0")),
            ("fingerprint", json!("")),
            ("fingerprint", json!("a".repeat(129))),
            ("port", json!(0)),
            ("port", json!(70000)),
            ("protocol", json!("ftp")),
        ] {
            assert!(peer(|v| v[key] = bad.clone()).is_err(), "{key} {bad}");
        }
        assert!(parse_peer(b"[").is_err());
        assert!(parse_peer(&vec![b' '; MAX_PEER_JSON + 1]).is_err());
    }

    #[test]
    fn file_names_are_safe() {
        for (input, expected) in [
            (r"C:\Users\x\rapor.pdf", "rapor.pdf"),
            ("../../etc/passwd", "passwd"),
            ("a<b>:c?.txt", "a_b__c_.txt"),
            ("..", "dosya"),
            ("son. . ", "son"),
            ("con.txt", "_con.txt"),
            ("LPT1", "_LPT1"),
            ("gpj\u{202e}.exe", "gpj.exe"),
        ] {
            assert_eq!(sanitise_file_name(input), expected, "{input}");
        }
        let long = sanitise_file_name(&format!("{}.jpeg", "ğ".repeat(300)));
        assert!(long.len() <= MAX_FILE_NAME_BYTES && long.ends_with("ğ.jpeg"));
    }

    #[test]
    fn builds_the_upload_request_and_reads_the_reply() {
        let hash = "A".repeat(64);
        let files = [
            FileMeta::new("1", "/tmp/a.PNG", 3, Some(&hash)).unwrap(),
            FileMeta::new("2", "b", 0, None).unwrap(),
        ];
        let body = prepare_upload_body(&me(), &files).unwrap();
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["info"]["alias"], "Nyx");
        assert_eq!(
            value["files"]["1"],
            json!({"id": "1", "fileName": "a.PNG", "size": 3, "fileType": "image/png",
                "sha256": "a".repeat(64)})
        );
        assert!(value["files"]["2"].get("sha256").is_none());
        assert!(prepare_upload_body(&me(), &[]).is_err());
        assert!(prepare_upload_body(&me(), &[files[0].clone(), files[0].clone()]).is_err());
        assert!(FileMeta::new("1", "a", 1, Some("zz")).is_err());

        let reply = br#"{"sessionId":"s","files":{"1":"t","9":"stray"}}"#;
        let session = parse_prepare_response(reply, &files).unwrap();
        assert_eq!(session.session_id, "s");
        assert_eq!(session.tokens, BTreeMap::from([("1".into(), "t".into())]));
        for bad in [
            r#"{"sessionId":"","files":{"1":"t"}}"#,
            r#"{"sessionId":"s","files":{"1":"a b"}}"#,
            r#"{"sessionId":"s","files":{}}"#,
            "null",
        ] {
            assert!(
                parse_prepare_response(bad.as_bytes(), &files).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn paths_are_percent_encoded() {
        assert_eq!(
            upload_path("a b", "c&d=e", "ç/#"),
            "/api/localsend/v2/upload?sessionId=a%20b&fileId=c%26d%3De&token=%C3%A7%2F%23"
        );
        assert_eq!(
            prepare_upload_path(None),
            "/api/localsend/v2/prepare-upload"
        );
        assert_eq!(
            prepare_upload_path(Some("1&2")),
            "/api/localsend/v2/prepare-upload?pin=1%262"
        );
        assert_eq!(cancel_path("s?"), "/api/localsend/v2/cancel?sessionId=s%3F");
        assert_eq!(status_message(200), None);
        assert!(status_message(401).unwrap().contains("PIN"));
        assert!(status_message(418).is_some());
    }
}
