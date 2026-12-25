//! Looks for the sentences that were most often not understood and for what each may have been. It
//! asks the rules' own table and no model, and it only proposes: [`super::accept`] is the one way
//! anything is learned from it.

use std::collections::HashMap;

use crate::guess::TABLE;

/// The most mistakes looked at, the most frequent ones. The table is compared with each of them.
const MAX_MISTAKES: usize = 40;
/// How many commands one may have been.
const MAX_OPTIONS: usize = 3;

/// A sentence that came to nothing, and how often.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mistake {
    pub text: String,
    pub times: u32,
}

/// What a mistake may have been, the likeliest first.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub heard: String,
    pub times: u32,
    pub options: Vec<String>,
}

/// One correction the user is asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub heard: String,
    pub meant: String,
    pub times: u32,
}

/// The same sentences once each, the most frequent first. One that failed now stands in both the
/// ledger and the log, so the higher count is taken and not their sum.
fn merged(mistakes: Vec<Mistake>) -> Vec<Mistake> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut all: Vec<Mistake> = Vec::new();
    for mistake in mistakes {
        let key = nyx_intent::normalize(&mistake.text);
        if key.is_empty() || super::private(&mistake.text) {
            continue;
        }
        match at.get(&key) {
            Some(&i) => all[i].times = all[i].times.max(mistake.times),
            None => {
                at.insert(key, all.len());
                all.push(mistake);
            }
        }
    }
    all.sort_by_key(|m| std::cmp::Reverse(m.times));
    all.truncate(MAX_MISTAKES);
    all
}

/// What each of `mistakes` may have been: what the user once wrote for it in `meant` (heard and
/// meant), or else what sounds like it in the table, in `meant` and among the sentences that ran,
/// `history`. Not for the UI thread.
pub fn find(
    mistakes: Vec<Mistake>,
    meant: &[(String, String)],
    mut history: Vec<(String, u32)>,
) -> Vec<Found> {
    history.extend(meant.iter().map(|(_, meant)| (meant.clone(), 1)));
    merged(mistakes)
        .into_iter()
        .map(|Mistake { text, times }| {
            let key = nyx_intent::normalize(&text);
            let mut options: Vec<String> = meant
                .iter()
                .filter(|(heard, _)| nyx_intent::normalize(heard) == key)
                .map(|(_, meant)| meant.clone())
                .collect();
            let near = TABLE.guesses_with(&text, "", &history);
            options.extend(near.into_iter().map(|guess| guess.text));
            options.truncate(MAX_OPTIONS);
            Found {
                heard: text,
                times,
                options,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mistake(text: &str, times: u32) -> Mistake {
        Mistake {
            text: text.into(),
            times,
        }
    }

    #[test]
    fn the_most_frequent_come_first_once_each_and_nothing_private() {
        let all = merged(vec![
            mistake("ışıkları ka", 2),
            mistake("Işıkları ka.", 5),
            mistake("sesi aza", 3),
            mistake("sesi aza", 1),
            mistake("şifrem kedi1234", 9),
            mistake("ilacımı al", 9),
            mistake("…", 9),
        ]);
        assert_eq!(all, [mistake("ışıkları ka", 5), mistake("sesi aza", 3)]);
        let many = (0..100)
            .map(|n| mistake(&format!("perde {n}"), 1))
            .collect();
        assert_eq!(merged(many).len(), MAX_MISTAKES);
    }

    #[test]
    fn each_has_what_the_user_wrote_first_and_then_what_sounds_like_it() {
        let mistakes = vec![mistake("ışıkları ka", 2), mistake("vallahi hiç", 1)];
        let meant = [("Işıkları ka".to_owned(), "ışığı mor yap".to_owned())];
        let found = find(mistakes, &meant, Vec::new());
        assert_eq!(found[0].options[0], "ışığı mor yap");
        assert!(found[0].options.len() > 1 && found[0].options.len() <= MAX_OPTIONS);
        assert_eq!(found[1].options, [""; 0]);
    }
}
