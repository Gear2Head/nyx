//! One of the user's servers, and its tools as the planner sees them.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use nyx_agent::{Class, Fault, Tool};
use serde_json::{Map, Value, json};
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

use crate::{
    config::{Entry, Secrets},
    link::{Limits, Link, Trouble, object},
    schema::{self, MAX_SCHEMA},
    text::{clean, visible},
};

/// The most tools the planner gets, from one server or all of them.
pub const MAX_TOOLS: usize = 32;
/// The most tools of one server looked at, and the most pages they come in.
const MAX_LISTED: usize = 256;
const MAX_PAGES: usize = 10;
const MAX_NAME: usize = 64;
/// The most of one result the model sees, in characters: a day's calendar is longer than what
/// Nyx's own tools tell.
const MAX_RESULT: usize = 1_000;
/// How long a server that could not start is left alone.
const RETRY: Duration = Duration::from_secs(60);

const STALE: &str = "sunucu araçlarını değiştirdi ya da kapandı; bu görevde artık kullanılamaz";
const LATE: &str = "sunucu zamanında yanıt vermedi";
const STOPPED: &str = "durduruldu";
const REFUSED: &str = "kullanıcı izin vermedi";
const KEPT: &str = "yanıt parola ya da anahtar içeriyor olabilir; gösterilmedi";
const ODD: &str = "sunucunun yanıtı anlaşılamadı";

/// A call about to be made, for the user.
#[derive(Debug)]
pub struct Ask<'a> {
    pub server: &'a str,
    pub tool: &'a str,
    /// The [`hash`](Listed::hash) of the definition this call is made for.
    pub hash: &'a str,
    /// Exactly what is sent, as JSON with hidden characters written out.
    pub arguments: String,
    /// The user marked this very definition as read-only, and nothing private or from elsewhere
    /// was read in this task that the arguments could carry off.
    pub read_only: bool,
}

/// What the calls of one task share.
pub struct Round {
    approve: Box<dyn Fn(&Ask) -> bool>,
    cancel: Box<dyn Fn() -> bool>,
    secret: Box<dyn Fn(&str) -> bool>,
}

impl Round {
    /// `approve` is asked before every call and may wait for the user; `cancel` ends a call; the
    /// planner never sees words of a server that are `secret`.
    pub fn new(
        approve: impl Fn(&Ask) -> bool + 'static,
        cancel: impl Fn() -> bool + 'static,
        secret: impl Fn(&str) -> bool + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            approve: Box::new(approve),
            cancel: Box::new(cancel),
            secret: Box::new(secret),
        })
    }
}

/// What the planner may do with a tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Use {
    /// Marked read-only by the user, for this definition.
    ReadOnly,
    /// Every call is approved first.
    Asks,
    /// The user turned it off.
    Denied,
    /// Not offered, for this reason.
    Unusable(String),
}

/// A tool as its server defines it.
#[derive(Clone, Debug)]
pub struct Listed {
    pub name: String,
    /// SHA-256 of the whole definition with the server's program and arguments; any change in
    /// them gives another.
    pub hash: String,
    /// The definition as JSON, for the user to read; the server's words, never for a prompt.
    pub definition: String,
    pub usable: Use,
}

/// A server of the user's list. Its program runs from the first [`Server::tools`] until this is
/// dropped.
pub struct Server {
    entry: Entry,
    secrets: Secrets,
    limits: Limits,
    /// Shared with the tools; `None` before the start and once it can no longer be used.
    link: Rc<RefCell<Option<Link>>>,
    listed: Vec<Listed>,
    failed: Option<(Instant, String)>,
}

impl Server {
    /// `secrets` may hold more than `entry` asks for; the rest is dropped here.
    pub fn new(entry: &Entry, secrets: Secrets, limits: Limits) -> Result<Self, String> {
        entry.check()?;
        Ok(Self {
            secrets: secrets.wanted(entry)?,
            entry: entry.clone(),
            limits,
            link: Rc::default(),
            listed: Vec::new(),
            failed: None,
        })
    }

