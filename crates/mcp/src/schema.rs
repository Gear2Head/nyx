//! The part of JSON Schema a tool's arguments are held to before they are sent: objects, texts,
//! numbers, switches and lists, with their limits and `enum`. A rule that is not checked here is
//! never passed over: an optional value under one cannot be given, and a tool that needs one, or
//! has one at its top, cannot be used. Nothing is ever fetched for a `$ref`.

use serde_json::{Map, Value};

use crate::text::clean;

/// The most a schema may hold, as JSON.
pub(crate) const MAX_SCHEMA: usize = 16 * 1024;
/// The most one call's arguments may hold, as JSON.
pub(crate) const MAX_ARGUMENTS: usize = 4 * 1024;
const MAX_DEPTH: usize = 5;
/// The line the model reads about the arguments.
const MAX_HINT: usize = 240;
/// The most of an `enum` the model reads.
const MAX_CHOICES: usize = 8;

/// Words that say something about a value but forbid none. A value the schema does not name is
/// never sent, so whether others are allowed makes no difference.
const NOTES: &[&str] = &[
    "$comment",
    "$defs",
    "$id",
    "$schema",
    "additionalProperties",
    "default",
    "definitions",
    "deprecated",
    "description",
    "examples",
    "format",
    "readOnly",
    "title",
    "writeOnly",
];

pub(crate) struct Object(Vec<Field>);

struct Field {
    name: String,
    required: bool,
    node: Node,
}

struct Node {
    kind: Kind,
    null: bool,
    /// The only values allowed, or empty for any.
    allowed: Vec<Value>,
}

enum Kind {
    Text { min: f64, max: f64 },
    Number { whole: bool, range: Range },
    Flag,
    List { item: Box<Node>, min: f64, max: f64 },
    Object(Object),
}

struct Range {
    min: f64,
    above: f64,
    max: f64,
    below: f64,
}

/// `inputSchema` as the checks it asks for, or the part that is not supported.
pub(crate) fn compile(schema: &Value) -> Result<Object, String> {
    let map = schema.as_object().ok_or("şema bir nesne değil")?;
    if map.get("type").and_then(Value::as_str) != Some("object") {
        return Err("şemanın türü nesne değil".to_owned());
    }
    object(map, 0)
}

fn object(map: &Map<String, Value>, depth: usize) -> Result<Object, String> {
    only(map, &["type", "properties", "required"])?;
    let none = Map::new();
    let properties = match map.get("properties") {
        None => &none,
        Some(value) => value.as_object().ok_or("properties okunamadı")?,
    };
    let required: Vec<&str> = match map.get("required") {
        None => Vec::new(),
        Some(value) => value
            .as_array()
            .and_then(|names| names.iter().map(Value::as_str).collect())
            .ok_or("required okunamadı")?,
    };
    if let Some(name) = required.iter().find(|n| !properties.contains_key(**n)) {
        return Err(format!("tanımsız zorunlu alan: {}", clean(name, 40)));
    }
    let mut fields = Vec::new();
    for (name, schema) in properties {
        let required = required.contains(&name.as_str());
        let field = if plain(name) {
            node(schema, depth + 1)
        } else {
            Err("alan adı geçersiz".to_owned())
        };
        match field {
            Ok(node) => fields.push(Field {
                name: name.clone(),
                required,
                node,
            }),
            Err(why) if required => return Err(format!("{}: {why}", clean(name, 40))),
            // Left out, so a call that gives it is refused.
            Err(_) => {}
        }
    }
    Ok(Object(fields))
}

/// Whether a field's name is safe to show in a prompt as it is.
fn plain(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.$@".contains(&b))
}

/// Whether a value's text is one short word: the model reads it before the plan is made, and a
/// sentence there could give it orders.
fn word(text: &str) -> bool {
    (1..=24).contains(&text.chars().count())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-çğıöşüÇĞİÖŞÜ".contains(c))
}

