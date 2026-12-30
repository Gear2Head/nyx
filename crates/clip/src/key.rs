//! Whether a text holds a key or a token of a service. Only shapes that services give their own
//! keys count, a known beginning and then as many characters as belong to it, so that a hash, an
//! id or a long word is none.

/// What may follow the beginning of a key.
#[derive(Clone, Copy)]
enum Rest {
    /// Letters and digits.
    Plain,
    /// Also "_" and "-".
    Marks,
    /// Capital letters and digits.
    Capitals,
    /// What a path or a coded value has.
    Web,
}

impl Rest {
    fn holds(self, b: u8) -> bool {
        match self {
            Rest::Plain => b.is_ascii_alphanumeric(),
            Rest::Marks => b.is_ascii_alphanumeric() || b"_-".contains(&b),
            Rest::Capitals => b.is_ascii_uppercase() || b.is_ascii_digit(),
            Rest::Web => b.is_ascii_alphanumeric() || b"_-+/=%".contains(&b),
        }
    }
}

/// How a key begins, how many characters follow at least and at most, and which.
const SHAPES: &[(&str, usize, usize, Rest)] = &[
    // Models: Anthropic, OpenAI, OpenRouter, Groq, xAI, Hugging Face, Replicate, Perplexity, ElevenLabs.
    ("sk-ant-", 32, ANY, Rest::Marks),
    ("sk-proj-", 32, ANY, Rest::Marks),
    ("sk-svcacct-", 32, ANY, Rest::Marks),
    ("sk-admin-", 32, ANY, Rest::Marks),
    ("sk-or-v1-", 32, ANY, Rest::Plain),
    ("sk-", 32, ANY, Rest::Plain),
    ("gsk_", 40, ANY, Rest::Plain),
    ("xai-", 60, ANY, Rest::Plain),
    ("hf_", 30, ANY, Rest::Plain),
    ("r8_", 36, ANY, Rest::Plain),
    ("pplx-", 40, ANY, Rest::Plain),
    ("sk_", 48, ANY, Rest::Plain),
    // Google: an API key, an OAuth secret and an access token.
    ("AIza", 35, 35, Rest::Marks),
    ("GOCSPX-", 28, 28, Rest::Marks),
    ("ya29.", 40, ANY, Rest::Marks),
    // Amazon.
    ("AKIA", 16, 16, Rest::Capitals),
    ("ASIA", 16, 16, Rest::Capitals),
    // Code: GitHub, GitLab, npm, PyPI, Docker.
    ("ghp_", 36, ANY, Rest::Plain),
    ("gho_", 36, ANY, Rest::Plain),
    ("ghu_", 36, ANY, Rest::Plain),
    ("ghs_", 36, ANY, Rest::Plain),
    ("ghr_", 36, ANY, Rest::Plain),
    ("github_pat_", 50, ANY, Rest::Marks),
    ("glpat-", 20, ANY, Rest::Marks),
    ("npm_", 36, 36, Rest::Plain),
    ("pypi-", 50, ANY, Rest::Marks),
    ("dckr_pat_", 20, ANY, Rest::Marks),
    // Slack, Stripe, SendGrid, Shopify, DigitalOcean, Supabase.
    ("xoxb-", 20, ANY, Rest::Marks),
    ("xoxp-", 20, ANY, Rest::Marks),
    ("xoxa-", 20, ANY, Rest::Marks),
    ("xoxr-", 20, ANY, Rest::Marks),
    ("xoxs-", 20, ANY, Rest::Marks),
    ("xoxc-", 20, ANY, Rest::Marks),
    ("xoxd-", 20, ANY, Rest::Web),
    // A link that anybody may post through.
    ("hooks.slack.com/services/T", 36, ANY, Rest::Web),
    ("discord.com/api/webhooks/", 60, ANY, Rest::Web),
    ("xapp-", 20, ANY, Rest::Marks),
    ("sk_live_", 16, ANY, Rest::Plain),
    ("sk_test_", 16, ANY, Rest::Plain),
    ("rk_live_", 16, ANY, Rest::Plain),
    ("rk_test_", 16, ANY, Rest::Plain),
    ("whsec_", 24, ANY, Rest::Web),
    ("SG.", 20, 24, Rest::Marks),
    ("shpat_", 32, ANY, Rest::Plain),
    ("dop_v1_", 40, ANY, Rest::Plain),
    ("sbp_", 40, ANY, Rest::Plain),
    ("sb_secret_", 20, ANY, Rest::Marks),
];
const ANY: usize = usize::MAX;

