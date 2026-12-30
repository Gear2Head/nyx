//! What a local agent may do with Nyx through MCP, `nyx mcp`: tell the user something, show how
//! far a piece of work is, add a to-do and ask a question. Nothing here runs, approves or reads
//! anything of the user's. The child only passes a call on over [`crate::wire`]; the running Nyx
//! checks it with [`ask`] and [`Rates`], as whoever holds the token could send it as well.

use std::{
    collections::VecDeque,
    io::{self, BufRead, Write},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::hook::{self, Request, hidden};

/// Names a call on the wire, where hooks send theirs too.
pub const KEY: &str = "nyx_mcp";
/// The revisions spoken, the newest first.
const REVISIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The longest message read; a longer one is passed over.
const MAX_LINE: usize = 64 << 10;
const MAX_NOTICE: usize = 200;
const MAX_TITLE: usize = 60;
const MAX_ID: usize = 40;
const MAX_TODO: usize = 200;
const MAX_QUESTION: usize = 200;
const MAX_LABEL: usize = 60;

/// A call that keeps to its limits. Every text is one plain line.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Notice(String),
    /// Work that goes on; `share` from 0 to 1 when known.
    Activity {
        id: String,
        title: String,
        share: Option<f32>,
    },
    /// The work called this is over.
    Over(String),
    Todo(String),
    /// A hook's input with the question, so it goes the way of the agents' own.
    Question(Value),
}

/// The tools as `tools/list` tells them.
fn list() -> Value {
    let text = |max: usize, about: &str| json!({"type": "string", "minLength": 1, "maxLength": max, "description": about});
    let tool = |name: &str, about: &str, properties: Value, required: &[&str]| {
        json!({"name": name, "description": about, "inputSchema": {"type": "object",
            "properties": properties, "required": required, "additionalProperties": false}})
    };
    json!([
        tool(
            "notify",
            "Show the user a short notice on Nyx's island for a moment. Only for what they should know now.",
            json!({"text": text(MAX_NOTICE, "One line, in the user's language.")}),
            &["text"],
        ),
        tool(
            "activity",
            "Show or update a live activity on Nyx's island, such as a long build. Set done when it is over; it goes by itself after ten minutes without an update.",
            json!({
                "id": text(MAX_ID, "Your own name for this work; the same one updates it."),
                "title": text(MAX_TITLE, "What goes on, in a few words. Needed unless done."),
                "percent": {"type": "number", "minimum": 0, "maximum": 100, "description": "Leave out when not known."},
                "done": {"type": "boolean"}
            }),
            &["id"],
        ),
        tool(
            "add_todo",
            "Add one item to the user's own to-do list in Nyx. The list cannot be read.",
            json!({"text": text(MAX_TODO, "One line, in the user's language.")}),
            &["text"],
        ),
        tool(
            "ask_user",
            "Ask the user one multiple-choice question on Nyx's island and wait up to 20 seconds. The answer is only an opinion: it never stands for a permission. Without an answer, ask in your own conversation.",
            json!({
                "question": text(MAX_QUESTION, "One line, in the user's language."),
                "options": {"type": "array", "minItems": 2, "maxItems": hook::MAX_OPTIONS, "uniqueItems": true,
                    "items": text(MAX_LABEL, "Without commas when several may be picked.")},
                "multi": {"type": "boolean", "description": "Whether several may be picked."}
            }),
            &["question", "options"],
        ),
    ])
}

/// `args[key]` as one plain line of at most `max` characters. A longer one is refused, not cut,
/// so the agent knows what the user saw.
fn line(args: &Value, key: &str, max: usize) -> Result<String, String> {
    plain(&args[key], max).ok_or_else(|| {
        format!("\"{key}\" must be one line of 1 to {max} characters without hidden ones.")
    })
}

fn plain(text: &Value, max: usize) -> Option<String> {
    let text = text.as_str()?.trim();
    let clean = !text.chars().any(|c| hidden(c) || matches!(c, '\n' | '\t'));
    (clean && !text.is_empty() && text.chars().count() <= max).then(|| text.to_owned())
}

