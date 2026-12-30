//! The loopback endpoint and its caller. Both sides prove they hold the per-install token,
//! which is never sent: a program that only took over the port learns nothing and cannot
//! answer for Nyx. The port is part of every proof, so a relay through another port fails.
//!
//! One exchange, a JSON object per line: the caller's nonce; the server's nonce and proof;
//! the caller's proof and request; the server's proof and reply.

use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const TOKEN_FILE: &str = "agent-token";
const PORT_FILE: &str = "agent-port";
/// The largest line either side reads.
const MAX_LINE: u64 = 1 << 20;
const MAX_HELLO: u64 = 256;
const MAX_NONCE: usize = 128;
const QUICK: Duration = Duration::from_secs(2);
const MAX_CALLERS: usize = 16;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn random() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(hex(&bytes))
}

/// HMAC-SHA-256 (RFC 2104).
fn hmac(key: &[u8], message: &[u8]) -> String {
    let mut block = [0u8; 64];
    if key.len() > block.len() {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |x: u8| block.map(|b| b ^ x);
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(message);
    let outer = Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner.finalize());
    hex(&outer.finalize())
}

/// The proof of `side` over everything it vouches for. `parts` hold no line break.
fn proof(token: &str, side: &str, parts: &[&str]) -> String {
    hmac(
        token.as_bytes(),
        format!("{side}\n{}", parts.join("\n")).as_bytes(),
    )
}

/// Equality that takes the same time wherever the strings differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// One line of at most `limit` bytes that is whole within `wait`, however slowly it trickles in.
fn read(reader: &mut BufReader<TcpStream>, limit: u64, wait: Duration) -> io::Result<Value> {
    let started = Instant::now();
    let mut line = Vec::new();
    while line.last() != Some(&b'\n') {
        let left = wait.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        reader.get_ref().set_read_timeout(Some(left))?;
        let bytes = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let take = bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |at| at + 1);
        if take == 0 || (line.len() + take) as u64 > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        line.extend_from_slice(&bytes[..take]);
        reader.consume(take);
    }
    serde_json::from_slice(&line).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn write(stream: &mut impl Write, value: &Value) -> io::Result<()> {
    stream.write_all(format!("{value}\n").as_bytes())
}

fn text<'a>(value: &'a Value, key: &str) -> io::Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// The other side's nonce. It goes into a proof line by line, so only short hex passes.
fn nonce(hello: &Value) -> io::Result<&str> {
    let nonce = text(hello, "nonce")?;
    let hex = !nonce.is_empty() && nonce.bytes().all(|b| b.is_ascii_hexdigit());
    (hex && nonce.len() <= MAX_NONCE)
        .then_some(nonce)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// This install's token in `dir`, made on the first use.
pub fn token(dir: &Path) -> io::Result<String> {
    let path = dir.join(TOKEN_FILE);
    if let Ok(token) = fs::read_to_string(&path)
        && token.len() == 64
    {
        return Ok(token);
    }
    fs::create_dir_all(dir)?;
    let token = random()?;
    fs::write(&path, &token)?;
    Ok(token)
}

/// The caller's side of a connection, to see whether it still waits.
pub struct Caller(TcpStream);

impl Caller {
    pub fn gone(&self) -> bool {
        let mut byte = [0u8];
        if self.0.set_nonblocking(true).is_err() {
            return true;
        }
        let gone = match self.0.peek(&mut byte) {
            // It sends nothing more, so bytes are as wrong as the end.
            Ok(_) => true,
            Err(e) => e.kind() != io::ErrorKind::WouldBlock,
        };
        gone || self.0.set_nonblocking(false).is_err()
    }
}

/// Listens on a free loopback port and records it in `dir`. `handle` runs on a thread of its
/// own for each caller that proved itself; `None` is "no decision".
pub fn serve(
    dir: &Path,
    handle: impl Fn(Value, &Caller) -> Option<Value> + Send + Sync + 'static,
) -> io::Result<u16> {
    let token = token(dir)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    fs::write(dir.join(PORT_FILE), port.to_string())?;
    let handle = Arc::new(handle);
    let callers = Arc::new(AtomicUsize::new(0));
    thread::Builder::new()
        .name("nyx-bridge".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if callers.fetch_add(1, Ordering::SeqCst) >= MAX_CALLERS {
                    callers.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (token, handle, done) = (token.clone(), handle.clone(), callers.clone());
                let spawned = thread::Builder::new().spawn(move || {
                    // A caller that fails any step is dropped without a word.
                    let _ = answer(&stream, port, &token, &*handle);
                    // A program started meanwhile may have inherited the socket, which would stay open.
                    let _ = stream.shutdown(Shutdown::Both);
                    done.fetch_sub(1, Ordering::SeqCst);
                });
                if spawned.is_err() {
                    callers.fetch_sub(1, Ordering::SeqCst);
                }
            }
        })?;
    Ok(port)
}

