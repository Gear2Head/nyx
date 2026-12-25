//! Counter-Strike 2 Game State Integration: the official local HTTP feed.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Deserialize;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::w;

use crate::{Cs2Config, GameEvent};

pub const CFG_FILE_NAME: &str = "gamestate_integration_lantern.cfg";
const CFG_MARKER: &str = "// Lantern of Magic game state integration";
const APP_ID: u32 = 730;
/// The game repeats its state this often even when nothing changes.
pub(crate) const HEARTBEAT: Duration = Duration::from_secs(10);

const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 64 * 1024;
const REQUEST_DEADLINE: Duration = Duration::from_millis(250);

// --- Setup ------------------------------------------------------------------------------

/// Creates a random auth token. Store it in [`Cs2Config::token`].
pub fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    // SAFETY: the buffer is valid for the whole call.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok()?;
    Ok(bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// Whether a stored token can be used; create a new one when it cannot.
pub fn valid_token(token: &str) -> bool {
    (16..=128).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The cfg text that makes the game post to this app.
pub fn cfg_text(config: &Cs2Config) -> io::Result<String> {
    if !valid_token(&config.token) || config.port == 0 {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "CS2 token or port is not set",
        ));
    }
    Ok(format!(
        r#"{CFG_MARKER}
"Lantern of Magic"
{{
    "uri"       "http://127.0.0.1:{port}"
    "timeout"   "2.0"
    "buffer"    "0.1"
    "throttle"  "0.1"
    "heartbeat" "{heartbeat}.0"
    "auth"
    {{
        "token" "{token}"
    }}
    "data"
    {{
        "provider"     "1"
        "map"          "1"
        "round"        "1"
        "player_id"    "1"
        "player_state" "1"
    }}
}}
"#,
        port = config.port,
        heartbeat = HEARTBEAT.as_secs(),
        token = config.token,
    ))
}

/// Finds the game's cfg directory through the Steam library folders.
pub fn locate_cfg_dir() -> Option<PathBuf> {
    locate_cfg_dir_in(&steam_root()?)
}

/// The folder Steam is installed in, as Steam itself noted it for this user.
pub fn steam_root() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: `bytes` is the size of `buf`, and the call null-terminates the string.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    status.ok().ok()?;
    let len = buf.iter().position(|&c| c == 0)?;
    (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

fn locate_cfg_dir_in(steam: &Path) -> Option<PathBuf> {
    let vdf = fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
    std::iter::once(steam.to_path_buf())
        .chain(library_paths(&vdf))
        .map(|lib| lib.join("steamapps/common/Counter-Strike Global Offensive/game/csgo/cfg"))
        .find(|dir| dir.is_dir())
}

fn library_paths(vdf: &str) -> impl Iterator<Item = PathBuf> {
    vdf.lines().filter_map(|line| {
        let value = line.trim().strip_prefix("\"path\"")?.trim();
        let value = value.strip_prefix('"')?.strip_suffix('"')?;
        Some(PathBuf::from(value.replace("\\\\", "\\")))
    })
}

/// Writes the cfg file. Call it only after the user asked for it: it changes the game's
/// folder. A file this app did not write is left alone and reported as `AlreadyExists`.
pub fn install_cfg(cfg_dir: &Path, config: &Cs2Config) -> io::Result<PathBuf> {
    let text = cfg_text(config)?;
    let path = cfg_dir.join(CFG_FILE_NAME);
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut file) => file.write_all(text.as_bytes())?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            let mut head = vec![0; CFG_MARKER.len()];
            let ours = fs::File::open(&path)?.read_exact(&mut head).is_ok()
                && head == CFG_MARKER.as_bytes();
            if !ours {
                return Err(io::Error::new(
                    ErrorKind::AlreadyExists,
                    format!("{} was not created by this app", path.display()),
                ));
            }
            fs::write(&path, text)?;
        }
        Err(e) => return Err(e),
    }
    Ok(path)
}

