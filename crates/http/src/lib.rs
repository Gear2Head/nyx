//! HTTPS through WinHTTP, which brings Windows' own certificate checks and proxy settings.
//!
//! Every call blocks: run it off the UI thread. A URL can be a secret of its own (a private
//! calendar link), so no error here holds any part of one.

pub mod lan;

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    ptr::null_mut,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::Networking::{
        WinHttp::{
            INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            WINHTTP_CONNECTION_INFO, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_CONNECTION_INFO,
            WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
            WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
            WINHTTP_QUERY_RETRY_AFTER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle,
            WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
            WinHttpQueryHeaders, WinHttpQueryOption, WinHttpReadData, WinHttpReceiveResponse,
            WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
        },
        WinSock::{AF_INET, AF_INET6, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_STORAGE},
    },
    core::{HSTRING, PCWSTR, w},
};

/// Resolve, connect, send and receive, each in milliseconds.
const TIMEOUT_MS: i32 = 10_000;
/// How long a whole call may take: a server that drips bytes never hits [`TIMEOUT_MS`].
const LIMIT: Duration = Duration::from_secs(60);
const LATE: &str = "yanıt çok uzun sürdü";
/// The error of [`https`] and [`get`] for an answer over the caller's limit.
pub const TOO_BIG: &str = "yanıt çok büyük";
const MAX_URL: usize = 4096;

pub struct Response {
    pub status: u16,
    /// Seconds, when the server asked to wait.
    pub retry_after: Option<u64>,
    pub body: Vec<u8>,
}

/// What stands before the body of an answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    /// Seconds, when the server asked to wait.
    pub retry_after: Option<u64>,
    /// The size of the body, when the server told it.
    pub length: Option<u64>,
    /// Where a redirect points; it is never followed here, so the caller checks it first.
    pub location: Option<String>,
}

/// What a streamed answer may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How long the server may say nothing.
    pub silence: Duration,
    /// The whole call.
    pub total: Duration,
    /// The body, in bytes.
    pub body: u64,
}

