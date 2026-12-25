//! The Hafıza page: the entries of the memory with search, and the buttons to edit, pin and delete
//! one. Its jobs go through the memory's one queue, so a delete here wins over a write queued before
//! it. The page works with the memory off too, as what was kept stays until it is deleted.

use std::cell::RefCell;

use nyx_light::ui::{AppWindow, Memories, MemoryRow};
use nyx_memory::{Entry, Error, Kind, Memory, Origin, Picked, Role};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::{deliver, queue, waiting, with};
use crate::{commands_log, shell};

/// The most rows at once; the search finds the rest.
const SHOWN: usize = 100;
/// The longest search that is read.
const MAX_QUERY: usize = 100;
const LOADING: i32 = 0;
const LISTED: i32 = 1;
const FAILED: i32 = 2;
const BUSY: &str = "Hafıza şu an meşgul, bir şey yapılmadı; birazdan yeniden dene.";
const CHANGED: &str = "Bu kayıt bu arada değişmiş; liste yenilendi.";

thread_local! {
    /// What the list is searched for now; an answer to an older search is dropped.
    static QUERY: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn bind(window: &AppWindow) {
    let page = window.global::<Memories>();
    page.on_load(load);
    page.on_look(|query| {
        QUERY.set(query.chars().take(MAX_QUERY).collect());
        load();
    });
    page.on_keep(|key, old, text| {
        act(&key, &old, "Düzelttim.", true, move |memory, entry| {
            // The memory's own look misses one between marks.
            if nyx_clip::holds_key(&text) {
                return Err(Error::Secret);
            }
            memory.edit(entry, &text)
        });
    });
    page.on_pin(|key, old, on| {
        let done = if on {
            "İğneledim; temizlikte silinmez."
        } else {
            "İğneyi kaldırdım."
        };
        act(&key, &old, done, false, move |memory, entry| {
            memory.pin(entry, on)
        });
    });
    page.on_remove(|key, old| {
        act(&key, &old, "Sildim.", true, |memory, entry| {
            memory.delete(entry)
        });
    });
}

/// The page was opened, or chosen again; it begins without a search.
pub fn show(window: &AppWindow) {
    QUERY.take();
    let page = window.global::<Memories>();
    page.set_state(LOADING);
    page.set_search("".into());
    page.set_rows(ModelRc::default());
    page.set_note("".into());
    page.set_edit("".into());
    page.set_sure("".into());
    load();
}

/// Something else changed the memory; read again only while the page shows.
pub fn changed() {
    if shell::window().is_some_and(|w| shell::on_page(&w, shell::MEMORY_PAGE)) {
        load();
    }
}

fn with_page(f: impl FnOnce(&Memories)) {
    if let Some(window) = shell::window() {
        f(&window.global::<Memories>());
    }
}

type Listed = Result<(Vec<Entry>, usize), Error>;

fn load() {
    if waiting() >= super::MAX_JOBS {
        return with_page(|page| {
            page.set_note(BUSY.into());
            if page.get_state() == LOADING {
                page.set_state(FAILED);
            }
        });
    }
    let query = QUERY.with_borrow(Clone::clone);
    queue(Box::new(move |store| {
        // Looking alone makes no file.
        let listed = if store.is_none() && !super::kept() {
            Ok((Vec::new(), 0))
        } else {
            with(store, |m| m.list(&query, SHOWN))
        };
        deliver(move || fill(&query, listed));
    }));
}

fn fill(query: &str, listed: Listed) {
    if QUERY.with_borrow(|now| now != query) {
        return;
    }
    with_page(|page| {
        // New rows would take the text being written; they are read again once it is kept or left.
        if !page.get_edit().is_empty() {
            return;
        }
        let Ok((entries, total)) = listed else {
            page.set_rows(ModelRc::default());
            return page.set_state(FAILED);
        };
        page.set_count(count(entries.len(), total, query).into());
        let now = commands_log::now();
        let rows: Vec<_> = entries.into_iter().map(|e| row(e, now)).collect();
        page.set_rows(ModelRc::new(VecModel::from(rows)));
        page.set_state(LISTED);
    });
}

fn count(shown: usize, total: usize, query: &str) -> String {
    let all = if query.trim().is_empty() {
        format!("{total} kayıt.")
    } else {
        format!("{total} kayıt bulundu.")
    };
    if shown < total {
        format!("{all} İlk {shown} tanesi görünüyor; gerisi için ara.")
    } else {
        all
    }
}

fn row(entry: Entry, now: u64) -> MemoryRow {
    let (letter, from) = match entry.origin {
        Origin::Told(kind) => {
            let kind = match kind {
                Kind::Preference => "tercih",
                Kind::Rule => "kural",
                Kind::Project => "proje",
                Kind::Date => "tarih",
                _ => "bilgi",
            };
            ('f', format!("Sen kaydettin · {kind}"))
        }
        Origin::Said(Role::User) => ('e', "Konuşmadan · sen söyledin".to_owned()),
        Origin::Said(_) => ('e', "Konuşmadan · Nyx söyledi".to_owned()),
    };
    let age = commands_log::age(now, u64::try_from(entry.time).unwrap_or(0));
    MemoryRow {
        key: format!("{letter}{}", entry.id).into(),
        talk: letter == 'e',
        text: entry.text.into(),
        detail: format!("{from} · {age}").into(),
        pinned: entry.pinned,
    }
}

/// The entry a row's key and text name.
fn picked(key: &str, text: &str) -> Option<Picked> {
    let (talk, id) = match key.split_at_checked(1)? {
        ("f", id) => (false, id),
        ("e", id) => (true, id),
        _ => return None,
    };
    Some(Picked {
        id: id.parse().ok()?,
        talk,
        text: text.to_owned(),
    })
}

/// Does `job` with the entry of a row and reads the list again; a refusal leaves the row as it is.
/// With `forgets` the conversation goes first, so she neither tells nor keeps the old text from
/// there.
fn act(
    key: &str,
    text: &str,
    done: &'static str,
    forgets: bool,
    job: impl FnOnce(&Memory, &Picked) -> Result<bool, Error> + Send + 'static,
) {
    let Some(entry) = picked(key, text) else {
        return acted(key, Ok(false), done);
    };
    if waiting() >= super::MAX_JOBS {
        return with_page(|page| page.set_note(BUSY.into()));
    }
    if forgets {
        crate::voice::forget_talk();
    }
    let key = key.to_owned();
    queue(Box::new(move |store| {
        let result = with(store, |m| job(m, &entry));
        deliver(move || acted(&key, result, done));
    }));
}

fn acted(key: &str, result: Result<bool, Error>, done: &'static str) {
    let note = match result {
        Ok(true) => done.to_owned(),
        Ok(false) => CHANGED.to_owned(),
        Err(why) => return with_page(|page| page.set_note(refusal(why).into())),
    };
    with_page(|page| {
        page.set_note(note.into());
        // Another row may be open by now.
        if page.get_edit() == key {
            page.set_edit("".into());
        }
        if page.get_sure() == key {
            page.set_sure("".into());
        }
    });
    load();
}

fn refusal(why: Error) -> String {
    match why {
        Error::Empty => "Boş bırakılamaz; istemiyorsan sil.".into(),
        Error::TooLong => "Bu çok uzun, kısaltıp kaydet.".into(),
        other => super::why(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(origin: Origin) -> Entry {
        Entry {
            id: 12,
            origin,
            text: "kedim Pamuk".into(),
            time: 40,
            pinned: true,
        }
    }

    #[test]
    fn a_row_tells_where_it_came_from_and_names_its_entry() {
        let told = row(entry(Origin::Told(Kind::Preference)), 100);
        assert_eq!(told.detail, "Sen kaydettin · tercih · 1 dk önce");
        assert!(told.pinned && !told.talk);
        let found = picked(&told.key, &told.text).unwrap();
        assert_eq!((found.id, found.talk), (12, false));
        let said = row(entry(Origin::Said(Role::Nyx)), 100);
        assert_eq!(said.detail, "Konuşmadan · Nyx söyledi · 1 dk önce");
        assert!(said.talk && picked(&said.key, "").unwrap().talk);
        for bad in ["", "f", "x1", "f-", "ş1", "e1x"] {
            assert_eq!(picked(bad, ""), None, "{bad}");
        }
    }

    #[test]
    fn the_count_says_when_not_all_are_shown() {
        assert_eq!(count(3, 3, ""), "3 kayıt.");
        assert_eq!(count(3, 3, "kedi"), "3 kayıt bulundu.");
        let more = count(100, 240, " ");
        assert!(more.starts_with("240 kayıt.") && more.contains("100"));
    }
}
