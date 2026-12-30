//! Spotify through its Web API: a one-time sign-in in the browser, then playback and playlists.
//!
//! The user brings their own Spotify app's Client ID; the sign-in is Authorization Code with PKCE,
//! so there is no client secret. The browser comes back to a one-shot listener on
//! [`REDIRECT_URI`]. Tokens are kept encrypted for this Windows user (DPAPI) in
//! `%LOCALAPPDATA%\GearTech\Nyx\spotify.bin` and never logged. Every call blocks: run it off the
//! UI thread.

pub mod win;

use std::{
    fmt,
    fs::{self, File},
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use nyx_http::encode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const PORT: u16 = 43821;
/// Must be registered exactly like this in the user's Spotify app.
pub const REDIRECT_URI: &str = "http://127.0.0.1:43821/callback";
const SCOPES: &str = "playlist-read-private playlist-read-collaborative \
                      user-read-playback-state user-modify-playback-state \
                      user-read-currently-playing";
const ACCOUNTS: &str = "accounts.spotify.com";
const API: &str = "api.spotify.com";
/// How long the browser gets for the sign-in.
const LOGIN_WAIT: Duration = Duration::from_secs(180);
/// A token this close to its end is refreshed first, in seconds.
const EARLY: u64 = 60;
/// The longest Retry-After waited out; a longer one is told to the user.
const MAX_WAIT: u64 = 5;
/// Playlist pages of 50 read at most.
const MAX_PAGES: usize = 4;
const MIN_SCORE: f32 = 0.6;
/// The largest answer read; a playlist page is well below it.
const MAX_BODY: usize = 1 << 20;
/// How long one browser request may take to send its first line.
const READ_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
pub enum Error {
    /// No tokens: the user has not connected, or disconnected.
    NotConnected,
    /// Spotify runs on no device of the account.
    NoDevice,
    /// A skip was sent and no answer came: it may have worked, so nothing should send it again.
    Unsure(String),
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotConnected => f.write_str("Spotify bağlı değil."),
            Error::NoDevice => f.write_str("Spotify açık bir cihaz bulamadı."),
            Error::Unsure(why) | Error::Other(why) => f.write_str(why),
        }
    }
}

fn other(why: impl Into<String>) -> Error {
    Error::Other(why.into())
}

/// Spotify Client IDs are 32 hex digits.
pub fn valid_client_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// No `Debug`: the tokens must not reach a log by accident.
#[derive(Clone, Serialize, Deserialize)]
struct Tokens {
    client_id: String,
    access: String,
    refresh: String,
    /// Unix seconds.
    expires: u64,
}

/// `None` until the file is first read.
static STATE: Mutex<Option<Option<Tokens>>> = Mutex::new(None);
/// Held while tokens change: a refresh (Spotify may rotate the refresh token), a sign-in's
/// commit and a disconnect never overlap.
static REFRESH: Mutex<()> = Mutex::new(());
/// Mirrors the state for the UI thread, which must not read the file or wait for a lock.
static CONNECTED: AtomicBool = AtomicBool::new(false);
/// Why the newest tokens are not on disk. The refresh token there may be spent then, so the next
/// start may need a new sign-in.
static UNSAVED: Mutex<Option<String>> = Mutex::new(None);
/// Bumped by every disconnect; a sign-in started before one is not kept.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn file() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(r"GearTech\Nyx\spotify.bin"))
}

/// A missing, foreign or broken file is no connection.
fn load() -> Option<Tokens> {
    let sealed = fs::read(file()?).ok()?;
    serde_json::from_slice(&win::unprotect(&sealed).ok()?).ok()
}

fn save(tokens: &Tokens) -> Result<(), String> {
    let path = file().ok_or("LOCALAPPDATA yok")?;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let plain = serde_json::to_vec(tokens).map_err(|e| e.to_string())?;
    let part = path.with_extension("bin.part");
    let sealed = win::protect(&plain)?;
    File::create(&part)
        .and_then(|mut new| {
            new.write_all(&sealed)?;
            // Else a power cut could leave an empty file, and the old refresh token may be spent.
            new.sync_all()
        })
        .and_then(|()| fs::rename(&part, &path))
        .map_err(|e| e.to_string())
}

