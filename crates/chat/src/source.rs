//! Who can answer: the model of Nyx, the two signed-in CLIs, the model servers of this computer and
//! the services that speak OpenAI's chat completions. Parts are ported, see `NOTICE`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The most of a service's list of models that is kept, and the longest name.
const MAX_MODELS: usize = 500;
const MAX_MODEL: usize = 200;
/// The longest answer, in tokens.
const MAX_TOKENS: u32 = 4096;
/// The same for the model of Nyx, whose whole context is 4096.
const LOCAL_TOKENS: u32 = 1200;

/// In the order they are offered.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The model Nyx runs herself.
    #[default]
    Local,
    Agy,
    Claude,
    Ollama,
    LmStudio,
    OpenAi,
    Google,
    OpenRouter,
    /// Any other server, at an address the user typed.
    Custom,
}

/// Where a chat completions service is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    /// Plain HTTP on 127.0.0.1; `path` is the part before "/models", without a slash at its end.
    Here { port: u16, path: String },
    /// HTTPS on port 443 of a named host.
    Away { host: String, path: String },
}

impl Address {
    /// As it is shown and as a key is bound to it.
    pub fn text(&self) -> String {
        match self {
            Self::Here { port, path } => format!("http://127.0.0.1:{port}{path}"),
            Self::Away { host, path } => format!("https://{host}{path}"),
        }
    }
}

impl Source {
    pub const ALL: [Self; 9] = [
        Self::Local,
        Self::Agy,
        Self::Claude,
        Self::Ollama,
        Self::LmStudio,
        Self::OpenAi,
        Self::Google,
        Self::OpenRouter,
        Self::Custom,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Local => "Nyx (yerel)",
            Self::Agy => "Agy",
            Self::Claude => "Claude",
            Self::Ollama => "Ollama",
            Self::LmStudio => "LM Studio",
            Self::OpenAi => "OpenAI",
            Self::Google => "Google AI",
            Self::OpenRouter => "OpenRouter",
            Self::Custom => "Kendi sunucun",
        }
    }

    /// Whether it is reached over [`Address`]; the others are Nyx's own model and the CLIs.
    pub fn serves(self) -> bool {
        !matches!(self, Self::Local | Self::Agy | Self::Claude)
    }

    /// Whether the user can give a key for it.
    pub fn takes_key(self) -> bool {
        matches!(
            self,
            Self::OpenAi | Self::Google | Self::OpenRouter | Self::Custom
        )
    }

    /// Whether nothing works without a key.
    pub fn needs_key(self) -> bool {
        self.takes_key() && self != Self::Custom
    }

    /// Its fixed address; none for [`Source::Custom`], whose address is the user's.
    pub fn address(self) -> Option<Address> {
        let here = |port| Address::Here {
            port,
            path: "/v1".into(),
        };
        let away = |host: &str, path: &str| Address::Away {
            host: host.into(),
            path: path.into(),
        };
        match self {
            Self::Ollama => Some(here(11434)),
            Self::LmStudio => Some(here(1234)),
            Self::OpenAi => Some(away("api.openai.com", "/v1")),
            Self::Google => Some(away("generativelanguage.googleapis.com", "/v1beta/openai")),
            Self::OpenRouter => Some(away("openrouter.ai", "/api/v1")),
            Self::Local | Self::Agy | Self::Claude | Self::Custom => None,
        }
    }

    /// Whether what is asked of `model` leaves this computer, or may. A server of the user's own
    /// can hand on to a cloud from wherever it stands, so it always counts; so do the models that
    /// Ollama only passes on, which have "cloud" in their tag.
    pub fn leaves(self, model: &str) -> bool {
        match self {
            Self::Local | Self::LmStudio => false,
            Self::Ollama => model.to_ascii_lowercase().contains("cloud"),
            _ => true,
        }
    }

    /// Models with any of these in their name do not chat.
    fn not_chat(self) -> &'static [&'static str] {
        match self {
            Self::OpenAi => &[
                "embed",
                "tts",
                "whisper",
                "dall-e",
                "audio",
                "realtime",
                "moderat",
                "codex",
                "computer-use",
                "transcribe",
                "image",
                "sora",
                "babbage",
                "davinci",
                "instruct",
            ],
            Self::Google => &["embed", "imagen", "veo", "aqa", "tts", "audio", "live"],
            Self::Ollama | Self::LmStudio | Self::Custom => {
                &["embed", "bge-", "all-minilm", "clip", "rerank"]
            }
            _ => &[],
        }
    }

    /// The names of the chat models in the answer to "/models"; `None` when it is no such list.
    pub fn models(self, answer: &[u8]) -> Option<Vec<String>> {
        let answer: Value = serde_json::from_slice(answer).ok()?;
        let mut names: Vec<String> = answer["data"]
            .as_array()?
            .iter()
            .filter_map(|model| model["id"].as_str())
            .filter(|name| {
                let lower = name.to_lowercase();
                !name.is_empty()
                    && name.len() <= MAX_MODEL
                    && !name.chars().any(char::is_control)
                    && !self.not_chat().iter().any(|part| lower.contains(part))
            })
            .take(MAX_MODELS)
            .map(str::to_owned)
            .collect();
        names.sort();
        names.dedup();
        Some(names)
    }

    /// The request for a streamed answer to `messages`.
    pub fn body(self, model: &str, messages: &[Value]) -> String {
        let mut body = json!({"messages": messages, "stream": true});
        match self {
            // Reasoning models there refuse the older name.
            Self::OpenAi => body["max_completion_tokens"] = json!(MAX_TOKENS),
            Self::Local => {
                body["max_tokens"] = json!(LOCAL_TOKENS);
                body["temperature"] = json!(0.6);
                body["top_p"] = json!(0.9);
                body["min_p"] = json!(0.05);
                // It would otherwise think aloud first.
                body["chat_template_kwargs"] = json!({"enable_thinking": false});
            }
            _ => body["max_tokens"] = json!(MAX_TOKENS),
        }
        if self != Self::Local {
            body["model"] = json!(model);
        }
        body.to_string()
    }
}

