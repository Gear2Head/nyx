//! `nyxfall.exe "<hedef>"` hands the goal to a resident `nyxfall.exe --serve` over a named pipe.
//! That process keeps the model in VRAM until 5 minutes after the last goal, or until "kapan",
//! and runs one goal at a time.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::mem::ManuallyDrop;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FlushFileBuffers, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{HSTRING, PWSTR};

use crate::guard::Uia;
use crate::overlay::Overlay;
use crate::run::{self, End};
use crate::server::{self, Loaded};
use crate::token;

/// The model stays loaded this long after the last goal.
pub const IDLE: Duration = Duration::from_secs(5 * 60);
pub const MAX_GOAL: usize = 300;
/// The longest one client may hold the process, approvals included.
const STUCK: Duration = Duration::from_secs(30 * 60);
const MAX_LINE: u64 = 4096;
const START_WAIT: Duration = Duration::from_secs(10);
const BUSY_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub unload: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Line {
    Say(String),
    End { ok: bool, message: String },
}

/// Per session and per user, so neither another session nor another user shares or squats it.
fn pipe_name() -> Result<String, String> {
    let mut session = 0;
    // SAFETY: plain query into a live local.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session) }
        .map_err(|e| format!("oturum okunamadı: {e}"))?;
    let user = token::sid_hash(&token::own()?.sid);
    Ok(format!(r"\\.\pipe\nyxfall-{session}-{user}"))
}

/// Checks a request at the pipe, the trust boundary: one goal of bounded length, or "kapan".
pub fn check(request: &Request) -> Result<(), String> {
    match (&request.goal, request.unload) {
        (None, true) => Ok(()),
        (Some(goal), false) => {
            let goal = goal.trim();
            if goal.is_empty()
                || goal.chars().count() > MAX_GOAL
                || goal.chars().any(char::is_control)
            {
                Err(format!(
                    "hedef boş, {MAX_GOAL} karakterden uzun ya da denetim karakterli"
                ))
            } else {
                Ok(())
            }
        }
        _ => Err("istek bir hedef ya da kapan olmalı".into()),
    }
}

/// Whether `goal` is the "kapan" command.
pub fn is_unload(goal: &str) -> bool {
    goal.trim().to_lowercase() == "kapan"
}

// ---- client ----