// --- Payload ----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct Payload {
    provider: Provider,
    round: Option<Round>,
    player: Option<Player>,
    auth: Auth,
}

#[derive(Debug, Deserialize)]
struct Provider {
    appid: u32,
    steamid: String,
}

#[derive(Debug, Deserialize)]
struct Auth {
    token: String,
}

#[derive(Debug, Deserialize)]
struct Round {
    phase: Option<String>,
    win_team: Option<String>,
    bomb: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Player {
    steamid: Option<String>,
    team: Option<String>,
    state: Option<PlayerState>,
}

#[derive(Debug, Deserialize)]
struct PlayerState {
    health: Option<u16>,
    #[serde(default)]
    flashed: u16,
    #[serde(default)]
    round_kills: u16,
}

#[derive(Debug, PartialEq)]
enum Reject {
    Malformed,
    Forbidden,
}

fn parse(body: &[u8], token: &str) -> Result<Payload, Reject> {
    let payload: Payload = serde_json::from_slice(body).map_err(|_| Reject::Malformed)?;
    let given = payload.auth.token.as_bytes();
    // Compared without an early exit, so timing does not reveal the matching prefix.
    let same = given.len() == token.len()
        && given
            .iter()
            .zip(token.as_bytes())
            .fold(0, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if !same {
        return Err(Reject::Forbidden);
    }
    if payload.provider.appid != APP_ID {
        return Err(Reject::Malformed);
    }
    Ok(payload)
}

/// Turns consecutive payloads into events. Repeated or skipped payloads are harmless.
#[derive(Debug, Default)]
pub(crate) struct Cs2State {
    seen: bool,
    health: Option<u16>,
    flashed: u16,
    round_kills: u16,
    team: Option<String>,
    phase: Option<String>,
    bomb: Option<String>,
}

impl Cs2State {
    pub(crate) fn health(&self) -> Option<f32> {
        self.health.map(|h| f32::from(h) / 100.0)
    }

    pub(crate) fn bomb_is_planted(&self) -> bool {
        self.bomb.as_deref() == Some("planted")
    }

    pub(crate) fn apply(&mut self, payload: Payload) -> Vec<GameEvent> {
        let mut events = Vec::new();
        let round = payload.round.unwrap_or(Round {
            phase: None,
            win_team: None,
            bomb: None,
        });
        // While dead the game reports whoever is being watched; only our own player counts.
        let own = payload
            .player
            .filter(|p| p.steamid.as_deref() == Some(payload.provider.steamid.as_str()));
        if let Some(team) = own.as_ref().and_then(|p| p.team.clone()) {
            self.team = Some(team);
        }

        // Coming back in the middle of a round, the plant itself was never seen. How long ago it
        // was is unknown, so the pulse starts calm; the game still tells how the bomb ends.
        let planted_before = !self.seen
            && round.bomb.as_deref() == Some("planted")
            && round.phase.as_deref() != Some("over");
        if planted_before {
            events.push(GameEvent::BombPlanted);
        }
        if self.seen && round.bomb != self.bomb {
            match round.bomb.as_deref() {
                Some("planted") => events.push(GameEvent::BombPlanted),
                Some("defused") => events.push(GameEvent::BombDefused),
                Some("exploded") => events.push(GameEvent::BombExploded),
                // The match was left or replaced, so this bomb no longer ticks.
                _ if self.bomb.as_deref() == Some("planted") => {
                    events.push(GameEvent::BombDefused);
                }
                _ => {}
            }
        }
        let phase_changed = round.phase != self.phase;
        if self.seen && phase_changed && round.phase.as_deref() == Some("over") {
            match (&round.win_team, &self.team) {
                (Some(winner), Some(team)) if winner == team => events.push(GameEvent::RoundWon),
                (Some(_), Some(_)) => events.push(GameEvent::RoundLost),
                _ => {}
            }
        }
        if phase_changed && round.phase.as_deref() == Some("freezetime") && self.health.is_some() {
            // The refill at round start is not healing.
            self.health = None;
            events.push(GameEvent::Health(None));
        }

        let state = own.and_then(|p| p.state);
        let health = state.as_ref().and_then(|s| s.health).map(|h| h.min(100));
        if health != self.health {
            if health == Some(0) && self.health.is_some() {
                events.push(GameEvent::Death);
            }
            events.push(GameEvent::Health(health.map(|h| f32::from(h) / 100.0)));
        }
        if let Some(s) = state {
            if self.health.is_some() && s.round_kills > self.round_kills {
                events.push(GameEvent::Kill);
            }
            // The value decays over many payloads; only a clear rise is a new flash.
            let flashed = s.flashed.min(255);
            if flashed > self.flashed.saturating_add(30) {
                events.push(GameEvent::Flashed(f32::from(flashed) / 255.0));
            }
            self.flashed = flashed;
            self.round_kills = s.round_kills;
        } else {
            self.flashed = 0;
        }
        self.health = health;
        self.phase = round.phase;
        self.bomb = round.bomb;
        self.seen = true;
        events
    }
}

// --- Server -----------------------------------------------------------------------------

/// Accepts posts on the loopback interface only. Blocks in `accept`, so idle costs nothing.
pub(crate) struct Cs2Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Cs2Server {
    pub(crate) fn start(
        config: &Cs2Config,
        on_payload: impl Fn(Payload) + Send + 'static,
    ) -> io::Result<Self> {
        if !valid_token(&config.token) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "CS2 token is not set",
            ));
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (token, stopping) = (config.token.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("lantern-cs2".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopping.load(Ordering::Acquire) {
                        return;
                    }
                    match stream {
                        Ok(stream) => serve(stream, &token, &on_payload),
                        // Keeps a persistent accept error, such as handle exhaustion, from spinning.
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
                    }
                }
            })?;
        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Cs2Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wakes the blocking accept. If that fails, joining would hang, so the thread is left.
        let woken = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1)).is_ok();
        if let Some(thread) = self.thread.take()
            && (woken || thread.is_finished())
        {
            let _ = thread.join();
        }
    }
}

