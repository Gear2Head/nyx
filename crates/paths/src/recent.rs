//! "Az önce oluşturduğun dosya": what Nyx made last, or else the newest entry on disk.

use std::time::{Duration, SystemTime};

use crate::{
    Found, Hit, Want,
    heard::{klasor, made},
    index::{Finder, words},
    resolve::{STEM_LOOSE, close, filler, inside},
    target,
};

/// Older than this, the newest entry is not "the one just made".
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// Words around "oluşturduğum" that name neither the entry nor its place.
const AROUND: &[&str] = &[
    "az", "once", "evvel", "demin", "son", "en", "yeni", "daha", "biraz", "simdi", "bugun",
    "sabah", "aksam", "benim", "icin", "bana", "nyx", "bir",
];
const NONE: &str = "Az önce oluşturulmuş uygun bir şey bulamadım.";
const OLD: &str = "Son bir günde oluşturulmuş uygun bir şey yok.";

impl Finder {
    /// The entry `said` means by when it was made; `None` when it does not speak of that, or an
    /// entry really is called so. `mine` are the entries Nyx made in this run, the last one last.
    /// Reads the time of every candidate, so never on the main thread.
    pub fn just_made(
        &self,
        said: &str,
        want: Want,
        mine: &[Hit],
    ) -> Option<Result<Hit, &'static str>> {
        let said_words: Vec<String> = words(said)
            .into_iter()
            .map(|w| klasor(&w).map_or(w, |(fixed, _)| fixed))
            .collect();
        if !said_words.iter().any(|w| made(w)) || self.ranked(said, want).0 >= STEM_LOOSE {
            return None;
        }
        let folder = want == Want::Folder
            || said_words
                .last()
                .is_some_and(|w| w.starts_with("klasor") && !inside(w));
        let at = said_words.iter().rposition(|w| inside(w));
        let mut place = Vec::new();
        let mut name = Vec::new();
        let mut ext = None;
        for (n, word) in said_words.iter().enumerate() {
            if made(word) || filler(word) || inside(word) || AROUND.contains(&word.as_str()) {
                continue;
            }
            if target::known(word) {
                ext = Some(word.clone());
            } else if at.is_some_and(|at| n < at) || self.names_root(word) || self.is_root(word) {
                place.push(word.clone());
            // A short leftover is a misheard scrap, as in "oluşturduğun kız dosya".
            } else if word.chars().count() > 3 {
                name.push(word.clone());
            }
        }
        let places = if place.is_empty() {
            None
        } else {
            Some(match self.find(&place.join(" "), Want::Folder) {
                Found::Nothing => return Some(Err("Söylediğin yer eklediğin klasörlerde yok.")),
                Found::One(hit) => vec![hit],
                Found::Unsure(hits) => hits,
            })
        };
        let fits = |hit: &Hit, is_folder: bool, called: &[String]| {
            !hit.rel.is_empty()
                && is_folder == folder
                && ext.as_ref().is_none_or(|e| called.last() == Some(e))
                && name.iter().all(|s| called.iter().any(|c| close(s, c)))
                && places.as_ref().is_none_or(|places| {
                    places.iter().any(|p| {
                        p.root == hit.root
                            && (p.rel.is_empty() || hit.rel.starts_with(&format!("{}\\", p.rel)))
                    })
                })
        };
        let own = mine.iter().rev().find(|hit| {
            let path = hit.root.join(&hit.rel);
            let called = path.file_name().and_then(|n| n.to_str()).map(words);
            self.has(&hit.root)
                && path.exists()
                && called.is_some_and(|called| fits(hit, path.is_dir(), &called))
        });
        if let Some(hit) = own {
            return Some(Ok(hit.clone()));
        }
        // shortcut: asks the disk for each candidate's time; keep it in the index if that is slow.
        let newest = self
            .entries
            .iter()
            .filter_map(|e| {
                let hit = self.hit(e);
                if !fits(&hit, e.folder, &e.words) {
                    return None;
                }
                let made = hit.root.join(&hit.rel).metadata().ok()?.created().ok()?;
                Some((made, hit))
            })
            .max_by_key(|(made, _)| *made);
        Some(match newest {
            None => Err(NONE),
            // A time ahead of the clock counts as new.
            Some((made, _))
                if SystemTime::now()
                    .duration_since(made)
                    .is_ok_and(|age| age > FRESH) =>
            {
                Err(OLD)
            }
            Some((_, hit)) => Ok(hit),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::windows::fs::FileTimesExt};

    use super::*;
    use crate::Temp;

    fn set_made(path: &std::path::Path, ago: u64) {
        let at = SystemTime::now() - Duration::from_secs(ago);
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_times(fs::FileTimes::new().set_created(at))
            .unwrap();
    }

    #[test]
    fn the_one_just_made_is_found() {
        let temp = Temp::new("recent");
        let root = temp.root(
            "Projects",
            &[
                "eski.txt",
                "yeni.txt",
                "daha.md",
                "alt/ic.txt",
                "node_modules/x.txt",
            ],
        );
        set_made(&root.join("eski.txt"), 7200);
        set_made(&root.join("yeni.txt"), 60);
        set_made(&root.join("daha.md"), 30);
        set_made(&root.join(r"alt\ic.txt"), 600);
        let finder = Finder::new(std::slice::from_ref(&root));
        let hit = |rel: &str| Hit {
            root: root.clone(),
            rel: rel.into(),
        };
        let ask = |said: &str, mine: &[Hit]| finder.just_made(said, Want::File, mine);
        let ok = |rel: &str| Some(Ok(hit(rel)));
        assert_eq!(ask("oluşturduğun kız", &[]), ok("daha.md"));
        assert_eq!(ask("az önce oluşturdun", &[]), ok("daha.md"));
        assert_eq!(
            ask("bugün sabah benim için oluşturduğun", &[]),
            ok("daha.md")
        );
        let row7 = "project closor'unda oluşturulmuş az önce oluşturduğum txt";
        assert_eq!(ask(row7, &[]), ok("yeni.txt"));
        assert_eq!(
            ask("alt klasöründe son oluşturduğum txt", &[]),
            ok(r"alt\ic.txt")
        );
        // What Nyx made herself comes first, where it fits.
        assert_eq!(
            ask("az önce oluşturdun", &[hit("eski.txt")]),
            ok("eski.txt")
        );
        assert_eq!(
            ask("az önce oluşturdun md", &[hit("eski.txt")]),
            ok("daha.md")
        );
        assert_eq!(ask("az önce oluşturdun", &[hit("yok.txt")]), ok("daha.md"));
        assert_eq!(
            finder.just_made("az önce oluşturduğun", Want::Folder, &[]),
            ok("alt")
        );
        assert_eq!(ask("oluşturduğum bütçe", &[]), Some(Err(NONE)));
        assert_eq!(
            ask("yokyer klasöründe oluşturduğum", &[]),
            Some(Err("Söylediğin yer eklediğin klasörlerde yok."))
        );
        assert_eq!(ask("yeni txt", &[]), None, "nothing about making");
    }

    #[test]
    fn an_old_newest_or_a_real_name_is_not_guessed_over() {
        let temp = Temp::new("recent-old");
        let root = temp.root("kök", &["eski.txt"]);
        set_made(&root.join("eski.txt"), 2 * 24 * 60 * 60);
        let finder = Finder::new(std::slice::from_ref(&root));
        assert_eq!(
            finder.just_made("oluşturduğum", Want::File, &[]),
            Some(Err(OLD))
        );
        fs::write(root.join("oluşturduğum.txt"), "x").unwrap();
        let finder = Finder::new(&[root]);
        assert_eq!(finder.just_made("oluşturduğum", Want::File, &[]), None);
    }
}