fn with_state<R>(f: impl FnOnce(&mut Option<Tokens>) -> R) -> R {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let tokens = state.get_or_insert_with(load);
    let result = f(tokens);
    CONNECTED.store(tokens.is_some(), Ordering::Release);
    result
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether tokens are kept; never blocks. False until [`preload`] (or any call) read the file.
pub fn connected() -> bool {
    CONNECTED.load(Ordering::Acquire)
}

/// Why a renewed connection could not be kept on disk, while that is so.
pub fn unsaved() -> Option<String> {
    UNSAVED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_unsaved(why: Option<String>) {
    *UNSAVED.lock().unwrap_or_else(|e| e.into_inner()) = why;
}

/// Reads the kept tokens; blocks on the file and DPAPI, so not on the UI thread.
pub fn preload() {
    with_state(|_| ());
}

/// Forgets the tokens on disk, then here; a file that cannot be deleted keeps the connection.
/// Blocks while a refresh or a sign-in's commit runs.
pub fn disconnect() -> io::Result<()> {
    let _one = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
    forget()
}

/// [`disconnect`] for a caller that already holds `REFRESH`.
fn forget() -> io::Result<()> {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    match file().map(fs::remove_file) {
        Some(Err(e)) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    with_state(|t| *t = None);
    set_unsaved(None);
    Ok(())
}

/// Keeps the tokens of a sign-in started in `generation`, unless a disconnect came since.
fn commit(tokens: Tokens, generation: u64) -> Result<(), Error> {
    let _one = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
    if GENERATION.load(Ordering::Acquire) != generation {
        return Err(other("Giriş iptal edildi."));
    }
    save(&tokens).map_err(|e| other(format!("Bağlantı kaydedilemedi: {e}")))?;
    with_state(|t| *t = Some(tokens));
    set_unsaved(None);
    Ok(())
}

/// Signs in through the browser: `open` shows Spotify's page, the user agrees there and the
/// browser comes back to [`REDIRECT_URI`] within [`LOGIN_WAIT`].
pub fn connect(
    client_id: &str,
    open: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), Error> {
    if !valid_client_id(client_id) {
        return Err(other("Client ID 32 karakterlik bir onaltılık sayı olmalı."));
    }
    let generation = GENERATION.load(Ordering::Acquire);
    let listener = TcpListener::bind(("127.0.0.1", PORT))
        .map_err(|e| other(format!("{PORT} numaralı port açılamadı: {e}")))?;
    let verifier = random_text(48)?;
    let state = random_text(16)?;
    let url = format!(
        "https://{ACCOUNTS}/authorize?client_id={client_id}&response_type=code&redirect_uri={}\
         &code_challenge_method=S256&code_challenge={}&state={state}&scope={}",
        encode(REDIRECT_URI),
        challenge(&verifier),
        encode(SCOPES)
    );
    open(&url).map_err(|e| other(format!("Tarayıcı açılamadı: {e}")))?;
    // A disconnect ends the wait at once, so the port is free for the next sign-in.
    let code = wait_code(&listener, &state, || {
        GENERATION.load(Ordering::Acquire) != generation
    })?;
    let body = form(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", REDIRECT_URI),
        ("client_id", client_id),
        ("code_verifier", &verifier),
    ]);
    commit(token_call(&body, client_id, None)?, generation)
}

/// `n` random bytes as URL-safe text.
fn random_text(n: usize) -> Result<String, Error> {
    let mut bytes = vec![0; n];
    win::random(&mut bytes).map_err(other)?;
    Ok(base64url(&bytes))
}

fn challenge(verifier: &str) -> String {
    base64url(&win::sha256(verifier.as_bytes()))
}

/// Base64url without padding (RFC 4648 §5), as PKCE wants.
fn base64url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// What one request to the listener means.
#[derive(Debug, PartialEq)]
enum Callback {
    Code(String),
    /// The user refused, or Spotify said why it could not go on.
    Denied(String),
    /// Not the callback, such as the browser's favicon request; the listener goes on.
    Ignore,
    /// The callback, but not the one started here.
    Bad,
}

/// Reads the request line `GET /callback?code=…&state=… HTTP/1.1`.
fn parse_callback(line: &str, state: &str) -> Callback {
    let mut parts = line.split(' ');
    let (Some("GET"), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Callback::Ignore;
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/callback" || !version.starts_with("HTTP/") {
        return Callback::Ignore;
    }
    let (mut code, mut got_state, mut error) = (None, None, None);
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let Some(value) = decode(value) else {
            return Callback::Bad;
        };
        let slot = match key {
            "code" => &mut code,
            "state" => &mut got_state,
            "error" => &mut error,
            _ => continue,
        };
        // A repeated key is not something Spotify sends.
        if slot.replace(value).is_some() {
            return Callback::Bad;
        }
    }
    if !got_state.is_some_and(|got| same(got.as_bytes(), state.as_bytes())) {
        return Callback::Bad;
    }
    match (code, error) {
        (_, Some(error)) => Callback::Denied(error),
        (Some(code), None) if !code.is_empty() => Callback::Code(code),
        _ => Callback::Bad,
    }
}

/// Equal bytes, compared in a time that does not tell where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// Waits for the browser on `listener` and answers it; other requests get a 404. Gives up as
/// soon as `cancelled` says so.
fn wait_code(
    listener: &TcpListener,
    state: &str,
    cancelled: impl Fn() -> bool,
) -> Result<String, Error> {
    listener
        .set_nonblocking(true)
        .map_err(|e| other(e.to_string()))?;
    let deadline = Instant::now() + LOGIN_WAIT;
    while Instant::now() < deadline {
        if cancelled() {
            return Err(other("Giriş iptal edildi."));
        }
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(other(e.to_string())),
        };
        let Some(line) = request_line(&stream, READ_WAIT) else {
            continue;
        };
        let callback = parse_callback(&line, state);
        let (status, page) = match &callback {
            Callback::Code(_) => (
                "200 OK",
                "Nyx Spotify'a bağlandı. Bu sekmeyi kapatabilirsin.",
            ),
            Callback::Ignore => ("404 Not Found", "Bulunamadı."),
            Callback::Denied(_) => (
                "400 Bad Request",
                "Bağlantı kurulamadı; Nyx ayarlarından yeniden dene.",
            ),
            Callback::Bad => ("400 Bad Request", "Bu bağlantı Nyx'in beklediği değil."),
        };
        respond(stream, status, page);
        match callback {
            Callback::Code(code) => return Ok(code),
            // A stale tab or another program cannot end the real sign-in.
            Callback::Ignore | Callback::Bad => {}
            Callback::Denied(why) => return Err(other(format!("Spotify izin vermedi ({why})."))),
        }
    }
    Err(other("Tarayıcıda onay zaman aşımına uğradı."))
}

