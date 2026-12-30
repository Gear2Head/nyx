//! What Claude Code sends to its hooks, and the only two things Nyx ever answers: a decision
//! on a permission request, and the answers to the agent's own questions.

use std::io::Read;

use serde_json::{Map, Value, json};

const DENIED: &str = "Kullanıcı bunu Nyx adasında reddetti.";
const QUESTION_TOOL: &str = "AskUserQuestion";
/// Asks whether a plan may be carried out.
pub(crate) const PLAN: &str = "ExitPlanMode";
pub const MAX_OPTIONS: usize = 4;
/// The most of a hook's input that is read: a tool's output can be many megabytes.
const MAX_READ: u64 = 64 << 20;
/// The most that is passed on. Quoted into a line it at most doubles, which [`crate::wire`]
/// still takes.
const MAX_BODY: usize = (1 << 19) - 1024;
/// The most letters of a step.
const MAX_STEP: usize = 48;
/// All that is passed on of any event, with a [`step`] made of what a tool did; `tool_input` only when the event may ask something.
const KEPT: [&str; 6] = [
    "session_id",
    "cwd",
    "hook_event_name",
    "tool_name",
    "notification_type",
    "rate_limits",
];

#[derive(Debug, PartialEq)]
pub enum Request {
    /// May the agent run `tool`? `detail` is everything it would run with.
    Permission { tool: String, detail: String },
    /// The agent's questions, all of them answerable by one click each.
    Questions(Vec<Question>),
}

#[derive(Debug, PartialEq)]
pub struct Question {
    pub text: String,
    /// Label and description.
    pub options: Vec<(String, String)>,
    /// Several options may be picked.
    pub multi: bool,
}

/// A hook's whole input, as it came.
pub fn read(from: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(MAX_READ).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The part of a hook's `input` Nyx uses: tool outputs, transcripts and prompts are left out. A
/// `tool_input` too big to pass on is left out whole, never cut, so the terminal asks about it.
pub fn slim(input: &Value) -> Option<Value> {
    let input = input.as_object()?;
    let event = input.get("hook_event_name").and_then(Value::as_str);
    let asks = matches!(event, Some("PermissionRequest" | "PreToolUse"));
    let mut slim: Map<String, Value> = KEPT
        .iter()
        .filter_map(|&key| Some((key.to_owned(), input.get(key)?.clone())))
        .collect();
    let fits = |slim: &Map<String, Value>| {
        serde_json::to_string(slim).is_ok_and(|text| text.len() <= MAX_BODY)
    };
    if let Some(args) = input.get("tool_input").filter(|_| asks) {
        slim.insert("tool_input".into(), args.clone());
        if !fits(&slim) {
            slim.remove("tool_input");
        }
    }
    if let Some(step) = step(input).filter(|_| event == Some("PostToolUse")) {
        slim.insert("step".into(), step.into());
    }
    fits(&slim).then_some(Value::Object(slim))
}

/// What the tool of `input` did, in a word and the name of the file or program: "yazdı ·
/// main.rs". Nothing else of what it ran with leaves the hook.
fn step(input: &Map<String, Value>) -> Option<String> {
    let tool = input.get("tool_name")?.as_str()?;
    let args = input.get("tool_input");
    let text = |key: &str| args?.get(key)?.as_str();
    let file = || {
        let path = ["file_path", "notebook_path", "path"]
            .iter()
            .find_map(|key| text(key))?;
        path.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
    };
    // Its very first word and only a plain one: what follows may hold a key or a password, and so
    // may `NAME=value` or a quoted word.
    let program = || {
        let word = text("command")?.split_whitespace().next()?;
        let name = word.rsplit(['/', '\\']).next()?;
        let plain = |c: char| c.is_alphanumeric() || r"._-+/\:~".contains(c);
        word.chars().all(plain).then_some(name)
    };
    let (did, what) = match tool {
        "Read" => ("okudu", file()),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ("yazdı", file()),
        "Bash" | "PowerShell" => ("çalıştırdı", program()),
        "Grep" | "Glob" => ("aradı", None),
        "WebFetch" | "WebSearch" => ("web'e baktı", None),
        _ => (tool, None),
    };
    let step = match what.filter(|what| !what.is_empty()) {
        Some(what) => format!("{did} · {what}"),
        None => did.to_owned(),
    };
    (!step.chars().any(|c| hidden(c) || matches!(c, '\n' | '\t')))
        .then(|| step.chars().take(MAX_STEP).collect())
}

/// Characters that could make the sheet show something other than what runs.
pub(crate) fn hidden(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
            | '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{e0000}'..='\u{e007f}')
}