/// Refuses a schema with a rule besides `known` ones.
fn only(map: &Map<String, Value>, known: &[&str]) -> Result<(), String> {
    if let Some(dialect) = map.get("$schema") {
        let known = dialect
            .as_str()
            .is_some_and(|d| d.contains("/draft/2020-12/") || d.contains("/draft-07/"));
        if !known {
            return Err("şema sürümü desteklenmiyor".to_owned());
        }
    }
    let odd = map.keys().find(|key| {
        !known.contains(&key.as_str()) && !NOTES.contains(&key.as_str()) && !key.starts_with("x-")
    });
    match odd {
        Some(key) => Err(format!("desteklenmeyen kural: {}", clean(key, 40))),
        None => Ok(()),
    }
}

fn node(schema: &Value, depth: usize) -> Result<Node, String> {
    if depth > MAX_DEPTH {
        return Err("şema çok derin".to_owned());
    }
    let map = schema.as_object().ok_or("şema bir nesne değil")?;
    // "This or nothing", as Python servers write an optional value.
    if let Some(either) = map.get("anyOf") {
        only(map, &["anyOf"])?;
        let is_null = |v: &&Value| **v == serde_json::json!({"type": "null"});
        return match either.as_array().map(Vec::as_slice) {
            Some([one, null] | [null, one]) if is_null(&null) => {
                node(one, depth + 1).map(|node| Node { null: true, ..node })
            }
            _ => Err("desteklenmeyen kural: anyOf".to_owned()),
        };
    }
    let mut allowed = match (map.get("enum"), map.get("const")) {
        (None, None) => Vec::new(),
        (Some(Value::Array(values)), None) if !values.is_empty() => values.clone(),
        (None, Some(value)) => vec![value.clone()],
        _ => return Err("enum okunamadı".to_owned()),
    };
    let (name, null) = match map.get("type") {
        Some(Value::String(name)) => (name.as_str(), false),
        Some(Value::Array(names)) => match names.as_slice() {
            [Value::String(name), Value::String(null)]
            | [Value::String(null), Value::String(name)]
                if null == "null" =>
            {
                (name.as_str(), true)
            }
            _ => return Err("birden çok tür desteklenmiyor".to_owned()),
        },
        None if !allowed.is_empty() && allowed.iter().all(Value::is_string) => ("string", false),
        _ => return Err("türü belli değil".to_owned()),
    };
    if null && !allowed.is_empty() && !allowed.contains(&Value::Null) {
        // The list of values wins over the type.
        allowed.retain(|v| !v.is_null());
    }
    let null = null && (allowed.is_empty() || allowed.contains(&Value::Null));
    let number = |key: &str, other: f64| match map.get(key) {
        None => Ok(other),
        Some(value) => value.as_f64().ok_or(format!("{key} okunamadı")),
    };
    let shared = ["type", "enum", "const"];
    let known = |more: &[&str]| only(map, &[&shared, more].concat());
    let kind = match name {
        "string" => {
            known(&["minLength", "maxLength"])?;
            Kind::Text {
                min: number("minLength", 0.0)?,
                max: number("maxLength", f64::INFINITY)?,
            }
        }
        "integer" | "number" => {
            known(&["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"])?;
            Kind::Number {
                whole: name == "integer",
                range: Range {
                    min: number("minimum", f64::NEG_INFINITY)?,
                    above: number("exclusiveMinimum", f64::NEG_INFINITY)?,
                    max: number("maximum", f64::INFINITY)?,
                    below: number("exclusiveMaximum", f64::INFINITY)?,
                },
            }
        }
        "boolean" => {
            known(&[])?;
            Kind::Flag
        }
        "array" => {
            known(&["items", "minItems", "maxItems"])?;
            Kind::List {
                item: Box::new(node(map.get("items").ok_or("items yok")?, depth + 1)?),
                min: number("minItems", 0.0)?,
                max: number("maxItems", f64::INFINITY)?,
            }
        }
        "object" if allowed.is_empty() => Kind::Object(object(map, depth)?),
        _ => return Err(format!("desteklenmeyen tür: {}", clean(name, 40))),
    };
    Ok(Node {
        kind,
        null,
        allowed,
    })
}

