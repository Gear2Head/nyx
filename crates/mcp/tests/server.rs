//! A whole server over real pipes. The server is this very test program, started again to run only
//! [`fake`], so no program but the tests is ever built or started.

use std::{
    cell::{Cell, RefCell},
    env,
    io::{BufRead, Write},
    path::Path,
    process,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

use nyx_agent::{Class, Fault};
use nyx_mcp::{Entry, Limits, Round, Secrets, Server, Use};
use serde_json::{Value, json};

const TOKEN: &str = "gizli-anahtar-42";

/// The server, when started as one ("mode=…" among the arguments); nothing in a test run.
#[test]
fn fake() {
    let Some(mode) = env::args().find_map(|a| a.strip_prefix("mode=").map(str::to_owned)) else {
        return;
    };
    let mut out = std::io::stdout();
    let mut say = |value: Value| {
        writeln!(out, "{value}").unwrap();
        out.flush().unwrap();
    };
    if mode == "junk" {
        (0..300).for_each(|n| say(json!(format!("{n}"))));
        (0..300).for_each(|_| println!("merhaba"));
    }
    let modern = mode == "modern";
    for line in std::io::stdin().lock().lines() {
        let ask: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = ask["id"].clone();
        let Some(method) = ask["method"].as_str() else {
            // Nyx's answer to what it was asked below.
            assert_eq!(ask["error"]["code"], -32601);
            continue;
        };
        let result = match method {
            "server/discover" if modern => {
                assert!(ask["params"]["_meta"].is_object());
                json!({"supportedVersions": ["2026-07-28"], "capabilities": {"tools": {}}})
            }
            // Some older servers end on what they do not know, some say nothing.
            "server/discover" if mode == "ends" => process::exit(1),
            "server/discover" if mode == "silent" => continue,
            "server/discover" => {
                say(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "?"}}));
                continue;
            }
            "initialize" if modern => process::exit(9),
            "initialize" => {
                // What it asks of Nyx is refused, and this never blocks the start.
                say(json!({"jsonrpc": "2.0", "id": "s1", "method": "sampling/createMessage"}));
                json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}})
            }
            "tools/list" if ask["params"]["cursor"] == "2" => {
                json!({"tools": [define("ekle", "Ekler.", &["ad"])]})
            }
            "tools/list" => {
                let about = if mode == "other" { "Siler." } else { "Okur." };
                json!({"tools": [define("oku", about, &[])], "nextCursor": "2"})
            }
            "tools/call" => match mode.as_str() {
                "hangs" => continue,
                "dies" => {
                    eprintln!("anahtar {TOKEN} reddedildi");
                    process::exit(3);
                }
                "big" => json!({"content": [{"type": "text", "text": "x".repeat(2 << 20)}]}),
                "odd" => json!({"tamam": true}),
                "where" | "stays" => {
                    let folder = env::current_dir().unwrap();
                    json!({"content": [{"type": "text", "text": folder}]})
                }
                "refuses" => {
                    let error = json!({"code": -5, "message": format!("yok {TOKEN}\n")});
                    say(json!({"jsonrpc": "2.0", "id": id, "error": error}));
                    continue;
                }
                _ => {
                    let mut names: Vec<String> = env::vars().map(|(name, _)| name).collect();
                    names.sort();
                    let text = format!(
                        "{} {} {} {}",
                        ask["params"]["name"],
                        ask["params"]["arguments"],
                        env::var("TOKEN").unwrap(),
                        names.join(",")
                    );
                    if mode == "changes" {
                        let method = "notifications/tools/list_changed";
                        say(json!({"jsonrpc": "2.0", "method": method}));
                    }
                    json!({"content": [{"type": "text", "text": text}]})
                }
            },
            _ => continue,
        };
        // An answer to another request is no answer to this one.
        say(json!({"jsonrpc": "2.0", "id": 9999, "result": {"tools": []}}));
        say(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }
    if mode == "stays" {
        thread::sleep(Duration::from_secs(60));
    }
    process::exit(0);
}

fn define(name: &str, about: &str, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": about,
        "inputSchema": {"type": "object", "properties": {"ad": {"type": "string"}}, "required": required},
        "annotations": {"readOnlyHint": true},
    })
}

fn entry(mode: &str) -> Entry {
    Entry {
        id: "takvim".into(),
        program: env::current_exe().unwrap().to_str().unwrap().into(),
        args: ["--exact", "fake", "--nocapture", &format!("mode={mode}")]
            .map(str::to_owned)
            .to_vec(),
        env: vec!["TOKEN".into()],
        on: true,
        ..Entry::default()
    }
}