fn serve(mut stream: TcpStream, token: &str, on_payload: &impl Fn(Payload)) {
    let status = match read_body(&mut stream) {
        Ok(body) => match parse(&body, token) {
            Ok(payload) => {
                on_payload(payload);
                "200 OK"
            }
            Err(Reject::Forbidden) => "403 Forbidden",
            Err(Reject::Malformed) => "400 Bad Request",
        },
        Err(e) if e.kind() == ErrorKind::PermissionDenied => "403 Forbidden",
        Err(e) if e.kind() == ErrorKind::FileTooLarge => "413 Content Too Large",
        Err(_) => "400 Bad Request",
    };
    // The game ignores the answer, and a client that already left is not a fault here.
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
}

fn read_body(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut data = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut read_more = |data: &mut Vec<u8>| -> io::Result<()> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut chunk)? {
            0 => Err(ErrorKind::UnexpectedEof.into()),
            n => {
                data.extend_from_slice(&chunk[..n]);
                Ok(())
            }
        }
    };
    let head_end = loop {
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if data.len() > MAX_HEAD {
            return Err(ErrorKind::FileTooLarge.into());
        }
        read_more(&mut data)?;
    };
    // A browser page cannot be the game; refuse before reading the body.
    if has_origin(&data[..head_end]) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let length = content_length(&data[..head_end])?;
    if length > MAX_BODY {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let mut body = data.split_off(head_end + 4);
    while body.len() < length {
        read_more(&mut body)?;
    }
    body.truncate(length);
    Ok(body)
}

fn has_origin(head: &[u8]) -> bool {
    String::from_utf8_lossy(head)
        .split("\r\n")
        .filter_map(|l| l.split_once(':'))
        .any(|(name, _)| name.eq_ignore_ascii_case("origin"))
}

