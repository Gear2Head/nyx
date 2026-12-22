//! Web sites a spoken command opens: a name of a small table ("youtube"), one of the user's own
//! names ("sitem") or a domain, typed or spoken ("lutheus nokta fun"). What is heard and what a
//! model answers are untrusted; only `https://` plus a checked domain, or one of the user's own
//! checked links, ever reaches the shell.

use std::collections::BTreeMap;

use nyx_intent::key;

/// Sites known by name. The rule table opens "spotify" as the app; the web player is for a
/// model's answer or "spotify sitesini aç".
const KNOWN: &[(&str, &str)] = &[
    ("youtube", "https://www.youtube.com/"),
    ("google", "https://www.google.com/"),
    ("github", "https://github.com/"),
    ("spotify", "https://open.spotify.com/"),
    ("gmail", "https://mail.google.com/"),
    ("instagram", "https://www.instagram.com/"),
    ("twitch", "https://www.twitch.tv/"),
    ("netflix", "https://www.netflix.com/"),
    ("chatgpt", "https://chatgpt.com/"),
    ("vikipedi", "https://tr.wikipedia.org/"),
];
/// Spoken top-level domains: without a dot or "nokta", "X fun sitesi" is read as `x.fun` only
/// for these.
const SPOKEN_TLDS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "fun", "tr", "co", "me", "ai", "gg", "tv", "xyz",
    "info", "site", "online", "store", "tech", "edu", "gov",
];
/// Words that say "a web site": with one of them, spoken words may be joined into a domain.
const SITE_WORDS: &[&str] = &["site", "adres", "sayfa", "web", "link", "url"];
/// Command words around a site name, compared by their matching keys.
const FILLERS: &[&str] = &[
    "aç",
    "geç",
    "git",
    "gir",
    "getir",
    "göster",
    "başlat",
    "site",
    "sitesi",
    "sitesini",
    "adres",
    "adresini",
    "sayfa",
    "sayfasını",
    "web",
    "internet",
    "link",
    "linkini",
    "url",
    "tarayıcıda",
];
/// The most user names kept; more are ignored.
const MAX_ALIASES: usize = 64;
const MAX_URL: usize = 2048;
/// The longest site name the settings page takes, in characters.
const MAX_NAME: usize = 40;

/// The user's own site names as `hub.json` seeds them; the user asked for this one.
pub fn default_aliases() -> BTreeMap<String, String> {
    BTreeMap::from([("sitem".to_owned(), "https://lutheus.fun".to_owned())])
}

/// The URL a site name or domain stands for, as a model answers it: a user name first, then a
/// known site, then a domain.
pub fn url(name: &str, aliases: &BTreeMap<String, String>) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 253 {
        return None;
    }
    let wanted = key(name);
    if !wanted.is_empty() {
        let alias = aliases
            .iter()
            .take(MAX_ALIASES)
            .find(|(alias, _)| key(alias) == wanted)
            .and_then(|(_, link)| checked_link(link));
        if alias.is_some() {
            return alias;
        }
        if let Some((_, url)) = KNOWN.iter().find(|(known, _)| key(known) == wanted) {
            return Some((*url).to_owned());
        }
    }
    domain(name).map(|domain| format!("https://{domain}/"))
}

/// Every name a site may be asked for by, for a transcript that misspells one.
pub fn names(aliases: &BTreeMap<String, String>) -> Vec<String> {
    let known = KNOWN.iter().map(|(name, _)| (*name).to_owned());
    known
        .chain(aliases.keys().take(MAX_ALIASES).cloned())
        .collect()
}

/// The URL a whole transcript asks for when it only names a site: "youtube'a geç",
/// "lutheus.fun adresini aç", "lutheus nokta fun", "sitemi aç". `None` for anything more.
pub fn heard(text: &str, aliases: &BTreeMap<String, String>) -> Option<String> {
    let fillers: Vec<String> = FILLERS.iter().map(|f| key(f)).collect();
    let mut site_word = false;
    let mut words = Vec::new();
    for raw in text.split_whitespace().take(12) {
        // Keep inner dots and dashes; drop the sentence's own punctuation and a case suffix.
        let word = raw.trim_matches(|c: char| !c.is_alphanumeric());
        let word = word.split(['\'', '’']).next().unwrap_or_default();
        let k = key(word);
        if SITE_WORDS.iter().any(|s| k.starts_with(s)) {
            site_word = true;
        }
        if k.is_empty() || fillers.contains(&k) {
            continue;
        }
        words.push(word.to_lowercase());
    }
    // A lone "Spotify'dan" or "YouTube'da" is half a sentence, not a site to open.
    let mut said = text.split_whitespace();
    if let (Some(word), None) = (said.next(), said.next())
        && let Some((_, case)) = word.split_once(['\'', '’'])
        && case.starts_with(['d', 't'])
    {
        return None;
    }
    let joined = match words.as_slice() {
        [] => return None,
        [one] => one.clone(),
        many if many.iter().any(|w| w == "nokta") => many
            .iter()
            .map(|w| if w == "nokta" { "." } else { w.as_str() })
            .collect(),
        [rest @ .., tld] if site_word && SPOKEN_TLDS.contains(&tld.as_str()) => {
            format!("{}.{tld}", rest.concat())
        }
        _ => return None,
    };
    url(&joined, aliases)
}