/// The words before "KEY" that make it one.
const KEY_KINDS: &[&str] = &[
    "ACCOUNT",
    "API",
    "ENCRYPTION",
    "PRIVATE",
    "SECRET",
    "ACCESS",
    "SIGNING",
    "MASTER",
];
/// How a value begins that code reads from somewhere.
const CODE: &[&str] = &[
    "process.",
    "os.",
    "env.",
    "config.",
    "settings.",
    "self.",
    "this.",
];
/// The most of a value that is looked at.
const MOST_VALUE: usize = 400;
/// The words of a name that make its value a secret, and the last ones that make it none.
const SECRET_NAMES: &[&str] = &[
    "PWD", "SIFRE", "SIFREM", "SIFRESI", "PAROLA", "PAROLAM", "PAROLASI", "SECRET", "TOKEN",
    "PASSWORD", "PASSWD", "APIKEY",
];
const PLAIN_NAMES: &[&str] = &[
    "COLOR", "COLOUR", "URL", "URI", "FILE", "PATH", "DIR", "NAME", "ID", "TYPE", "LENGTH",
    "LIMIT", "SIZE", "COUNT", "TTL", "AGE", "EXPIRY", "EXPIRES", "TIMEOUT", "HEADER", "PREFIX",
    "FIELD", "PARAM", "HASH", "HINT", "ENABLED",
];
/// The least a password in a line or a link has.
const LEAST_VALUE: usize = 6;
const LEAST_PASSWORD: usize = 4;
/// The least a value of only letters or only digits has.
const LEAST_WORD: usize = 8;
/// Words after a secret's name that name a kind of value or say something about it.
const PLAIN_VALUES: &[&str] = &[
    "authentication",
    "disabled",
    "encrypted",
    "expected",
    "generated",
    "incorrect",
    "optional",
    "password",
    "passwords",
    "protected",
    "readonly",
    "redacted",
    "required",
    "undefined",
    "belirtilmedi",
    "geçersiz",
    "gerekli",
    "zorunlu",
    "boolean",
    "integer",
    "invalid",
    "missing",
    "nullable",
    "expired",
    "enabled",
];

/// Whether `text` holds a key or a token of a known service, a signed token, a private key, a
/// secret of a settings file or a link with a password.
pub fn holds_key(text: &str) -> bool {
    if text.split("-----BEGIN ").skip(1).any(|rest| {
        rest.lines()
            .next()
            .is_some_and(|l| l.contains("PRIVATE KEY"))
    }) {
        return true;
    }
    let bytes = text.as_bytes();
    // A key begins a word: "task-…" and "disk-…" hold no "sk-".
    (0..bytes.len())
        .filter(|&at| at == 0 || !Rest::Marks.holds(bytes[at - 1]) || escaped(&bytes[..at]))
        .any(|at| shaped(&bytes[at..]) || signed(&bytes[at..]) || discord(&bytes[at..]))
        || text.match_indices(':').any(|(at, _)| telegram(bytes, at))
        || text
            .match_indices(['=', ':'])
            .any(|(at, _)| named(text, at))
        || text.match_indices("://").any(|(at, _)| login(text, at))
}

/// Whether `before` ends with a written escape, as "\\n" or "%22", and no word goes on after it.
fn escaped(before: &[u8]) -> bool {
    matches!(before, [.., b'\\', b'n' | b'r' | b't'])
        || matches!(before, [.., b'%', a, b] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit())
}

/// A variable or a blank of a template: "$NAME", "${..}", "$(..)", "%NAME%", "<..>", "{{..}}".
fn blank(value: &str) -> bool {
    let name = |text: &str, more: &str| {
        text.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || more.contains(c))
    };
    ["${", "$(", "%(", "***"]
        .iter()
        .any(|start| value.starts_with(start))
        // "$env:KEY" and "$HOME/key", but not the "$2b$12$..." of a password's hash.
        || value.strip_prefix('$').is_some_and(|rest| name(rest, ":.[]'-/\\"))
        || value
            .strip_prefix('%')
            .and_then(|rest| rest.strip_suffix('%'))
            .is_some_and(|rest| name(rest, ""))
        // Also one that a space cut before it closed.
        || [('<', '>'), ('[', ']'), ('{', '}')].iter().any(|&(open, close)| {
            value
                .strip_prefix(open)
                .is_some_and(|rest| !rest.contains(close) || rest.ends_with(close))
        })
}