/// Sends `request` to the resident process, starting it for a goal, and prints its lines.
/// Returns whether the goal was reached.
pub fn send(request: &Request) -> Result<bool, String> {
    check(request)?;
    let pipe = match connect(BUSY_WAIT)? {
        Some(pipe) => pipe,
        None if request.unload => {
            println!("Model zaten yüklü değil.");
            return Ok(true);
        }
        None => {
            let model = request.model.as_deref().unwrap_or(server::DEFAULT);
            spawn_daemon(model)?;
            let deadline = Instant::now() + START_WAIT;
            loop {
                if let Some(pipe) = connect(BUSY_WAIT)? {
                    break pipe;
                }
                if Instant::now() > deadline {
                    return Err("Nyxfall arka planda başlamadı".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    let mut writer = &pipe;
    let mut line = serde_json::to_vec(request).map_err(|e| e.to_string())?;
    line.push(b'\n');
    writer.write_all(&line).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(&pipe);
    loop {
        let mut text = String::new();
        let read = (&mut reader)
            .take(MAX_LINE)
            .read_line(&mut text)
            .map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("Nyxfall yanıt vermeden kapandı".into());
        }
        match serde_json::from_str::<Line>(text.trim()) {
            Ok(Line::Say(say)) => println!("{say}"),
            Ok(Line::End { ok, message }) => {
                println!("{message}");
                return Ok(ok);
            }
            Err(e) => return Err(format!("bozuk yanıt: {e}")),
        }
    }
}

/// The pipe of a resident Nyxfall that is this same program, or `None` when there is none.
fn connect(busy: Duration) -> Result<Option<File>, String> {
    let name = pipe_name()?;
    let deadline = Instant::now() + busy;
    loop {
        match OpenOptions::new().read(true).write(true).open(&name) {
            Ok(pipe) => {
                same_program(&pipe)?;
                return Ok(Some(pipe));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            // ERROR_PIPE_BUSY: another goal runs.
            Err(e) if e.raw_os_error() == Some(231) => {
                if Instant::now() > deadline {
                    return Err("Nyxfall şu an başka bir hedefle meşgul".into());
                }
                // SAFETY: plain wait on a name.
                let _ = unsafe { WaitNamedPipeW(&HSTRING::from(&name), 500) };
            }
            Err(e) => return Err(format!("Nyxfall'a bağlanılamadı: {e}")),
        }
    }
}

/// Refuses a pipe served by another program that took the name first.
fn same_program(pipe: &File) -> Result<(), String> {
    let mut pid = 0;
    // SAFETY: a valid pipe handle and a live out-pointer.
    unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }
        .map_err(|e| e.to_string())?;
    same_exe(pid)
}

/// Refuses a client that is not this program, run by this user at no lower integrity.
fn trusted_client(pipe: &File) -> Result<(), String> {
    let mut pid = 0;
    // SAFETY: a valid pipe handle and a live out-pointer.
    unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }
        .map_err(|e| e.to_string())?;
    let (me, them) = (token::own()?, token::of(pid)?);
    if them.sid != me.sid || them.integrity < me.integrity {
        return Err("istemci başka bir kullanıcı ya da daha düşük bütünlük düzeyinde".into());
    }
    same_exe(pid)
}

fn same_exe(pid: u32) -> Result<(), String> {
    let theirs = image_of(pid).ok_or("karşı süreç tanınamadı")?;
    let ours = std::env::current_exe().map_err(|e| e.to_string())?;
    let same = |a: &Path, b: &Path| {
        let canon = |p: &Path| std::fs::canonicalize(p).ok();
        canon(a).is_some() && canon(a) == canon(b)
    };
    if same(Path::new(&theirs), &ours) {
        Ok(())
    } else {
        Err(format!(
            "kanalın öbür ucunda başka bir program var: {theirs}"
        ))
    }
}

pub(crate) fn image_of(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed once; the buffer's length goes with it.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let read = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        read.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn spawn_daemon(model: &str) -> Result<(), String> {
    server::model(model)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(exe)
        .args(["--serve", "--model", model])
        .creation_flags((DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("Nyxfall başlatılamadı: {e}"))
}

// ---- server ----

static BUSY: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// The resident process: loads `model` into VRAM at once, then serves goals until idle.
pub fn serve(model: &str) -> Result<(), String> {
    let model = server::model(model)?;
    let name = HSTRING::from(pipe_name()?);
    // Only this user, and no process below medium integrity may write to it.
    let sddl = HSTRING::from(format!("D:P(A;;GA;;;{})S:(ML;;NW;;;ME)", token::own()?.sid));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a valid SDDL string; the descriptor is freed once the pipe holds a copy.
    let pipe = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .map_err(|e| format!("kanal izinleri: {e}"))?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        // Only this process may create it first, and nobody can add an instance while it holds
        // the only one.
        let pipe = CreateNamedPipeW(
            &name,
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 << 10,
            64 << 10,
            0,
            Some(&attributes),
        );
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        pipe
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err("Nyxfall zaten çalışıyor".into());
    }
    // SAFETY: COM for UI Automation on this thread, for the life of the process.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.to_string())?;
    let uia = Uia::new()?;
    let overlay = Overlay::start()?;
    let models = server::models_dir()?;
    // Into VRAM now, so the first goal does not wait for it from scratch. A failure here is
    // reported to the first goal, which tries again.
    let mut server = server::start_fitting(model, &models).ok();
    touch();
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            // A client that never finishes cannot keep the model loaded for ever.
            let limit = if BUSY.load(Ordering::SeqCst) {
                STUCK
            } else {
                IDLE
            };
            let over = LAST
                .lock()
                .ok()
                .and_then(|last| *last)
                .is_some_and(|last| last.elapsed() > limit);
            if over {
                // The job takes llama-server down with this process.
                std::process::exit(0);
            }
        }
    });
    loop {
        // SAFETY: the pipe handle lives for the whole process.
        let connected = unsafe { ConnectNamedPipe(pipe, None) };
        if let Err(e) = connected
            && e.code() != ERROR_PIPE_CONNECTED.to_hresult()
        {
            // A client that left at once (ERROR_NO_DATA); reset the instance, without spinning.
            // SAFETY: as above.
            let _ = unsafe { DisconnectNamedPipe(pipe) };
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        touch();
        BUSY.store(true, Ordering::SeqCst);
        // SAFETY: borrowed for this client only; never closed through the `File`.
        let file = ManuallyDrop::new(unsafe { File::from_raw_handle(pipe.0) });
        let unload = serve_one(&file, &mut server, &models, &overlay, &uia);
        // SAFETY: as above.
        unsafe {
            let _ = FlushFileBuffers(pipe);
            let _ = DisconnectNamedPipe(pipe);
        }
        touch();
        BUSY.store(false, Ordering::SeqCst);
        if unload {
            return Ok(());
        }
    }
}

fn touch() {
    if let Ok(mut last) = LAST.lock() {
        *last = Some(Instant::now());
    }
}

/// Serves one client; true when it asked to unload.
fn serve_one(
    pipe: &File,
    server: &mut Option<Loaded>,
    models: &Path,
    overlay: &Overlay,
    uia: &Uia,
) -> bool {
    let mut writer = pipe;
    let mut send = |line: Line| {
        if let Ok(mut bytes) = serde_json::to_vec(&line) {
            bytes.push(b'\n');
            let _ = writer.write_all(&bytes);
        }
    };
    if let Err(why) = trusted_client(pipe) {
        send(Line::End {
            ok: false,
            message: why,
        });
        return false;
    }
    let mut text = String::new();
    let read = BufReader::new(pipe).take(MAX_LINE).read_line(&mut text);
    let request: Result<Request, String> = read
        .map_err(|e| e.to_string())
        .and_then(|_| serde_json::from_str(text.trim()).map_err(|e| e.to_string()))
        .and_then(|r: Request| check(&r).map(|()| r));
    let request = match request {
        Ok(r) => r,
        Err(why) => {
            send(Line::End {
                ok: false,
                message: why,
            });
            return false;
        }
    };
    if request.unload {
        *server = None;
        send(Line::End {
            ok: true,
            message: "Model kapatıldı.".into(),
        });
        return true;
    }
    let goal = request.goal.unwrap_or_default();
    let end = (|| -> Result<End, String> {
        let running = ready(
            server,
            request.model.as_deref(),
            models,
            &mut |note| send(Line::Say(note)),
            &|| false,
        )?;
        let goal = goal.trim();
        crate::overlay::arm();
        overlay.begin(&format!("Nyxfall: {goal}"));
        let mut host = Console {
            overlay,
            goal,
            send: &mut send,
        };
        let end = run::run(goal, running, overlay, uia, &mut host);
        overlay.end();
        Ok(end)
    })();
    let (ok, message) = match end {
        Ok(End::Done) => (true, "Hedefe ulaşıldı.".to_owned()),
        Ok(End::Failed(why)) => (false, format!("Başarısız: {why}")),
        Ok(End::Stopped(why)) => (false, format!("Durduruldu: {why}")),
        Err(why) => (false, format!("Başarısız: {why}")),
    };
    send(Line::End { ok, message });
    false
}

/// The server for `model` (the default when `None`), loaded and ready: the one already loaded
/// when it was asked for the same model, else a new one. A fallback's note goes to `note` once.
pub fn ready<'a>(
    server: &'a mut Option<Loaded>,
    model: Option<&str>,
    models: &Path,
    note: &mut dyn FnMut(String),
    stopped: &dyn Fn() -> bool,
) -> Result<&'a mut server::Server, String> {
    let wanted = server::model(model.unwrap_or(server::DEFAULT))?;
    // Compared with the model asked for, so a fallback is not reloaded for every goal.
    if server.as_ref().is_none_or(|l| l.asked != wanted.name) {
        *server = None;
        *server = Some(server::start_fitting(wanted, models)?);
    }
    let loaded = server.as_mut().ok_or("model yok")?;
    if let Some(text) = loaded.note.take() {
        note(text);
    }
    if let Err(why) = loaded.server.wait_ready(stopped) {
        *server = None;
        return Err(why);
    }
    // Borrowed again, so the failure above could empty the slot.
    Ok(&mut server.as_mut().ok_or("model yok")?.server)
}

