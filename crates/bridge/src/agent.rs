//! The coding agents other than Claude Code: where each keeps its hooks, which of its events
//! say something, and what it must read back. One table, [`AGENTS`], holds all of it.
//!
//! Only an agent with a permission event of its own is ever answered, and only as Claude Code
//! is: by the user. To the others Nyx listens; it stays out of the events that run before a
//! tool, so a missing or broken Nyx can neither allow nor block one.
//!
//! The event names, files and replies follow coucou (MIT, see `LICENSE-coucou`).

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::setup::{ASK_TIMEOUT, BAD, HOOK_ARG, Plan, TELL_TIMEOUT, strip};

/// The group that is Nyx's in a file of named groups.
const GROUP: &str = "nyx";

/// How an agent's file holds its hooks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// `hooks.<event>[] = {hooks: [hook]}`.
    Groups,
    /// The same with a `*` matcher, and timeouts in milliseconds.
    MatchedMillis,
    /// `<name>.<event>[]`: tool events hold matched groups, the others hooks.
    Named,
    /// `hooks.<event>[] = {command}`, next to a `version`.
    Flat,
}

#[derive(Debug)]
pub struct Agent {
    /// Its name on the hook's command line.
    pub id: &'static str,
    pub name: &'static str,
    /// The variable that moves its folder, and its file under the home folder.
    home: Option<&'static str>,
    dir: &'static str,
    file: &'static str,
    shape: Shape,
    /// Its shell on Windows is PowerShell; otherwise `cmd` or none.
    powershell: bool,
    /// Its own event names, and the ones Nyx knows them by.
    events: &'static [(&'static str, &'static str)],
    /// What it reads when nothing was decided.
    pub silent: Option<&'static str>,
    /// What is left for the user to do once the file is written.
    next: &'static str,
}

pub const AGENTS: [Agent; 4] = [
    Agent {
        id: "codex",
        name: "Codex",
        home: Some("CODEX_HOME"),
        dir: ".codex",
        file: "hooks.json",
        shape: Shape::Groups,
        powershell: false,
        events: &[
            ("SessionStart", "SessionStart"),
            ("UserPromptSubmit", "UserPromptSubmit"),
            ("PermissionRequest", "PermissionRequest"),
            ("PostToolUse", "PostToolUse"),
            ("SubagentStart", "SubagentStart"),
            ("SubagentStop", "SubagentStop"),
            ("Stop", "Stop"),
            ("Interrupt", "Interrupt"),
            ("SessionEnd", "SessionEnd"),
        ],
        silent: None,
        next: "Codex'i açıp /hooks ile Nyx'e bir kez güven.",
    },
    Agent {
        id: "gemini",
        name: "Gemini CLI",
        home: None,
        dir: ".gemini",
        file: "settings.json",
        shape: Shape::MatchedMillis,
        powershell: true,
        events: &[
            ("SessionStart", "SessionStart"),
            ("BeforeAgent", "UserPromptSubmit"),
            ("AfterTool", "PostToolUse"),
            ("AfterAgent", "Stop"),
            ("SessionEnd", "SessionEnd"),
        ],
        silent: Some("{}"),
        next: "Yeni bir Gemini CLI oturumu aç.",
    },
    Agent {
        id: "antigravity",
        name: "Antigravity",
        home: None,
        dir: ".gemini/config",
        file: "hooks.json",
        shape: Shape::Named,
        powershell: false,
        events: &[
            ("PreInvocation", "UserPromptSubmit"),
            ("PostToolUse", "PostToolUse"),
            ("Stop", "Stop"),
        ],
        silent: Some("{}"),
        next: "Yeni bir Antigravity konuşması aç.",
    },
    Agent {
        id: "cursor",
        name: "Cursor",
        home: None,
        dir: ".cursor",
        file: "hooks.json",
        shape: Shape::Flat,
        powershell: false,
        events: &[
            ("sessionStart", "SessionStart"),
            ("beforeSubmitPrompt", "UserPromptSubmit"),
            ("postToolUse", "PostToolUse"),
            ("stop", "Stop"),
            ("sessionEnd", "SessionEnd"),
        ],
        silent: None,
        next: "Cursor'ı yeniden başlat.",
    },
];

pub fn find(id: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|a| a.id == id)
}

/// The agent a session is of; `None` is Claude Code.
pub fn of(session: &str) -> Option<&'static Agent> {
    find(session.split_once(':')?.0)
}

/// `project` as it is shown, after the name of the agent `session` is of.
pub fn label(session: &str, project: &str) -> String {
    match of(session) {
        Some(agent) => format!("{} · {project}", agent.name),
        None => project.to_owned(),
    }
}