/// What stands for a secret in an example or is filled in later.
fn stands_in(value: &str) -> bool {
    const WHOLE: &[&str] = &[
        "none",
        "null",
        "undefined",
        "true",
        "false",
        "pass",
        "password",
        "passwd",
        "secret",
        "token",
        "parola",
        "şifre",
        "sifre",
    ];
    // One of these as a word of its own: "todo-key", but no key with those letters inside.
    const WORDS: &[&str] = &[
        "your",
        "example",
        "changeme",
        "changethis",
        "placeholder",
        "dummy",
        "örnek",
        "ornek",
        "todo",
        "replace",
        "buraya",
        "anahtar",
        "anahtarım",
        "anahtarın",
        "anahtarınız",
        "insert",
    ];
    const PARTS: &[&str] = &[
        "change_me",
        "change-me",
        "xxxx",
        "...",
        "…",
        "change-this",
        "change_this",
        "api-key",
        "api_key",
        "apikey",
        "-here",
        "_here",
        "yourpass",
        "yourtoken",
        "yoursecret",
        "yourkey",
    ];
    let lower = value.to_lowercase();
    let mut chars = value.chars();
    let first = chars.next();
    first.is_none_or(|first| chars.all(|c| c == first))
        || blank(value)
        || WHOLE.contains(&&*lower)
        || lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| WORDS.contains(&word))
        || PARTS.iter().any(|part| lower.contains(part))
}

/// Whether a value of only letters or only digits can be a password. "authToken" and
/// "SecretString" in code name a variable or a type.
fn wordlike(value: &str, quoted: bool) -> bool {
    let mut pairs = value.chars().zip(value.chars().skip(1));
    let camel = pairs.any(|(a, b)| a.is_lowercase() && b.is_uppercase());
    value.chars().count() >= LEAST_WORD
        && !PLAIN_VALUES.contains(&&*value.to_lowercase())
        && (value.chars().all(|c| c.is_ascii_digit())
            || value.chars().all(char::is_alphabetic)
                && !(camel && (!quoted || secret_name(value))))
}

/// Whether nothing but punctuation or a comment follows on the line: a sentence goes on.
fn ends_line(rest: &str) -> bool {
    let rest = rest.trim_start_matches([' ', '\t', ';', ',']);
    rest.is_empty()
        || rest.starts_with(['\n', '\r', '}', ']', '"', '\'', '`', '#'])
        || rest.starts_with("//")
}

/// The words of a name in capitals: "db_password", "api-key" and "apiKey" have two.
fn name_words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut small = false;
    for c in name.chars() {
        let c = match c {
            'ş' | 'Ş' => 's',
            'ı' | 'İ' => 'i',
            c => c,
        };
        let mark = !c.is_alphanumeric();
        if mark || (small && c.is_ascii_uppercase()) {
            words.push(String::new());
        }
        if let (false, Some(word)) = (mark, words.last_mut()) {
            word.push(c.to_ascii_uppercase());
        }
        small = c.is_ascii_lowercase();
    }
    words
}

/// Whether a setting of this name is a secret.
fn secret_name(name: &str) -> bool {
    let words = name_words(name);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let secret = words.iter().any(|w| SECRET_NAMES.contains(w))
        || words
            .windows(2)
            .any(|two| two[1] == "PASS" || (two[1] == "KEY" && KEY_KINDS.contains(&two[0])));
    // "nextToken" and "page_token" are the place in a list.
    let place = words.ends_with(&["TOKEN"]) && words.iter().any(|w| ["NEXT", "PAGE"].contains(w));
    secret && !place && words.last().is_some_and(|w| !PLAIN_NAMES.contains(w))
}