/// What the call of `tool` with `args`, from an agent in the folder `cwd`, asks for.
pub fn ask(tool: &str, args: &Value, cwd: &str) -> Result<Ask, String> {
    match tool {
        "notify" => Ok(Ask::Notice(line(args, "text", MAX_NOTICE)?)),
        "add_todo" => Ok(Ask::Todo(line(args, "text", MAX_TODO)?)),
        "activity" => {
            let id = line(args, "id", MAX_ID)?;
            if args["done"] == true {
                return Ok(Ask::Over(id));
            }
            let share = match &args["percent"] {
                Value::Null => None,
                percent => Some(
                    percent
                        .as_f64()
                        .filter(|p| (0.0..=100.0).contains(p))
                        .ok_or("\"percent\" must be a number from 0 to 100.")?
                        as f32
                        / 100.0,
                ),
            };
            Ok(Ask::Activity {
                id,
                title: line(args, "title", MAX_TITLE)?,
                share,
            })
        }
        "ask_user" => question(args, cwd).map(Ask::Question),
        _ => Err("There is no such tool.".into()),
    }
}

fn question(args: &Value, cwd: &str) -> Result<Value, String> {
    let text = line(args, "question", MAX_QUESTION)?;
    let options: Option<Vec<String>> = args["options"]
        .as_array()
        .filter(|all| (2..=hook::MAX_OPTIONS).contains(&all.len()))
        .and_then(|all| all.iter().map(|o| plain(o, MAX_LABEL)).collect());
    let mut options = options.ok_or_else(|| {
        format!(
            "\"options\" must be 2 to {} lines of at most {MAX_LABEL} characters.",
            hook::MAX_OPTIONS
        )
    })?;
    let labels: Vec<Value> = options.iter().map(|o| json!({"label": o})).collect();
    options.sort_unstable();
    options.dedup();
    if options.len() < labels.len() {
        return Err("\"options\" must differ from each other.".into());
    }
    let input = json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "AskUserQuestion",
        "cwd": cwd,
        "tool_input": {"questions": [{
            "question": text,
            "multiSelect": args["multi"] == true,
            "options": labels,
        }]},
    });
    match hook::request(&input) {
        Some(Request::Questions(_)) => Ok(input),
        _ => Err("The question cannot be shown; options may hold no comma with \"multi\".".into()),
    }
}

/// What the user picked, from the hook's output `reply` that answers a [`Ask::Question`].
pub fn picked(reply: &Value) -> Option<&str> {
    let answers = &reply["hookSpecificOutput"]["updatedInput"]["answers"];
    answers.as_object()?.values().next()?.as_str()
}

/// How often each tool was used of late, by all agents together.
#[derive(Debug)]
pub struct Rates([VecDeque<Instant>; 4]);

impl Rates {
    #[expect(clippy::new_without_default, reason = "a static needs it const")]
    pub const fn new() -> Self {
        Self([const { VecDeque::new() }; 4])
    }

    /// Counts `ask` at `now`, or says why it comes too often.
    pub fn take(&mut self, ask: &Ask, now: Instant) -> Result<(), String> {
        const MINUTE: Duration = Duration::from_secs(60);
        let (of, most) = match ask {
            Ask::Notice(_) => (0, 4),
            Ask::Activity { .. } | Ask::Over(_) => (1, 60),
            Ask::Todo(_) => (2, 10),
            Ask::Question(_) => (3, 3),
        };
        let used = &mut self.0[of];
        used.retain(|at| now.saturating_duration_since(*at) < MINUTE);
        if used.len() >= most {
            return Err(format!("Too often: at most {most} a minute. Try later."));
        }
        used.push_back(now);
        Ok(())
    }
}