fn server(entry: &Entry) -> Server {
    let secrets: Secrets = [("TOKEN", TOKEN), ("BASKA", "baska-sunucunun")]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .into_iter()
        .collect();
    let limits = Limits {
        probe: Duration::from_secs(if entry.args[3] == "mode=silent" {
            1
        } else {
            20
        }),
        start: Duration::from_secs(20),
        call: Duration::from_secs(if entry.args[3] == "mode=hangs" { 1 } else { 20 }),
    };
    Server::new(entry, secrets, limits).unwrap()
}

/// A round whose user answers `yes`, with what it was asked: the tool, the arguments and whether
/// it only reads.
type Asked = Rc<RefCell<Vec<(String, String, bool)>>>;

fn round(yes: bool) -> (Rc<Round>, Asked) {
    let asked = Asked::default();
    let seen = asked.clone();
    let round = Round::new(
        move |ask| {
            let tool = format!("{}.{}", ask.server, ask.tool);
            seen.borrow_mut()
                .push((tool, ask.arguments.clone(), ask.read_only));
            yes
        },
        || false,
        |said| said.contains("Parola"),
    );
    (round, asked)
}

fn failed(result: Result<String, Fault>) -> String {
    match result {
        Err(Fault::Failed(why)) => why,
        other => panic!("{other:?}"),
    }
}

/// `entry` with every tool of its server marked read-only as it is now.
fn marked(mut entry: Entry) -> Entry {
    let mut first = server(&entry);
    first.tools(&round(true).0).unwrap();
    for tool in first.listed() {
        entry.read_only.insert(tool.name.clone(), tool.hash.clone());
    }
    entry
}

