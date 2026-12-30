//! Agents of other machines, through a reverse SSH tunnel the user opens. Each machine has a key
//! of its own, never this install's token, and comes to a listener of its own
//! ([`crate::wire::serve_remote`]). So which machine asks is known from the key it proved to
//! hold, not from what it says, and all it can do is what [`tagged`] lets through.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::{hook, sessions, setup, wire};

/// The same at both ends of the tunnel, as it is part of every proof.
pub const PORT: u16 = 47_831;
const FILE: &str = "agent-remotes.json";
const HOOK: &str = include_str!("remote_hook.py");
/// Before the machine and the agent's own id in the id of a session.
const FAR: &str = "uzak:";
const MAX_MACHINES: usize = 8;
const MAX_NAME: usize = 32;
const MAX_ID: usize = 128;
const MAX_PROJECT: usize = 64;

#[derive(Clone, PartialEq)]
pub struct Machine {
    /// What `ssh` calls it: `sunucu` or `ali@sunucu`.
    pub name: String,
    key: String,
}

/// The machines the user added.
#[derive(Clone, Default)]
pub struct Machines(Vec<Machine>);

/// A name is part of commands, a file's name and a session's id, so only plain ones pass.
fn named(name: &str) -> bool {
    name.len() <= MAX_NAME
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b))
}

impl Machines {
    /// Those kept in `dir`; none when there is no file yet.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let bad = || format!("{FILE} okunamadı; dokunmadım.");
        let text = match fs::read_to_string(dir.join(FILE)) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(bad()),
        };
        let list: Vec<(String, String)> = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                let pair = |m: &Value| {
                    Some((
                        m["name"].as_str()?.to_owned(),
                        m["key"].as_str()?.to_owned(),
                    ))
                };
                v.as_array()?.iter().map(pair).collect()
            })
            .ok_or_else(bad)?;
        let whole = |(name, key): &(String, String)| {
            named(name) && key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
        };
        if !list.iter().all(whole) {
            return Err(bad());
        }
        let machine = |(name, key)| Machine { name, key };
        Ok(Self(list.into_iter().map(machine).collect()))
    }

    fn save(&self, dir: &Path) -> Result<(), String> {
        let list: Vec<Value> = (self.0.iter())
            .map(|m| json!({"name": m.name, "key": m.key}))
            .collect();
        let (file, new) = (dir.join(FILE), dir.join(FILE).with_extension("tmp"));
        fs::create_dir_all(dir)
            .and_then(|()| fs::write(&new, Value::from(list).to_string()))
            .and_then(|()| fs::rename(&new, file))
            .map_err(|e| format!("{FILE} yazılamadı ({e})."))
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|m| m.name.as_str())
    }

    pub fn key(&self, name: &str) -> Option<String> {
        Some(self.0.iter().find(|m| m.name == name)?.key.clone())
    }

    /// Adds `name` with a new key and keeps it in `dir`.
    pub fn add(&mut self, dir: &Path, name: &str) -> Result<(), String> {
        if !named(name) {
            return Err(format!(
                "Makine adı ssh'ta yazdığın gibi olmalı (sunucu ya da ali@sunucu): harf, rakam ve . _ - @, en çok {MAX_NAME} karakter."
            ));
        }
        // Windows takes names that differ in case only for one file.
        if self.names().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(format!("{name} zaten ekli."));
        }
        if self.0.len() >= MAX_MACHINES {
            return Err(format!("En çok {MAX_MACHINES} makine eklenebilir."));
        }
        let key = wire::random().map_err(|e| format!("Anahtar üretilemedi ({e})."))?;
        let mut next = self.clone();
        next.0.push(Machine {
            name: name.to_owned(),
            key,
        });
        next.save(dir)?;
        *self = next;
        Ok(())
    }

    /// Forgets `name` and its key, in `dir` too.
    pub fn forget(&mut self, dir: &Path, name: &str) -> Result<(), String> {
        let mut next = self.clone();
        next.0.retain(|m| m.name != name);
        next.save(dir)?;
        *self = next;
        match fs::remove_file(script(dir, name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(format!("{name} için hazırlanan betik silinemedi ({e})."))
            }
            _ => Ok(()),
        }
    }

    /// Writes the hook of `name` into `dir` and gives the command that installs it there. The
    /// key goes with the file; the command holds none.
    pub fn install(&self, dir: &Path, name: &str) -> Result<String, String> {
        let key = self.key(name).ok_or("Makine bulunamadı.")?;
        let file = script(dir, name);
        fs::write(&file, hook_of(name, &key, PORT))
            .map_err(|e| format!("Betik yazılamadı ({e})."))?;
        Ok(format!(
            "type \"{}\" | ssh {name} \"umask 077; mkdir -p ~/.nyx; cat > ~/.nyx/hook.py; python3 ~/.nyx/hook.py install\"",
            file.display()
        ))
    }
}

fn script(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("agent-remote-{name}.py"))
}

/// The command that opens the tunnel to `name`, only on its loopback.
pub fn tunnel(name: &str) -> String {
    format!(
        "ssh -N -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 -R 127.0.0.1:{PORT}:127.0.0.1:{PORT} {name}"
    )
}