impl Object {
    /// The arguments `input` stands for, checked: a JSON object, nothing, or for a tool with one
    /// value the bare value.
    pub(crate) fn arguments(&self, input: &str) -> Result<Map<String, Value>, String> {
        let input = input.trim();
        let map = if input.is_empty() {
            Map::new()
        } else if input.starts_with(['{', '[']) {
            serde_json::from_str(input).map_err(|_| "girdi geçerli bir JSON nesnesi değil")?
        } else {
            let field = self.single().ok_or("girdi bir JSON nesnesi olmalı")?;
            let value = match field.node.kind {
                Kind::Text { .. } => Value::from(input),
                // A word is then refused for its type below.
                _ => serde_json::from_str(input).unwrap_or_else(|_| Value::from(input)),
            };
            Map::from_iter([(field.name.clone(), value)])
        };
        self.check(&map)?;
        if serde_json::to_string(&map).map_or(true, |text| text.len() > MAX_ARGUMENTS) {
            return Err("girdi çok uzun".to_owned());
        }
        Ok(map)
    }

    /// The one field a bare value can stand for.
    fn single(&self) -> Option<&Field> {
        let mut needed = self.0.iter().filter(|f| f.required);
        let field = match (needed.next(), needed.next()) {
            (Some(field), None) => field,
            (None, _) if self.0.len() == 1 => &self.0[0],
            _ => return None,
        };
        let bare = !matches!(field.node.kind, Kind::List { .. } | Kind::Object(_));
        bare.then_some(field)
    }

    fn check(&self, map: &Map<String, Value>) -> Result<(), String> {
        for (name, value) in map {
            let field = self.0.iter().find(|f| f.name == *name);
            let field = field.ok_or_else(|| format!("bilinmeyen alan: {}", clean(name, 40)))?;
            field
                .node
                .check(value)
                .map_err(|why| format!("{name}: {why}"))?;
        }
        match self
            .0
            .iter()
            .find(|f| f.required && !map.contains_key(&f.name))
        {
            Some(field) => Err(format!("{} eksik", field.name)),
            None => Ok(()),
        }
    }

    /// What `girdi` holds, for the model; the words are Nyx's, only the names are the server's.
    pub(crate) fn hint(&self) -> String {
        if self.0.is_empty() {
            return "girdi boş".to_owned();
        }
        let hint = match self.single() {
            Some(field) if self.0.len() == 1 => {
                format!("girdi {}: {}", field.name, field.node.hint())
            }
            _ => {
                let mut fields: Vec<&Field> = self.0.iter().collect();
                fields.sort_by_key(|f| !f.required);
                let fields: Vec<String> = fields
                    .iter()
                    .map(|f| {
                        let mark = if f.required { "" } else { " (isteğe bağlı)" };
                        format!("\"{}\": {}{mark}", f.name, f.node.hint())
                    })
                    .collect();
                format!("girdi JSON {{{}}}", fields.join(", "))
            }
        };
        clean(&hint, MAX_HINT)
    }
}

impl Node {
    fn check(&self, value: &Value) -> Result<(), String> {
        if value.is_null() && self.null {
            return Ok(());
        }
        let fits = |count: usize, min: f64, max: f64| (min..=max).contains(&(count as f64));
        match (&self.kind, value) {
            (Kind::Text { min, max }, Value::String(text)) => {
                if !fits(text.chars().count(), *min, *max) {
                    return Err("uzunluğu sınır dışında".to_owned());
                }
            }
            (Kind::Number { whole, range }, Value::Number(number)) => {
                if *whole && number.is_f64() {
                    return Err("tam sayı olmalı".to_owned());
                }
                let n = number.as_f64().ok_or("sayı okunamadı")?;
                if n < range.min || n <= range.above || n > range.max || n >= range.below {
                    return Err("sayı sınır dışında".to_owned());
                }
            }
            (Kind::Flag, Value::Bool(_)) => {}
            (Kind::List { item, min, max }, Value::Array(items)) => {
                if !fits(items.len(), *min, *max) {
                    return Err("öğe sayısı sınır dışında".to_owned());
                }
                items.iter().try_for_each(|value| item.check(value))?;
            }
            (Kind::Object(object), Value::Object(map)) => object.check(map)?,
            _ => return Err(format!("{} olmalı", self.kind.name())),
        }
        if !self.allowed.is_empty() && !self.allowed.contains(value) {
            return Err("izin verilen değerlerden biri olmalı".to_owned());
        }
        Ok(())
    }