/// What `input`, a hook's JSON, asks the user; `None` leaves it to the terminal.
pub fn request(input: &Value) -> Option<Request> {
    let tool = input["tool_name"].as_str()?;
    // Without it there is nothing to show, so nothing to allow.
    let args = input.get("tool_input").filter(|args| args.is_object())?;
    // The folder and the tool stand above the text, so they may not disguise it either.
    let folder = input["cwd"].as_str().unwrap_or_default();
    if (tool.chars().chain(folder.chars())).any(|c| hidden(c) || matches!(c, '\n' | '\t')) {
        return None;
    }
    match input["hook_event_name"].as_str()? {
        "PreToolUse" if tool == QUESTION_TOOL => questions(args).map(Request::Questions),
        // Questions come through PreToolUse, and a plan is decided on in the terminal.
        "PermissionRequest" if tool != QUESTION_TOOL && tool != PLAN => {
            let detail = detail(tool, args)?;
            Some(Request::Permission {
                tool: tool.to_owned(),
                detail,
            })
        }
        _ => None,
    }
}

/// The whole input: a shell command as it is, anything else as JSON with every field.
fn detail(tool: &str, args: &Value) -> Option<String> {
    let text = match args["command"].as_str() {
        Some(command) if matches!(tool, "Bash" | "PowerShell") => {
            let mut text = command.to_owned();
            // Fields beyond the command and its description change how it runs.
            let rest: Map<String, Value> = args
                .as_object()?
                .iter()
                .filter(|(key, _)| !matches!(key.as_str(), "command" | "description"))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            if !rest.is_empty() {
                text = format!("{text}\n{}", Value::Object(rest));
            }
            text
        }
        _ => args.to_string(),
    };
    (!text.chars().any(hidden)).then_some(text)
}

fn questions(args: &Value) -> Option<Vec<Question>> {
    let list = args["questions"].as_array()?;
    let questions: Option<Vec<Question>> = list
        .iter()
        .map(|q| {
            let multi = q["multiSelect"].as_bool() == Some(true);
            let options: Option<Vec<(String, String)>> = q["options"]
                .as_array()?
                .iter()
                .map(|o| {
                    let label = o["label"].as_str()?;
                    let about = o["description"].as_str().unwrap_or_default();
                    Some((label.to_owned(), about.to_owned()))
                })
                .collect();
            let options = options?;
            let text = q["question"].as_str()?.to_owned();
            let shown = std::iter::once(&text).chain(options.iter().flat_map(|o| [&o.0, &o.1]));
            let clean = !shown.flat_map(|s| s.chars()).any(hidden);
            // Several labels are answered joined by commas, so none may hold one.
            let told_apart = !multi || options.iter().all(|o| !o.0.contains(','));
            (clean && told_apart && (1..=MAX_OPTIONS).contains(&options.len())).then_some(
                Question {
                    text,
                    options,
                    multi,
                },
            )
        })
        .collect();
    questions.filter(|q| (1..=MAX_OPTIONS).contains(&q.len()))
}

/// The hook's output for the user's yes or no on a permission request.
pub fn decision(allow: bool) -> Value {
    let decision = if allow {
        json!({"behavior": "allow"})
    } else {
        json!({"behavior": "deny", "message": DENIED})
    };
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}})
}

