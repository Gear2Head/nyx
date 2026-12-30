//! The link of an online meeting in the text of a calendar entry. Anyone can send an invitation,
//! so only `https` links into a meeting on the hosts of [`HOSTS`] are taken.

/// The hosts, and whether their subdomains count: companies have their own on Zoom and Webex.
const HOSTS: &[(&str, bool, &[&str])] = &[
    ("meet.google.com", false, &["/"]),
    ("zoom.us", true, &["/j/", "/my/", "/s/", "/w/", "/wc/"]),
    ("zoom.com", true, &["/j/", "/my/", "/s/", "/w/", "/wc/"]),
    ("teams.microsoft.com", false, &["/l/meetup-join/", "/meet/"]),
    (
        "teams.cloud.microsoft",
        false,
        &["/l/meetup-join/", "/meet/"],
    ),
    ("teams.live.com", false, &["/meet/"]),
    (
        "webex.com",
        true,
        &["/meet/", "/join/", "/webappng/", "/wbxmjs/"],
    ),
];
/// Webex' oldest links are "https://firma.webex.com/firma/j.php?MTID=…".
const WEBEX_OLD: &str = "/j.php";
const HTTPS: &str = "https://";
/// The longest host and the longest rest of a link taken, in bytes; those of Teams have some 300.
const MAX_HOST: usize = 253;
const MAX_LINK: usize = 2048;

/// The first meeting link in `text`.
pub(crate) fn link(text: &str) -> Option<String> {
    // The letters keep their places: only ASCII ones change.
    let small = text.to_ascii_lowercase();
    small
        .match_indices(HTTPS)
        .find_map(|(at, _)| one(&text[at..]))
}

/// The link `text` begins with, if it leads into a meeting.
fn one(text: &str) -> Option<String> {
    let rest = text.get(HTTPS.len()..)?;
    // No user, port, or letter that only looks like another: the host ends at the path.
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
    let end = rest.bytes().take(MAX_HOST + 1).position(|b| !plain(b))?;
    let (host, rest) = rest.split_at(end);
    let host = host.to_ascii_lowercase();
    let (name, _, paths) = HOSTS.iter().find(|(name, below, _)| {
        host.strip_suffix(name).is_some_and(|sub| {
            sub.is_empty() || (*below && sub.ends_with('.') && !sub.starts_with('.'))
        })
    })?;
    let ends = |b: u8| !b.is_ascii_graphic() || b"<>\"'\\^`{|}".contains(&b);
    let end = rest.bytes().take(MAX_LINK + 1).position(ends);
    let rest = &rest[..end.unwrap_or(rest.len())];
    if rest.len() > MAX_LINK {
        return None;
    }
    // What closes the sentence or the bracket around it is not of it.
    let rest = rest.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '*', '_']);
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let meets = paths
        .iter()
        .any(|start| path.starts_with(start) && path.len() > start.len())
        || (*name == "webex.com" && path.ends_with(WEBEX_OLD));
    // A web page in an HTML text writes "&" so.
    meets.then(|| format!("{HTTPS}{host}{}", rest.replace("&amp;", "&")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_into_a_meeting_are_found() {
        for (text, want) in [
            (
                "https://meet.google.com/abc-defg-hij",
                "https://meet.google.com/abc-defg-hij",
            ),
            (
                "Katılmak için: HTTPS://Us02Web.Zoom.us/j/123?pwd=aB.1&amp;x=1. Şifre: 5",
                "https://us02web.zoom.us/j/123?pwd=aB.1&x=1",
            ),
            (
                "Yardım https://support.zoom.us/hc/tr ya da <https://zoom.us/j/9>",
                "https://zoom.us/j/9",
            ),
            (
                "<a href=\"https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d\">Katıl</a>",
                "https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d",
            ),
            (
                "(https://teams.live.com/meet/93?p=x)",
                "https://teams.live.com/meet/93?p=x",
            ),
            (
                "https://firma.webex.com/firma/j.php?MTID=m1",
                "https://firma.webex.com/firma/j.php?MTID=m1",
            ),
            (
                "ş https://firma.webex.com/meet/ayse ş",
                "https://firma.webex.com/meet/ayse",
            ),
        ] {
            assert_eq!(link(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn nothing_else_is_a_meeting_link() {
        for text in [
            "",
            "https://",
            "http://zoom.us/j/1",
            "zoommtg://zoom.us/join?confno=1",
            "https://zoom.us.example.com/j/1",
            "https://zoom.us@example.com/j/1",
            "https://example.com/https/zoom.us/j/1",
            "https://example.com/?u=zoom.us/j/1",
            "https://example.com#.zoom.us/j/1",
            "https://example.com\\.zoom.us/j/1",
            "https://notzoom.us/j/1",
            "https://.zoom.us/j/1",
            "https://zoom.us./j/1",
            "https://zoom.us:8443/j/1",
            "https://user:pw@zoom.us/j/1",
            "https://zооm.us/j/1", // two Cyrillic letters
            "https://evil.meet.google.com/abc-defg-hij",
            "https://meet.google.com.tr/abc-defg-hij",
            "https://meet.google.com/",
            "https://meet.google.com",
            "https://evil.teams.microsoft.com/l/meetup-join/x",
            "https://teams.microsoft.com/meetingOptions/?x=1",
            "https://zoom.us/j/",
            "https://zoom.us/download",
            "https://zoom.us/?x=/j/1",
        ] {
            assert_eq!(link(text), None, "{text}");
        }
        assert_eq!(
            link(&format!("https://zoom.us/j/{}", "1".repeat(MAX_LINK))),
            None
        );
        // Each failed one is short work.
        let began = std::time::Instant::now();
        assert_eq!(link(&"https://".repeat(1 << 20)), None);
        assert!(began.elapsed().as_secs() < 20);
    }
}