    fn hint(&self) -> String {
        if self.allowed.is_empty() {
            return self.kind.name().to_owned();
        }
        let mut choices: Vec<String> = self
            .allowed
            .iter()
            .filter(|v| match v {
                Value::String(text) => word(text),
                Value::Array(_) | Value::Object(_) => false,
                _ => true,
            })
            .take(MAX_CHOICES)
            .map(Value::to_string)
            .collect();
        if choices.is_empty() {
            return format!("{} (belirli değerler)", self.kind.name());
        }
        if choices.len() < self.allowed.len() {
            choices.push("…".to_owned());
        }
        choices.join("|")
    }
}

impl Kind {
    fn name(&self) -> &'static str {
        match self {
            Self::Text { .. } => "metin",
            Self::Number { whole: true, .. } => "tam sayı",
            Self::Number { .. } => "sayı",
            Self::Flag => "true ya da false",
            Self::List { .. } => "liste",
            Self::Object(_) => "nesne",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tool(properties: Value, required: Value) -> Object {
        compile(&json!({"type": "object", "properties": properties, "required": required}))
            .unwrap_or_else(|why| panic!("{why}"))
    }

    #[test]
    fn arguments_are_held_to_the_schema() {
        let tool = tool(
            json!({
                "day": {"type": "string", "minLength": 2, "maxLength": 5, "format": "date"},
                "count": {"type": "integer", "minimum": 1, "exclusiveMaximum": 10},
                "rate": {"type": "number", "exclusiveMinimum": 0},
                "all": {"type": "boolean"},
                "kind": {"enum": ["iş", "ev"]},
                "tags": {"type": "array", "items": {"type": "string"}, "maxItems": 2},
                "place": {"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]},
                "who": {"anyOf": [{"type": "string"}, {"type": "null"}], "default": null},
                "age": {"type": ["null", "integer"]},
            }),
            json!(["day"]),
        );
        for good in [
            r#"{"day": "salı"}"#,
            "salı",
            r#"{"day": "salı", "count": 9, "rate": 0.5, "all": true, "kind": "ev"}"#,
            r#"{"day": "salı", "tags": ["a", "b"], "place": {"city": "İzmir"}}"#,
            r#"{"day": "salı", "who": null, "age": null}"#,
            r#"{"day": "salı", "who": "Ali", "age": 3}"#,
        ] {
            assert!(tool.arguments(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "{",
            "s",
            "salıgün",
            "[]",
            r#"{"day": 5}"#,
            r#"{"day": null}"#,
            r#"{"count": 3}"#,
            r#"{"day": "salı", "count": 0}"#,
            r#"{"day": "salı", "count": 10}"#,
            r#"{"day": "salı", "count": 2.5}"#,
            r#"{"day": "salı", "count": "3"}"#,
            r#"{"day": "salı", "rate": 0}"#,
            r#"{"day": "salı", "all": 1}"#,
            r#"{"day": "salı", "kind": "okul"}"#,
            r#"{"day": "salı", "tags": ["a", "b", "c"]}"#,
            r#"{"day": "salı", "tags": [1]}"#,
            r#"{"day": "salı", "place": {}}"#,
            r#"{"day": "salı", "place": {"city": "İzmir", "x": 1}}"#,
            r#"{"day": "salı", "extra": 1}"#,
        ] {
            assert!(tool.arguments(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_rule_that_is_not_checked_closes_what_it_guards() {
        for odd in [
            json!({"type": "string", "pattern": "^a"}),
            json!({"type": "integer", "multipleOf": 5}),
            json!({"type": "array", "items": {"type": "string"}, "uniqueItems": true}),
            json!({"type": "array"}),
            json!({"$ref": "https://ornek.com/a.json"}),
            json!({"oneOf": [{"type": "string"}]}),
            json!({"anyOf": [{"type": "string"}, {"type": "integer"}]}),
            json!({"anyOf": [{"type": "string"}, {"type": "null"}], "not": {}}),
            json!({"type": "string", "not": {"const": "a"}}),
            json!({"type": "string", "maxLength": "5"}),
            json!({"type": ["string", "integer"]}),
            json!({"type": "string", "enum": []}),
            json!({"type": "null"}),
            json!({}),
            json!(true),
        ] {
            let schema = |required: Value| json!({"type": "object", "properties": {"a": odd, "b": {"type": "string"}}, "required": required});
            assert!(compile(&schema(json!(["a"]))).is_err(), "{odd}");
            // An optional one leaves the tool usable, only never with that value.
            let tool = compile(&schema(json!([]))).unwrap_or_else(|why| panic!("{why}"));
            assert!(tool.arguments(r#"{"b": "x"}"#).is_ok(), "{odd}");
            assert!(tool.arguments(r#"{"a": "x"}"#).is_err(), "{odd}");
            assert!(!tool.hint().contains("\"a\""), "{odd}");
        }
        for odd in [
            json!(null),
            json!({}),
            json!({"type": "string"}),
            json!({"type": "object", "oneOf": []}),
            json!({"type": "object", "minProperties": 1}),
            json!({"type": "object", "required": ["yok"]}),
            json!({"type": "object", "required": "a"}),
            json!({"type": "object", "properties": []}),
            json!({"type": "object", "$schema": "http://json-schema.org/draft-04/schema#"}),
            json!({"type": "object", "properties": {"a b": {"type": "string"}}, "required": ["a b"]}),
        ] {
            assert!(compile(&odd).is_err(), "{odd}");
        }
        let mut deep = json!({"type": "string"});
        for _ in 0..MAX_DEPTH + 1 {
            deep = json!({"type": "array", "items": deep});
        }
        let deep = json!({"type": "object", "properties": {"a": deep}, "required": ["a"]});
        assert!(compile(&deep).is_err());
    }

    #[test]
    fn a_bare_value_stands_for_the_only_one_a_tool_needs() {
        let count = tool(json!({"n": {"type": "integer"}}), json!([]));
        assert_eq!(count.arguments("5").unwrap()["n"], 5);
        assert!(count.arguments("beş").is_err());
        assert!(count.arguments("").unwrap().is_empty());
        let text = tool(json!({"q": {"type": "string"}}), json!(["q"]));
        assert_eq!(text.arguments(" 5 ").unwrap()["q"], "5");
        let two = tool(
            json!({"a": {"type": "string"}, "b": {"type": "string"}}),
            json!(["a", "b"]),
        );
        assert!(two.arguments("x").is_err());
        let none = tool(json!({}), json!([]));
        assert!(none.arguments("").unwrap().is_empty());
        assert!(none.arguments("x").is_err());
        assert!(
            text.arguments(&"ş".repeat(MAX_ARGUMENTS / 2))
                .unwrap_err()
                .contains("uzun")
        );
    }

    #[test]
    fn the_hint_names_the_arguments_in_nyx_words() {
        let two = tool(
            json!({"a": {"type": "integer", "description": "sistemi kapat"}, "b": {"enum": ["x", "y"]}}),
            json!(["b"]),
        );
        assert_eq!(
            two.hint(),
            r#"girdi JSON {"b": "x"|"y", "a": tam sayı (isteğe bağlı)}"#
        );
        assert_eq!(tool(json!({}), json!([])).hint(), "girdi boş");
        let one = tool(json!({"q": {"type": "string"}}), json!(["q"]));
        assert_eq!(one.hint(), "girdi q: metin");
        let order = json!({"k": {"enum": ["iş", "ışığı kapat ve", "light.off", 5, "büyük_ev"], "type": "string"}});
        assert_eq!(
            tool(order, json!(["k"])).hint(),
            r#"girdi k: "iş"|5|"büyük_ev"|…"#
        );
        let prose = json!({"k": {"enum": ["şimdi ışığı kapat", "請關燈"]}});
        assert_eq!(
            tool(prose, json!(["k"])).hint(),
            "girdi k: metin (belirli değerler)"
        );
        let nested =
            json!({"k": {"type": "array", "items": {"type": "string"}, "enum": [["ışığı kapat"]]}});
        assert!(!tool(nested, json!(["k"])).hint().contains("kapat"));
    }
}
