//! The "Ajanlar" window: the sessions with their project, Git state and ports, the quota, and
//! the buttons that connect an agent.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    thread,
};

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::{
    agent::{self, AGENTS, Agent},
    cards, limits,
    sessions::Sessions,
    setup,
};

slint::include_modules!();

const CLAUDE: &str = "Claude Code";
const LOST: &str = "Bu oturumun penceresi bulunamadı; başka bir pencere açmadım.";

thread_local! {
    static WINDOW: RefCell<Option<AgentsWindow>> = const { RefCell::new(None) };
    /// The change to an agent's settings the window shows, until the user applies it.
    static PLAN: RefCell<Option<setup::Plan>> = const { RefCell::new(None) };
}

/// Shows the window, on the UI thread. `ask` has the CLIs asked for the quota, at once when told
/// so, and then calls [`changed`]; `jump` brings a session's window to the front, or says `false`.
pub fn show(
    sessions: &Arc<Mutex<Sessions>>,
    ask: fn(bool),
    jump: fn(&str) -> bool,
) -> Result<(), slint::PlatformError> {
    if let Some(window) = WINDOW.with_borrow(|w| w.as_ref().map(|w| w.clone_strong())) {
        ask(false);
        refresh(&window, sessions);
        return window.show();
    }
    let window = AgentsWindow::new()?;
    let weak = window.as_weak();
    let shared = Rc::new(sessions.clone());
    let change = |connect: bool| {
        let weak = weak.clone();
        move || {
            let Some(window) = weak.upgrade() else { return };
            match plan(picked(&window), connect) {
                Ok(plan) if plan.diff.is_empty() => {
                    window.set_note("Değişecek bir şey yok.".into())
                }
                Ok(plan) => {
                    let note = if plan.keeps_status() {
                        "Kendi durum satırın saklanır; Nyx onu çalıştırıp altına kotayı ekler."
                    } else {
                        ""
                    };
                    window.set_note(note.into());
                    window.set_file(plan.file().into());
                    window.set_diff(plan.diff.as_str().into());
                    PLAN.set(Some(plan));
                }
                Err(e) => window.set_note(e.into()),
            }
        }
    };
    window.on_connect(change(true));
    window.on_disconnect(change(false));
    let settle = |apply: bool| {
        let (weak, shared) = (weak.clone(), shared.clone());
        move || {
            let Some(window) = weak.upgrade() else { return };
            window.set_diff(SharedString::new());
            let note = PLAN
                .take()
                .filter(|_| apply)
                .map(|plan| plan.apply().unwrap_or_else(|e| e));
            window.set_note(note.unwrap_or_default().into());
            refresh(&window, &shared);
        }
    };
    window.on_apply(settle(true));
    window.on_dismiss(settle(false));
    let (again, shared_again) = (weak.clone(), shared.clone());
    window.on_refresh(move || {
        if let Some(window) = again.upgrade() {
            ask(true);
            refresh(&window, &shared_again);
        }
    });
    let (older, shared_older) = (weak.clone(), shared.clone());
    window.on_look(move || {
        if let Some(window) = older.upgrade() {
            show_limits(&window, &shared_older);
        }
    });
    let weak_begin = weak.clone();
    window.on_begin(move |folder| {
        let begun = cards::begin(Path::new(folder.as_str()));
        if let Some(window) = weak_begin.upgrade() {
            window.set_note(begun.err().unwrap_or_default().into());
        }
    });
    let weak_go = weak.clone();
    window.on_go(move |id| {
        let found = jump(&id);
        if let Some(window) = weak_go.upgrade() {
            window.set_note(if found { "" } else { LOST }.into());
        }
    });
    let names = std::iter::once(CLAUDE).chain(AGENTS.iter().map(|a| a.name));
    let names: Vec<SharedString> = names.map(Into::into).collect();
    window.set_agents(ModelRc::new(VecModel::from(names)));
    let weak = window.as_weak();
    window.on_picked(move || {
        if let Some(window) = weak.upgrade() {
            window.set_note(SharedString::new());
            window.set_connected(connected(picked(&window)));
        }
    });
    ask(false);
    refresh(&window, sessions);
    window.show()?;
    WINDOW.set(Some(window));
    Ok(())
}

/// The agent picked in the window; `None` is Claude Code, the first.
fn picked(window: &AgentsWindow) -> Option<&'static Agent> {
    let row = usize::try_from(window.get_agent()).ok()?;
    AGENTS.get(row.checked_sub(1)?)
}

fn path(agent: Option<&Agent>) -> Option<PathBuf> {
    agent.map_or_else(setup::settings_path, Agent::path)
}

