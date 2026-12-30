//! One request to a device on the local network, such as a LocalSend receiver. Such a device
//! signs its own certificate, so the usual checks are replaced by its certificate's SHA-256,
//! which it announced; nothing of the request, not the path with its PIN or token either, goes out
//! before that matches. No proxy, no redirect, and only private addresses.

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    io::Read,
    net::Ipv4Addr,
    ptr::null_mut,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Networking::WinHttp::{
            SECURITY_FLAG_IGNORE_CERT_CN_INVALID, SECURITY_FLAG_IGNORE_CERT_DATE_INVALID,
            SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE, SECURITY_FLAG_IGNORE_UNKNOWN_CA,
            WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_CALLBACK_STATUS_REQUEST_SENT,
            WINHTTP_CALLBACK_STATUS_SENDING_REQUEST, WINHTTP_FLAG_SECURE,
            WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT,
            WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
            WINHTTP_OPTION_SECURITY_FLAGS, WINHTTP_OPTION_SERVER_CERT_CONTEXT,
            WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle,
            WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
            WinHttpQueryHeaders, WinHttpQueryOption, WinHttpReadData, WinHttpReceiveResponse,
            WinHttpSendRequest, WinHttpSetOption, WinHttpSetStatusCallback, WinHttpSetTimeouts,
            WinHttpWriteData,
        },
        Security::Cryptography::{
            BCRYPT_SHA256_ALG_HANDLE, BCryptHash, CERT_CONTEXT, CertFreeCertificateContext,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

use super::Handle;

/// A receiver answers the first request only once its user accepted or refused.
const ANSWER_MS: i32 = 180_000;
const STEP_MS: i32 = 15_000;
const CHUNK: usize = 64 << 10;
/// The slowest Wi-Fi a send is still waited for, in bytes a second.
const SLOWEST: u64 = 100 << 10;

/// How long a whole send of `length` bytes may take: the user's answer, the bytes and some room.
fn limit(length: u64) -> Duration {
    Duration::from_millis(ANSWER_MS as u64) + super::LIMIT + Duration::from_secs(length / SLOWEST)
}

/// Where a request goes and how the other side is recognised.
#[derive(Clone, Copy, Debug)]
pub struct Peer<'a> {
    pub addr: Ipv4Addr,
    pub port: u16,
    /// The SHA-256 of its certificate in hex for HTTPS; `None` for a peer that speaks plain
    /// HTTP, which nothing can recognise.
    pub fingerprint: Option<&'a str>,
}

/// Whether `addr` is of this network: private or link-local.
pub fn local(addr: Ipv4Addr) -> bool {
    addr.is_private() || addr.is_link_local()
}

fn matches(der: &[u8], fingerprint: &str) -> bool {
    let mut digest = [0u8; 32];
    // SAFETY: both buffers live through the call; the pseudo-handle needs no opening.
    let hashed = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, der, &mut digest) };
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hashed.is_ok() && hex.eq_ignore_ascii_case(fingerprint)
}

/// Whether the certificate of the connection `request` is on has this fingerprint.
///
/// # Safety
/// `request` is a WinHTTP request handle whose TLS handshake is done.
unsafe fn certificate(request: *mut c_void, fingerprint: &str) -> Result<(), String> {
    let mut context: *mut CERT_CONTEXT = null_mut();
    let mut size = size_of::<*mut CERT_CONTEXT>() as u32;
    // SAFETY: the option writes one pointer, to a context that is read and then freed once.
    unsafe {
        WinHttpQueryOption(
            request,
            WINHTTP_OPTION_SERVER_CERT_CONTEXT,
            Some((&raw mut context).cast()),
            &mut size,
        )
        .map_err(|e| e.message())?;
        if context.is_null() {
            return Err("cihazın sertifikası okunamadı".into());
        }
        let der =
            std::slice::from_raw_parts((*context).pbCertEncoded, (*context).cbCertEncoded as usize);
        let same = matches(der, fingerprint);
        let _ = CertFreeCertificateContext(Some(context));
        if !same {
            return Err("cihazın kimliği duyurduğuyla uyuşmuyor, gönderilmedi".into());
        }
    }
    Ok(())
}

/// What [`sending`] is to check, and what it found once it ran.
struct Check<'a> {
    fingerprint: &'a str,
    passed: Cell<bool>,
    /// Why it refused; the request's handle is closed from then on.
    refused: RefCell<Option<String>>,
}

impl Check<'_> {
    fn refusal(&self) -> Result<(), String> {
        self.refused.borrow().clone().map_or(Ok(()), Err)
    }
}

/// Closes the request on every way out, unless [`sending`] has closed it already.
struct Request<'a, 'f> {
    handle: Option<Handle>,
    check: Option<&'a Check<'f>>,
}