/// The first line of the request, read within `wait` in all and 8 KiB.
fn request_line(mut stream: &TcpStream, wait: Duration) -> Option<String> {
    let deadline = Instant::now() + wait;
    stream.set_nonblocking(false).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0; 1024];
    while buf.len() < 8192 {
        let left = deadline.checked_duration_since(Instant::now())?;
        stream
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(2).position(|w| w == b"\r\n") {
            return String::from_utf8(buf[..end].to_vec()).ok();
        }
    }
    None
}

fn respond(mut stream: TcpStream, status: &str, text: &str) {
    let page = format!("<!doctype html><meta charset=utf-8><title>Nyx</title><p>{text}</p>");
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
    // The sign-in goes on whether the browser saw the page or not.
    let _ = stream.write_all(reply.as_bytes());
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
}

/// Posts to the token endpoint. A refresh may leave out the refresh token: `old` is kept then.
fn token_call(body: &str, client_id: &str, old: Option<&str>) -> Result<Tokens, Error> {
    let answer = nyx_http::https(
        "POST",
        ACCOUNTS,
        "/api/token",
        "Content-Type: application/x-www-form-urlencoded\r\n",
        body.as_bytes(),
        MAX_BODY,
    )
    .map_err(|e| other(format!("Spotify'a ulaşılamadı: {e}")))?;
    if answer.status != 200 {
        let error: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
        let code = error["error"].as_str().unwrap_or("bilinmiyor");
        if code == "invalid_grant" && old.is_some() {
            // The user took the access back on Spotify's side. Only a refresh gets here, and
            // it holds REFRESH already.
            let _ = forget();
            return Err(other(
                "Spotify bağlantısı düştü; Ayarlar'dan yeniden bağlan.",
            ));
        }
        return Err(other(format!(
            "Spotify girişi reddetti ({}, {code}).",
            answer.status
        )));
    }
    let answer: TokenAnswer =
        serde_json::from_slice(&answer.body).map_err(|_| other("Spotify'ın yanıtı okunamadı."))?;
    let refresh = answer
        .refresh_token
        .or_else(|| old.map(str::to_owned))
        .ok_or_else(|| other("Spotify yenileme anahtarı vermedi."))?;
    Ok(Tokens {
        client_id: client_id.to_owned(),
        access: answer.access_token,
        refresh,
        expires: now().saturating_add(answer.expires_in),
    })
}