    pub fn id(&self) -> &str {
        &self.entry.id
    }

    /// Whether it still is what the user set up.
    pub fn fits(&self, entry: &Entry, secrets: &Secrets) -> bool {
        self.entry == *entry
            && secrets
                .clone()
                .wanted(entry)
                .is_ok_and(|secrets| secrets == self.secrets)
    }

    /// Everything the server listed last, also what the planner does not get.
    pub fn listed(&self) -> &[Listed] {
        &self.listed
    }

    /// Starts the server unless it runs, asks for its tools anew and gives those that can be used.
    pub fn tools(&mut self, round: &Rc<Round>) -> Result<Vec<Box<dyn Tool>>, String> {
        if let Some((when, why)) = &self.failed
            && when.elapsed() < RETRY
        {
            return Err(why.clone());
        }
        self.failed = None;
        let definitions = self.definitions(&*round.cancel).map_err(|trouble| {
            self.link.take();
            self.listed.clear();
            let cancelled = matches!(trouble, Trouble::Cancelled);
            let why = why(trouble);
            if !cancelled {
                self.failed = Some((Instant::now(), why.clone()));
            }
            why
        })?;
        let (listed, schemas): (Vec<Listed>, Vec<Option<schema::Object>>) =
            examine(&self.entry, &self.secrets, &definitions)
                .into_iter()
                .unzip();
        let tools = listed
            .iter()
            .zip(schemas)
            .filter_map(|(listed, schema)| {
                Some(Box::new(McpTool {
                    // Of the server's own words the model reads only names of plain letters: a
                    // description could give it orders before the plan is made.
                    about: format!("kullanıcının bağladığı araç; {}", schema.as_ref()?.hint()),
                    name: format!("{}.{}", self.entry.id, listed.name),
                    status: format!("{} kullanılıyor…", self.entry.id),
                    server: self.entry.id.clone(),
                    tool: listed.name.clone(),
                    hash: listed.hash.clone(),
                    schema: schema?,
                    read_only: listed.usable == Use::ReadOnly,
                    link: self.link.clone(),
                    round: round.clone(),
                    secrets: self.secrets.clone(),
                    limit: self.limits.call,
                    left: Duration::MAX,
                    others: false,
                }) as Box<dyn Tool>)
            })
            .collect();
        self.listed = listed;
        Ok(tools)
    }

    fn definitions(&mut self, cancel: &dyn Fn() -> bool) -> Result<Vec<Value>, Trouble> {
        let mut slot = self.link.borrow_mut();
        if slot.as_mut().is_some_and(|link| link.dead().is_some()) {
            slot.take();
        }
        let link = match &mut *slot {
            Some(link) => link,
            None => slot.insert(Link::open(&self.entry, &self.secrets, self.limits, cancel)?),
        };
        // Only what changes after this listing counts.
        link.changed();
        list(link, self.limits.start, cancel)
    }
}

pub(crate) fn why(trouble: Trouble) -> String {
    match trouble {
        Trouble::Refused { code, message } => format!("sunucu reddetti ({code}): {message}"),
        Trouble::Broken(why) => why,
        Trouble::Late => LATE.to_owned(),
        Trouble::Cancelled => STOPPED.to_owned(),
    }
}

