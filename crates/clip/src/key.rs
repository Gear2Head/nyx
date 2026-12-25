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
    /// Also "+", "/" and "=".
    Base64,
}

impl Rest {
    fn holds(self, b: u8) -> bool {
        match self {
            Rest::Plain => b.is_ascii_alphanumeric(),
            Rest::Marks => b.is_ascii_alphanumeric() || b"_-".contains(&b),
            Rest::Capitals => b.is_ascii_uppercase() || b.is_ascii_digit(),
            Rest::Base64 => b.is_ascii_alphanumeric() || b"+/=".contains(&b),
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
    ("xapp-", 20, ANY, Rest::Marks),
    ("sk_live_", 16, ANY, Rest::Plain),
    ("sk_test_", 16, ANY, Rest::Plain),
    ("rk_live_", 16, ANY, Rest::Plain),
    ("rk_test_", 16, ANY, Rest::Plain),
    ("whsec_", 24, ANY, Rest::Base64),
    ("SG.", 20, 24, Rest::Marks),
    ("shpat_", 32, ANY, Rest::Plain),
    ("dop_v1_", 40, ANY, Rest::Plain),
    ("sbp_", 40, ANY, Rest::Plain),
    ("sb_secret_", 20, ANY, Rest::Marks),
];
const ANY: usize = usize::MAX;

/// Whether `text` holds a key or a token of a known service, a signed token or a private key.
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
        .filter(|&at| at == 0 || !Rest::Marks.holds(bytes[at - 1]))
        .any(|at| shaped(&bytes[at..]) || signed(&bytes[at..]))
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