fn needs_refresh(expires: u64, now: u64) -> bool {
    now.saturating_add(EARLY) >= expires
}

/// A usable access token, refreshed first when it is about to end or `force` says it failed.
fn access(force: bool) -> Result<String, Error> {
    let _one = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
    let tokens = with_state(|t| t.clone()).ok_or(Error::NotConnected)?;
    if !force && !needs_refresh(tokens.expires, now()) {
        return Ok(tokens.access);
    }
    let body = form(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &tokens.refresh),
        ("client_id", &tokens.client_id),
    ]);
    let fresh = token_call(&body, &tokens.client_id, Some(&tokens.refresh))?;
    // A disconnect waits for REFRESH, so the tokens are still the ones read above.
    with_state(|t| *t = Some(fresh.clone()));
    // The old refresh token may be spent; keeping the new one only in memory still works now.
    set_unsaved(save(&fresh).err());
    Ok(fresh.access)
}

/// The error of a call that got no answer; only a POST (the skips) does more when sent twice.
fn lost(method: &str, why: &str) -> Error {
    let why = format!("Spotify'a ulaşılamadı: {why}");
    if method == "POST" {
        Error::Unsure(why)
    } else {
        Error::Other(why)
    }
}

/// One Web API call: refreshes once on 401, waits out a short 429 once.
fn api(method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), Error> {
    let body = body.map(Value::to_string).unwrap_or_default();
    let (mut refreshed, mut waited) = (false, false);
    loop {
        let token = access(refreshed)?;
        let mut headers = format!("Authorization: Bearer {token}\r\n");
        if !body.is_empty() || method == "PUT" {
            headers.push_str("Content-Type: application/json\r\n");
        }
        let answer = nyx_http::https(
            method,
            API,
            &format!("/v1{path}"),
            &headers,
            body.as_bytes(),
            MAX_BODY,
        )
        .map_err(|e| lost(method, &e))?;
        let json: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
        match answer.status {
            200..=299 => return Ok((answer.status, json)),
            401 if !refreshed => refreshed = true,
            429 => match answer.retry_after.unwrap_or(1) {
                wait if !waited && wait <= MAX_WAIT => {
                    waited = true;
                    thread::sleep(Duration::from_secs(wait));
                }
                wait => {
                    return Err(other(format!(
                        "Spotify şu an yoğun; {wait} saniye sonra dene."
                    )));
                }
            },
            404 => return Err(Error::NoDevice),
            403 => {
                return Err(other(
                    "Spotify bunu yapmadı; çalma kontrolü için Premium gerekir.",
                ));
            }
            status => return Err(other(format!("Spotify hata verdi ({status})."))),
        }
    }
}

/// What plays now; `None` when no device is active.
fn player() -> Result<Option<Value>, Error> {
    let (status, json) = api("GET", "/me/player", None)?;
    Ok((status == 200 && json["device"].is_object()).then_some(json))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Play,
    Pause,
    Next,
    Previous,
}

/// Sends `control` to Spotify when it is what plays (or, for play, what was last active).
/// `Ok(false)`: Spotify is not the player, and the local media keys should be used.
pub fn control(control: Control) -> Result<bool, Error> {
    let Some(player) = player()? else {
        return Ok(false);
    };
    if player["is_playing"] != true && control != Control::Play {
        return Ok(false);
    }
    let (method, path) = match control {
        Control::Play => ("PUT", "/me/player/play"),
        Control::Pause => ("PUT", "/me/player/pause"),
        Control::Next => ("POST", "/me/player/next"),
        Control::Previous => ("POST", "/me/player/previous"),
    };
    api(method, path, None)?;
    Ok(true)
}