/// The next line of `input`; `Some(None)` for one longer than [`MAX_LINE`], `None` at the end.
fn next(input: &mut impl BufRead) -> io::Result<Option<Option<Vec<u8>>>> {
    let (mut line, mut long) = (Vec::new(), false);
    loop {
        let bytes = input.fill_buf()?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let end = bytes.iter().position(|b| *b == b'\n');
        let take = end.map_or(bytes.len(), |at| at + 1);
        long |= line.len() + take > MAX_LINE;
        if !long {
            line.extend_from_slice(&bytes[..take]);
        }
        input.consume(take);
        if end.is_some() {
            return Ok(Some((!long).then_some(line)));
        }
    }
}

/// Speaks MCP over `input` and `output` until the agent closes them. `call` does a tool's call
/// and tells what came of it.
pub fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    version: &str,
    call: impl Fn(&str, &Value) -> Result<String, String>,
) -> io::Result<()> {
    while let Some(line) = next(&mut input)? {
        let message = line.and_then(|line| serde_json::from_slice::<Value>(&line).ok());
        let reply = match message {
            Some(message) => match answer(&message, version, &call) {
                Some(reply) => reply,
                None => continue,
            },
            None => error(&Value::Null, -32700, "Not a JSON message of at most 64 KB."),
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
    Ok(())
}

fn error(id: &Value, code: i32, why: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": why}})
}

/// The reply to one `message`; `None` for a notification or a response.
fn answer(
    message: &Value,
    version: &str,
    call: &impl Fn(&str, &Value) -> Result<String, String>,
) -> Option<Value> {
    let Some(method) = message["method"].as_str() else {
        let response = message.get("result").is_some() || message.get("error").is_some();
        return (!response).then(|| error(&Value::Null, -32600, "Not a request."));
    };
    let id = message.get("id")?;
    if !(id.is_string() || id.is_number()) {
        return Some(error(&Value::Null, -32600, "Not a request."));
    }
    let params = &message["params"];
    let result = match method {
        "initialize" => {
            let wanted = REVISIONS
                .into_iter()
                .find(|r| params["protocolVersion"] == *r);
            json!({
                "protocolVersion": wanted.unwrap_or(REVISIONS[0]),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "nyx", "version": version},
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": list()}),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return Some(error(id, -32602, "No tool is named."));
            };
            let said = call(name, &params["arguments"]);
            let failed = said.is_err();
            let text = said.unwrap_or_else(|why| why);
            json!({"content": [{"type": "text", "text": text}], "isError": failed})
        }
        _ => return Some(error(id, -32601, "No such method.")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(input: &str) -> Vec<Value> {
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, "1", |tool, args| {
            ask(tool, args, "C:\\nyx").map(|_| "ok".into())
        })
        .unwrap();
        let out = String::from_utf8(out).unwrap();
        out.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn a_client_is_greeted_told_the_tools_and_may_call_them() {
        let said = talk(concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"notify","arguments":{"text":"hazır"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"run","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"resources/list"}"#,
            "\n",
        ));
        assert_eq!(said.len(), 5, "a notification gets no reply");
        assert_eq!(said[0]["result"]["protocolVersion"], "2025-06-18");
        let tools = said[1]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["notify", "activity", "add_todo", "ask_user"]);
        assert_eq!(said[2]["result"]["isError"], false);
        assert_eq!(said[3]["result"]["isError"], true);
        assert_eq!(said[4]["error"]["code"], -32601);
    }

    #[test]
    fn what_is_no_message_is_refused_and_the_next_one_is_heard() {
        let long = "x".repeat(MAX_LINE + 1);
        let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let said = talk(&format!("{long}\n{{\n[]\n{ping}\n"));
        let codes: Vec<_> = said.iter().map(|s| s["error"]["code"].as_i64()).collect();
        assert_eq!(codes, [Some(-32700), Some(-32700), Some(-32600), None]);
        assert_eq!(said[3]["id"], 1);
    }

    #[test]
    fn a_text_is_one_plain_line_within_its_limit() {
        let notify = |text: &str| ask("notify", &json!({"text": text}), "");
        assert_eq!(notify(" bitti "), Ok(Ask::Notice("bitti".into())));
        for bad in ["", "  ", "a\nb", "a\u{202e}b", &"ş".repeat(MAX_NOTICE + 1)] {
            assert!(notify(bad).is_err(), "{bad:?}");
        }
        assert!(notify(&"ş".repeat(MAX_NOTICE)).is_ok());
        assert!(ask("add_todo", &json!({"text": 3}), "").is_err());
    }

    #[test]
    fn an_activity_has_a_share_only_when_it_is_told() {
        let of = |args: Value| ask("activity", &args, "");
        let known = |share| {
            Ok(Ask::Activity {
                id: "b".into(),
                title: "Derleme".into(),
                share,
            })
        };
        assert_eq!(of(json!({"id": "b", "title": "Derleme"})), known(None));
        let half = json!({"id": "b", "title": "Derleme", "percent": 50});
        assert_eq!(of(half), known(Some(0.5)));
        for bad in [json!(101), json!(-1), json!("5")] {
            assert!(of(json!({"id": "b", "title": "Derleme", "percent": bad})).is_err());
        }
        assert_eq!(
            of(json!({"id": "b", "done": true})),
            Ok(Ask::Over("b".into()))
        );
    }

    #[test]
    fn a_question_goes_the_way_of_the_agents_own_and_its_answer_comes_back() {
        let args = json!({"question": "Hangisi?", "options": ["A", "B"]});
        let Ok(Ask::Question(input)) = ask("ask_user", &args, "C:\\nyx") else {
            panic!()
        };
        let Some(Request::Questions(questions)) = hook::request(&input) else {
            panic!("it may only ever be a question")
        };
        let reply = hook::answers(&input, &questions, &[vec![1]]).unwrap();
        assert_eq!(picked(&reply), Some("B"));
        assert_eq!(picked(&hook::decision(true)), None);
        for bad in [
            json!({"question": "?", "options": ["A"]}),
            json!({"question": "?", "options": ["A", "A"]}),
            json!({"question": "?", "options": ["A", "B", "C", "D", "E"]}),
            json!({"question": "?", "options": ["A,B", "C"], "multi": true}),
            json!({"options": ["A", "B"]}),
        ] {
            assert!(ask("ask_user", &bad, "").is_err(), "{bad}");
        }
        assert!(ask("ask_user", &args, "C:\\a\nb").is_err());
    }

    #[test]
    fn a_call_crosses_the_bridge_as_it_is() {
        let dir = std::env::temp_dir().join(format!("nyx-tools-{}", std::process::id()));
        crate::wire::serve(&dir, |body, _| {
            let call = &body[KEY];
            assert!(hook::request(&body).is_none(), "a call is no hook");
            let ask = ask(call["tool"].as_str()?, &call["arguments"], "");
            Some(json!({"ok": format!("{ask:?}")}))
        })
        .unwrap();
        let mut out = Vec::new();
        let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"add_todo","arguments":{"text":"çöpü \"at\""}}}"#;
        serve(
            format!("{call}\n").as_bytes(),
            &mut out,
            "1",
            |tool, args| {
                let body = json!({KEY: {"tool": tool, "arguments": args}});
                let reply =
                    crate::wire::call(&dir, &body, Duration::from_secs(5)).ok_or("closed")?;
                Ok(reply["ok"].as_str().unwrap_or_default().to_owned())
            },
        )
        .unwrap();
        let said: Value = serde_json::from_slice(&out).unwrap();
        let text = &said["result"]["content"][0]["text"];
        assert_eq!(text, r#"Ok(Todo("çöpü \"at\""))"#);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_tool_has_its_own_rate() {
        let (mut rates, start) = (Rates::new(), Instant::now());
        let notice = Ask::Notice("a".into());
        for _ in 0..4 {
            rates.take(&notice, start).unwrap();
        }
        assert!(rates.take(&notice, start).is_err());
        assert!(rates.take(&Ask::Todo("a".into()), start).is_ok());
        assert!(rates.take(&notice, start + Duration::from_secs(61)).is_ok());
    }
}