/// A WinHTTP handle, closed once.
struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(raw: *mut core::ffi::c_void) -> Result<Self, String> {
        if raw.is_null() {
            Err(windows::core::Error::from_thread().message())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from WinHTTP and is closed only here.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// One HTTPS request to `host` on 443, with an answer of at most `max_body` bytes. `headers` are
/// CRLF-separated lines; they and the body may carry tokens, so neither is ever logged.
/// A redirect is not followed: its 3xx status comes back. The request runs on a thread of its own,
/// so the caller waits [`LIMIT`] at most.
pub fn https(
    method: &str,
    host: &str,
    path: &str,
    headers: &str,
    body: &[u8],
    max_body: usize,
) -> Result<Response, String> {
    request(method, host, path, headers, body, max_body, false)
}

/// Gets a full `https://` URL that came from outside, such as one the user pasted. Refused:
/// another scheme or port, a user name or password, `localhost`, one-word names, every IP
/// address however it is spelled, and a name that led to an address that is not public. A
/// redirect is not followed.
/// 198.18.0.0/15, meant for benchmarks, is let through: a VPN or proxy that catches every
/// connection gives each name an address there, so refusing it would leave its users no site.
/// shortcut: the address is checked once the answer is there, so the request itself (a GET with
/// no token) still reaches it, and behind a proxy the proxy's own lookup is trusted.
pub fn get(url: &str, max_body: usize) -> Result<Response, String> {
    let (host, path) = target(url)?;
    request("GET", &host, &path, "", &[], max_body, true)
}

fn request(
    method: &str,
    host: &str,
    path: &str,
    headers: &str,
    body: &[u8],
    max_body: usize,
    public_only: bool,
) -> Result<Response, String> {
    let [method, host, path, headers] = [method, host, path, headers].map(str::to_owned);
    let body = body.to_vec();
    within(&CALLS, MAX_CALLS, LIMIT, move || {
        talk(
            &method,
            &host,
            &path,
            &headers,
            &body,
            max_body,
            public_only,
        )
    })
}

/// Whether [`get`] would ask for `url` at all.
pub fn allowed(url: &str) -> bool {
    target(url).is_ok()
}

/// The host and the path with the query.
fn target(url: &str) -> Result<(String, String), &'static str> {
    const BAD: &str = "bağlantı geçersiz";
    if url.len() > MAX_URL || !url.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(BAD);
    }
    let (scheme, rest) = url.split_once("://").ok_or(BAD)?;
    if !scheme.eq_ignore_ascii_case("https") {
        return Err("yalnızca https bağlantısı açılır");
    }
    // The fragment is the browser's own and never goes to a server.
    let rest = rest.split('#').next().unwrap_or_default();
    let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    let host = host.to_ascii_lowercase();
    // The last label of a name starts with a letter; that of an IPv4 address in any spelling
    // (127.1, 0x7f.1) with a digit. '@', ':' and '[' are in no label.
    let label = |l: &str| {
        !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let (_, last) = host.rsplit_once('.').ok_or(BAD)?;
    if host.len() > 253
        || !host.split('.').all(label)
        || !last.starts_with(|c: char| c.is_ascii_alphabetic())
        || last == "localhost"
    {
        return Err(BAD);
    }
    let slash = if path.starts_with('/') { "" } else { "/" };
    Ok((host, format!("{slash}{path}")))
}

/// Calls still on a thread of their own, those left after [`LIMIT`] among them.
static CALLS: AtomicUsize = AtomicUsize::new(0);
/// Every left call ends by WinHTTP's own timeouts, so a full count clears by itself.
const MAX_CALLS: usize = 16;

/// Gives its place in the count back, however the thread ends.
struct Place(&'static AtomicUsize);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What `call` gives, or [`LATE`] after `limit`; WinHTTP only bounds each step, so a call past it
/// is left to end on its own. At most `max` of them run at once.
fn within<T: Send + 'static>(
    calls: &'static AtomicUsize,
    max: usize,
    limit: Duration,
    call: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let before = calls.fetch_add(1, Ordering::AcqRel);
    let place = Place(calls);
    if before >= max {
        return Err("çok fazla istek yanıt bekliyor, biraz sonra yeniden dene".to_owned());
    }
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("nyx-http".into())
        .spawn(move || {
            let answer = call();
            drop(place);
            // Nobody listens any more after the wait ran out.
            let _ = tx.send(answer);
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(limit)
        .unwrap_or_else(|_| Err(LATE.to_owned()))
}

/// Whether `addr` is an address of the public internet.
fn public(addr: IpAddr) -> bool {
    match addr.to_canonical() {
        IpAddr::V4(a) => {
            let [first, second, ..] = a.octets();
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_multicast()
                || a.is_broadcast()
                || first == 0
                // 198.18.0.0/15 is not here on purpose, see [`get`].
                // Carrier NAT, which private overlay networks use too.
                || first == 100 && (64..128).contains(&second))
        }
        IpAddr::V6(a) => {
            !(a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || a.is_unique_local()
                || a.is_unicast_link_local())
        }
    }
}

/// Whether an answer that came from `remote` may not be read. A direct connection is always on
/// 443; another port is a proxy's, whose address says nothing of the server.
fn inside(remote: SocketAddr) -> bool {
    remote.port() == INTERNET_DEFAULT_HTTPS_PORT && !public(remote.ip())
}

/// The other end of the connection the answer to `request` came over.
fn remote(request: &Handle) -> Option<SocketAddr> {
    let mut info = WINHTTP_CONNECTION_INFO {
        cbSize: size_of::<WINHTTP_CONNECTION_INFO>() as u32,
        ..Default::default()
    };
    let mut size = info.cbSize;
    // SAFETY: the structure is a live local of the size given.
    unsafe {
        WinHttpQueryOption(
            request.0,
            WINHTTP_OPTION_CONNECTION_INFO,
            Some((&raw mut info).cast()),
            &mut size,
        )
    }
    .ok()?;
    socket(&info.RemoteAddress)
}

fn socket(storage: &SOCKADDR_STORAGE) -> Option<SocketAddr> {
    let raw = std::ptr::from_ref(storage);
    if storage.ss_family == AF_INET {
        // SAFETY: the family says an IPv4 address is stored, which the storage is made to hold.
        let a = unsafe { raw.cast::<SOCKADDR_IN>().read_unaligned() };
        // SAFETY: every view of the union is the same four bytes, in network order.
        let ip = Ipv4Addr::from(unsafe { a.sin_addr.S_un.S_addr }.to_ne_bytes());
        Some(SocketAddr::new(ip.into(), u16::from_be(a.sin_port)))
    } else if storage.ss_family == AF_INET6 {
        // SAFETY: as above, for IPv6.
        let a = unsafe { raw.cast::<SOCKADDR_IN6>().read_unaligned() };
        // SAFETY: as above, sixteen bytes.
        let ip = Ipv6Addr::from(unsafe { a.sin6_addr.u.Byte });
        Some(SocketAddr::new(ip.into(), u16::from_be(a.sin6_port)))
    } else {
        None
    }
}

/// As [`https`], but the body goes to `on_data` as it arrives instead of being kept, after `on_head`
/// got what stands before it. Either ends the call by answering `false`, which is no error. It
/// blocks the caller for up to [`Limits::total`], so it belongs on a thread of its own.
#[allow(clippy::too_many_arguments)]
pub fn stream(
    method: &str,
    host: &str,
    path: &str,
    headers: &str,
    body: &[u8],
    limits: Limits,
    on_head: &mut dyn FnMut(&Head) -> bool,
    on_data: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<Head, String> {
    exchange(
        method, host, path, headers, body, limits, false, on_head, on_data,
    )
}

/// [`stream`], which with `public_only` reads nothing that came from a private address.
#[allow(clippy::too_many_arguments)]
fn exchange(
    method: &str,
    host: &str,
    path: &str,
    headers: &str,
    body: &[u8],
    limits: Limits,
    public_only: bool,
    on_head: &mut dyn FnMut(&Head) -> bool,
    on_data: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<Head, String> {
    let length = u32::try_from(body.len()).map_err(|_| "istek çok büyük")?;
    let started = Instant::now();
    let silence = i32::try_from(limits.silence.as_millis()).unwrap_or(i32::MAX);
    let mut taken = 0u64;
    // SAFETY: every pointer handed on lives through its call; the handles close on drop, the
    // request before the connection before the session.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Nyx"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, silence)
            .map_err(|e| e.message())?;
        let connection = Handle::new(WinHttpConnect(
            session.0,
            &HSTRING::from(host),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            &HSTRING::from(method),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            null_mut(),
            WINHTTP_FLAG_SECURE,
        ))?;
        // A redirect would carry the token or the verifier elsewhere.
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()),
        )
        .map_err(|e| e.message())?;
        let headers: Vec<u16> = headers.encode_utf16().collect();
        WinHttpSendRequest(
            request.0,
            (!headers.is_empty()).then_some(headers.as_slice()),
            (!body.is_empty()).then_some(body.as_ptr().cast()),
            length,
            length,
            0,
        )
        .map_err(|e| e.message())?;
        WinHttpReceiveResponse(request.0, null_mut()).map_err(|e| e.message())?;
        // Unreadable counts as private.
        if public_only && remote(&request).is_none_or(inside) {
            return Err("bağlantı yerel bir adrese gidiyor, okunmadı".into());
        }
        let head = Head {
            status: number(&request, WINHTTP_QUERY_STATUS_CODE).ok_or("durum kodu yok")? as u16,
            retry_after: number(&request, WINHTTP_QUERY_RETRY_AFTER).map(u64::from),
            // As text: a number would end at 4 GB.
            length: text(&request, WINHTTP_QUERY_CONTENT_LENGTH)
                .and_then(|length| length.trim().parse().ok()),
            location: text(&request, WINHTTP_QUERY_LOCATION),
        };
        if !on_head(&head) {
            return Ok(head);
        }
        let mut chunk = Vec::new();
        loop {
            // The caller may be gone by then; this ends the call and the connection.
            if started.elapsed() > limits.total {
                return Err(LATE.into());
            }
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut available).map_err(|e| e.message())?;
            if available == 0 {
                return Ok(head);
            }
            taken += u64::from(available);
            if taken > limits.body {
                return Err(TOO_BIG.into());
            }
            chunk.resize(available as usize, 0);
            let mut read = 0u32;
            WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), available, &mut read)
                .map_err(|e| e.message())?;
            if !on_data(&chunk[..read as usize]) {
                return Ok(head);
            }
        }
    }
}