/// Sets Spotify's own volume to `to` of its current percent when it plays on another device,
/// such as a phone or speaker, and returns the new level. `Ok(None)`: this computer's volume is
/// the one.
/// shortcut: any device of type "Computer" counts as this one; a second PC is turned through
/// its own volume only.
pub fn volume(to: impl FnOnce(i32) -> i32) -> Result<Option<u8>, Error> {
    let Some(player) = player()? else {
        return Ok(None);
    };
    let device = &player["device"];
    if player["is_playing"] != true
        || device["type"] == "Computer"
        || device["supports_volume"] == false
    {
        return Ok(None);
    }
    let now = device["volume_percent"].as_i64().unwrap_or(50) as i32;
    let level = to(now).clamp(0, 100) as u8;
    api(
        "PUT",
        &format!("/me/player/volume?volume_percent={level}"),
        None,
    )?;
    Ok(Some(level))
}

/// The song after `playing` in the user's queue; `None` when something else plays or nothing
/// follows. A sign-in from before this asked for the right to see the queue is refused here until
/// the user connects again.
pub fn next_song(playing: &str) -> Result<Option<NextSong>, Error> {
    let (_, queue) = api("GET", "/me/player/queue", None)?;
    Ok(following(&queue, playing))
}

#[derive(Clone, Debug, PartialEq)]
pub struct NextSong {
    pub title: String,
    pub artist: String,
    pub length: Duration,
}

fn following(queue: &Value, playing: &str) -> Option<NextSong> {
    let next = &queue["queue"][0];
    let same = queue["currently_playing"]["name"].as_str()? == playing;
    // An episode of a podcast has no artists.
    (same && next["type"] == "track").then_some(())?;
    Some(NextSong {
        title: next["name"].as_str()?.to_owned(),
        artist: next["artists"][0]["name"].as_str()?.to_owned(),
        length: Duration::from_millis(next["duration_ms"].as_u64()?),
    })
}

/// Plays the best match of `query`: an artist named so exactly, else the top track. Returns
/// what plays.
pub fn play_search(query: &str) -> Result<String, Error> {
    let (_, found) = api(
        "GET",
        &format!(
            "/search?q={}&type=artist,track&limit=1",
            encode(query.trim())
        ),
        None,
    )?;
    let artist = &found["artists"]["items"][0];
    let track = &found["tracks"]["items"][0];
    let wanted = nyx_intent::fold(query);
    let (name, body) = if artist["name"]
        .as_str()
        .is_some_and(|n| nyx_intent::fold(n) == wanted)
    {
        (
            artist["name"].clone(),
            json!({ "context_uri": artist["uri"] }),
        )
    } else if track["uri"].is_string() {
        (track["name"].clone(), json!({ "uris": [track["uri"]] }))
    } else {
        return Err(other("Spotify'da bulamadım."));
    };
    start(&body)?;
    Ok(name.as_str().unwrap_or(query).to_owned())
}

/// Plays the user's own playlist whose name is closest to `name`, and returns its name.
pub fn play_playlist(name: &str) -> Result<String, Error> {
    let lists = playlists()?;
    let names: Vec<&str> = lists.iter().map(|(n, _)| n.as_str()).collect();
    let best = best_match(name, &names).ok_or_else(|| other("Bu adla bir çalma listen yok."))?;
    let (name, uri) = &lists[best];
    play_uri(uri)?;
    Ok(name.clone())
}

/// The user's own playlists as name and URI, at most `MAX_PAGES` pages of 50.
pub fn playlists() -> Result<Vec<(String, String)>, Error> {
    let mut lists = Vec::new();
    for page in 0..MAX_PAGES {
        let (_, json) = api(
            "GET",
            &format!("/me/playlists?limit=50&offset={}", page * 50),
            None,
        )?;
        for item in json["items"].as_array().into_iter().flatten() {
            if let (Some(name), Some(uri)) = (item["name"].as_str(), item["uri"].as_str()) {
                lists.push((name.to_owned(), uri.to_owned()));
            }
        }
        if !json["next"].is_string() {
            break;
        }
    }
    Ok(lists)
}

/// Plays the playlist `uri`, one that [`playlists`] gave.
pub fn play_uri(uri: &str) -> Result<(), Error> {
    if !uri.starts_with("spotify:playlist:") {
        return Err(other("Geçersiz çalma listesi."));
    }
    start(&json!({ "context_uri": uri }))
}

