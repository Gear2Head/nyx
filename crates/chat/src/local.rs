//! One HTTP request to a model server of this computer. It only ever connects to 127.0.0.1, takes no
//! proxy and follows no redirect.

use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};

/// A server that is there takes the connection at once.
const CONNECT: Duration = Duration::from_millis(800);
/// How often a waiting read looks whether it was stopped.
const POLL: Duration = Duration::from_millis(50);
const MAX_HEAD: usize = 64 << 10;

/// What an answer may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How long the server may say nothing; a model that loads first is silent for long.
    pub silence: Duration,
    pub total: Duration,
    pub body: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Head,
    /// A chunk's length line.
    Size,
    /// This many bytes of a chunk are left.
    Chunk(usize),
    /// The line end after a chunk.
    Gap,
    /// A body that is not in chunks, and how much of it is left if the server told.
    Plain(Option<usize>),
    End,
}

/// Takes the framing off an HTTP answer as its bytes arrive.
struct Reply {
    part: Part,
    line: Vec<u8>,
    status: u16,
}

impl Reply {
    fn new() -> Self {
        Self {
            part: Part::Head,
            line: Vec::new(),
            status: 0,
        }
    }

    /// The bytes of the body in `bytes`.
    fn push(&mut self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        const BROKEN: &str = "Sunucunun yanıtı okunamadı.";
        let mut body = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            match self.part {
                Part::End => break,
                Part::Chunk(left) => {
                    let (now, later) = rest.split_at(left.min(rest.len()));
                    body.extend_from_slice(now);
                    self.part = match left - now.len() {
                        0 => Part::Gap,
                        left => Part::Chunk(left),
                    };
                    rest = later;
                }
                Part::Plain(None) => {
                    body.extend_from_slice(rest);
                    break;
                }
                Part::Plain(Some(left)) => {
                    let (now, later) = rest.split_at(left.min(rest.len()));
                    body.extend_from_slice(now);
                    self.part = match left - now.len() {
                        0 => Part::End,
                        left => Part::Plain(Some(left)),
                    };
                    rest = later;
                }
                Part::Head | Part::Size | Part::Gap => {
                    let byte = rest[0];
                    rest = &rest[1..];
                    if self.line.len() >= MAX_HEAD {
                        return Err(BROKEN.into());
                    }
                    self.line.push(byte);
                    if self.part == Part::Head {
                        if self.line.ends_with(b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&self.line).into_owned();
                            self.line.clear();
                            self.head(&head).ok_or(BROKEN)?;
                        }
                    } else if byte == b'\n' {
                        let line = String::from_utf8_lossy(&self.line).trim().to_owned();
                        self.line.clear();
                        self.part = if self.part == Part::Gap {
                            line.is_empty().then_some(Part::Size).ok_or(BROKEN)?
                        } else {
                            let digits = line.split(';').next().unwrap_or_default().trim();
                            match usize::from_str_radix(digits, 16).map_err(|_| BROKEN)? {
                                0 => Part::End,
                                size => Part::Chunk(size),
                            }
                        };
                    }
                }
            }
        }
        Ok(body)
    }

    fn head(&mut self, head: &str) -> Option<()> {
        let mut lines = head.split("\r\n");
        let first = lines.next()?;
        self.status = first
            .starts_with("HTTP/1.")
            .then(|| first.split_whitespace().nth(1)?.parse().ok())??;
        let (mut chunked, mut length) = (false, None);
        for (name, value) in lines.filter_map(|line| line.split_once(':')) {
            let name = name.trim();
            if name.eq_ignore_ascii_case("transfer-encoding") {
                chunked = value.to_ascii_lowercase().contains("chunked");
            } else if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse().ok()?);
            }
        }
        self.part = match (chunked, length) {
            (true, _) => Part::Size,
            (false, Some(0)) => Part::End,
            (false, length) => Part::Plain(length),
        };
        Some(())
    }
}

