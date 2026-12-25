//! Sending files to another device with LocalSend's protocol, version 2: find who is there, ask
//! the chosen one, which its own user confirms or protects with a PIN, then upload. Nyx only
//! sends; it receives nothing.

use std::{
    collections::hash_map::RandomState,
    fs::File,
    hash::BuildHasher,
    net::{IpAddr, Ipv4Addr, UdpSocket},
    path::PathBuf,
    time::{Duration, Instant},
};

use nyx_http::lan;
use nyx_share::localsend::{self, DeviceInfo, FileMeta, MULTICAST_ADDR, PORT, Protocol};

/// How long answers to the announcement are collected.
const LISTEN: Duration = Duration::from_secs(3);
const MAX_PEERS: usize = 8;
/// The largest answer read from a peer.
const MAX_ANSWER: usize = 64 << 10;

/// A receiver that answered.
#[derive(Clone, Debug)]
pub struct Receiver {
    pub addr: Ipv4Addr,
    pub info: DeviceInfo,
}

/// How a send failed; a PIN can be tried again with the same receiver.
#[derive(Debug, PartialEq)]
pub enum Failed {
    Pin,
    Other(String),
}

fn me() -> DeviceInfo {
    // Only to tell our own announcement apart; it names no certificate.
    let random = RandomState::new().hash_one(Instant::now());
    DeviceInfo {
        alias: "Nyx".into(),
        version: localsend::VERSION.into(),
        device_model: Some("Windows".into()),
        device_type: Some("desktop".into()),
        fingerprint: format!("{random:016x}"),
        port: PORT,
        protocol: Protocol::Http,
        download: false,
    }
}

/// Announces and collects who answers. Blocks for [`LISTEN`].
pub fn discover() -> Result<Vec<Receiver>, String> {
    crate::gate::pass("localsend")?;
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).map_err(|e| {
        format!("53317 portu açılamadı ({e}); bu bilgisayarda LocalSend açıksa kapat")
    })?;
    let failed = |e: std::io::Error| format!("Ağ aranamadı: {e}");
    socket
        .join_multicast_v4(&MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED)
        .map_err(failed)?;
    let me = me();
    let message = localsend::announce_message(&me);
    socket
        .send_to(message.as_bytes(), (MULTICAST_ADDR, PORT))
        .map_err(failed)?;
    let until = Instant::now() + LISTEN;
    let mut found: Vec<Receiver> = Vec::new();
    let mut buffer = [0u8; 4096];
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        socket
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .map_err(failed)?;
        let Ok((length, from)) = socket.recv_from(&mut buffer) else {
            break;
        };
        let IpAddr::V4(addr) = from.ip() else {
            continue;
        };
        let Ok(peer) = localsend::parse_peer(&buffer[..length]) else {
            continue;
        };
        if !lan::local(addr)
            || peer.info.fingerprint == me.fingerprint
            || found.len() >= MAX_PEERS
            || found.iter().any(|r| r.addr == addr)
        {
            continue;
        }
        found.push(Receiver {
            addr,
            info: peer.info,
        });
    }
    Ok(found)
}

fn call(
    receiver: &Receiver,
    path: &str,
    content_type: &str,
    length: u64,
    body: &mut dyn std::io::Read,
    sent: &mut dyn FnMut(u64) -> bool,
) -> Result<(u16, Vec<u8>), Failed> {
    let peer = lan::Peer {
        addr: receiver.addr,
        port: receiver.info.port,
        fingerprint: (receiver.info.protocol == Protocol::Https)
            .then_some(receiver.info.fingerprint.as_str()),
    };
    lan::post(peer, path, content_type, length, body, MAX_ANSWER, sent)
        .map_err(|e| Failed::Other(format!("Gönderilemedi: {e}")))
}

fn status(code: u16) -> Result<(), Failed> {
    match localsend::status_message(code) {
        None => Ok(()),
        Some(_) if code == 401 => Err(Failed::Pin),
        Some(why) => Err(Failed::Other(why.into())),
    }
}

/// What the receiver took of `files`. One that takes none, also with a 204, is no success.
fn accepted(code: u16, answer: &[u8], files: &[FileMeta]) -> Result<localsend::Session, Failed> {
    status(code)?;
    localsend::parse_prepare_response(answer, files).map_err(Failed::Other)
}

/// Sends `paths` to `receiver` and answers how many went. `progress` hears the share sent, 0 to
/// 1. Blocks, for as long as the other side takes to accept.
pub fn send(
    receiver: &Receiver,
    paths: &[PathBuf],
    pin: Option<&str>,
    progress: &mut dyn FnMut(f32),
) -> Result<usize, Failed> {
    crate::gate::pass("localsend").map_err(Failed::Other)?;
    let mut files = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let name = path.file_name().and_then(|n| n.to_str());
        let size = path
            .metadata()
            .map_err(|e| Failed::Other(format!("Dosya okunamadı: {e}")))?
            .len();
        let file = FileMeta::new(&format!("f{i}"), name.unwrap_or("dosya"), size, None)
            .map_err(Failed::Other)?;
        files.push(file);
    }
    let request = localsend::prepare_upload_body(&me(), &files).map_err(Failed::Other)?;
    let (code, answer) = call(
        receiver,
        &localsend::prepare_upload_path(pin),
        "application/json",
        request.len() as u64,
        &mut request.as_bytes(),
        &mut |_| true,
    )?;
    let session = accepted(code, &answer, &files)?;
    let total: u64 = files.iter().map(|f| f.size).sum::<u64>().max(1);
    let mut before = 0u64;
    let mut count = 0;
    for (file, path) in files.iter().zip(paths) {
        // The receiver may take only some of them.
        let Some(token) = session.tokens.get(&file.id) else {
            continue;
        };
        let mut body =
            File::open(path).map_err(|e| Failed::Other(format!("Dosya okunamadı: {e}")))?;
        let (code, _) = call(
            receiver,
            &localsend::upload_path(&session.session_id, &file.id, token),
            "application/octet-stream",
            file.size,
            &mut body,
            &mut |done| {
                progress((before + done) as f32 / total as f32);
                true
            },
        )?;
        status(code)?;
        before += file.size;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_that_takes_nothing_is_no_success() {
        assert!(matches!(accepted(204, b"", &[]), Err(Failed::Other(_))));
        assert!(matches!(accepted(401, b"", &[]), Err(Failed::Pin)));
    }
}