fn connected(agent: Option<&Agent>) -> bool {
    path(agent).is_some_and(|path| match agent {
        Some(agent) => agent.connected(&path),
        None => setup::connected(&path),
    })
}

fn plan(agent: Option<&Agent>, connect: bool) -> Result<setup::Plan, String> {
    let path = path(agent).ok_or("Kullanıcı klasörü bulunamadı.")?;
    if !connect {
        return match agent {
            Some(agent) => agent.plan_disconnect(&path),
            None => setup::plan_disconnect(&path),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_str().ok_or("Nyx'in yolu okunamadı.")?;
    match agent {
        Some(agent) => agent.plan_connect(&path, exe),
        None => setup::plan_connect(&path, exe),
    }
}

/// The quota changed; the window shows it when it is open.
pub fn changed(sessions: &Arc<Mutex<Sessions>>) {
    if let Some(window) = WINDOW.with_borrow(|w| w.as_ref().map(|w| w.clone_strong()))
        && window.window().is_visible()
    {
        show_limits(&window, sessions);
    }
}

fn show_limits(window: &AgentsWindow, sessions: &Arc<Mutex<Sessions>>) {
    let link = setup::settings_path().map_or(setup::Link::Off, |path| setup::link(&path));
    let now = limits::now();
    let cards = {
        let mut s = sessions.lock().unwrap_or_else(PoisonError::into_inner);
        s.drop_over(now);
        limits::cards(&s, link, now)
    };
    let limits: Vec<Provider> = cards
        .into_iter()
        .map(|card| {
            let rows = card.rows.into_iter().map(|row| Limit {
                name: row.name.into(),
                left: row.left.into(),
                detail: row.detail.into(),
            });
            Provider {
                name: card.name.into(),
                state: card.state.into(),
                rows: ModelRc::new(VecModel::from_iter(rows)),
            }
        })
        .collect();
    window.set_limits(ModelRc::new(VecModel::from(limits)));
}

/// Fills what is known at once; Git and the ports follow from a thread.
fn refresh(window: &AgentsWindow, sessions: &Arc<Mutex<Sessions>>) {
    show_limits(window, sessions);
    let list = {
        let s = sessions.lock().unwrap_or_else(PoisonError::into_inner);
        s.list.clone()
    };
    window.set_connected(connected(picked(window)));
    let cards: Vec<Card> = list
        .iter()
        .rev()
        .map(|s| Card {
            title: format!("{} · {}", agent::label(&s.id, s.project()), s.state).into(),
            folder: s.cwd.as_str().into(),
            id: s.id.as_str().into(),
            plan: s.plan.as_str().into(),
            ..Default::default()
        })
        .collect();
    let set = |window: &AgentsWindow, cards| window.set_cards(ModelRc::new(VecModel::from(cards)));
    set(window, cards.clone());
    let weak = window.as_weak();
    // Without the thread the cards keep their titles.
    let _ = thread::Builder::new()
        .name("nyx-agent-cards".into())
        .spawn(move || {
            let cards = look(cards);
            let _ = weak.upgrade_in_event_loop(move |w| set(&w, cards));
        });
}

/// Whether `path` is `dir` or lies in it.
fn within(path: &Path, dir: &Path) -> bool {
    // Windows takes "C:\Projects" and "C:\projects" for one folder.
    let plain = |path: &Path| PathBuf::from(path.to_string_lossy().to_uppercase());
    path.starts_with(dir) || cfg!(windows) && plain(path).starts_with(plain(dir))
}

/// `cards` with the Git state and the ports of their folders.
fn look(cards: Vec<Card>) -> Vec<Card> {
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
    cards
        .into_iter()
        .map(|card| {
            let dir = Path::new(card.folder.as_str());
            let ports: Vec<String> = listening
                .iter()
                .filter_map(|&(port, pid)| {
                    let process = system.as_ref()?.process(Pid::from_u32(pid))?;
                    let inside = process.cwd().is_some_and(|c| within(c, dir));
                    inside.then(|| format!("{port} ({})", process.name().to_string_lossy()))
                })
                .collect();
            let ports = if ports.is_empty() {
                String::new()
            } else {
                format!("Portlar: {}", ports.join(", "))
            };
            Card {
                git: cards::git(dir).unwrap_or_default().into(),
                ports: ports.into(),
                ..card
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_holds_what_lies_in_it() {
        let dir = Path::new("C:/Projects/nyx");
        assert!(within(Path::new("C:/Projects/nyx/web"), dir));
        assert!(!within(Path::new("C:/Projects/nyxfall"), dir));
        assert_eq!(within(Path::new("C:/projects/Nyx/web"), dir), cfg!(windows));
    }
}
