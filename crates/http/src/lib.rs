//! HTTPS through WinHTTP, which brings Windows' own certificate checks and proxy settings.
//!
//! Every call blocks: run it off the UI thread. A URL can be a secret of its own (a private
//! calendar link), so no error here holds any part of one.

pub mod lan;

use std::{
    ptr::null_mut,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::Networking::WinHttp::{
        INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
        WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_RETRY_AFTER, WINHTTP_QUERY_STATUS_CODE,
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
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
    let [method, host, path, headers] = [method, host, path, headers].map(str::to_owned);
    let body = body.to_vec();
    within(LIMIT, move || {
        talk(&method, &host, &path, &headers, &body, max_body)
    })
}

/// Gets a full `https://` URL that came from outside, such as one the user pasted. Refused:
/// another scheme or port, a user name or password, `localhost`, one-word names, and every IP
/// address however it is spelled, so the private ones too. A redirect is not followed.
/// shortcut: a public name that points at a private address is not caught; check the address
/// after the lookup once a URL can come from anyone but the user.
pub fn get(url: &str, max_body: usize) -> Result<Response, String> {
    let (host, path) = target(url)?;
    https("GET", &host, &path, "", &[], max_body)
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

/// What `call` gives, or [`LATE`] after `limit`; WinHTTP only bounds each step, so a call past it
/// is left to end on its own.
fn within<T: Send + 'static>(
    limit: Duration,
    call: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("nyx-http".into())
        .spawn(move || {
            // Nobody listens any more after the wait ran out.
            let _ = tx.send(call());
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(limit)
        .unwrap_or_else(|_| Err(LATE.to_owned()))
}

fn talk(
    method: &str,
    host: &str,
    path: &str,
    headers: &str,
    body: &[u8],
    max_body: usize,
) -> Result<Response, String> {
    let started = Instant::now();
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
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)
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
            body.len() as u32,
            body.len() as u32,
            0,
        )
        .map_err(|e| e.message())?;
        WinHttpReceiveResponse(request.0, null_mut()).map_err(|e| e.message())?;
        let number = |query: u32| {
            let mut value = 0u32;
            let mut size = size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                request.0,
                query | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut value).cast()),
                &mut size,
                null_mut(),
            )
            .ok()
            .map(|()| value)
        };
        let status = number(WINHTTP_QUERY_STATUS_CODE).ok_or("durum kodu yok")? as u16;
        let retry_after = number(WINHTTP_QUERY_RETRY_AFTER).map(u64::from);
        let mut body = Vec::new();
        loop {
            // The caller is gone by then; this ends the thread and the connection.
            if started.elapsed() > LIMIT {
                return Err(LATE.into());
            }
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut available).map_err(|e| e.message())?;
            if available == 0 {
                break;
            }
            if body.len() + available as usize > max_body {
                return Err(TOO_BIG.into());
            }
            let start = body.len();
            body.resize(start + available as usize, 0);
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                body[start..].as_mut_ptr().cast(),
                available,
                &mut read,
            )
            .map_err(|e| e.message())?;
            body.truncate(start + read as usize);
        }
        Ok(Response {
            status,
            retry_after,
            body,
        })
    }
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
        let started = Instant::now();
        let slow = within(Duration::from_millis(50), || {
            thread::sleep(Duration::from_secs(60));
            Ok(())
        });
        assert_eq!(slow, Err(LATE.into()));
        assert!(started.elapsed() < Duration::from_secs(30));
        assert_eq!(within(LIMIT, || Ok(5)), Ok(5));
        assert_eq!(
            within::<()>(LIMIT, || Err("ağ yok".into())),
            Err("ağ yok".into())
        );
    }

    #[test]
    fn text_is_percent_encoded() {
        assert_eq!(encode("Iğdır & x"), "I%C4%9Fd%C4%B1r%20%26%20x");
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