/// "NAME=value", "name: value" and "\"name\": \"value\"" around the mark at `at`. Around a spaced
/// "=" only a quoted value counts, and code is none. Unless the name is as settings files have it,
/// the value needs letters and digits, as "password: string" is code or plain words.
fn named(text: &str, at: usize) -> bool {
    let colon = text.as_bytes()[at] == b':';
    let (before, after) = (&text[..at], &text[at + 1..]);
    let (name, value) = (before.trim_end_matches(' '), after.trim_start_matches(' '));
    let spaced = !colon && (name.len() < before.len() || value.len() < after.len());
    let name = name.strip_suffix(['"', '\'']).unwrap_or(name);
    let start = name
        .rfind(|c: char| !(c.is_alphanumeric() || "_-".contains(c)))
        .map_or(0, |i| {
            i + name[i..].chars().next().map_or(0, char::len_utf8)
        });
    let name = &name[start..];
    let name = name.strip_prefix("-D").unwrap_or(name);
    if name.eq_ignore_ascii_case("authorization") {
        return authorized(value);
    }
    // "boarding pass: …" is none.
    let alone = || {
        let line = text[..start].rsplit('\n').next().unwrap_or_default();
        let line = line.trim_end();
        line.is_empty() || line.ends_with(['{', ',', ';', '"', '\'', '?', '&'])
    };
    if !(secret_name(name) || (name == "pass" && alone())) {
        return false;
    }
    let settings = !colon && !name.contains(|c: char| c.is_ascii_lowercase());
    let value = value
        .char_indices()
        .nth(MOST_VALUE)
        .map_or(value, |(end, _)| &value[..end]);
    let quoted = value.chars().next().filter(|c| "\"'`".contains(*c));
    let value = match quoted {
        Some(quote) => value[1..].split([quote, '\n']).next(),
        None if spaced => None,
        None => value.split(char::is_whitespace).next(),
    };
    let Some(value) = value else { return false };
    let bare = value.trim_end_matches([';', ',']);
    let code = quoted.is_none()
        && (value.starts_with('=')
            || bare.ends_with([')', ']'])
            || CODE.iter().any(|start| value.starts_with(start))
            || (!settings && (bare.contains(|c| "<>()[]{}|.".contains(c)) || kind(bare))));
    let colour = bare.strip_prefix('#').is_some_and(|hex| {
        [3, 4, 6, 8].contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit())
    });
    let path = ["/", "./", "~/"]
        .iter()
        .any(|start| value.starts_with(start))
        || value.get(1..3) == Some(":\\");
    // Told to a reader, as in the texts of a page.
    let words = colon && quoted.is_some() && value.contains(char::is_whitespace);
    // "pass" alone is too common a word for a value without digits and letters.
    let word = || {
        secret_name(name)
            && wordlike(bare, quoted.is_some())
            && (quoted.is_some() || ends_line(&after.trim_start_matches(' ')[bare.len()..]))
    };
    let strong = settings
        || (value.contains(|c: char| c.is_ascii_digit()) && value.contains(char::is_alphabetic))
        || word();
    value.chars().count() >= LEAST_VALUE
        && strong
        && !(code || colour || path || words)
        // A mark inside quotes is part of the value.
        && !stands_in(if quoted.is_some() { value } else { bare })
}

/// The value of an "Authorization" header: the way it signs in, then the key.
fn authorized(value: &str) -> bool {
    let value = value.trim_start_matches(['"', '\'']);
    let Some((way, key)) = value.split_once(' ') else {
        return false;
    };
    let end = |c: char| c.is_whitespace() || "\"'`".contains(c);
    let (key, rest) = key.split_at(key.find(end).unwrap_or(key.len()));
    ["bearer", "basic", "token"].contains(&&*way.to_ascii_lowercase())
        && key.chars().count() >= LEAST_VALUE
        && (key.contains(|c: char| c.is_ascii_digit())
            || wordlike(key.trim_end_matches([';', ',']), false) && ends_line(rest))
        && !stands_in(key)
}

/// "sha256" and "uint64" name a kind of value.
fn kind(value: &str) -> bool {
    let name = value.trim_end_matches(|c: char| c.is_ascii_digit());
    ["sha", "base", "int", "uint", "float", "utf", "utf-", "sha-"].contains(&name)
}

