//! Reading QR codes from a greyscale picture. Nothing here ever opens anything.

use std::net::{Ipv4Addr, Ipv6Addr};

use crate::fsutil::clean_text;

const MAX_SIDE: usize = 8192;
const MAX_PIXELS: usize = 40_000_000;
const MAX_CODES: usize = 8;
/// Longer contents are dropped rather than cut: a cut link could point somewhere else.
const MAX_TEXT: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Qr {
    /// An http or https address. `host` is what the user should be shown before opening.
    Link {
        url: String,
        host: String,
    },
    Text(String),
}

/// `gray` holds one byte per pixel, row by row. Bad sizes give an empty list.
pub fn decode_luma(gray: &[u8], w: usize, h: usize) -> Vec<String> {
    let pixels = w.checked_mul(h);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Vec::new();
    }
    if pixels != Some(gray.len()) || gray.len() > MAX_PIXELS {
        return Vec::new();
    }
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| gray[y * w + x]);
    image
        .detect_grids()
        .iter()
        .take(MAX_CODES)
        .filter_map(|grid| grid.decode().ok())
        .filter_map(|(_, content)| sanitise(&content))
        .collect()
}

fn sanitise(content: &str) -> Option<String> {
    let text = clean_text(content).trim().to_string();
    (!text.is_empty() && text.chars().count() <= MAX_TEXT).then_some(text)
}

/// Anything that is not an unambiguous web address is plain text.
pub fn classify(text: &str) -> Qr {
    let text = clean_text(text).trim().to_string();
    match web_host(&text) {
        Some(host) => Qr::Link { url: text, host },
        None => Qr::Text(text),
    }
}

fn web_host(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return None;
    }
    // Browsers read a backslash as a slash, which would move the end of the host.
    if url.chars().any(|c| c.is_whitespace() || c == '\\') || url.len() > MAX_TEXT {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (ip, after) = inner.split_once(']')?;
        ip.parse::<Ipv6Addr>().ok()?;
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':')?),
        };
        (format!("[{ip}]"), port)
    } else {
        let (name, port) = match authority.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (authority, None),
        };
        (sane_name(name)?, port)
    };
    if let Some(port) = port
        && !(port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok())
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// ASCII only: a look-alike Unicode name is never presented as a link (punycode is fine).
fn sane_name(name: &str) -> Option<String> {
    let bare = name.strip_suffix('.').unwrap_or(name);
    let label_ok = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if bare.len() > 253 || !bare.split('.').all(label_ok) {
        return None;
    }
    // Browsers treat "2130706433" or "0x7f.1" as IP addresses; allow only the plain form.
    let last = bare.rsplit('.').next()?.to_ascii_lowercase();
    let numeric = last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x");
    if numeric && bare.parse::<Ipv4Addr>().is_err() {
        return None;
    }
    Some(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(text: &str) -> (Vec<u8>, usize) {
        let code = qrcode::QrCode::new(text).unwrap();
        let (modules, colors) = (code.width(), code.to_colors());
        let (scale, quiet) = (4, 4);
        let side = (modules + 2 * quiet) * scale;
        let gray = (0..side * side)
            .map(|i| {
                let x = (i % side / scale).checked_sub(quiet);
                let y = (i / side / scale).checked_sub(quiet);
                let dark = matches!((x, y), (Some(x), Some(y)) if x < modules && y < modules
                    && colors[y * modules + x] == qrcode::Color::Dark);
                if dark { 0 } else { 255 }
            })
            .collect();
        (gray, side)
    }

    #[test]
    fn round_trip_and_cleaning() {
        let (gray, side) = render("https://example.com/yol?a=1");
        assert_eq!(
            decode_luma(&gray, side, side),
            ["https://example.com/yol?a=1"]
        );
        let (gray, side) = render("Çay\u{1b}\u{202e}\nşeker");
        assert_eq!(decode_luma(&gray, side, side), ["Çay şeker"]);
    }

    #[test]
    fn rejects_bad_sizes() {
        assert!(decode_luma(&[], 0, 0).is_empty());
        assert!(decode_luma(&[0; 10], 3, 3).is_empty());
        assert!(decode_luma(&[0; 4], usize::MAX, 2).is_empty());
        assert!(decode_luma(&[255; 100], 10, 10).is_empty());
        assert_eq!(sanitise(&"a".repeat(MAX_TEXT + 1)), None);
    }

    #[test]
    fn links_show_the_real_host() {
        for (url, host) in [
            ("https://Example.COM/a@b", "example.com"),
            ("http://xn--pple-43d.com", "xn--pple-43d.com"),
            ("HTTPS://192.168.1.1:8080?q", "192.168.1.1"),
            ("http://[::1]:80/", "[::1]"),
        ] {
            let link = Qr::Link {
                url: url.into(),
                host: host.into(),
            };
            assert_eq!(classify(url), link);
        }
    }

    #[test]
    fn suspicious_addresses_are_text() {
        for url in [
            "ftp://example.com",
            "javascript:alert(1)",
            "file:///C:/Windows",
            "https://",
            "https://bank.com@evil.com/",
            "https://evil.com\\@bank.com",
            "https://exa mple.com",
            "https://аpple.com",
            "https://ex%61mple.com",
            "http://2130706433/",
            "http://0x7f.0.0.0x1",
            "http://a..b",
            "http://example.com:99999",
            "http://example.com:+80",
            "http://[zz]/",
        ] {
            assert_eq!(classify(url), Qr::Text(url.into()), "{url}");
        }
    }
}