/// Starts `body` on the active device, or on the first one that is open but idle, such as
/// Spotify for Windows just started.
fn start(body: &Value) -> Result<(), Error> {
    match api("PUT", "/me/player/play", Some(body)) {
        Err(Error::NoDevice) => {}
        done => return done.map(drop),
    }
    let (_, json) = api("GET", "/me/player/devices", None)?;
    let device = json["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d["is_restricted"] != true)
        .and_then(|d| d["id"].as_str())
        .ok_or(Error::NoDevice)?;
    api(
        "PUT",
        &format!("/me/player/play?device_id={}", encode(device)),
        Some(body),
    )
    .map(drop)
}

/// The index of the name closest to `query`, if any is close enough. Case, Turkish letters and
/// punctuation do not count.
fn best_match(query: &str, names: &[&str]) -> Option<usize> {
    let query = nyx_intent::fold(query);
    if query.is_empty() {
        return None;
    }
    names
        .iter()
        .map(|name| similarity(&query, &nyx_intent::fold(name)))
        .enumerate()
        .filter(|(_, score)| *score >= MIN_SCORE)
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(i, _)| i)
}

/// 1 for equal, above 0.8 when one holds the other (closer lengths higher), else how few edits
/// part them.
fn similarity(a: &str, b: &str) -> f32 {
    let (la, lb) = (a.chars().count(), b.chars().count());
    if a == b {
        return 1.0;
    }
    if la == 0 || lb == 0 {
        return 0.0;
    }
    if a.contains(b) || b.contains(a) {
        return 0.8 + 0.15 * la.min(lb) as f32 / la.max(lb) as f32;
    }
    1.0 - edits(a, b) as f32 / la.max(lb) as f32
}