/// The address the user typed for a server of their own. Plain HTTP only reaches this computer, as
/// anybody on the way could read it, and HTTPS only a named host on its usual port.
pub fn address(typed: &str) -> Result<Address, &'static str> {
    const BAD: &str = "Adres geçersiz. Örnek: http://127.0.0.1:8080/v1";
    const PLAIN: &str = "Şifresiz http yalnız bu bilgisayardaki sunucuya açılır; https kullan.";
    let typed = typed.trim();
    if typed.is_empty() || typed.len() > 500 || !typed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(BAD);
    }
    let (scheme, rest) = match typed.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.to_ascii_lowercase()), rest),
        None => (None, typed),
    };
    if rest.contains(['@', '?', '#', '\\', '%']) {
        return Err(BAD);
    }
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port.parse::<u16>().map_err(|_| BAD)?)),
        None => (authority, None),
    };
    let host = host.to_ascii_lowercase();
    let mut path = path.trim_end_matches('/');
    for end in ["/chat/completions", "/models"] {
        path = path.strip_suffix(end).unwrap_or(path);
    }
    if path.contains("//") || path.split('/').any(|part| part == "..") {
        return Err(BAD);
    }
    let path = if path.is_empty() { "/v1" } else { path }.to_owned();
    let here = ["127.0.0.1", "localhost"].contains(&host.as_str());
    match scheme.as_deref() {
        None | Some("http") if here => Ok(Address::Here {
            port: port.filter(|port| *port != 0).unwrap_or(80),
            path,
        }),
        Some("http") => Err(PLAIN),
        Some("https") | None if !here => {
            if port.is_some_and(|port| port != 443) {
                return Err("https yalnız 443 numaralı kapıdan açılır.");
            }
            named(&host).then_some(()).ok_or(BAD)?;
            Ok(Address::Away { host, path })
        }
        _ => Err(BAD),
    }
}