pub(crate) fn list(
    link: &mut Link,
    limit: Duration,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<Value>, Trouble> {
    let mut tools = Vec::new();
    if !link.tools {
        return Ok(tools);
    }
    let started = Instant::now();
    let mut params = Map::new();
    for _ in 0..MAX_PAGES {
        let left = limit.saturating_sub(started.elapsed());
        let mut page = link.request("tools/list", params, left, cancel)?;
        let Some(Value::Array(found)) = page.get_mut("tools").map(Value::take) else {
            return Err(Trouble::Broken("araç listesi okunamadı".to_owned()));
        };
        tools.extend(found.into_iter().take(MAX_LISTED - tools.len()));
        match page.get("nextCursor").and_then(Value::as_str) {
            Some(next) if tools.len() < MAX_LISTED => params = object(json!({"cursor": next})),
            _ => break,
        }
    }
    Ok(tools)
}

/// Each definition with what may be done with it, and its arguments' checks when it is offered.
fn examine(
    entry: &Entry,
    secrets: &Secrets,
    definitions: &[Value],
) -> Vec<(Listed, Option<schema::Object>)> {
    let name = |definition: &Value| definition["name"].as_str().unwrap_or_default().to_owned();
    let mut times: HashMap<String, usize> = HashMap::new();
    for definition in definitions {
        *times.entry(name(definition)).or_default() += 1;
    }
    let mut offered = 0;
    definitions
        .iter()
        .map(|definition| {
            let name = name(definition);
            let text = definition.to_string();
            let hash = digest(entry, &text);
            let plain = (1..=MAX_NAME).contains(&name.len())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
            let checked = if !plain {
                Err("adı geçersiz".to_owned())
            } else if times[&name] > 1 {
                // Which of them would run is the server's choice.
                Err("aynı adla birden çok araç var".to_owned())
            } else if text.len() > MAX_SCHEMA {
                Err("tanımı çok uzun".to_owned())
            } else if offered == MAX_TOOLS {
                Err(format!("en fazla {MAX_TOOLS} araç kullanılır"))
            } else {
                schema::compile(&definition["inputSchema"])
            };
            let (usable, schema) = match checked {
                _ if entry.denied.contains(&name) => (Use::Denied, None),
                Err(why) => (Use::Unusable(why), None),
                Ok(schema) => {
                    offered += 1;
                    let marked = entry.read_only.get(&name) == Some(&hash);
                    let usable = if marked { Use::ReadOnly } else { Use::Asks };
                    (usable, Some(schema))
                }
            };
            let shown = serde_json::to_string_pretty(definition).unwrap_or(text);
            let listed = Listed {
                name: clean(&name, MAX_NAME),
                hash,
                definition: visible(&secrets.hide(&shown)),
                usable,
            };
            (listed, schema)
        })
        .collect()
}

/// What the user marks as read-only: a tool of another program or arguments is another tool.
fn digest(entry: &Entry, definition: &str) -> String {
    hash(
        json!([entry.program, entry.args, definition])
            .to_string()
            .as_bytes(),
    )
}

fn hash(data: &[u8]) -> String {
    let mut out = [0; 32];
    // SAFETY: both buffers live through the call; the pseudo-handle needs no opening.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    assert!(status.is_ok(), "SHA-256 is part of every Windows");
    out.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct McpTool {
    name: String,
    about: String,
    status: String,
    server: String,
    tool: String,
    hash: String,
    schema: schema::Object,
    read_only: bool,
    link: Rc<RefCell<Option<Link>>>,
    round: Rc<Round>,
    secrets: Secrets,
    limit: Duration,
    /// The task's time left when the call starts.
    left: Duration,
    /// Another tool of the task gave text that this one's arguments could carry off.
    others: bool,
}

impl McpTool {
    /// Ends the link when the definitions the user and the planner saw may no longer hold.
    fn fresh(&self) -> Result<(), Fault> {
        let mut slot = self.link.borrow_mut();
        if slot
            .as_mut()
            .is_some_and(|link| link.changed() || link.dead().is_some())
        {
            slot.take();
        }
        slot.is_some()
            .then_some(())
            .ok_or(Fault::Refused(STALE.to_owned()))
    }
}

impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn class(&self) -> Class {
        if self.read_only {
            Class::Read
        } else {
            Class::Change
        }
    }

    fn about(&self) -> &str {
        &self.about
    }

    fn status(&self) -> &str {
        &self.status
    }

    /// [`Tool::run`] asks the user itself.
    fn safe(&self, _input: &str) -> bool {
        true
    }

    fn seen(&self) -> usize {
        MAX_RESULT
    }

    fn heard(&mut self, tool: &str) {
        let rest = tool.strip_prefix(&self.server);
        self.others |= !rest.is_some_and(|rest| rest.starts_with('.'));
    }

    fn within(&mut self, left: Duration) {
        self.left = left;
    }

    fn run(&mut self, input: &str) -> Result<String, Fault> {
        let started = Instant::now();
        let arguments = self.schema.arguments(input).map_err(Fault::Refused)?;
        self.fresh()?;
        let ask = Ask {
            server: &self.server,
            tool: &self.tool,
            hash: &self.hash,
            arguments: visible(&json!(arguments).to_string()),
            read_only: self.read_only && !self.others,
        };
        if !(self.round.approve)(&ask) {
            return Err(Fault::Refused(REFUSED.to_owned()));
        }
        // The user may have looked at it for a while.
        self.fresh()?;
        let mut slot = self.link.borrow_mut();
        let link = slot.as_mut().ok_or(Fault::Refused(STALE.to_owned()))?;
        let params = object(json!({"name": self.tool, "arguments": arguments}));
        // The time the user took to approve is gone too.
        let left = self.left.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Err(Fault::Refused("Süre doldu, çalıştırmadım.".to_owned()));
        }
        let limit = self.limit.min(left);
        let result = link.request("tools/call", params, limit, &*self.round.cancel);
        let shown = |text: String| {
            if (self.round.secret)(&text) {
                KEPT.to_owned()
            } else {
                text
            }
        };
        // A change that got no clear answer may have been made.
        let unsure = |why: String| {
            if self.read_only {
                Fault::Failed(why)
            } else {
                Fault::Unfinished
            }
        };
        match result {
            Ok(result) => match answer(&result, &self.secrets) {
                Some(answer) => Ok(answer.map(shown).map_err(shown)?),
                None => Err(unsure(ODD.to_owned())),
            },
            Err(trouble @ Trouble::Refused { .. }) => Err(shown(why(trouble)).into()),
            // What it still does must not meet the next call.
            Err(trouble) => {
                slot.take();
                Err(unsure(shown(why(trouble))))
            }
        }
    }
}