/// Forgets the port, so hooks know at once that Nyx is closed.
pub fn stop(dir: &Path) {
    let _ = fs::remove_file(dir.join(PORT_FILE));
}

fn answer(
    mut stream: &TcpStream,
    port: u16,
    token: &str,
    handle: &(impl Fn(Value, &Caller) -> Option<Value> + ?Sized),
) -> io::Result<()> {
    stream.set_write_timeout(Some(QUICK))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let hello = read(&mut reader, MAX_HELLO, QUICK)?;
    let (theirs, ours, port) = (nonce(&hello)?, random()?, port.to_string());
    let mine = proof(token, "nyx-server", &[&port, theirs, &ours]);
    write(&mut stream, &json!({"nonce": ours, "proof": mine}))?;
    let request = read(&mut reader, MAX_LINE, QUICK)?;
    let body = text(&request, "body")?;
    let expected = proof(token, "nyx-client", &[&port, &ours, theirs, body]);
    if !same(text(&request, "proof")?, &expected) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let body = serde_json::from_str(body).map_err(|_| io::ErrorKind::InvalidData)?;
    let reply =
        handle(body, &Caller(stream.try_clone()?)).map_or_else(String::new, |v| v.to_string());
    let mine = proof(token, "nyx-reply", &[&port, theirs, &ours, &reply]);
    write(&mut stream, &json!({"reply": reply, "proof": mine}))
}

/// Sends `body` to the Nyx that recorded its port in `dir`, and waits up to `wait` for its
/// decision. `None` for no decision and for every failure.
pub fn call(dir: &Path, body: &Value, wait: Duration) -> Option<Value> {
    let (port, token) = known(dir)?;
    exchange(port, &token, &body.to_string(), wait).ok()?
}

/// Sends `body` as [`call`] does, but stays for no reply. Says whether it was sent.
pub fn tell(dir: &Path, body: &Value) -> bool {
    known(dir).is_some_and(|(port, token)| Sent::new(port, &token, &body.to_string()).is_ok())
}

fn known(dir: &Path) -> Option<(u16, String)> {
    let token = fs::read_to_string(dir.join(TOKEN_FILE)).ok()?;
    let port = fs::read_to_string(dir.join(PORT_FILE)).ok()?.parse().ok()?;
    Some((port, token))
}

/// A request handed to a server that proved itself.
struct Sent {
    reader: BufReader<TcpStream>,
    port: String,
    ours: String,
    theirs: String,
}

impl Sent {
    fn new(port: u16, token: &str, body: &str) -> io::Result<Self> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500))?;
        stream.set_write_timeout(Some(QUICK))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let (ours, port) = (random()?, port.to_string());
        write(&mut stream, &json!({"nonce": ours}))?;
        let hello = read(&mut reader, MAX_HELLO, QUICK)?;
        let theirs = nonce(&hello)?.to_owned();
        if !same(
            text(&hello, "proof")?,
            &proof(token, "nyx-server", &[&port, &ours, &theirs]),
        ) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mine = proof(token, "nyx-client", &[&port, &theirs, &ours, body]);
        write(&mut stream, &json!({"proof": mine, "body": body}))?;
        Ok(Self {
            reader,
            port,
            ours,
            theirs,
        })
    }
}