impl Drop for Request<'_, '_> {
    fn drop(&mut self) {
        if self.check.is_some_and(|c| c.refusal().is_err()) {
            std::mem::forget(self.handle.take());
        } else if let (Some(_), Some(handle)) = (self.check, &self.handle) {
            // SAFETY: the handle is still open; no callback may outlive the `Check` it reads.
            unsafe { WinHttpSetStatusCallback(handle.0, None, u32::MAX, 0) };
        }
    }
}

/// WinHTTP calls this after the TLS handshake and before the first byte of the request. A device
/// that is not the announced one gets the request's handle closed, which cancels the send.
unsafe extern "system" fn sending(
    request: *mut c_void,
    context: usize,
    status: u32,
    _: *mut c_void,
    _: u32,
) {
    if status != WINHTTP_CALLBACK_STATUS_SENDING_REQUEST || context == 0 {
        return;
    }
    // SAFETY: the context is the `Check` of the `post` that waits for this very call.
    let check = unsafe { &*(context as *const Check<'_>) };
    if check.refusal().is_err() {
        return;
    }
    // SAFETY: the handshake is done by now.
    match unsafe { certificate(request, check.fingerprint) } {
        Ok(()) => check.passed.set(true),
        Err(why) => {
            check.refused.replace(Some(why));
            // SAFETY: `Request` leaves a refused handle alone, so it is closed here alone.
            let _ = unsafe { WinHttpCloseHandle(request) };
        }
    }
}

/// POSTs `length` bytes of `body` to `path` and answers the status and at most `max_body` bytes.
/// `sent` hears how many bytes went and may stop the send by answering `false`. Blocks.
pub fn post(
    peer: Peer<'_>,
    path: &str,
    content_type: &str,
    length: u64,
    body: &mut dyn Read,
    max_body: usize,
    sent: &mut dyn FnMut(u64) -> bool,
) -> Result<(u16, Vec<u8>), String> {
    if !local(peer.addr) {
        return Err("adres yerel ağda değil".into());
    }
    exchange(
        peer,
        path,
        content_type,
        length,
        body,
        max_body,
        limit(length),
        sent,
    )
}

/// [`post`] without its look at the address, within `limit` as a whole.
#[allow(clippy::too_many_arguments)]
fn exchange(
    peer: Peer<'_>,
    path: &str,
    content_type: &str,
    length: u64,
    body: &mut dyn Read,
    max_body: usize,
    limit: Duration,
    sent: &mut dyn FnMut(u64) -> bool,
) -> Result<(u16, Vec<u8>), String> {
    // Either would let a line break add a header or a request of its own.
    if [path, content_type]
        .iter()
        .any(|text| text.contains(['\r', '\n', '\0']))
    {
        return Err("istek geçersiz".into());
    }
    let total = u32::try_from(length).map_err(|_| "dosya 4 GB'den büyük")?;
    // Looked at between the steps, each of which WinHTTP bounds itself.
    let started = Instant::now();
    let in_time = || {
        if started.elapsed() > limit {
            Err(super::LATE.to_owned())
        } else {
            Ok(())
        }
    };
    let secure = peer.fingerprint.is_some();
    let failed = |e: windows::core::Error| e.message();
    let check = peer.fingerprint.map(|fingerprint| Check {
        fingerprint,
        passed: Cell::new(false),
        refused: RefCell::new(None),
    });
    let refusal = || check.as_ref().map_or(Ok(()), Check::refusal);
    let context = check.as_ref().map_or(0, |c| &raw const *c as usize);
    // SAFETY: every pointer handed on lives through its call, `check` longer than the request
    // that knows it; the handles close on drop.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Nyx"),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, STEP_MS, STEP_MS, STEP_MS, ANSWER_MS).map_err(failed)?;
        let connection = Handle::new(WinHttpConnect(
            session.0,
            &HSTRING::from(peer.addr.to_string()),
            peer.port,
            0,
        ))?;
        let handle = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("POST"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            null_mut(),
            if secure {
                WINHTTP_FLAG_SECURE
            } else {
                WINHTTP_OPEN_REQUEST_FLAGS(0)
            },
        ))?;
        let request = handle.0;
        let _closes = Request {
            handle: Some(handle),
            check: check.as_ref(),
        };
        WinHttpSetOption(
            Some(request),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()),
        )
        .map_err(failed)?;
        // By itself WinHTTP gives the answer's headers 90 s, less than the user's answer may take.
        WinHttpSetOption(
            Some(request),
            WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT,
            Some(&ANSWER_MS.to_ne_bytes()),
        )
        .map_err(failed)?;
        if secure {
            let ignore = SECURITY_FLAG_IGNORE_UNKNOWN_CA
                | SECURITY_FLAG_IGNORE_CERT_CN_INVALID
                | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID
                | SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE;
            WinHttpSetOption(
                Some(request),
                WINHTTP_OPTION_SECURITY_FLAGS,
                Some(&ignore.to_ne_bytes()),
            )
            .map_err(failed)?;
            WinHttpSetStatusCallback(
                request,
                Some(sending),
                WINHTTP_CALLBACK_STATUS_SENDING_REQUEST | WINHTTP_CALLBACK_STATUS_REQUEST_SENT,
                0,
            );
        }
        let headers: Vec<u16> = format!("Content-Type: {content_type}")
            .encode_utf16()
            .collect();
        // Only the headers go here, after `sending` saw the certificate.
        let went = WinHttpSendRequest(request, Some(&headers), None, 0, total, context);
        refusal()?;
        // Not looked at: an error before the handshake, or else nothing more is sent.
        if check.as_ref().is_some_and(|c| !c.passed.get()) {
            went.map_err(failed)?;
            return Err("cihazın sertifikası okunamadı".into());
        }
        went.map_err(failed)?;
        let mut chunk = vec![0; CHUNK];
        let mut done = 0u64;
        while done < length {
            in_time()?;
            let want = CHUNK.min(usize::try_from(length - done).unwrap_or(CHUNK));
            let read = body.read(&mut chunk[..want]).map_err(|e| e.to_string())?;
            if read == 0 {
                return Err("dosya gönderilirken kısaldı".into());
            }
            let mut written = 0u32;
            let wrote = WinHttpWriteData(
                request,
                Some(chunk.as_ptr().cast()),
                read as u32,
                &mut written,
            );
            // `sending` may run again here; its refusal leaves no handle to go on with.
            refusal()?;
            wrote.map_err(failed)?;
            if written as usize != read {
                return Err("gönderim yarıda kaldı".into());
            }
            done += read as u64;
            if !sent(done) {
                return Err("Gönderim iptal edildi".into());
            }
        }
        let received = WinHttpReceiveResponse(request, null_mut());
        refusal()?;
        received.map_err(failed)?;
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            null_mut(),
        )
        .map_err(failed)?;
        let mut answer = Vec::new();
        loop {
            in_time()?;
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request, &mut available).map_err(failed)?;
            if available == 0 {
                break;
            }
            if answer.len() + available as usize > max_body {
                return Err(super::TOO_BIG.into());
            }
            let start = answer.len();
            answer.resize(start + available as usize, 0);
            let mut read = 0u32;
            WinHttpReadData(
                request,
                answer[start..].as_mut_ptr().cast(),
                available,
                &mut read,
            )
            .map_err(failed)?;
            answer.truncate(start + read as usize);
        }
        Ok((status as u16, answer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_network_is_sent_to() {
        for (addr, ok) in [
            ([192, 168, 1, 5], true),
            ([10, 0, 0, 2], true),
            ([172, 16, 3, 4], true),
            ([169, 254, 1, 1], true),
            ([8, 8, 8, 8], false),
            ([127, 0, 0, 1], false),
        ] {
            assert_eq!(local(addr.into()), ok, "{addr:?}");
        }
    }

    #[test]
    fn a_line_break_never_reaches_the_request() {
        let peer = Peer {
            addr: [192, 168, 1, 5].into(),
            port: 1,
            fingerprint: None,
        };
        for (path, content_type) in [
            ("/x\r\nA: b", "text/plain"),
            ("/x", "text/plain\r\nA: b"),
            ("/x", "text/plain\0"),
        ] {
            let got = post(peer, path, content_type, 0, &mut &b""[..], 16, &mut |_| {
                true
            });
            assert_eq!(got, Err("istek geçersiz".into()), "{path} {content_type}");
        }
    }

    #[test]
    fn a_dripped_answer_ends_at_the_limit_of_the_whole_send() {
        use std::{io::Write, net::TcpListener, thread};

        assert!(limit(0) > Duration::from_millis(ANSWER_MS as u64));
        assert!(limit(4 << 30) > limit(0) + Duration::from_secs(3600));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n");
            for _ in 0..100 {
                thread::sleep(Duration::from_millis(100));
                if stream.write_all(b"a").is_err() {
                    break;
                }
            }
        });
        let peer = Peer {
            addr: Ipv4Addr::LOCALHOST,
            port,
            fingerprint: None,
        };
        let got = exchange(
            peer,
            "/",
            "text/plain",
            0,
            &mut &b""[..],
            1024,
            Duration::from_millis(500),
            &mut |_| true,
        );
        assert_eq!(got, Err(super::super::LATE.into()));
    }
}