/// Levenshtein distance over characters.
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let here = row[j + 1];
            row[j + 1] = (last + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(here + 1);
            last = here;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unanswered_skip_may_have_landed() {
        assert!(matches!(lost("POST", "zaman aşımı"), Error::Unsure(_)));
        for method in ["GET", "PUT"] {
            assert!(matches!(lost(method, "zaman aşımı"), Error::Other(_)));
        }
    }

    #[test]
    fn the_next_song_is_the_first_of_the_queue_of_what_plays() {
        let track = |name: &str| {
            json!({ "type": "track", "name": name, "duration_ms": 200_000,
                    "artists": [{ "name": "Sıla" }, { "name": "Mert" }] })
        };
        let queue = json!({ "currently_playing": track("Yan Benimle"), "queue": [track("Vaziyetler"), track("x")] });
        let next = following(&queue, "Yan Benimle").unwrap();
        assert_eq!(
            (next.title.as_str(), next.artist.as_str(), next.length),
            ("Vaziyetler", "Sıla", Duration::from_secs(200))
        );
        assert_eq!(following(&queue, "Başka"), None);
        let mut podcast = queue.clone();
        podcast["queue"][0] = json!({ "type": "episode", "name": "Bölüm 1" });
        assert_eq!(following(&podcast, "Yan Benimle"), None);
        assert_eq!(following(&json!({ "queue": [] }), ""), None);
        assert_eq!(following(&Value::Null, ""), None);
    }

    #[test]
    fn pkce_challenge_follows_rfc_7636() {
        // RFC 7636, appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let verifier = random_text(48).unwrap();
        assert_eq!(verifier.len(), 64, "within PKCE's 43..=128");
        assert!(
            verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        );
        assert_ne!(verifier, random_text(48).unwrap());
    }

    #[test]
    fn base64url_pads_nothing() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn the_callback_is_checked() {
        let s = "abc";
        let line = |q: &str| format!("GET /callback?{q} HTTP/1.1");
        assert_eq!(
            parse_callback(&line("code=A%2Bb&state=abc"), s),
            Callback::Code("A+b".into())
        );
        assert_eq!(
            parse_callback(&line("state=abc&error=access_denied"), s),
            Callback::Denied("access_denied".into())
        );
        for bad in [
            "code=x&state=abd",
            "code=x",
            "state=abc",
            "code=&state=abc",
            "code=x&state=abc&state=abc",
            "code=x&code=y&state=abc",
            "code=%ZZ&state=abc",
            "error=access_denied&state=nope",
        ] {
            assert_eq!(parse_callback(&line(bad), s), Callback::Bad, "{bad}");
        }
        for odd in [
            "GET /favicon.ico HTTP/1.1",
            "GET /callback/x?code=x&state=abc HTTP/1.1",
            "GET /?code=x&state=abc HTTP/1.1",
            "POST /callback?code=x&state=abc HTTP/1.1",
            "GET /callback?code=x&state=abc",
            "GET /callback?code=x&state=abc HTTP/1.1 extra",
            "",
        ] {
            assert_eq!(parse_callback(odd, s), Callback::Ignore, "{odd}");
        }
    }

    #[test]
    fn the_listener_answers_one_browser() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = thread::spawn(move || {
            let get = |path: &str| {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                let mut answer = String::new();
                s.read_to_string(&mut answer).unwrap();
                answer
            };
            (
                get("/favicon.ico"),
                get("/callback?code=evil&state=sx"),
                get("/callback?code=c0de&state=st"),
            )
        });
        assert_eq!(wait_code(&listener, "st", || false), Ok("c0de".into()));
        let (favicon, stale, callback) = browser.join().unwrap();
        assert!(favicon.starts_with("HTTP/1.1 404"));
        assert!(
            stale.starts_with("HTTP/1.1 400"),
            "answered, and the wait goes on"
        );
        assert!(callback.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn a_cancelled_wait_lets_the_port_go_at_once() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let started = Instant::now();
        assert!(wait_code(&listener, "st", || true).is_err());
        assert!(started.elapsed() < LOGIN_WAIT / 2);
        drop(listener);
        TcpListener::bind(("127.0.0.1", port)).expect("the port is free again");
    }

    #[test]
    fn a_slow_request_is_cut_off_in_all() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let drip = thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            // One byte at a time, each well within any per-read timeout, never a line end;
            // a minute long unless it is cut off.
            for _ in 0..1200 {
                if s.write_all(b"G").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let (stream, _) = listener.accept().unwrap();
        let started = Instant::now();
        assert_eq!(request_line(&stream, Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(30));
        drop(stream);
        drip.join().unwrap();
    }

    #[test]
    fn a_disconnect_during_sign_in_wins() {
        let generation = GENERATION.load(Ordering::Acquire);
        // What disconnect does first; the real file is not touched here.
        GENERATION.fetch_add(1, Ordering::AcqRel);
        let tokens = Tokens {
            client_id: String::new(),
            access: String::new(),
            refresh: String::new(),
            expires: 0,
        };
        assert!(commit(tokens, generation).is_err());
    }

    #[test]
    fn states_compare_whole() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"ab"));
        assert!(same(b"", b""));
    }

    #[test]
    fn tokens_refresh_a_minute_early() {
        assert!(!needs_refresh(1_000, 900));
        assert!(needs_refresh(1_000, 940));
        assert!(needs_refresh(1_000, 2_000));
        assert!(needs_refresh(u64::MAX, u64::MAX - 1), "no overflow");
    }

    #[test]
    fn client_ids_are_32_hex_digits() {
        assert!(valid_client_id("0123456789abcdef0123456789ABCDEF"));
        assert!(!valid_client_id("0123456789abcdef0123456789abcde"));
        assert!(!valid_client_id("0123456789abcdef0123456789abcdeg"));
        assert!(!valid_client_id(""));
    }

    #[test]
    fn playlists_match_loosely_but_not_wildly() {
        let names = [
            "Türkçe Rock",
            "Rock Klasikleri",
            "Sabah Kahvesi ☕",
            "Çalışma",
            "Rock",
        ];
        assert_eq!(best_match("rock", &names), Some(4));
        assert_eq!(best_match("türkçe rok", &names), Some(0));
        assert_eq!(best_match("sabah kahvesi", &names), Some(2));
        assert_eq!(best_match("CALISMA", &names), Some(3));
        assert_eq!(best_match("caz", &names), None);
        assert_eq!(best_match("  ", &names), None);
        assert_eq!(best_match("rock", &[]), None);
    }

    #[test]
    fn form_values_are_encoded() {
        assert_eq!(
            form(&[("a", "x y&z"), ("redirect_uri", REDIRECT_URI)]),
            "a=x%20y%26z&redirect_uri=http%3A%2F%2F127.0.0.1%3A43821%2Fcallback"
        );
        assert_eq!(decode("a%20b+c").as_deref(), Some("a b c"));
        assert_eq!(decode("%E"), None);
    }
}