/// The hook's output that answers the questions of `input` with the labels picked for each: one,
/// or at least one where several may be.
pub fn answers(input: &Value, questions: &[Question], picks: &[Vec<usize>]) -> Option<Value> {
    if questions.len() != picks.len() {
        return None;
    }
    let chosen: Option<Map<String, Value>> = questions
        .iter()
        .zip(picks)
        .map(|(q, picks)| {
            if picks.is_empty() || (!q.multi && picks.len() > 1) {
                return None;
            }
            let labels: Option<Vec<&str>> = picks
                .iter()
                .map(|&i| q.options.get(i).map(|o| o.0.as_str()))
                .collect();
            Some((q.text.clone(), json!(labels?.join(", "))))
        })
        .collect();
    let mut updated = input["tool_input"].as_object()?.clone();
    updated.insert("answers".into(), Value::Object(chosen?));
    Some(json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "allow",
        "updatedInput": updated,
    }}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permission(tool: &str, args: Value) -> Value {
        json!({"hook_event_name": "PermissionRequest", "tool_name": tool, "tool_input": args})
    }

    #[test]
    fn a_shell_command_is_shown_as_it_is() {
        let input = permission("Bash", json!({"command": "ls -a", "description": "list"}));
        let Some(Request::Permission { detail, .. }) = request(&input) else {
            panic!()
        };
        assert_eq!(detail, "ls -a");
        let input = permission("Bash", json!({"command": "ls", "run_in_background": true}));
        let Some(Request::Permission { detail, .. }) = request(&input) else {
            panic!()
        };
        assert!(detail.contains("run_in_background"));
    }

    #[test]
    fn text_that_could_mislead_goes_to_the_terminal() {
        for bad in ["a\rb", "a\u{202e}b", "a\u{1b}[2Kb", "a\u{200b}b"] {
            assert_eq!(request(&permission("Bash", json!({"command": bad}))), None);
        }
    }

    #[test]
    fn plans_and_unknown_events_are_left_alone() {
        assert_eq!(request(&permission("ExitPlanMode", json!({}))), None);
        assert_eq!(request(&permission("AskUserQuestion", json!({}))), None);
        assert_eq!(request(&json!({"hook_event_name": "Stop"})), None);
    }

    #[test]
    fn questions_are_answered_with_their_labels() {
        let input = json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{"question": "Which?", "header": "H", "multiSelect": false,
                "options": [{"label": "A", "description": "a"}, {"label": "B"}]}]}});
        let Some(Request::Questions(asked)) = request(&input) else {
            panic!()
        };
        let out = answers(&input, &asked, &[vec![1]]).unwrap();
        let updated = &out["hookSpecificOutput"]["updatedInput"];
        assert_eq!(updated["answers"], json!({"Which?": "B"}));
        assert_eq!(updated["questions"], input["tool_input"]["questions"]);
        assert_eq!(answers(&input, &asked, &[vec![2]]), None);
        assert_eq!(answers(&input, &asked, &[]), None);
        assert_eq!(answers(&input, &asked, &[vec![]]), None);
        assert_eq!(answers(&input, &asked, &[vec![0, 1]]), None, "one only");
    }

    #[test]
    fn several_picks_are_joined_and_need_at_least_one() {
        let mut input = json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{"question": "Which?", "multiSelect": true,
                "options": [{"label": "A"}, {"label": "B"}, {"label": "C"}]}]}});
        let Some(Request::Questions(asked)) = request(&input) else {
            panic!()
        };
        assert!(asked[0].multi);
        let out = answers(&input, &asked, &[vec![0, 2]]).unwrap();
        assert_eq!(
            out["hookSpecificOutput"]["updatedInput"]["answers"],
            json!({"Which?": "A, C"})
        );
        assert_eq!(answers(&input, &asked, &[vec![]]), None);
        input["tool_input"]["questions"][0]["options"][0]["label"] = json!("A, C");
        assert_eq!(request(&input), None, "could be read as two labels");
    }

    #[test]
    fn a_huge_output_is_left_out_and_the_event_still_arrives() {
        let big = "x".repeat(3 << 20);
        let input = json!({"session_id": "1", "cwd": "/p", "hook_event_name": "PostToolUse",
            "tool_name": "Read", "tool_input": {"content": big}, "tool_response": big,
            "tool_output": big, "transcript": big, "prompt": big});
        let bytes = read(input.to_string().as_bytes()).unwrap();
        let slim = slim(&serde_json::from_slice(&bytes).unwrap()).unwrap();
        assert_eq!(
            slim,
            json!({"session_id": "1", "cwd": "/p", "hook_event_name": "PostToolUse",
                "tool_name": "Read", "step": "okudu"})
        );
    }

    #[test]
    fn a_step_names_the_file_or_the_program_and_nothing_more() {
        let step = |tool: &str, args: Value| {
            let input = json!({"session_id": "1", "cwd": "/p", "hook_event_name": "PostToolUse",
                "tool_name": tool, "tool_input": args});
            slim(&input).unwrap()["step"].clone()
        };
        let edit = json!({"file_path": r"C:\x\nyx\main.rs", "new_string": "a secret"});
        assert_eq!(step("Edit", edit), "yazdı · main.rs");
        let run = json!({"command": "/usr/bin/curl -H 'token: abc' https://x"});
        assert_eq!(step("Bash", run), "çalıştırdı · curl");
        for command in [
            "KEY=abc",
            "KEY=abc curl x",
            "PASSWORD=\"hunter two\" curl x",
            "KEY=$(cat /x/secret.txt) curl",
            "mysql<<<hunter2",
            "$env:KEY='abc def'; x",
            "\"/opt/my secret\" x",
        ] {
            assert_eq!(step("Bash", json!({"command": command})), "çalıştırdı");
        }
        assert_eq!(step("Grep", json!({"pattern": "a secret"})), "aradı");
        assert_eq!(step("mcp__x__y", json!({"a": "b"})), "mcp__x__y");
        assert_eq!(
            step("Read", json!({"file_path": "a\u{202e}b"})),
            Value::Null
        );
        let long = json!({"file_path": "x".repeat(500)});
        assert_eq!(
            step("Read", long).as_str().unwrap().chars().count(),
            MAX_STEP
        );
        let asks = permission("Edit", json!({"file_path": "a"}));
        assert_eq!(slim(&asks).unwrap().get("step"), None);
    }

    #[test]
    fn what_is_asked_about_is_passed_whole_or_not_at_all() {
        let command = "echo \"a\"\n".repeat(1000);
        let mut input = permission("Bash", json!({"command": command}));
        input["tool_response"] = json!("x".repeat(2 << 20));
        let small = slim(&input).unwrap();
        assert_eq!(small["tool_input"], input["tool_input"]);
        assert_eq!(request(&small), request(&input));
        let huge = permission("Bash", json!({"command": "x".repeat(MAX_BODY)}));
        let huge = slim(&huge).unwrap();
        assert_eq!(huge["hook_event_name"], "PermissionRequest");
        assert_eq!(request(&huge), None, "the terminal asks");
    }

    #[test]
    fn a_folder_or_tool_name_that_could_disguise_the_text_is_never_shown() {
        for bad in ["nyx\nBash", "nyx\u{202e}", "a\tb"] {
            let mut input = permission("Bash", json!({"command": "ls"}));
            assert!(request(&input).is_some());
            input["cwd"] = json!(bad);
            assert_eq!(request(&input), None, "{bad:?}");
            assert_eq!(request(&permission(bad, json!({"command": "ls"}))), None);
        }
    }

    #[test]
    fn a_request_without_its_input_is_never_shown() {
        for args in [json!(null), json!("ls"), json!(["ls"])] {
            assert_eq!(request(&permission("Bash", args)), None);
        }
        let none = json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash"});
        assert_eq!(request(&none), None);
    }

    #[test]
    fn only_a_yes_allows() {
        let behavior = |v: Value| v["hookSpecificOutput"]["decision"]["behavior"].clone();
        assert_eq!(behavior(decision(true)), "allow");
        assert_eq!(behavior(decision(false)), "deny");
    }
}