impl Agent {
    /// `input`, sent for the agent's own `event`, as Claude Code would have sent it. What it
    /// would run is passed on only with a permission request.
    pub fn normalize(&self, event: &str, input: &Value) -> Option<Value> {
        let event = self.events.iter().find(|(own, _)| *own == event)?.1;
        let text = |keys: &[&str]| {
            keys.iter()
                .find_map(|&k| input.get(k)?.as_str().filter(|s| !s.is_empty()))
        };
        // Cursor tells in one event how a turn ended.
        let event = match (event, input.get("status").and_then(Value::as_str)) {
            ("Stop", Some("aborted")) => "Interrupt",
            ("Stop", Some("error")) => "StopFailure",
            _ => event,
        };
        let first = |key: &str| input.get(key)?.get(0)?.as_str();
        let id = text(&[
            "session_id",
            "conversation_id",
            "conversationId",
            "sessionId",
        ])?;
        let cwd = text(&["cwd"])
            .or_else(|| first("workspace_roots"))
            .or_else(|| first("workspacePaths"))?;
        let mut out = json!({
            "session_id": format!("{}:{id}", self.id),
            "cwd": drive(cwd),
            "hook_event_name": event,
        });
        if event == "PermissionRequest" {
            out["tool_name"] = input.get("tool_name")?.clone();
            out["tool_input"] = input.get("tool_input")?.clone();
        }
        Some(out)
    }

    /// Its hooks file.
    pub fn path(&self) -> Option<PathBuf> {
        let moved = self.home.and_then(std::env::var_os).map(PathBuf::from);
        let dir = moved.or_else(|| {
            let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
            Some(PathBuf::from(home).join(self.dir))
        })?;
        Some(dir.join(self.file))
    }

    fn mine(&self, hook: &Value) -> bool {
        hook["command"].as_str().is_some_and(|c| {
            c.to_ascii_lowercase().contains("nyx.exe")
                && c.contains(&format!("{HOOK_ARG} {} ", self.id))
        })
    }

    /// Whether `group`, a named one, holds nothing but Nyx's hooks.
    fn my_group(&self, group: &Value) -> bool {
        let mut hooks = group
            .as_object()
            .into_iter()
            .flat_map(Map::values)
            .flat_map(|list| list.as_array().into_iter().flatten())
            .flat_map(|entry| match entry["hooks"].as_array() {
                Some(hooks) => hooks.iter().collect(),
                None => vec![entry],
            })
            .peekable();
        hooks.peek().is_some() && hooks.all(|hook| self.mine(hook))
    }

    fn remove(&self, settings: &mut Map<String, Value>) {
        if self.shape != Shape::Named {
            strip(settings, |hook| self.mine(hook));
        } else if settings.get(GROUP).is_some_and(|g| self.my_group(g)) {
            settings.remove(GROUP);
        }
    }

    /// The command line that runs `exe` for `event`.
    fn command(&self, exe: &str, event: &str) -> Result<String, String> {
        // Each of these means something to one of the shells, some of them even in quotes.
        if exe.contains(|c: char| c.is_control() || "&<>()@^|%!'\"`$;".contains(c)) {
            return Err(
                "Nyx'in klasör yolunda kabuğun yanlış okuyacağı bir karakter var; dokunmadım."
                    .into(),
            );
        }
        let exe = exe.replace('/', "\\");
        let program = match (self.powershell, exe.contains(' ')) {
            // A quoted path alone is only a text to PowerShell.
            (true, _) => format!("& '{exe}'"),
            (false, true) => format!("\"{exe}\""),
            (false, false) => exe,
        };
        Ok(format!("{program} {HOOK_ARG} {} {event}", self.id))
    }

    fn add(&self, settings: &mut Map<String, Value>, exe: &str) -> Result<(), String> {
        let named = self.shape == Shape::Named;
        if named && settings.contains_key(GROUP) {
            return Err("\"nyx\" adlı bir grup zaten var ve Nyx'in değil; dokunmadım.".into());
        }
        let events = settings
            .entry(if named { GROUP } else { "hooks" })
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or(BAD)?;
        for &(own, event) in self.events {
            let command = self.command(exe, own)?;
            let seconds = if event == "PermissionRequest" {
                ASK_TIMEOUT
            } else {
                TELL_TIMEOUT
            };
            let hook = json!({"type": "command", "command": command, "timeout": seconds});
            let entry = match self.shape {
                Shape::Groups => json!({"hooks": [hook]}),
                Shape::MatchedMillis => {
                    let mut hook = hook;
                    hook["timeout"] = json!(seconds * 1000);
                    json!({"matcher": "*", "hooks": [hook]})
                }
                Shape::Named if own.ends_with("ToolUse") => {
                    json!({"matcher": "*", "hooks": [hook]})
                }
                Shape::Named => hook,
                Shape::Flat => json!({"command": command}),
            };
            events
                .entry(own)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or(BAD)?
                .push(entry);
        }
        if self.shape == Shape::Flat {
            settings.entry("version").or_insert_with(|| json!(1));
        }
        Ok(())
    }

