//! The agents of the user's other machines, let in through an SSH tunnel once the user turned it
//! on and added the machine. What they may do is less than an agent of this computer: only tell
//! of their sessions and ask. See [`nyx_bridge::remote`].

use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
};

use nyx_bridge::{
    remote::{self, Machines, PORT},
    wire,
};
use serde_json::Value;

use crate::{agents, gate, island, settings};

/// Those added; `Err` when their file cannot be read, which is then never written over.
static MACHINES: Mutex<Option<Result<Machines, String>>> = Mutex::new(None);

thread_local! {
    static LISTENER: RefCell<Option<wire::Remote>> = const { RefCell::new(None) };
}

fn machines() -> MutexGuard<'static, Option<Result<Machines, String>>> {
    MACHINES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn dir() -> Result<PathBuf, String> {
    gate::pass("agent-remotes")?;
    settings::app_folder("Nyx").map_err(|e| e.to_string())
}

fn key(name: &str) -> Option<String> {
    machines().as_ref()?.as_ref().ok()?.key(name)
}

/// On the main thread, at the start.
pub fn start(on: bool) {
    let Ok(dir) = dir() else { return };
    *machines() = Some(Machines::load(&dir));
    if on && let Err(why) = listen() {
        eprintln!("remote agents: {why}");
    }
}

fn listen() -> Result<(), String> {
    gate::pass("agent-remotes")?;
    if on() {
        return Ok(());
    }
    let hear = |input: Value, name: &str, caller: &wire::Caller| {
        let held = key(name);
        let out = agents::hear(remote::tagged(name, &input)?, caller);
        // Forgotten or added anew while it waited: it gets no answer.
        out.filter(|_| held.is_some() && key(name) == held)
    };
    let listener = wire::serve_remote(PORT, key, hear)
        .map_err(|e| format!("Uzak ajanlar için {PORT} numaralı kapı açılamadı ({e})."))?;
    LISTENER.set(Some(listener));
    Ok(())
}

pub fn stop() {
    drop(LISTENER.take());
}

pub fn on() -> bool {
    LISTENER.with_borrow(Option::is_some)
}

/// Whether `machine` may ask now. On the main thread, as a request may come to it only after its
/// machine was forgotten or all were turned off.
pub fn admits(machine: &str) -> bool {
    on() && key(machine).is_some()
}

pub fn switch(on: bool) -> Result<(), String> {
    if on {
        listen()?;
    } else {
        stop();
        agents::drop_remote(None);
    }
    island::write(|prefs| prefs.remote_agents = on)
        .map_err(|e| format!("Uzak ajan ayarı kaydedilemedi ({e})."))
}

pub fn names() -> Vec<String> {
    match &*machines() {
        Some(Ok(all)) => all.names().map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// Runs `f` on the machines kept in a folder.
fn with<R>(f: impl FnOnce(&mut Machines, PathBuf) -> Result<R, String>) -> Result<R, String> {
    let dir = dir()?;
    let mut all = machines();
    let all = all.get_or_insert_with(|| Machines::load(&dir));
    f(all.as_mut().map_err(|why| why.clone())?, dir)
}

pub fn add(name: &str) -> Result<(), String> {
    with(|all, dir| all.add(&dir, name))
}

/// Forgets a machine; its key counts no more at once. Says what is left to do there.
pub fn forget(name: &str) -> Result<String, String> {
    let forgotten = with(|all, dir| all.forget(&dir, name));
    // Even where only its file stayed behind.
    if key(name).is_none() {
        agents::drop_remote(Some(name));
    }
    forgotten.map(|()| {
        format!("{name} silindi, anahtarı artık geçmez. Oradaki kancaları da kaldırmak için: ssh {name} python3 .nyx/hook.py uninstall")
    })
}

/// Copies the command that installs the hook on `name`, or the one that opens the tunnel.
pub fn copy(name: &str, install: bool) -> Result<String, String> {
    let command = if install {
        with(|all, dir| all.install(&dir, name))?
    } else {
        remote::tunnel(name)
    };
    gate::pass("clipboard")?;
    nyx_clip::write_text(&command)?;
    Ok(format!("Kopyalandı: {command}"))
}