/// A link that signs in, "scheme://user:password@host", around the "://" at `at`. The same word
/// twice is what a new database comes with.
fn login(text: &str, at: usize) -> bool {
    let rest = &text[at + 3..];
    let end = |c: char| c.is_whitespace() || "/?#\"'`<>\\".contains(c);
    let place = rest.split(end).next().unwrap_or_default();
    let Some((user, password)) = place.rsplit_once('@').and_then(|(who, host)| {
        let named = host.starts_with(|c: char| c.is_alphanumeric() || c == '[');
        who.split_once(':').filter(|_| named)
    }) else {
        return false;
    };
    text[..at].ends_with(|c: char| c.is_ascii_alphanumeric())
        && password.chars().count() >= LEAST_PASSWORD
        && user != password
        && !stands_in(password)
}

/// A bot's token of Telegram around the ":" at `at`: its number, then 35 characters from "AA".
fn telegram(text: &[u8], at: usize) -> bool {
    let digits = text[..at].iter().rev().take_while(|b| b.is_ascii_digit());
    let key = &text[at + 1..];
    (8..=10).contains(&digits.count()) && key.starts_with(b"AA") && run(key, Rest::Marks) == 35
}

/// A bot's token of Discord: its number in Base64, six characters and the signature.
fn discord(word: &[u8]) -> bool {
    let id = run(word, Rest::Plain);
    // Every three digits of the number begin with one of these.
    let number =
        (23..=28).contains(&id) && word[..id].iter().step_by(4).all(|b| b"MNO".contains(b));
    let Some(rest) = word[id..].strip_prefix(b".").filter(|_| number) else {
        return false;
    };
    run(rest, Rest::Marks) == 6
        && rest[6..]
            .strip_prefix(b".")
            .is_some_and(|sign| (27..=40).contains(&run(sign, Rest::Marks)))
}

/// How many bytes at the start of `text` are of `rest`.
fn run(text: &[u8], rest: Rest) -> usize {
    text.iter().take_while(|b| rest.holds(**b)).count()
}

fn shaped(word: &[u8]) -> bool {
    SHAPES.iter().any(|&(start, least, most, rest)| {
        word.strip_prefix(start.as_bytes()).is_some_and(|key| {
            let long = run(key, rest);
            let has = |kind: fn(&u8) -> bool| key[..long].iter().any(kind);
            // One that goes on is no key of an exact length, and small letters alone are a name or
            // an example.
            (least..=most).contains(&long)
                && key.get(long).is_none_or(|b| !Rest::Marks.holds(*b))
                && (has(u8::is_ascii_digit) || has(u8::is_ascii_uppercase))
                // "XXXXXXXX" stands for one in an example.
                && !key[..long].windows(8).any(|w| w.iter().all(|b| *b == w[0]))
        })
    })
}