/// A run started from a terminal: steps on the overlay's label and in the terminal, approvals
/// in a message box.
struct Console<'a, F: FnMut(Line)> {
    overlay: &'a Overlay,
    goal: &'a str,
    send: &'a mut F,
}

impl<F: FnMut(Line)> run::Host for Console<'_, F> {
    fn step(&mut self, n: u32, text: &str) {
        self.overlay.say(&format!(
            "Nyxfall {n}/{}: {text}",
            crate::action::LIMITS.steps
        ));
        (self.send)(Line::Say(format!("{n}. {text}")));
    }

    fn approve(&mut self, question: &str) -> bool {
        self.overlay
            .approve(&format!("{question}\n\nHedef: {}", self.goal))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goal(text: &str) -> Request {
        Request {
            goal: Some(text.into()),
            model: None,
            unload: false,
        }
    }

    #[test]
    fn requests_are_checked_at_the_pipe() {
        assert!(check(&goal("Ayarlar'a tıkla")).is_ok());
        assert!(
            check(&Request {
                goal: None,
                model: None,
                unload: true
            })
            .is_ok()
        );
        for bad in [
            goal(""),
            goal("   "),
            goal(&"a".repeat(MAX_GOAL + 1)),
            goal("a\u{1b}b"),
            Request {
                goal: None,
                model: None,
                unload: false,
            },
            Request {
                goal: Some("x".into()),
                model: None,
                unload: true,
            },
        ] {
            assert!(check(&bad).is_err(), "{bad:?}");
        }
        assert!(serde_json::from_str::<Request>(r#"{"goal":"x","cmd":"calc"}"#).is_err());
        assert!(is_unload(" Kapan ") && !is_unload("kapanı aç"));
    }
}
