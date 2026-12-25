//! Which of the names Windows knows was meant by a spoken one.

/// Longest name said aloud or shown, in characters.
const MAX_SPOKEN: usize = 44;
/// How many names are listed at once.
const MAX_LISTED: usize = 6;

#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    One(usize),
    None,
    /// More than one fits as well.
    Many(Vec<usize>),
}

/// A name as letters and digits alone: "Ev_Ağı-5G" is "evagi5g".
fn compact(name: &str) -> String {
    nyx_intent::fold(name).replace(' ', "")
}

/// The one of `names` that `said` names: an exact one first, else the only one that holds it.
pub fn pick<S: AsRef<str>>(said: &str, names: &[S]) -> Pick {
    let said = compact(said);
    if said.is_empty() {
        return Pick::None;
    }
    let found = |fits: &dyn Fn(&str) -> bool| -> Vec<usize> {
        (names.iter().enumerate())
            .filter(|(_, name)| fits(&compact(name.as_ref())))
            .map(|(i, _)| i)
            .collect()
    };
    let mut fits = found(&|name| name == said);
    if fits.is_empty() && said.len() >= 2 {
        fits = found(&|name| name.contains(&said));
    }
    match fits[..] {
        [] => Pick::None,
        [one] => Pick::One(one),
        _ => Pick::Many(fits),
    }
}

/// A name from outside (a network's, a device's) made one short line fit to speak.
pub fn spoken(name: &str) -> String {
    name.split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_SPOKEN)
        .collect()
}

/// "a, b, c ve 4 tane daha"; the names are [`spoken`] ones or are made so by the caller.
pub fn listed<S: AsRef<str>>(names: &[S]) -> String {
    let shown: Vec<String> = names
        .iter()
        .take(MAX_LISTED)
        .map(|n| spoken(n.as_ref()))
        .collect();
    let mut out = shown.join(", ");
    if names.len() > MAX_LISTED {
        out.push_str(&format!(" ve {} tane daha", names.len() - MAX_LISTED));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exact_name_beats_a_longer_one_and_two_that_fit_are_asked_about() {
        let names = ["Ev_Ağı", "Ev Ağı 5G", "Ofis"];
        assert_eq!(pick("ev ağı", &names), Pick::One(0));
        assert_eq!(pick("ofi", &names), Pick::One(2));
        assert_eq!(pick("ev", &names), Pick::Many(vec![0, 1]));
        assert_eq!(pick("kafe", &names), Pick::None);
        assert_eq!(pick("", &names), Pick::None);
    }

    #[test]
    fn names_are_spoken_short_and_few() {
        assert_eq!(spoken("a\n\u{7}b"), "a b");
        assert_eq!(spoken(&"x".repeat(99)).len(), MAX_SPOKEN);
        let many: Vec<String> = (1..9).map(|i| i.to_string()).collect();
        assert_eq!(listed(&many), "1, 2, 3, 4, 5, 6 ve 2 tane daha");
    }
}