fn exchange(port: u16, token: &str, body: &str, wait: Duration) -> io::Result<Option<Value>> {
    let mut sent = Sent::new(port, token, body)?;
    let answer = read(&mut sent.reader, MAX_LINE, wait)?;
    let reply = text(&answer, "reply")?;
    let expected = proof(
        token,
        "nyx-reply",
        &[&sent.port, &sent.ours, &sent.theirs, reply],
    );
    if !same(text(&answer, "proof")?, &expected) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(serde_json::from_str(reply).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-bridge-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn hmac_matches_rfc_4231() {
        assert_eq!(
            hmac(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn a_call_reaches_the_handler_and_brings_its_reply() {
        let dir = dir("reply");
        serve(&dir, |body, caller| {
            assert!(!caller.gone());
            Some(json!({"echo": body}))
        })
        .unwrap();
        assert_eq!(call(&dir, &json!(1), WAIT), Some(json!({"echo": 1})));
        stop(&dir);
        assert_eq!(call(&dir, &json!(1), WAIT), None, "Nyx closed");
    }

    #[test]
    fn a_wrong_token_is_never_heard() {
        let dir = dir("token");
        serve(&dir, |_, _| {
            panic!("unauthenticated caller reached the handler")
        })
        .unwrap();
        fs::write(dir.join(TOKEN_FILE), "0".repeat(64)).unwrap();
        assert_eq!(call(&dir, &json!(1), WAIT), None);
    }

    #[test]
    fn a_squatter_without_the_token_cannot_answer_or_read_the_request() {
        let dir = dir("squat");
        token(&dir).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        fs::write(dir.join(PORT_FILE), port.to_string()).unwrap();
        let squatter = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            read(&mut reader, MAX_HELLO, WAIT).unwrap();
            write(&mut stream, &json!({"nonce": "a0", "proof": "y"})).unwrap();
            read(&mut reader, MAX_LINE, WAIT).is_ok()
        });
        assert_eq!(call(&dir, &json!("secret"), WAIT), None);
        assert!(!squatter.join().unwrap(), "the request was never sent");
    }

    #[test]
    fn a_nonce_that_is_no_short_hex_gets_no_answer() {
        let dir = dir("nonce");
        let port = serve(&dir, |_, _| None).unwrap();
        for bad in ["a\nb".to_owned(), "zz".into(), "a".repeat(MAX_NONCE + 1)] {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            write(&mut stream, &json!({"nonce": bad})).unwrap();
            assert!(read(&mut reader, MAX_LINE, WAIT).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_caller_that_trickles_is_dropped_after_the_whole_wait() {
        let dir = dir("slow");
        let port = serve(&dir, |_, _| None).unwrap();
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let started = Instant::now();
        // Each byte is well within one receive's wait.
        while stream.write_all(b" ").is_ok() && started.elapsed() < WAIT {
            thread::sleep(QUICK / 8);
        }
        assert!(started.elapsed() < WAIT, "still heard after {WAIT:?}");
    }

    #[test]
    fn no_decision_is_no_reply() {
        let dir = dir("none");
        serve(&dir, |_, _| None).unwrap();
        assert_eq!(call(&dir, &json!(1), WAIT), None);
    }

    #[test]
    fn telling_arrives_whole_and_waits_for_no_reply() {
        let dir = dir("tell");
        let (heard, hears) = std::sync::mpsc::channel();
        serve(&dir, move |body, _| {
            heard.send(body).unwrap();
            thread::sleep(WAIT);
            None
        })
        .unwrap();
        // Every character doubles when quoted: the largest body that is passed on still fits.
        let body = json!("\"".repeat((1 << 18) - 1024));
        let started = std::time::Instant::now();
        assert!(tell(&dir, &body));
        assert!(started.elapsed() < WAIT / 2, "it waited for the reply");
        assert_eq!(hears.recv_timeout(WAIT).unwrap(), body);
        stop(&dir);
        assert!(!tell(&dir, &json!(1)), "Nyx closed");
    }
}