fn hook_of(name: &str, key: &str, port: u16) -> String {
    let events: Vec<Value> = setup::EVENTS
        .iter()
        .map(|e| json!([e.0, e.1, e.2]))
        .collect();
    let kept: Vec<&str> = (hook::KEPT.into_iter())
        .filter(|k| *k != "rate_limits")
        .collect();
    HOOK.replace("\r\n", "\n")
        .replace("@PORT@", &port.to_string())
        .replace("@MACHINE@", name)
        .replace("@KEY@", key)
        .replace("@EVENTS@", &Value::from(events).to_string())
        .replace("@KEPT@", &json!(kept).to_string())
        .replace("@MAX_BODY@", &hook::MAX_BODY.to_string())
}

/// The other machine a session is of; `None` for this one's.
pub fn machine(session: &str) -> Option<&str> {
    Some(session.strip_prefix(FAR)?.split_once(':')?.0)
}

/// What Nyx takes in of `input`, sent by `machine`: a hook's news or request, never a quota or
/// anything else, slimmed again as the sender may be anyone's program. Its session can be taken
/// for none of this computer or another machine, and its folder is only a name, after the
/// machine's, never a path to look at here.
pub fn tagged(machine: &str, input: &Value) -> Option<Value> {
    input["hook_event_name"].as_str()?;
    let mut slim = hook::slim(input)?;
    let plain = |text: &str| !text.chars().any(|c| c.is_control() || hook::hidden(c));
    let id = input["session_id"].as_str()?;
    let project = sessions::project(input["cwd"].as_str()?);
    if id.is_empty() || id.len() > MAX_ID || !plain(id) || !plain(project) {
        return None;
    }
    let project: String = project.chars().take(MAX_PROJECT).collect();
    slim["session_id"] = json!(format!("{FAR}{machine}:{id}"));
    slim["cwd"] = json!(format!("uzak {machine} · {project}"));
    slim.as_object_mut()?.remove("rate_limits");
    Some(slim)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::Sessions;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-remote-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_machine_is_kept_with_its_own_key_until_it_is_forgotten() {
        let dir = dir("kept");
        let mut all = Machines::load(&dir).unwrap();
        all.add(&dir, "ali@sunucu").unwrap();
        all.add(&dir, "ev").unwrap();
        assert_ne!(all.key("ev"), all.key("ali@sunucu"));
        assert!(all.add(&dir, "EV").is_err());
        for bad in [
            "",
            "-oProxyCommand=x",
            "a b",
            "a;b",
            "a:b",
            "ş",
            "a/b",
            "\"a",
        ] {
            assert!(all.add(&dir, bad).is_err(), "{bad}");
        }
        let command = all.install(&dir, "ev").unwrap();
        let key = all.key("ev").unwrap();
        assert!(!command.contains(&key), "a key never goes to the clipboard");
        assert!(script(&dir, "ev").exists());
        all.forget(&dir, "ev").unwrap();
        assert!(!script(&dir, "ev").exists());
        let again = Machines::load(&dir).unwrap();
        assert_eq!(again.names().collect::<Vec<_>>(), ["ali@sunucu"]);
        assert_eq!(again.key("ali@sunucu"), all.key("ali@sunucu"));
        fs::write(dir.join(FILE), "{}").unwrap();
        assert!(Machines::load(&dir).is_err(), "never written over");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_a_machine_sends_is_marked_and_cut_to_a_hook() {
        let sent = json!({"hook_event_name": "PermissionRequest", "session_id": "1",
            "cwd": r"\\evil\share\nyx", "tool_name": "Bash", "tool_input": {"command": "ls"},
            "rate_limits": {"five_hour": {"used_percentage": 99}}, "step": "x", "nyx_tool": {}});
        let got = tagged("ev", &sent).unwrap();
        assert_eq!(
            got,
            json!({"hook_event_name": "PermissionRequest", "session_id": "uzak:ev:1",
                "cwd": "uzak ev · nyx", "tool_name": "Bash", "tool_input": {"command": "ls"}})
        );
        assert!(hook::request(&got).is_some());
        assert_eq!(machine("uzak:ev:codex:1"), Some("ev"));
        assert_eq!(machine("codex:1"), None);
        for (key, bad) in [
            ("session_id", json!("")),
            ("session_id", json!("a\nb")),
            ("cwd", json!("/a\u{202e}b")),
            ("cwd", json!(1)),
            ("hook_event_name", Value::Null),
        ] {
            let mut sent = sent.clone();
            sent[key] = bad;
            assert_eq!(tagged("ev", &sent), None, "{key}");
        }
    }

    #[test]
    fn other_machines_push_out_no_session_of_this_one() {
        let mut all = Sessions::default();
        let event = |id: String| json!({"session_id": id, "cwd": "/p", "hook_event_name": "Stop"});
        all.hear(&event("own".into()));
        for i in 0..40 {
            all.hear(&tagged("ev", &event(i.to_string())).unwrap());
        }
        assert_eq!(all.list[0].id, "own");
        assert_eq!(all.list.last().unwrap().id, "uzak:ev:39");
        for i in 0..40 {
            all.hear(&event(i.to_string()));
        }
        assert!(all.list.iter().all(|s| machine(&s.id).is_none()));
    }

    #[test]
    fn the_hook_is_plain_text_with_nothing_left_to_fill_in() {
        let hook = hook_of("ev", &"a".repeat(64), PORT);
        assert!(hook.is_ascii() && !hook.contains('\r'));
        for name in [
            "@PORT@",
            "@MACHINE@",
            "@KEY@",
            "@EVENTS@",
            "@KEPT@",
            "@MAX_BODY@",
        ] {
            assert!(HOOK.contains(name) && !hook.contains(name), "{name}");
        }
    }

    /// The script itself, run as Claude Code would.
    #[cfg(unix)]
    mod script {
        use std::{
            io::Write,
            process::{Command, Stdio},
            sync::mpsc,
            time::Duration,
        };

        use super::*;

        fn run(home: &Path, args: &[&str], input: &str) -> String {
            let mut child = Command::new("python3")
                .arg(home.join(".nyx/hook.py"))
                .args(args)
                .env("HOME", home)
                .env_remove("CLAUDE_CONFIG_DIR")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            (child.stdin.take().unwrap())
                .write_all(input.as_bytes())
                .unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
        }

        fn home(name: &str, key: &str, port: u16) -> PathBuf {
            let home = dir(name);
            fs::create_dir_all(home.join(".nyx")).unwrap();
            fs::write(home.join(".nyx/hook.py"), hook_of("ev", key, port)).unwrap();
            home
        }

        #[test]
        fn a_request_is_answered_and_only_with_the_right_key() {
            let key = "ab".repeat(32);
            let (heard, hears) = mpsc::channel();
            let own = key.clone();
            let remote = wire::serve_remote(
                0,
                move |name| (name == "ev").then(|| own.clone()),
                move |body, name, _| {
                    let body = tagged(name, &body)?;
                    heard.send(body.clone()).unwrap();
                    hook::request(&body).map(|_| hook::decision(true))
                },
            )
            .unwrap();
            let port = remote.port();
            let mine = home("asks", &key, port);
            let ask = json!({"hook_event_name": "PermissionRequest", "session_id": "1",
                "cwd": "/srv/işler", "tool_name": "Bash", "transcript_path": "/secret",
                "tool_input": {"command": "echo \"çöp\"\n"}});
            let said = run(&mine, &[], &ask.to_string());
            let said: Value = serde_json::from_str(&said).unwrap();
            assert_eq!(said, hook::decision(true));
            let wait = Duration::from_secs(5);
            let got = hears.recv_timeout(wait).unwrap();
            assert_eq!(got["tool_input"], ask["tool_input"]);
            assert_eq!(got["cwd"], "uzak ev · işler");

            let told = json!({"hook_event_name": "PostToolUse", "session_id": "1", "cwd": "/p",
                "tool_name": "Bash", "tool_input": {"command": "cargo login SECRET"}});
            assert_eq!(run(&mine, &[], &told.to_string()), "");
            assert_eq!(
                hears.recv_timeout(wait).unwrap()["step"],
                "çalıştırdı · cargo"
            );

            let other = home("other", &"cd".repeat(32), port);
            assert_eq!(run(&other, &[], &ask.to_string()), "", "a wrong key");
            drop(remote);
            assert_eq!(run(&mine, &[], &ask.to_string()), "", "Nyx listens no more");
            assert!(hears.try_recv().is_err());
            for home in [mine, other] {
                fs::remove_dir_all(home).unwrap();
            }
        }

        #[test]
        fn it_joins_the_settings_and_leaves_them_as_they_were() {
            use std::os::unix::fs::PermissionsExt;
            let home = home("settings", &"ab".repeat(32), PORT);
            let path = home.join(".claude/settings.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let own = json!({"model": "ş", "hooks": {"Stop": [
                {"hooks": [{"type": "command", "command": "bell"}]}]}});
            fs::write(&path, own.to_string()).unwrap();
            let settings =
                || serde_json::from_str::<Value>(&fs::read_to_string(&path).unwrap()).unwrap();
            for _ in 0..2 {
                assert!(run(&home, &["install"], "").contains("kuruldu"));
            }
            let hooks = settings()["hooks"].clone();
            assert_eq!(hooks.as_object().unwrap().len(), setup::EVENTS.len());
            assert_eq!(
                hooks["Stop"].as_array().unwrap().len(),
                2,
                "once, beside the own"
            );
            assert_eq!(hooks["PreToolUse"][0]["matcher"], "AskUserQuestion");
            let script = home.join(".nyx/hook.py");
            let mode = fs::metadata(&script).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            assert!(run(&home, &["uninstall"], "").contains("kald"));
            assert_eq!(settings(), own);
            assert!(!script.exists(), "the key is gone too");
            fs::remove_dir_all(home).unwrap();
        }
    }
}
