//! The "Ajanlar" window: the sessions with their project, Git state and ports, the quota, and
//! the buttons that connect Claude Code.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::{
    cards,
    sessions::{self, Sessions},
    setup,
};

slint::include_modules!();

thread_local! {
    static WINDOW: RefCell<Option<AgentsWindow>> = const { RefCell::new(None) };
}

/// Shows the window, on the UI thread.
pub fn show(sessions: &Arc<Mutex<Sessions>>) -> Result<(), slint::PlatformError> {
    if let Some(window) = WINDOW.with_borrow(|w| w.as_ref().map(|w| w.clone_strong())) {
        refresh(&window, sessions);
        return window.show();
    }
    let window = AgentsWindow::new()?;
    let weak = window.as_weak();
    let shared = Rc::new(sessions.clone());
    let change = |connect: bool| {
        let (weak, shared) = (weak.clone(), shared.clone());
        move || {
            let Some(window) = weak.upgrade() else { return };
            let note = change_settings(connect).unwrap_or_else(|e| e);
            window.set_note(note.into());
            refresh(&window, &shared);
        }
    };
    window.on_connect(change(true));
    window.on_disconnect(change(false));
    let (again, shared_again) = (weak.clone(), shared.clone());
    window.on_refresh(move || {
        if let Some(window) = again.upgrade() {
            refresh(&window, &shared_again);
        }
    });
    refresh(&window, sessions);
    window.show()?;
    WINDOW.set(Some(window));
    Ok(())
}

fn change_settings(connect: bool) -> Result<String, String> {
    let path = setup::settings_path().ok_or("Kullanıcı klasörü bulunamadı.")?;
    if !connect {
        return setup::disconnect(&path);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    setup::connect(&path, exe.to_str().ok_or("Nyx'in yolu okunamadı.")?)
}

/// Fills what is known at once; Git and the ports follow from a thread.
fn refresh(window: &AgentsWindow, sessions: &Arc<Mutex<Sessions>>) {
    let (list, quota) = {
        let s = sessions.lock().unwrap_or_else(PoisonError::into_inner);
        (s.list.clone(), s.quota)
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    window.set_quota(sessions::quota_line(quota, now).into());
    window.set_connected(setup::settings_path().is_some_and(|p| setup::connected(&p)));
    let titles: Vec<(String, PathBuf)> = list
        .iter()
        .rev()
        .map(|s| {
            let title = format!("{} · {}", s.project(), s.state);
            (title, PathBuf::from(&s.cwd))
        })
        .collect();
    set_cards(
        window,
        titles
            .iter()
            .map(|t| (t.0.clone(), String::new(), String::new())),
    );
    let weak = window.as_weak();
    // Without the thread the cards keep their titles.
    let _ = thread::Builder::new()
        .name("nyx-agent-cards".into())
        .spawn(move || {
            let cards = look(titles);
            let _ = weak.upgrade_in_event_loop(move |w| set_cards(&w, cards.into_iter()));
        });
}

fn set_cards(window: &AgentsWindow, cards: impl Iterator<Item = (String, String, String)>) {
    let cards: Vec<Card> = cards
        .map(|(title, git, ports)| Card {
            title: title.into(),
            git: SharedString::from(git),
            ports: ports.into(),
        })
        .collect();
    window.set_cards(ModelRc::new(VecModel::from(cards)));
}

fn look(titles: Vec<(String, PathBuf)>) -> Vec<(String, String, String)> {
    let listening = cards::listening();
    let pids: Vec<Pid> = listening.iter().map(|p| Pid::from_u32(p.1)).collect();
    // Without it the cards show no ports.
    let mut system = System::new().ok();
    if let Some(system) = &mut system {
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            true,
            ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always),
        );
    }
    titles
        .into_iter()
        .map(|(title, dir)| {
            let ports: Vec<String> = listening
                .iter()
                .filter_map(|&(port, pid)| {
                    let process = system.as_ref()?.process(Pid::from_u32(pid))?;
                    let inside = process.cwd().is_some_and(|c: &Path| c.starts_with(&dir));
                    inside.then(|| format!("{port} ({})", process.name().to_string_lossy()))
                })
                .collect();
            let ports = if ports.is_empty() {
                String::new()
            } else {
                format!("Portlar: {}", ports.join(", "))
            };
            (title, cards::git(&dir).unwrap_or_default(), ports)
        })
        .collect()
}