fn content_length(head: &[u8]) -> io::Result<usize> {
    let bad = || io::Error::from(ErrorKind::InvalidData);
    let head = std::str::from_utf8(head).map_err(|_| bad())?;
    let mut lines = head.split("\r\n");
    if !lines.next().is_some_and(|l| l.starts_with("POST ")) {
        return Err(bad());
    }
    lines
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse().ok())
        .ok_or_else(bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::mpsc;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn config(port: u16) -> Cs2Config {
        Cs2Config {
            enabled: true,
            port,
            token: TOKEN.into(),
        }
    }

    fn body(player: &str, health: u16, flashed: u16, kills: u16, round: Value) -> Vec<u8> {
        json!({
            "provider": { "name": "Counter-Strike: Global Offensive", "appid": 730, "steamid": "me" },
            "map": { "phase": "live" },
            "round": round,
            "player": {
                "steamid": player, "team": if player == "me" { "CT" } else { "T" },
                "state": { "health": health, "armor": 0, "flashed": flashed, "round_kills": kills }
            },
            "auth": { "token": TOKEN }
        })
        .to_string()
        .into_bytes()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lantern-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_round_produces_the_expected_events() {
        use GameEvent::*;
        let mut state = Cs2State::default();
        let mut step = |player, health, flashed, kills, round| {
            state.apply(parse(&body(player, health, flashed, kills, round), TOKEN).unwrap())
        };
        let live = || json!({ "phase": "live" });
        let planted = || json!({ "phase": "live", "bomb": "planted" });
        assert_eq!(step("me", 100, 0, 0, live()), [Health(Some(1.0))]);
        assert_eq!(step("me", 100, 0, 0, live()), []);
        assert_eq!(
            step("me", 40, 255, 1, live()),
            [Health(Some(0.4)), Kill, Flashed(1.0)]
        );
        assert_eq!(step("me", 40, 200, 1, planted()), [BombPlanted]);
        assert_eq!(step("me", 0, 0, 1, planted()), [Death, Health(Some(0.0))]);
        // Spectating a teammate: their health and kills are not ours.
        assert_eq!(step("mate", 80, 255, 4, planted()), [Health(None)]);
        let over = json!({ "phase": "over", "win_team": "T", "bomb": "exploded" });
        assert_eq!(step("mate", 80, 0, 4, over), [BombExploded, RoundLost]);
        assert_eq!(
            step("me", 100, 0, 0, json!({ "phase": "freezetime" })),
            [Health(Some(1.0))]
        );
        let won = json!({ "phase": "over", "win_team": "CT", "bomb": "defused" });
        assert_eq!(
            step("me", 60, 0, 0, won),
            [BombDefused, RoundWon, Health(Some(0.6))]
        );
        assert_eq!(
            step("me", 100, 0, 0, json!({ "phase": "freezetime" })),
            [Health(None), Health(Some(1.0))]
        );
        // Leaving the match while the bomb ticks must end its pulse.
        assert_eq!(step("me", 100, 0, 0, planted()), [BombPlanted]);
        assert_eq!(step("me", 100, 0, 0, json!({})), [BombDefused]);
    }

    #[test]
    fn coming_back_to_a_planted_bomb_starts_its_pulse() {
        use GameEvent::*;
        let first =
            |round| Cs2State::default().apply(parse(&body("me", 100, 0, 0, round), TOKEN).unwrap());
        let planted = json!({ "phase": "live", "bomb": "planted" });
        assert_eq!(first(planted), [BombPlanted, Health(Some(1.0))]);
        let over = json!({ "phase": "over", "win_team": "T", "bomb": "planted" });
        assert_eq!(first(over), [Health(Some(1.0))]);
        let defused = json!({ "phase": "live", "bomb": "defused" });
        assert_eq!(first(defused), [Health(Some(1.0))]);
    }

    #[test]
    fn parsing_is_strict() {
        let wrong = String::from_utf8(body("me", 1, 0, 0, json!({}))).unwrap();
        let cases = [
            (wrong.replace(TOKEN, "nope"), Reject::Forbidden),
            (wrong.replace("730", "570"), Reject::Malformed),
            (
                wrong.replace("\"health\":1", "\"health\":-1"),
                Reject::Malformed,
            ),
            ("{}".into(), Reject::Malformed),
            ("[".repeat(10_000), Reject::Malformed),
        ];
        for (text, reason) in cases {
            assert_eq!(parse(text.as_bytes(), TOKEN).unwrap_err(), reason);
        }
    }

    #[test]
    fn server_accepts_valid_posts_rejects_others_and_stops() {
        let (tx, rx) = mpsc::channel();
        let server = Cs2Server::start(&config(0), move |p| tx.send(p).unwrap()).unwrap();
        assert!(server.addr.ip().is_loopback());
        let post = |head: &str, body: &[u8]| {
            let mut s = TcpStream::connect(server.addr).unwrap();
            s.write_all(head.as_bytes()).unwrap();
            let _ = s.write_all(body);
            let mut answer = String::new();
            let _ = s.read_to_string(&mut answer);
            answer
        };
        let good = body("me", 55, 0, 0, json!({ "phase": "live" }));
        let head = |len: usize| format!("POST / HTTP/1.1\r\nContent-Length: {len}\r\n\r\n");
        assert!(post(&head(good.len()), &good).contains("200"));
        assert_eq!(
            rx.try_recv().unwrap().player.unwrap().state.unwrap().health,
            Some(55)
        );
        assert!(post(&head(MAX_BODY + 1), b"").contains("413"));
        assert!(post("GET / HTTP/1.1\r\n\r\n", b"").contains("400"));
        assert!(post("POST / HTTP/1.1\r\n\r\n", b"").contains("400"));
        let forged = String::from_utf8(good).unwrap().replace(TOKEN, "x");
        assert!(post(&head(forged.len()), forged.as_bytes()).contains("403"));
        let origin = "POST / HTTP/1.1\r\nOrigin: http://x\r\nContent-Length: 10\r\n\r\n";
        assert!(post(origin, b"").contains("403"));
        assert!(post(origin.replace("Origin", "oRiGiN").as_str(), b"").contains("403"));
        assert!(rx.try_recv().is_err());
        let addr = server.addr;
        drop(server);
        assert!(TcpListener::bind(addr).is_ok());
    }

    #[test]
    fn cfg_install_never_overwrites_a_foreign_file() {
        let dir = temp_dir("cfg");
        let path = install_cfg(&dir, &config(4000)).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("http://127.0.0.1:4000")
        );
        install_cfg(&dir, &config(4001)).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(":4001"));
        for foreign in ["\"Other\" {}", "", "// x"] {
            fs::write(&path, foreign).unwrap();
            let err = install_cfg(&dir, &config(4000)).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::AlreadyExists);
            assert_eq!(fs::read_to_string(&path).unwrap(), foreign);
        }
        fs::remove_file(&path).unwrap();
        let injected = Cs2Config {
            token: "aaaaaaaaaaaaaaaa\" }".into(),
            ..config(1)
        };
        assert!(install_cfg(&dir, &injected).is_err());
        assert!(!path.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finds_the_game_in_a_second_library() {
        let root = temp_dir("steam");
        let library = root.join("games");
        let cfg = library.join("steamapps/common/Counter-Strike Global Offensive/game/csgo/cfg");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(root.join("steamapps")).unwrap();
        assert_eq!(locate_cfg_dir_in(&root), None);
        let escaped = library.display().to_string().replace('\\', "\\\\");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{escaped}\"\n\t}}\n}}"
        );
        fs::write(root.join("steamapps/libraryfolders.vdf"), vdf).unwrap();
        assert_eq!(locate_cfg_dir_in(&root), Some(cfg));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tokens_are_random_and_valid() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert!(valid_token(&a) && a != b);
    }
}