/// Sends `method` to `path` of the server on `port`, with `key` if it has one. The body goes to
/// `on_data` as it arrives, with the status, until that answers `false`; `stop` ends the call within
/// a moment. The status is answered.
#[allow(clippy::too_many_arguments)]
pub fn request(
    method: &str,
    port: u16,
    path: &str,
    key: Option<&str>,
    body: &[u8],
    limits: Limits,
    stop: &dyn Fn() -> bool,
    on_data: &mut dyn FnMut(u16, &[u8]) -> bool,
) -> Result<u16, String> {
    const GONE: &str = "Sunucuya ulaşılamadı; çalıştığından emin ol.";
    let clean = |text: &str| text.bytes().all(|b| b.is_ascii_graphic());
    let word = !method.is_empty() && method.bytes().all(|b| b.is_ascii_uppercase());
    if !word || !clean(path) || !key.is_none_or(clean) {
        return Err("Adres ya da anahtar geçersiz.".into());
    }
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, CONNECT).map_err(|_| GONE)?;
    let ready = stream
        .set_read_timeout(Some(POLL))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(10))));
    ready.map_err(|_| GONE)?;
    let key = key.map_or(String::new(), |key| {
        format!("Authorization: Bearer {key}\r\n")
    });
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAccept: */*\r\n{key}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body))
        .map_err(|_| GONE)?;
    let started = Instant::now();
    let mut heard = started;
    let mut taken = 0;
    let mut reply = Reply::new();
    let mut chunk = [0; 8192];
    loop {
        if stop() {
            return Ok(reply.status);
        }
        if heard.elapsed() > limits.silence || started.elapsed() > limits.total {
            return Err("Sunucu zamanında yanıt vermedi.".into());
        }
        let read = match stream.read(&mut chunk) {
            Ok(0) if matches!(reply.part, Part::Plain(None)) => return Ok(reply.status),
            Ok(0) => return Err("Bağlantı yanıt bitmeden koptu.".into()),
            Ok(read) => read,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => return Err("Bağlantı yanıt bitmeden koptu.".into()),
        };
        heard = Instant::now();
        let data = reply.push(&chunk[..read])?;
        taken += data.len();
        if taken > limits.body {
            return Err("Yanıt çok büyük.".into());
        }
        if !data.is_empty() && !on_data(reply.status, &data) || reply.part == Part::End {
            return Ok(reply.status);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, thread};

    use super::*;

    const LIMITS: Limits = Limits {
        silence: Duration::from_secs(5),
        total: Duration::from_secs(10),
        body: 1 << 16,
    };

    /// A server that answers one request with `answer` and hands back what it was sent.
    fn serve(answer: &'static [u8]) -> (u16, thread::JoinHandle<String>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0; 1024];
            while !String::from_utf8_lossy(&seen).contains("\r\n\r\n{}") {
                let read = stream.read(&mut chunk).unwrap();
                seen.extend_from_slice(&chunk[..read]);
            }
            for piece in answer.chunks(5) {
                stream.write_all(piece).unwrap();
            }
            String::from_utf8(seen).unwrap()
        });
        (port, server)
    }

    fn ask(port: u16, key: Option<&str>) -> (Result<u16, String>, String) {
        let mut body = Vec::new();
        let status = request(
            "POST",
            port,
            "/v1/x",
            key,
            b"{}",
            LIMITS,
            &|| false,
            &mut |_, data| {
                body.extend_from_slice(data);
                true
            },
        );
        (status, String::from_utf8(body).unwrap())
    }

    #[test]
    fn a_body_in_chunks_comes_whole() {
        let (port, server) = serve(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nmerha\r\n2;x=1\r\nba\r\n0\r\n\r\n",
        );
        assert_eq!(ask(port, Some("gizli")), (Ok(200), "merhaba".into()));
        let seen = server.join().unwrap();
        assert!(seen.starts_with("POST /v1/x HTTP/1.1\r\n"), "{seen}");
        assert!(
            seen.contains("\r\nAuthorization: Bearer gizli\r\n"),
            "{seen}"
        );
    }

    #[test]
    fn a_body_with_a_length_or_to_the_end_comes_whole() {
        let (port, _) = serve(b"HTTP/1.1 404 Not Found\r\nContent-Length: 3\r\n\r\nyok++");
        assert_eq!(ask(port, None), (Ok(404), "yok".into()));
        let (port, _) = serve(b"HTTP/1.0 200 OK\r\n\r\nson");
        assert_eq!(ask(port, None), (Ok(200), "son".into()));
    }

    #[test]
    fn a_broken_or_cut_answer_is_an_error() {
        for answer in [
            &b"merhaba\r\n\r\n"[..],
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nson",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
        ] {
            let (port, _) = serve(answer);
            assert!(ask(port, None).0.is_err());
        }
    }

    #[test]
    fn nothing_that_would_forge_a_header_is_sent() {
        assert!(ask(9, Some("a\r\nX: y")).0.is_err());
        let forged = request(
            "GET / HTTP/1.1\r\nX:",
            9,
            "/",
            None,
            b"",
            LIMITS,
            &|| false,
            &mut |_, _| true,
        );
        assert!(forged.unwrap_err().contains("geçersiz"));
        let gone = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = gone.local_addr().unwrap().port();
        drop(gone);
        assert!(ask(port, None).0.unwrap_err().contains("ulaşılamadı"));
    }

    #[test]
    fn a_stop_ends_a_silent_server_at_once() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let started = Instant::now();
        let stop = || started.elapsed() > Duration::from_millis(100);
        let ended = request("GET", port, "/", None, b"", LIMITS, &stop, &mut |_, _| true);
        assert_eq!(ended, Ok(0));
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