    /// Whether the file at `path` holds Nyx's hooks.
    pub fn connected(&self, path: &Path) -> bool {
        self.plan_disconnect(path)
            .is_ok_and(|plan| !plan.diff.is_empty())
    }

    /// What connecting `exe`, the full path of `nyx.exe`, changes; writes nothing.
    pub fn plan_connect(&self, path: &Path, exe: &str) -> Result<Plan, String> {
        Plan::of(path, format!("Bağlandı. {}", self.next), |settings| {
            self.remove(settings);
            self.add(settings, exe)
        })
    }

    /// What taking Nyx out changes; writes nothing.
    pub fn plan_disconnect(&self, path: &Path) -> Result<Plan, String> {
        Plan::of(path, "Bağlantı kaldırıldı.".into(), |settings| {
            self.remove(settings);
            Ok(())
        })
    }
}

/// A folder given as the path of a URL, `/c:/x`, as Windows knows it.
fn drive(path: &str) -> &str {
    match path.as_bytes() {
        [b'/', letter, b':', ..] if letter.is_ascii_alphabetic() => &path[1..],
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::hook::{self, Request};

    const EXE: &str = r"C:\nyx\nyx.exe";

    fn agent(id: &str) -> &'static Agent {
        find(id).unwrap()
    }

    fn file(name: &str, text: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-agent-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hooks.json");
        if let Some(text) = text {
            fs::write(&path, text).unwrap();
        }
        path
    }

    fn json_of(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn only_a_permission_request_of_one_that_has_them_asks() {
        let input = json!({"session_id": "1", "cwd": "/p", "tool_name": "Bash",
            "tool_input": {"command": "ls"}, "hook_event_name": "PermissionRequest"});
        for agent in &AGENTS {
            for (own, event) in agent.events {
                let out = agent.normalize(own, &input).unwrap();
                let asks = agent.id == "codex" && *event == "PermissionRequest";
                assert_eq!(hook::request(&out).is_some(), asks, "{} {own}", agent.id);
            }
            assert_eq!(agent.normalize("PreToolUse", &input), None);
            // Nothing decided says nothing that could be read as a decision.
            assert!(matches!(agent.silent, None | Some("{}")));
        }
        let out = agent("codex").normalize("PermissionRequest", &input);
        assert_eq!(
            hook::request(&out.unwrap()),
            Some(Request::Permission {
                tool: "Bash".into(),
                detail: "ls".into()
            })
        );
    }

    #[test]
    fn no_event_before_a_tool_is_hooked() {
        for agent in &AGENTS {
            for (own, _) in agent.events {
                let own = own.to_lowercase();
                assert!(!own.starts_with("pretool") && !own.starts_with("beforetool"));
            }
        }
    }

    #[test]
    fn each_payload_becomes_a_session() {
        let normal = |id: &str, event, input| agent(id).normalize(event, &input);
        assert_eq!(
            normal(
                "cursor",
                "beforeSubmitPrompt",
                json!({"conversation_id": "c", "workspace_roots": ["/c:/w/proj"],
                    "prompt": "secret", "rate_limits": {}})
            ),
            Some(json!({"session_id": "cursor:c", "cwd": "c:/w/proj",
                "hook_event_name": "UserPromptSubmit"}))
        );
        assert_eq!(
            normal(
                "antigravity",
                "Stop",
                json!({"conversationId": "a", "workspacePaths": ["/w"]})
            ),
            Some(json!({"session_id": "antigravity:a", "cwd": "/w", "hook_event_name": "Stop"}))
        );
        assert_eq!(
            normal(
                "gemini",
                "AfterAgent",
                json!({"session_id": "g", "cwd": "/w"})
            ),
            Some(json!({"session_id": "gemini:g", "cwd": "/w", "hook_event_name": "Stop"}))
        );
        for (status, event) in [
            ("completed", "Stop"),
            ("aborted", "Interrupt"),
            ("error", "StopFailure"),
        ] {
            let end = json!({"conversation_id": "c", "workspace_roots": ["/w"], "status": status});
            let told = normal("cursor", "stop", end).unwrap();
            assert_eq!(told["hook_event_name"], event);
        }
        for odd in [
            json!(null),
            json!([]),
            json!({"session_id": 3, "cwd": "/w"}),
            json!({"session_id": "x", "workspace_roots": "y"}),
        ] {
            assert_eq!(normal("cursor", "stop", odd), None);
        }
    }

    #[test]
    fn a_session_is_shown_with_its_agent() {
        assert_eq!(label("codex:1", "nyx"), "Codex · nyx");
        assert_eq!(label("0b1f-22", "nyx"), "nyx");
        assert_eq!(label("other:1", "nyx"), "nyx");
    }

    #[test]
    fn connecting_keeps_what_is_the_users_and_disconnecting_brings_it_back() {
        for (id, own) in [
            (
                "codex",
                r#"{"description":"d","hooks":{"Stop":[{"hooks":[{"command":"a"}]}]}}"#,
            ),
            (
                "gemini",
                r#"{"theme":"x","hooks":{"AfterTool":[{"matcher":"m","hooks":[{"command":"a"}]}]}}"#,
            ),
            (
                "antigravity",
                r#"{"guard":{"PreToolUse":[{"matcher":"x","hooks":[{"command":"a"}]}]}}"#,
            ),
            (
                "cursor",
                r#"{"version":1,"hooks":{"stop":[{"command":"a"}],"afterFileEdit":[{"command":"b"}]}}"#,
            ),
        ] {
            let agent = agent(id);
            let path = file(id, Some(own));
            assert!(!agent.connected(&path), "{id}");
            let plan = agent.plan_connect(&path, EXE).unwrap();
            assert!(plan.diff.contains(HOOK_ARG), "{id}");
            assert_eq!(fs::read_to_string(&path).unwrap(), own, "only shown yet");
            plan.apply().unwrap();
            assert!(agent.connected(&path), "{id}");
            let again = agent.plan_connect(&path, EXE).unwrap();
            assert_eq!(again.diff, "", "{id}: no doubles");
            agent.plan_disconnect(&path).unwrap().apply().unwrap();
            assert_eq!(
                json_of(&path),
                serde_json::from_str::<Value>(own).unwrap(),
                "{id}"
            );
        }
    }

    #[test]
    fn each_file_gets_its_own_shape() {
        let made = |id: &str| {
            let path = file(&format!("shape-{id}"), None);
            agent(id).plan_connect(&path, EXE).unwrap().apply().unwrap();
            json_of(&path)
        };
        let codex = &made("codex")["hooks"];
        assert_eq!(
            codex["PermissionRequest"][0]["hooks"][0],
            json!({"type": "command", "timeout": ASK_TIMEOUT,
                "command": r"C:\nyx\nyx.exe --agent-hook codex PermissionRequest"})
        );
        assert_eq!(codex["Stop"][0]["hooks"][0]["timeout"], TELL_TIMEOUT);
        let gemini = &made("gemini")["hooks"]["AfterTool"][0];
        assert_eq!(gemini["matcher"], "*");
        assert_eq!(gemini["hooks"][0]["timeout"], TELL_TIMEOUT * 1000);
        assert_eq!(
            gemini["hooks"][0]["command"],
            r"& 'C:\nyx\nyx.exe' --agent-hook gemini AfterTool"
        );
        let antigravity = &made("antigravity")["nyx"];
        assert_eq!(antigravity["PostToolUse"][0]["matcher"], "*");
        assert!(antigravity["Stop"][0]["command"].is_string());
        let cursor = made("cursor");
        assert_eq!(cursor["version"], 1);
        assert_eq!(
            cursor["hooks"]["stop"][0],
            json!({"command": r"C:\nyx\nyx.exe --agent-hook cursor stop"})
        );
    }

    #[test]
    fn a_path_a_shell_could_misread_is_refused() {
        let path = file("path", None);
        for bad in [
            r"C:\a&b\nyx.exe",
            r"C:\x (86)\nyx.exe",
            r"C:\o'n\nyx.exe",
            r"C:\%a%\nyx.exe",
        ] {
            for agent in &AGENTS {
                assert!(agent.plan_connect(&path, bad).is_err(), "{bad}");
            }
        }
        let spaced = agent("codex").command(r"C:\n y\nyx.exe", "Stop").unwrap();
        assert_eq!(spaced, r#""C:\n y\nyx.exe" --agent-hook codex Stop"#);
    }

    #[test]
    fn what_is_not_nyxs_or_not_understood_is_refused() {
        for (id, text) in [
            (
                "antigravity",
                r#"{"nyx":{"Stop":[{"command":"someone else"}]}}"#,
            ),
            ("codex", r#"{"hooks":[]}"#),
            ("cursor", r#"{"hooks":{"stop":{}}}"#),
            ("gemini", "{ // a comment\n}"),
        ] {
            let path = file(&format!("odd-{id}"), Some(text));
            assert!(agent(id).plan_connect(&path, EXE).is_err(), "{id}");
            assert!(!agent(id).connected(&path), "{id}");
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn the_status_line_kept_for_claude_code_is_not_touched() {
        let path = file("status", None);
        let kept = path.with_file_name("nyx-statusline.json");
        fs::write(&kept, "{}").unwrap();
        agent("gemini")
            .plan_connect(&path, EXE)
            .unwrap()
            .apply()
            .unwrap();
        assert!(kept.exists());
    }
}