/// A header of the answer to `request` that is a number.
fn number(request: &Handle, query: u32) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the value is a live local of the size given.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            query | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut value).cast()),
            &mut size,
            null_mut(),
        )
    }
    .ok()
    .map(|()| value)
}

/// A header of the answer to `request` as text; one longer than any URL Nyx takes is none.
fn text(request: &Handle, query: u32) -> Option<String> {
    let mut value = vec![0u16; MAX_URL];
    let mut size = size_of_val(value.as_slice()) as u32;
    // SAFETY: the buffer is live and `size` is its length in bytes.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            query,
            PCWSTR::null(),
            Some(value.as_mut_ptr().cast()),
            &mut size,
            null_mut(),
        )
    }
    .ok()?;
    String::from_utf16(value.get(..size as usize / 2)?).ok()
}

fn talk(
    method: &str,
    host: &str,
    path: &str,
    headers: &str,
    body: &[u8],
    max_body: usize,
    public_only: bool,
) -> Result<Response, String> {
    let limits = Limits {
        silence: Duration::from_millis(TIMEOUT_MS as u64),
        total: LIMIT,
        body: max_body as u64,
    };
    let mut answer = Vec::new();
    let head = exchange(
        method,
        host,
        path,
        headers,
        body,
        limits,
        public_only,
        &mut |_| true,
        &mut |data| {
            answer.extend_from_slice(data);
            true
        },
    )?;
    Ok(Response {
        status: head.status,
        retry_after: head.retry_after,
        body: answer,
    })
}

