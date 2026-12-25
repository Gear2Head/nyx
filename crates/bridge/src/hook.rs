//! What Claude Code sends to its hooks, and the only two things Nyx ever answers: a decision
//! on a permission request, and the answers to the agent's own questions.

use serde_json::{Map, Value, json};

const DENIED: &str = "Kullanıcı bunu Nyx adasında reddetti.";
const QUESTION_TOOL: &str = "AskUserQuestion";
pub const MAX_OPTIONS: usize = 4;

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
}

/// Characters that could make the sheet show something other than what runs.
fn hidden(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
            | '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{e0000}'..='\u{e007f}')
}

/// What `input`, a hook's JSON, asks the user; `None` leaves it to the terminal.
pub fn request(input: &Value) -> Option<Request> {
    let tool = input["tool_name"].as_str()?;
    let args = &input["tool_input"];
    match input["hook_event_name"].as_str()? {
        "PreToolUse" if tool == QUESTION_TOOL => questions(args).map(Request::Questions),
        // Questions come through PreToolUse, and a plan is read in the terminal.
        "PermissionRequest" if tool != QUESTION_TOOL && tool != "ExitPlanMode" => {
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
            // Several choices at once are answered in the terminal.
            if q["multiSelect"].as_bool() == Some(true) {
                return None;
            }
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
            (clean && (1..=MAX_OPTIONS).contains(&options.len()))
                .then_some(Question { text, options })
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

/// The hook's output that answers the questions of `input` with the chosen `labels`.
pub fn answers(input: &Value, questions: &[Question], picks: &[usize]) -> Option<Value> {
    if questions.len() != picks.len() {
        return None;
    }
    let chosen: Option<Map<String, Value>> = questions
        .iter()
        .zip(picks)
        .map(|(q, &i)| Some((q.text.clone(), json!(q.options.get(i)?.0))))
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
        let out = answers(&input, &asked, &[1]).unwrap();
        let updated = &out["hookSpecificOutput"]["updatedInput"];
        assert_eq!(updated["answers"], json!({"Which?": "B"}));
        assert_eq!(updated["questions"], input["tool_input"]["questions"]);
        assert_eq!(answers(&input, &asked, &[2]), None);
        assert_eq!(answers(&input, &asked, &[]), None);
        let mut many = input.clone();
        many["tool_input"]["questions"][0]["multiSelect"] = json!(true);
        assert_eq!(request(&many), None);
    }

    #[test]
    fn only_a_yes_allows() {
        let behavior = |v: Value| v["hookSpecificOutput"]["decision"]["behavior"].clone();
        assert_eq!(behavior(decision(true)), "allow");
        assert_eq!(behavior(decision(false)), "deny");
    }
}