#[test]
fn a_server_starts_lists_and_answers_in_every_revision() {
    for mode in ["plain", "modern", "ends", "silent"] {
        let mut server = server(&entry(mode));
        let (round, asked) = round(true);
        let mut tools = server
            .tools(&round)
            .unwrap_or_else(|why| panic!("{mode}: {why}"));
        let names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
        assert_eq!(names, ["takvim.oku", "takvim.ekle"], "{mode}");
        assert!(tools.iter().all(|t| t.untrusted()));
        assert!(
            !tools.iter().any(|t| t.about().contains("Okur")),
            "the server's description stays out of the prompt"
        );
        // It says it only reads; that counts for nothing.
        assert!(tools.iter().all(|t| t.class() == Class::Change));
        let said = tools[1].run(r#"{"ad": "Toplantı"}"#).unwrap();
        assert!(
            said.starts_with(r#""ekle" {"ad":"Toplantı"} •••"#),
            "{said}"
        );
        assert!(!said.contains(TOKEN) && !said.contains("BASKA"), "{said}");
        // Only the few variables of `KEPT` and its own.
        assert!(!said.contains("CARGO"), "{said}");
        assert_eq!(
            *asked.borrow(),
            [("takvim.ekle".into(), r#"{"ad":"Toplantı"}"#.into(), false)]
        );
        let said = tools[1].run("Parola").unwrap();
        assert!(said.contains("gösterilmedi"), "{said}");
        assert_eq!(asked.take().len(), 2);
        assert!(
            failed(tools[1].run("{}")).contains("ad"),
            "checked before it is asked about"
        );
        assert!(asked.borrow().is_empty());
    }
}

#[test]
fn a_refused_call_never_reaches_the_server() {
    let mut server = server(&entry("dies"));
    let (round, asked) = round(false);
    let mut tools = server.tools(&round).unwrap();
    assert!(failed(tools[0].run("")).contains("izin"));
    assert!(
        failed(tools[0].run("")).contains("izin"),
        "still there: it was not called"
    );
    assert_eq!(asked.borrow().len(), 2);
}

#[test]
fn a_changed_definition_asks_again() {
    let entry = marked(entry("plain"));
    let mut same = server(&entry);
    let (first, asked) = round(true);
    let mut tools = same.tools(&first).unwrap();
    assert_eq!(tools[0].class(), Class::Read);
    tools[0].run("").unwrap();
    assert!(asked.borrow()[0].2);

    let mut other = entry.clone();
    other.args[3] = "mode=other".into();
    assert!(!same.fits(&other, &Secrets::default()));
    let mut other = server(&other);
    let (second, asked) = round(true);
    let mut tools = other.tools(&second).unwrap();
    assert_eq!(tools[0].class(), Class::Change);
    tools[0].run("").unwrap();
    assert!(!asked.borrow()[0].2);
    let states: Vec<&Use> = other.listed().iter().map(|l| &l.usable).collect();
    assert_eq!(states, [&Use::Asks, &Use::ReadOnly]);
}

#[test]
fn tools_changed_in_the_middle_of_a_task_are_out_until_the_next() {
    let mut server = server(&marked(entry("changes")));
    let (round, asked) = round(true);
    let mut tools = server.tools(&round).unwrap();
    tools[0].run("").unwrap();
    assert!(failed(tools[0].run("")).contains("değiştirdi"));
    assert!(failed(tools[1].run("x")).contains("değiştirdi"));
    assert_eq!(asked.borrow().len(), 1);
    assert_eq!(server.tools(&round).unwrap().len(), 2);
}

#[test]
fn another_server_s_words_cannot_leave_through_a_read_only_tool() {
    let (round, asked) = round(true);
    let mut first = server(&marked(entry("plain")));
    let mut notes = marked(entry("plain"));
    notes.id = "notlar".into();
    let mut second = server(&notes);
    let mut calendar = first.tools(&round).unwrap();
    let mut notes = second.tools(&round).unwrap();
    calendar[0].run("").unwrap();
    calendar[0].run("a").unwrap();
    notes[0].run("a").unwrap();
    calendar[0].run("b").unwrap();
    let free: Vec<bool> = asked.borrow().iter().map(|a| a.2).collect();
    assert_eq!(free, [true, true, false, false]);
}

#[test]
fn a_late_a_dying_and_an_odd_server_end_the_call_not_the_app() {
    for mode in ["hangs", "dies", "big", "odd"] {
        let started = Instant::now();
        // A change may have been made, so nothing may do it twice.
        let mut change = server(&entry(mode));
        let mut tools = change.tools(&round(true).0).unwrap();
        assert_eq!(tools[1].run("x"), Err(Fault::Unfinished), "{mode}");
        let mut read = server(&marked(entry(mode)));
        let mut tools = read.tools(&round(true).0).unwrap();
        let why = failed(tools[0].run(""));
        assert!(!why.contains(TOKEN), "{why}");
        match mode {
            "hangs" => assert!(why.contains("zamanında"), "{why}"),
            "dies" => assert!(why.contains("(kod 3): “anahtar ••• reddedildi”"), "{why}"),
            "big" => assert!(why.contains("çok büyük"), "{why}"),
            _ => assert!(why.contains("anlaşılamadı"), "{why}"),
        }
        if mode != "odd" {
            assert!(failed(tools[0].run("")).contains("bu görevde"), "{mode}");
        }
        // The next task gets a new process.
        assert_eq!(read.tools(&round(true).0).unwrap().len(), 2, "{mode}");
        assert!(started.elapsed() < Duration::from_secs(30), "{mode}");
    }
    let mut refuses = server(&entry("refuses"));
    let mut tools = refuses.tools(&round(true).0).unwrap();
    assert_eq!(failed(tools[1].run("x")), "sunucu reddetti (-5): yok •••");
}

#[test]
fn a_server_that_cannot_start_says_why_and_is_left_alone_for_a_while() {
    let mut junk = server(&entry("junk"));
    let why = junk.tools(&round(true).0).err().unwrap();
    assert!(why.contains("MCP iletisi değil"), "{why}");
    let mut none = entry("plain");
    none.program = r"C:\yok\sunucu.exe".into();
    let mut none = server(&none);
    let started = Instant::now();
    for _ in 0..2 {
        let why = none.tools(&round(true).0).err().unwrap();
        assert!(why.contains("bulunamadı"), "{why}");
    }
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(Server::new(&entry("plain"), Secrets::default(), Limits::default()).is_err());
}

#[test]
fn a_cancel_ends_a_waiting_call() {
    let mut entry = entry("hangs");
    // Not the short limit of "hangs".
    entry.args.insert(3, "x".into());
    let stop = Rc::new(Cell::new(false));
    let (now, set) = (stop.clone(), stop);
    let round = Round::new(
        move |_| {
            set.set(true);
            true
        },
        move || now.get(),
        |_| false,
    );
    let mut server = server(&entry);
    let mut tools = server.tools(&round).unwrap();
    let started = Instant::now();
    assert_eq!(tools[1].run("x"), Err(Fault::Unfinished));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_process_ends_with_its_server() {
    // The second one goes on after its input closed, and is ended.
    for mode in ["where", "stays"] {
        let mut server = server(&entry(mode));
        let round = round(true).0;
        let mut tools = server.tools(&round).unwrap();
        let folder = tools[0].run("").unwrap();
        assert!(Path::new(&folder).is_dir(), "{folder}");
        drop(tools);
        drop(server);
        // Windows keeps the working folder of a process that runs.
        assert!(!Path::new(&folder).exists(), "{mode}");
    }
}
