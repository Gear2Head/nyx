//! The coding agents of this computer as Nyx's guests: `nyx mcp` is a server for one of them, by
//! which it may show a notice or an activity on the island, add a to-do and ask a question. Off
//! until asked for. The server only passes a call on; this Nyx checks it, whoever sent it. See
//! [`nyx_bridge::tools`].

use std::{
    ffi::OsString,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use nyx_bridge::{
    sessions,
    tools::{self, Ask, KEY, Rates},
    wire,
};
use serde_json::{Value, json};

use crate::{agenda, agents, island, island::clock, settings, system, voice, watch};

const ARG: &str = "mcp";
/// Longer than any question waits.
const CALL_WAIT: Duration = Duration::from_secs(120);
/// How long the main thread and the to-do list may take.
const UI_WAIT: Duration = Duration::from_secs(3);
const OFF: &str = "The user has not allowed this. It is turned on in Nyx's settings, Araçlar.";
const HUSHED: &str = "Not shown: the user is busy, or wants no notices now.";

static ON: AtomicBool = AtomicBool::new(false);
static RATES: Mutex<Rates> = Mutex::new(Rates::new());

/// Run as an agent's MCP server when the arguments say so, and exit. Such a run is no second Nyx.
pub fn child(mut args: impl Iterator<Item = OsString>) {
    if args.next().is_none_or(|arg| arg != ARG) {
        return;
    }
    let dir = settings::app_folder("Nyx").ok();
    let cwd = std::env::current_dir().unwrap_or_default();
    let call = |tool: &str, args: &Value| {
        let body = json!({KEY: {"tool": tool, "arguments": args, "cwd": cwd.to_string_lossy()}});
        let reply = dir.as_ref().and_then(|d| wire::call(d, &body, CALL_WAIT));
        let reply = reply.ok_or("Nyx is not running.")?;
        match reply["ok"].as_str() {
            Some(said) => Ok(said.to_owned()),
            None => Err(reply["error"].as_str().unwrap_or("It failed.").to_owned()),
        }
    };
    let (input, output) = (std::io::stdin().lock(), std::io::stdout().lock());
    // Ends when the agent does.
    let _ = tools::serve(input, output, env!("CARGO_PKG_VERSION"), call);
    std::process::exit(0);
}

pub fn start(on: bool) {
    ON.store(on, Ordering::Release);
}

pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

pub fn switch(on: bool) -> Result<(), String> {
    island::write(|prefs| prefs.agent_tools = on)
        .map_err(|e| format!("Ajan araçları ayarı kaydedilemedi ({e})."))?;
    start(on);
    if !on {
        island::end_works();
    }
    Ok(())
}

/// What the user gives to Claude Code to have it start this server.
pub fn command() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    format!(
        "claude mcp add --scope user nyx -- \"{}\" {ARG}",
        exe.display()
    )
}

/// The reply to `input` when it is a guest's call; `None` when it is a hook's.
pub fn answer(input: &Value, caller: &wire::Caller) -> Option<Value> {
    let call = input.get(KEY)?;
    Some(match allowed(call).and_then(|ask| act(ask, call, caller)) {
        Ok(said) => json!({"ok": said}),
        Err(why) => json!({"error": why}),
    })
}

/// What `call` asks for, when guests are let in and it keeps to its limits.
fn allowed(call: &Value) -> Result<Ask, String> {
    if !on() {
        return Err(OFF.into());
    }
    let text = |key: &str| call[key].as_str().unwrap_or_default();
    let ask = tools::ask(text("tool"), &call["arguments"], text("cwd"))?;
    let mut rates = RATES.lock().unwrap_or_else(PoisonError::into_inner);
    rates.take(&ask, Instant::now())?;
    Ok(ask)
}

/// "Ajan · nyx", so nobody takes a guest's words for Nyx's own.
fn from(call: &Value) -> String {
    let folder = sessions::project(call["cwd"].as_str().unwrap_or_default());
    let name: String = folder
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect();
    if name.is_empty() {
        "Ajan".into()
    } else {
        format!("Ajan · {name}")
    }
}

fn act(ask: Ask, call: &Value, caller: &wire::Caller) -> Result<String, String> {
    let from = from(call);
    match ask {
        Ask::Notice(text) => match on_ui(move || shown(&format!("{from}: {text}")))? {
            true => Ok("Shown.".into()),
            false => Err(HUSHED.into()),
        },
        Ask::Activity { id, title, share } => {
            let work = island::Work {
                of: format!("{from}\n{id}"),
                label: format!("{from}: {title}"),
                share,
            };
            on_ui(move || island::work(work))?.map(|()| "Shown.".into())
        }
        Ask::Over(id) => {
            let of = format!("{from}\n{id}");
            on_ui(move || island::work_over(&of))?;
            Ok("Ended.".into())
        }
        Ask::Todo(text) => {
            let (done, result) = mpsc::sync_channel(1);
            let line = format!("{from} listene ekledi: {text}");
            agenda::add_todo(text, move |added| {
                let _ = done.send(added);
            });
            result.recv_timeout(UI_WAIT).map_err(|_| "Nyx is busy.")??;
            // The user sees whose it is where a line may be shown; the to-do is kept either way.
            let _ = on_ui(move || shown(&line));
            Ok("Added.".into())
        }
        Ask::Question(input) => {
            let reply = agents::put(input, caller);
            let picked = reply.as_ref().and_then(tools::picked);
            picked
                .map(|labels| format!("The user picked: {labels}"))
                .ok_or_else(|| "No answer. Ask in your own conversation.".into())
        }
    }
}

/// Runs `f` on the main thread and waits for what it returns.
fn on_ui<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (done, result) = mpsc::sync_channel(1);
    let sent = slint::invoke_from_event_loop(move || {
        let _ = done.send(f());
    });
    sent.ok()
        .and_then(|()| result.recv_timeout(UI_WAIT).ok())
        .ok_or_else(|| "Nyx is busy.".into())
}

/// Writes `line` on the island, never aloud, unless the user is not to be disturbed.
fn shown(line: &str) -> bool {
    let alerts = watch::alerts();
    let may = alerts.on
        && !alerts.hushed(clock::now().hour)
        && island::enabled()
        && system::locked() != Some(true)
        && !voice::occupied()
        && !island::covered_now();
    if may {
        watch::show_silently(line);
    }
    may
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_let_in_until_the_user_says_so_and_then_only_the_known_tools() {
        let call = json!({"tool": "notify", "arguments": {"text": "bitti"}, "cwd": "C:\\p\\nyx"});
        start(false);
        assert_eq!(allowed(&call), Err(OFF.into()));
        start(true);
        assert_eq!(allowed(&call), Ok(Ask::Notice("bitti".into())));
        for tool in ["run", "memory", "clipboard", "approve"] {
            assert!(allowed(&json!({"tool": tool, "arguments": {}})).is_err());
        }
        start(false);
        assert_eq!(from(&call), "Ajan · nyx");
        assert_eq!(from(&json!({})), "Ajan");
    }

    #[test]
    fn only_the_word_mcp_makes_a_server() {
        // Returns, as each other start goes on.
        child(std::iter::empty());
        child(["--tray".into()].into_iter());
    }
}
