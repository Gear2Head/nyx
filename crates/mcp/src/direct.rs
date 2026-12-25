//! One server asked directly, without a planner, for a caller that knows which of its tools only
//! read. Tools are listed at run time and called without arguments; one that wants any is refused,
//! as nothing here guesses their names. What the server says is untrusted, as everywhere here.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::{
    config::{Entry, Secrets},
    link::{Limits, Link, object},
    server,
};

/// The most of one result, in characters.
const MAX_TEXT: usize = 64 << 10;

/// Calls `tool` of the server `program` started with `args`, and gives the words of its result.
pub fn ask(program: &str, args: &[String], tool: &str, limits: Limits) -> Result<String, String> {
    if !Path::new(program).is_file() {
        return Err(format!("program bulunamadı: {program}"));
    }
    let entry = Entry {
        id: "lychnos".to_owned(),
        program: program.to_owned(),
        args: args.to_vec(),
        on: true,
        ..Entry::default()
    };
    let secrets = Secrets::default();
    let started = Instant::now();
    let never = || false;
    let mut link = Link::open(&entry, &secrets, limits, &never).map_err(server::why)?;
    let tools = server::list(&mut link, limits.start, &never).map_err(server::why)?;
    let definition = tools
        .iter()
        .find(|definition| definition["name"] == tool)
        .ok_or_else(|| format!("sunucuda {tool} aracı yok"))?;
    let required = definition["inputSchema"]["required"].as_array();
    if required.is_some_and(|required| !required.is_empty()) {
        return Err(format!("{tool} aracı argüman istiyor, tahmin etmiyorum"));
    }
    let params = object(json!({"name": tool, "arguments": Value::Object(Default::default())}));
    let left: Duration = limits
        .call
        .saturating_sub(started.elapsed())
        .max(limits.probe);
    let result = link
        .request("tools/call", params, left, &never)
        .map_err(server::why)?;
    // Line by line, so a table stays one: `answer` flattens what it is given.
    let lines: Vec<String> = result["content"]
        .as_array()
        .ok_or_else(|| "sunucunun yanıtı anlaşılamadı".to_owned())?
        .iter()
        .filter_map(|item| item["text"].as_str())
        .flat_map(str::lines)
        .map(crate::text::line)
        .filter(|line| !line.is_empty())
        .collect();
    let mut said = lines.join("\n");
    if let Some((end, _)) = said.char_indices().nth(MAX_TEXT) {
        said.truncate(end);
    }
    if said.is_empty() && result["structuredContent"].is_object() {
        said = result["structuredContent"].to_string();
    }
    if result["isError"] == true {
        Err(said)
    } else if said.is_empty() {
        Ok("Boş yanıt.".to_owned())
    } else {
        Ok(said)
    }
}