/// RFC 3986 percent-encoding: only unreserved characters stay.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_splits_into_host_and_path() {
        for (url, host, path) in [
            ("https://a.example.com", "a.example.com", "/"),
            (
                "HTTPS://A.Example.com:443/x/y?k=v&z#part",
                "a.example.com",
                "/x/y?k=v&z",
            ),
            ("https://example.com?q=1", "example.com", "/?q=1"),
            (
                "https://xn--mnchen-3ya.de/a@b:c",
                "xn--mnchen-3ya.de",
                "/a@b:c",
            ),
        ] {
            assert_eq!(target(url), Ok((host.into(), path.into())), "{url}");
        }
    }

    #[test]
    fn unsafe_urls_are_refused_without_naming_them() {
        for url in [
            "",
            "example.com/secret",
            "http://example.com/secret",
            "file:///C:/secret",
            "https://",
            "https:///secret",
            "https://user:pw@example.com/secret",
            "https://example.com@127.0.0.1/secret",
            "https://example.com\\@evil.com/secret",
            "https://example.com:8443/secret",
            "https://example.com:443:443/secret",
            "https://localhost/secret",
            "https://a.localhost/secret",
            "https://localhost./secret",
            "https://router/secret",
            "https://127.0.0.1/secret",
            "https://127.1/secret",
            "https://0x7f.0.0.0x1/secret",
            "https://2130706433/secret",
            "https://192.168.1.1/secret",
            "https://[::1]/secret",
            "https://[fd00::1]:443/secret",
            "https://exa mple.com/secret",
            "https://example.com/secret\r\nX: y",
            "https://münchen.de/secret",
            "https://.com/secret",
        ] {
            let why = target(url).expect_err(url);
            assert!(!why.contains("secret") && !why.contains("example"), "{why}");
        }
        assert!(target(&format!("https://example.com/{}", "a".repeat(MAX_URL))).is_err());
    }

    #[test]
    fn a_call_that_does_not_end_is_left_after_the_limit() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let started = Instant::now();
        let slow = within(&CALLS, 2, Duration::from_millis(50), || {
            thread::sleep(Duration::from_secs(60));
            Ok(())
        });
        assert_eq!(slow, Err(LATE.into()));
        assert!(started.elapsed() < Duration::from_secs(30));
        // An ended call gives its place back; a left one keeps it.
        for _ in 0..3 {
            assert_eq!(within(&CALLS, 2, LIMIT, || Ok(5)), Ok(5));
        }
        assert_eq!(
            within::<()>(&CALLS, 2, LIMIT, || Err("ağ yok".into())),
            Err("ağ yok".into())
        );
        let full = within(&CALLS, 1, LIMIT, || Ok(5));
        assert!(full.is_err_and(|why| why.contains("çok fazla")));
        assert_eq!(CALLS.load(Ordering::Acquire), 1);
    }

    #[test]
    fn a_name_that_leads_inside_is_not_read() {
        for (remote, refused) in [
            ("93.184.216.34:443", false),
            ("[2606:2800:220:1::]:443", false),
            // What a VPN that catches every connection gives a name.
            ("198.18.0.1:443", false),
            ("127.0.0.1:443", true),
            ("10.0.0.1:443", true),
            ("192.168.1.1:443", true),
            ("169.254.1.1:443", true),
            ("100.101.1.1:443", true),
            ("0.0.0.0:443", true),
            ("[::1]:443", true),
            ("[fd00::1]:443", true),
            ("[fe80::1]:443", true),
            ("[::ffff:192.168.1.1]:443", true),
            // A proxy of the local network.
            ("10.0.0.1:8080", false),
        ] {
            assert_eq!(inside(remote.parse().unwrap()), refused, "{remote}");
        }
    }

    #[test]
    fn text_is_percent_encoded() {
        assert_eq!(encode("Iğdır & x"), "I%C4%9Fd%C4%B1r%20%26%20x");
    }

    #[test]
    #[ignore = "reaches example.com"]
    fn a_public_site_passes_the_look_at_its_address() {
        let answer = get("https://example.com/", 1 << 16).expect("answer");
        assert_eq!(answer.status, 200);
    }

    #[test]
    #[ignore = "reaches accounts.spotify.com"]
    fn https_reaches_spotify_and_reads_the_status() {
        let answer = https(
            "POST",
            "accounts.spotify.com",
            "/api/token",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            b"grant_type=nope",
            1 << 20,
        )
        .unwrap();
        assert_eq!(answer.status, 400);
        assert!(String::from_utf8_lossy(&answer.body).contains("error"));
    }
}