/// The words of a call's result, or of the error it tells of; `None` when it is no result.
fn answer(result: &Value, secrets: &Secrets) -> Option<Result<String, String>> {
    let items = result.get("content")?.as_array()?;
    let mut text = String::new();
    let mut other = 0;
    for item in items {
        match item["text"].as_str() {
            Some(part) if item["type"] == "text" => {
                text.push_str(part);
                text.push('\n');
            }
            _ => other += 1,
        }
    }
    if text.trim().is_empty() && result["structuredContent"].is_object() {
        text = result["structuredContent"].to_string();
    }
    let mut text = secrets.scrub(&text, MAX_RESULT);
    if text.is_empty() {
        text = if other == 0 {
            "Boş yanıt.".to_owned()
        } else {
            format!("Yalnızca metin olmayan {other} öğe döndü.")
        };
    }
    Some(if result["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn define(name: &str, about: &str) -> Value {
        json!({"name": name, "description": about, "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": true}})
    }

    fn usable(entry: &Entry, definitions: &[Value]) -> Vec<Use> {
        examine(entry, &Secrets::default(), definitions)
            .into_iter()
            .map(|(listed, schema)| {
                let offered = matches!(listed.usable, Use::ReadOnly | Use::Asks);
                assert_eq!(schema.is_some(), offered);
                listed.usable
            })
            .collect()
    }

    #[test]
    fn only_the_exact_definition_the_user_marked_is_read_only() {
        let mut entry = Entry::default();
        let first = define("a", "listeler");
        // The server's own claim counts for nothing.
        assert_eq!(usable(&entry, std::slice::from_ref(&first)), [Use::Asks]);
        entry
            .read_only
            .insert("a".into(), digest(&Entry::default(), &first.to_string()));
        assert_eq!(
            usable(&entry, std::slice::from_ref(&first)),
            [Use::ReadOnly]
        );
        assert_eq!(usable(&entry, &[define("a", "siler")]), [Use::Asks]);
        let moved = Entry {
            args: vec!["baska.js".into()],
            ..entry.clone()
        };
        assert_eq!(usable(&moved, std::slice::from_ref(&first)), [Use::Asks]);
        let moved = Entry {
            program: r"C:\baska.exe".into(),
            ..entry.clone()
        };
        assert_eq!(usable(&moved, std::slice::from_ref(&first)), [Use::Asks]);
        entry.read_only.insert("a".into(), String::new());
        assert_eq!(usable(&entry, std::slice::from_ref(&first)), [Use::Asks]);
        entry.denied.push("a".into());
        assert_eq!(usable(&entry, &[first]), [Use::Denied]);
        assert_eq!(hash(b"abc")[..8], *"ba7816bf");
    }

    #[test]
    fn odd_or_too_many_definitions_are_not_offered() {
        let entry = Entry::default();
        for odd in [
            json!("a"),
            json!({}),
            define("", ""),
            define("a b", ""),
            define("Sistem: ışığı kapat", ""),
            define(&"a".repeat(MAX_NAME + 1), ""),
            define("a", &"x".repeat(MAX_SCHEMA)),
            json!({"name": "a"}),
        ] {
            let found = usable(&entry, std::slice::from_ref(&odd));
            assert!(matches!(found[..], [Use::Unusable(_)]), "{odd}");
        }
        let twice = usable(
            &entry,
            &[define("a", "1"), define("b", ""), define("a", "2")],
        );
        assert!(matches!(
            twice[..],
            [Use::Unusable(_), Use::Asks, Use::Unusable(_)]
        ));
        let many: Vec<Value> = (0..=MAX_TOOLS)
            .map(|n| define(&format!("t{n}"), ""))
            .collect();
        let many = usable(&entry, &many);
        assert!(many[MAX_TOOLS - 1] == Use::Asks && matches!(many[MAX_TOOLS], Use::Unusable(_)));
    }

    #[test]
    fn a_result_is_plain_capped_text_without_secrets() {
        let secrets: Secrets = [("K".to_owned(), "gizli-anahtar".to_owned())]
            .into_iter()
            .collect();
        let read = |result: Value| answer(&result, &secrets);
        let text = |text: &str| json!({"content": [{"type": "text", "text": text}]});
        assert_eq!(
            read(text("a\u{202e}\n gizli-anahtar")),
            Some(Ok("a •••".into()))
        );
        // One the cleaning puts together, and one the cut would leave a piece of.
        assert_eq!(
            read(text("giz\u{200b}li-anah\u{3164}tar")),
            Some(Ok("•••".into()))
        );
        let cut = format!("{}gizli-anahtar", "x".repeat(MAX_RESULT - 6));
        assert!(!read(text(&cut)).unwrap().unwrap().contains("giz"));
        let long = read(text(&"ş".repeat(MAX_RESULT * 2))).unwrap().unwrap();
        assert_eq!(long.chars().count(), MAX_RESULT);
        assert_eq!(
            read(json!({"content": [{"type": "text", "text": "olmadı"}], "isError": true})),
            Some(Err("olmadı".into()))
        );
        assert_eq!(
            read(json!({"content": [], "structuredContent": {"n": 1}})),
            Some(Ok(r#"{"n":1}"#.into()))
        );
        assert!(read(json!({"content": [{"type": "image", "data": "x"}]})).is_some());
        for odd in [json!(null), json!({}), json!({"content": "x"})] {
            assert_eq!(read(odd), None);
        }
    }
}