/// A JSON Web Token: two parts that each begin an object, then the signature.
fn signed(word: &[u8]) -> bool {
    const LEAST: usize = 10;
    let part = |text: &[u8]| Some(run(text, Rest::Marks)).filter(|long| *long >= LEAST);
    let after = |text: &[u8]| -> Option<usize> {
        let long = part(text.starts_with(b"eyJ").then_some(text)?)?;
        (text.get(long) == Some(&b'.')).then_some(long + 1)
    };
    after(word)
        .and_then(|first| Some(first + after(&word[first..])?))
        .is_some_and(|start| part(&word[start..]).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up rest of `long` characters; no whole key stands in this file.
    fn rest(long: usize) -> String {
        "a1B2c3D4e5".chars().cycle().take(long).collect()
    }

    #[test]
    fn keys_of_known_services_are_found_wherever_they_stand() {
        for (start, least, _, kind) in SHAPES {
            let mut key = rest(*least);
            if matches!(kind, Rest::Capitals) {
                key = key.to_uppercase();
            }
            let key = format!("{start}{key}");
            assert!(holds_key(&key), "{start}");
            for around in [
                format!("export API_KEY={key}\n"),
                format!("{{\"key\": \"{key}\"}}"),
                format!("https://ornek.com/v1?key={key}&x=1"),
                format!("anahtarım şu: {key}, sakla"),
                format!(r"satır\n{key}\n"),
                format!("q=%22{key}"),
            ] {
                assert!(holds_key(&around), "{start}");
            }
            let short = &key[..key.len() - 1];
            assert!(!holds_key(short), "{start}");
        }
        let token = format!("eyJ{}.eyJ{}.{}", rest(20), rest(30), rest(43));
        assert!(holds_key(&token) && holds_key(&format!("Bearer {token}")));
        for kind in ["", "RSA ", "OPENSSH "] {
            assert!(holds_key(&format!(
                "-----BEGIN {kind}PRIVATE KEY-----\nabc"
            )));
        }
    }

    #[test]
    fn keys_of_bots_settings_and_links_are_found() {
        let word = rest(12);
        let bot = format!("{}:AA{}", "1234567890", rest(33));
        let discord = format!("{}.{}.{}", "MTIz".repeat(6), rest(6), rest(38));
        for text in [
            bot.clone(),
            format!("https://api.telegram.org/bot{bot}/getMe"),
            discord.clone(),
            format!("token: \"{discord}\""),
            format!("DB_PASSWORD={word}"),
            format!("PORT=80\nexport GITHUB_TOKEN={word} # benim\nA=b"),
            format!("- OPENAI_API_KEY={word}"),
            format!("const CLIENT_SECRET = \"{word}\";"),
            format!("cmake -DAPI_KEY={word}"),
            format!("SECRET_KEY='iki söz {word}'"),
            format!("postgres://ali:{word}@db.ornek.com:5432/a"),
            format!("DB_PASS={word}"),
            format!("ENCRYPTION_KEY={word}"),
            format!("PRIVATE_KEY={word}"),
            format!("db_password={word}"),
            format!("api_key = '{word}'"),
            format!("password: {word}"),
            format!("x-api-key: {word}"),
            format!("Server=db;Uid=ali;Pwd={word};"),
            format!("pass: {word}"),
            format!("{{\"pass\": \"{word}\"}}"),
            format!("şifre: {word}"),
            format!("Wifi şifresi: {word}"),
            format!("parola={word}"),
            format!("AccountName=a;AccountKey={word}==;"),
            format!("curl -H 'Authorization: Bearer {word}' x"),
            format!("NEXT_PUBLIC_API_KEY={word}"),
            format!("{{\"user\": \"ali\", \"password\": \"{word}\"}}"),
            format!("{{\"accessToken\":\"{word}\"}}"),
            format!("DATABASE_URL=redis://:{word}@localhost"),
        ] {
            assert!(holds_key(&text), "{text}");
        }
    }

    #[test]
    fn settings_code_and_links_without_a_secret_are_no_key() {
        let word = rest(12);
        for text in [
            "API_KEY=",
            "API_KEY=\nPORT=8080",
            "API_KEY=\"\"",
            "API_KEY=${API_KEY}",
            "API_KEY=$OTHER_KEY",
            "API_KEY=<anahtarın>",
            "API_KEY=your-api-key-here",
            "DB_PASSWORD=changeme",
            "DB_PASSWORD=********",
            "TOKEN=xxxxxxxxxxxx",
            "TOKEN = get_token(user)",
            "TOKEN=read_token()",
            "TOKEN=process.env.TOKEN;",
            "if TOKEN == \"deneme-metni\":",
            "MAX_TOKENS=4096000",
            "TOKENIZER=sentencepiece",
            "TOKEN_URL=https://ornek.com/token",
            "PASSWORD_MIN_LENGTH=1200000",
            "SECRET = compute_value",
            "şifre=ÖĞE_TOKEN",
            "https://ornek.com/a:b@c",
            "https://ornek.com:8080/yol?x=1",
            "git@github.com:ali/depo.git",
            "ssh://git@github.com:22/ali",
            "postgres://user:password@localhost/db",
            "postgres://postgres:postgres@localhost/db",
            "postgres://ali:${DB_PASS}@localhost/db",
            "API_KEY_HEADER=x-api-key",
            "CSRF_TOKEN_HEADER=X-CSRF-Token-v2",
            "API_KEY=change-this",
            "API_KEY=replace_me_please",
            "API_KEY=buraya-anahtar",
            "password: string",
            "password: Option<String>,",
            "let token: Vec<u8>;",
            "token: sha256",
            "\"password\": \"Parolanız en az sekiz harf\"",
            "f(token=token, api_key=settings.API_KEY_2)",
            "password_hash: a1B2c3D4e5",
            "max_tokens: 4096",
            "private_key: /etc/ssl/anahtar1",
            "boarding pass: A12B34",
            "PASS: test_1234",
            "--token-color: #a1b2c3;",
            "\"tokenColor\": \"#a1b2c3\"",
            "nextToken: page2abc",
            "\"password\": \"Parola en az 8 karakter olmalı\"",
            "PWD=/home/ali",
            "PWD=C:\\Users\\ali",
            "Authorization: Bearer ${TOKEN_1}",
            "Authorization: Bearer <token>",
            "headers.Authorization = \"Bearer \" + token1",
            "şifre: yok",
            "12:45:30 AA",
            "1234567890:AAkisa",
            "MyLongModuleNameInTheCode.handle.withAVeryLongFunctionNameThere",
            &format!("COMMIT={word}"),
            &format!(
                "https://hooks.slack.com/services/T00000000/B00000000/{}",
                "X".repeat(24)
            ),
        ] {
            assert!(!holds_key(text), "{text}");
        }
    }

    #[test]
    fn passwords_of_one_kind_of_character_or_with_marks_are_found() {
        for text in [
            "password: correcthorsebatterystaple",
            "Wifi şifresi: correcthorse",
            "parola: 12345678",
            "{\"password\": \"correcthorse\"}",
            "password: correcthorse # ev",
            "Authorization: Bearer correcthorsebatterystaple",
            "curl -H 'Authorization: Basic correcthorse' x",
            "DB_PASSWORD=$2b$12$abcdefghijklmnopqrstuv",
            "DB_PASSWORD=#benimsifrem",
            "password: #Gizli123",
            "API_KEY=abyourcd1234",
            "API_KEY=qtodox99887766",
            "DB_PASSWORD=<9aB>sonrasi1",
            "DB_PASSWORD=\"password;\"",
            "DB_PASSWORD='password,'",
        ] {
            assert!(holds_key(text), "{text}");
        }
        for text in [
            "password: required",
            "password: optional,",
            "token: SecretString",
            "{ password: newPassword }",
            "secret: clientSecret,",
            "\"password\": \"currentPassword\"",
            "token=accessToken",
            "password: minimum eight characters",
            "Şifre: unutulmuş olabilir, sıfırla",
            "token: expected",
            "boarding pass: tomorrow",
            "Authorization: Basic authentication is used",
            "Authorization: token required",
            "password: 1234567",
            "API_KEY=$env:API_KEY",
            "API_KEY=$HOME/anahtar1",
            "API_KEY=%API_KEY%",
            "API_KEY={{API_KEY}}",
            "API_KEY=<paste here>",
            "API_KEY=[REDACTED]",
            "DB_PASSWORD=password;",
            "DB_PASSWORD=\"password\";",
            "API_KEY=$(cat /run/x)",
            "password={password}",
            "API_KEY=todo-later-1",
            "TOKEN=example_token_1",
            "--token-color: #a1b2c3d4;",
        ] {
            assert!(!holds_key(text), "{text}");
        }
    }

    #[test]
    fn what_only_looks_random_is_no_key() {
        let long = rest(64);
        for text in [
            "",
            "sk-",
            "Merhaba dünya",
            "sk-bir-iki-uc-dort-bes-alti-yedi-sekiz-dokuz",
            "sk-loading-spinner-container-wrapper-1",
            "959b2dc4c978a8f0da732b894246c211c1afe00a",
            "550e8400-e29b-41d4-a716-446655440000",
            "TR33 0006 1005 1978 6457 8413 26",
            "https://ornek.com/a/b?id=Zm9vYmFyMTIzNDU2Nzg5MDEyMzQ1Njc4OTAx",
            "-----BEGIN CERTIFICATE-----\nMIIB",
            "-----BEGIN PUBLIC KEY-----\nMIIB",
            "AKIATOKYO",
            "npm_config_registry_and_other_long_names_1",
            "hf_transformers_and_other_libraries_v2",
            "eyJhbGciOiJIUzI1NiJ9",
            "eyJhbGciOiJIUzI1NiJ9.dosya.adi",
            "github_pat_ ile başlayan anahtarlar",
            "ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            &format!("task-{long}"),
            &format!("disk-{long}"),
            &format!("AIza{long}"),
            &long,
        ] {
            assert!(!holds_key(text), "{text}");
        }
    }
}