/// Whether `host` is a name with a dot, and no number however it is spelled: the last part of an
/// IPv4 address starts with a digit in every spelling.
fn named(host: &str) -> bool {
    let label = |l: &str| {
        !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let Some((_, last)) = host.rsplit_once('.') else {
        return false;
    };
    host.len() <= 253
        && host.split('.').all(label)
        && last.starts_with(|c: char| c.is_ascii_alphabetic())
        && !["localhost", "local", "localdomain", "lan", "internal"].contains(&last)
}

/// Why a service answered with `status`; what it wrote itself is not shown, as it may repeat the key.
pub fn refusal(status: u16) -> String {
    match status {
        401 | 403 => "Anahtar kabul edilmedi.".into(),
        402 => "Hesapta bakiye yok.".into(),
        404 => "Bu model ya da adres bulunamadı.".into(),
        413 => "Sohbet bu model için çok uzun; yeni bir sohbet aç.".into(),
        429 => "Çok istek gitti ya da kota doldu; biraz sonra dene.".into(),
        300..=399 => "Sunucu başka bir adrese yönlendirdi; oraya gitmedim.".into(),
        500..=599 => format!("Sunucuda sorun var (HTTP {status})."),
        _ => format!("Sunucu isteği kabul etmedi (HTTP {status})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here(port: u16, path: &str) -> Result<Address, &'static str> {
        Ok(Address::Here {
            port,
            path: path.into(),
        })
    }

    fn away(host: &str, path: &str) -> Result<Address, &'static str> {
        Ok(Address::Away {
            host: host.into(),
            path: path.into(),
        })
    }

    #[test]
    fn a_typed_address_is_read_the_way_it_is_meant() {
        assert_eq!(address("localhost:8080"), here(8080, "/v1"));
        assert_eq!(address(" http://127.0.0.1:8080/v1/ "), here(8080, "/v1"));
        assert_eq!(
            address("http://LOCALHOST:9/api/v1/chat/completions"),
            here(9, "/api/v1")
        );
        assert_eq!(
            address("https://Api.Example.com/openai/v1/models"),
            away("api.example.com", "/openai/v1")
        );
        assert_eq!(address("api.example.com"), away("api.example.com", "/v1"));
        assert_eq!(
            address("https://api.example.com:443"),
            away("api.example.com", "/v1")
        );
    }

    #[test]
    fn an_unsafe_address_is_refused() {
        for typed in [
            "",
            "http://",
            "http://192.168.1.5:11434",
            "http://example.com/v1",
            "https://192.168.1.5/v1",
            "https://0x7f.1/v1",
            "https://[::1]/v1",
            "https://localhost/v1",
            "https://router/v1",
            "https://nas.local/v1",
            "https://nas.lan/v1",
            "https://nas.localdomain/v1",
            "https://api.internal/v1",
            "https://user:pw@example.com/v1",
            "https://example.com:8443/v1",
            "https://example.com/v1?key=x",
            "https://example.com/../v1",
            "https://example.com/a//b",
            "file:///C:/x",
            "ftp://example.com",
            "localhost:99999",
            "exa mple.com",
            "http://127.0.0.1.example.com/v1",
        ] {
            assert!(address(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn what_may_reach_a_cloud_counts_as_leaving() {
        assert!(!Source::Local.leaves(""));
        assert!(!Source::Ollama.leaves("llama3.2:3b"));
        assert!(!Source::LmStudio.leaves("qwen"));
        assert!(Source::Ollama.leaves("gpt-oss:120b-cloud"));
        assert!(Source::Ollama.leaves("kimi:CLOUD"));
        for source in [
            Source::Agy,
            Source::Claude,
            Source::OpenAi,
            Source::Google,
            Source::OpenRouter,
            Source::Custom,
        ] {
            assert!(source.leaves("x"), "{source:?}");
        }
    }

    #[test]
    fn only_chat_models_are_listed() {
        let answer = br#"{"data":[{"id":"gpt-4o"},{"id":"text-embedding-3"},{"id":"whisper-1"},{"id":"a\nb"},{"x":1},{"id":"gpt-4.1"},{"id":"gpt-4o"}]}"#;
        assert_eq!(
            Source::OpenAi.models(answer).unwrap(),
            ["gpt-4.1", "gpt-4o"]
        );
        assert_eq!(Source::Ollama.models(br#"{"data":[]}"#), Some(Vec::new()));
        assert_eq!(Source::Ollama.models(b"<html>"), None);
        assert_eq!(Source::Ollama.models(br#"{"error":"x"}"#), None);
    }

    #[test]
    fn the_request_names_the_limit_as_the_service_wants_it() {
        let read = |source: Source| -> Value {
            serde_json::from_str(&source.body("m", &[json!({"role": "user", "content": "s"})]))
                .unwrap()
        };
        let openai = read(Source::OpenAi);
        assert_eq!(openai["max_completion_tokens"], MAX_TOKENS);
        assert!(openai["max_tokens"].is_null());
        assert_eq!(openai["model"], "m");
        assert_eq!(openai["stream"], true);
        assert_eq!(read(Source::Ollama)["max_tokens"], MAX_TOKENS);
        let local = read(Source::Local);
        assert_eq!(local["max_tokens"], LOCAL_TOKENS);
        assert!(local["model"].is_null());
    }

    #[test]
    fn a_source_is_kept_by_its_name() {
        for source in Source::ALL {
            let text = serde_json::to_string(&source).unwrap();
            assert_eq!(serde_json::from_str::<Source>(&text).unwrap(), source);
        }
        assert_eq!(
            serde_json::to_string(&Source::LmStudio).unwrap(),
            "\"lmstudio\""
        );
    }
}