/// Adds the user's site `name` for `link` from the settings page, or says why it cannot.
pub fn add(aliases: &mut BTreeMap<String, String>, name: &str, link: &str) -> Result<(), String> {
    let name = name.trim();
    if key(name).is_empty() {
        return Err("Site adı boş olamaz.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("Site adı en çok {MAX_NAME} harf olabilir."));
    }
    if aliases.keys().any(|alias| key(alias) == key(name)) {
        return Err(format!("\"{name}\" adında bir site zaten var."));
    }
    if aliases.len() >= MAX_ALIASES {
        return Err(format!("En çok {MAX_ALIASES} site eklenebilir."));
    }
    let link = checked_link(link).ok_or(
        "Bağlantı https:// ile başlayan bir site adresi olmalı; http:// yalnız bu bilgisayar ve ev ağı için.",
    )?;
    aliases.insert(name.to_owned(), link);
    Ok(())
}

/// `name` as a lower-case domain of at least two labels with an alphabetic top level, so no
/// IP address, `localhost`, scheme or path gets through. A leading `https://` or `http://` and a
/// trailing slash are dropped.
pub fn domain(name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase();
    let name = name
        .strip_prefix("https://")
        .or_else(|| name.strip_prefix("http://"))
        .unwrap_or(&name);
    let name = name.strip_suffix('/').unwrap_or(name);
    if name.is_empty() || name.len() > 253 {
        return None;
    }
    let labels: Vec<&str> = name.split('.').collect();
    let label_ok = |l: &&str| {
        (1..=63).contains(&l.len())
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
            // Punycode can spell a look-alike of a known name.
            && !l.starts_with("xn--")
    };
    let tld = labels.last()?;
    let tld_ok = (2..=24).contains(&tld.len()) && tld.bytes().all(|b| b.is_ascii_lowercase());
    (labels.len() >= 2 && tld_ok && labels.iter().all(label_ok)).then(|| name.to_owned())
}

/// A link the user typed into `hub.json`, with an optional port and a path of plain URL
/// characters: `https` to a domain, or `http(s)` to this machine or a private IPv4 address of the
/// home network. Link-local addresses such as 169.254.169.254 are refused.
fn checked_link(link: &str) -> Option<String> {
    let link = link.trim();
    if link.len() > MAX_URL {
        return None;
    }
    let rest = link
        .strip_prefix("https://")
        .or_else(|| link.strip_prefix("http://"))?;
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let secure = link.starts_with("https://");
    let local = host == "localhost"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_private());
    let host_ok = local || (secure && domain(host).is_some_and(|d| d == host));
    let port_ok = port.is_none_or(|p| {
        (1..=5).contains(&p.len())
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u16>().is_ok_and(|p| p > 0)
    });
    let path_ok = path
        .bytes()
        .all(|b| b.is_ascii_graphic() && !br#""<>\^`{|}"#.contains(&b));
    (host_ok && port_ok && path_ok).then(|| link.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mine() -> BTreeMap<String, String> {
        default_aliases()
    }

    #[test]
    fn the_settings_page_adds_only_checked_new_names() {
        let mut sites = mine();
        add(&mut sites, "  Okul ", "https://okul.edu.tr/giris").unwrap();
        assert_eq!(sites["Okul"], "https://okul.edu.tr/giris");
        assert_eq!(
            url("okul", &sites).as_deref(),
            Some("https://okul.edu.tr/giris")
        );
        add(&mut sites, "nas", "http://192.168.1.10:5000").unwrap();
        for (name, link) in [
            ("", "https://a.com"),
            (" ' ", "https://a.com"),
            ("SİTEM", "https://a.com"),
            ("okul", "https://b.com"),
            ("kötü", "http://example.com"),
            ("kötü", "javascript:alert(1)"),
            ("kötü", "https://169.254.169.254/"),
            ("kötü", "https://a.com/<x>"),
            ("kötü", ""),
        ] {
            let before = sites.clone();
            assert!(add(&mut sites, name, link).is_err(), "{name} {link}");
            assert_eq!(sites, before, "{name} {link}");
        }
        assert!(add(&mut sites, &"a".repeat(MAX_NAME + 1), "https://a.com").is_err());
        let mut full: BTreeMap<String, String> = (0..MAX_ALIASES)
            .map(|i| (format!("s{i}"), "https://a.com".to_owned()))
            .collect();
        assert!(add(&mut full, "yeni", "https://a.com").is_err());
    }

    #[test]
    fn spoken_sites_open_their_page() {
        for (said, want) in [
            ("youtube", "https://www.youtube.com/"),
            ("YouTube'a geç", "https://www.youtube.com/"),
            ("youtube'u aç.", "https://www.youtube.com/"),
            ("Google'ı aç", "https://www.google.com/"),
            ("github sitesine git", "https://github.com/"),
            ("sitemi aç", "https://lutheus.fun"),
            ("Sitem", "https://lutheus.fun"),
            ("lutheus.fun adresini aç", "https://lutheus.fun/"),
            ("Lutheus.fun'ı aç", "https://lutheus.fun/"),
            ("lutheus nokta fun", "https://lutheus.fun/"),
            ("lutheus nokta fun sitesini aç", "https://lutheus.fun/"),
            ("lutheus fun sitesini aç", "https://lutheus.fun/"),
            (
                "gear head nokta com nokta tr aç",
                "https://gearhead.com.tr/",
            ),
        ] {
            assert_eq!(heard(said, &mine()).as_deref(), Some(want), "{said}");
        }
    }

    #[test]
    fn other_sentences_are_not_sites() {
        for said in [
            "",
            "aç",
            "ışıkları aç",
            "müzik modu",
            "lutheus fun aç",
            "youtube'da kedi ara",
            "dosya nokta",
            "nokta com",
            "127.0.0.1 aç",
            "localhost aç",
            "javascript:alert(1)",
            "Spotify'dan",
            "YouTube’da.",
        ] {
            assert_eq!(heard(said, &mine()), None, "{said}");
        }
    }

    #[test]
    fn domains_are_checked_strictly() {
        assert_eq!(domain("Lutheus.FUN").as_deref(), Some("lutheus.fun"));
        assert_eq!(
            domain("https://a-b.example.com/").as_deref(),
            Some("a-b.example.com")
        );
        for bad in [
            "lutheus",
            "lutheus.",
            ".fun",
            "a..fun",
            "-a.fun",
            "a-.fun",
            "a.f",
            "a.c0m",
            "192.168.1.1",
            "localhost",
            "file:///c:/x.com",
            "javascript:x.com",
            "ftp://a.com",
            "a.com/path",
            "a b.com",
            "a.com:80",
            "üç.com",
            "user@a.com",
            "xn--ggle-0nda.com",
            "a.xn--p1ai",
            &format!("{}.com", "a".repeat(64)),
        ] {
            assert_eq!(domain(bad), None, "{bad}");
        }
    }

    #[test]
    fn user_names_win_and_their_links_are_checked() {
        let mut aliases = mine();
        aliases.insert("youtube".into(), "https://music.youtube.com/".into());
        aliases.insert("evim".into(), "http://192.168.1.5:8123/lovelace".into());
        aliases.insert("kötü".into(), "javascript:alert(1)".into());
        aliases.insert("dosya".into(), "file:///C:/Windows".into());
        aliases.insert("boşluk".into(), "https://a.com/x y".into());
        aliases.insert("tırnak".into(), "https://a.com/\"x".into());
        for (name, link) in [
            ("düz", "http://a.com/"),
            ("bulut", "http://169.254.169.254/latest"),
            ("bulut2", "https://169.254.169.254/"),
            ("genel", "http://8.8.8.8/"),
            ("artı", "https://a.com:+80/"),
            ("sıfır", "https://a.com:0/"),
            ("taşan", "https://a.com:65536/"),
            ("puny", "https://xn--ggle-0nda.com/"),
        ] {
            aliases.insert(name.into(), link.into());
        }
        aliases.insert("yerel".into(), "http://localhost:3000/".into());
        aliases.insert("güvenli".into(), "https://a.com:8443/x?y=1".into());
        assert_eq!(
            url("youtube", &aliases).as_deref(),
            Some("https://music.youtube.com/")
        );
        assert_eq!(
            url("evim", &aliases).as_deref(),
            Some("http://192.168.1.5:8123/lovelace")
        );
        for name in [
            "kötü", "dosya", "boşluk", "tırnak", "düz", "bulut", "bulut2", "genel", "artı",
            "sıfır", "taşan", "puny",
        ] {
            assert_eq!(url(name, &aliases), None, "{name}");
        }
        assert_eq!(
            url("lutheus.fun", &BTreeMap::new()).as_deref(),
            Some("https://lutheus.fun/")
        );
        assert_eq!(url("sitem", &BTreeMap::new()), None);
        assert_eq!(
            url("yerel", &aliases).as_deref(),
            Some("http://localhost:3000/")
        );
        assert_eq!(
            url("güvenli", &aliases).as_deref(),
            Some("https://a.com:8443/x?y=1")
        );
        assert_eq!(url("xn--ggle-0nda.com", &BTreeMap::new()), None);
        for (_, link) in KNOWN {
            assert_eq!(checked_link(link).as_deref(), Some(*link));
        }
        for (_, link) in default_aliases() {
            assert!(checked_link(&link).is_some());
        }
    }
}
