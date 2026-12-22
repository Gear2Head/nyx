//! The Spotify part of the settings: the user's own Client ID, the browser sign-in and the
//! disconnect. The Web API itself is `nyx_spotify`; commands reach it from `command`.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    thread,
};

use crate::settings::HubPrefs;

thread_local! {
    static PREFS: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static CLIENT_ID: RefCell<String> = const { RefCell::new(String::new()) };
    /// A browser sign-in is waiting.
    static CONNECTING: Cell<bool> = const { Cell::new(false) };
    /// Why the last step failed; empty after a success.
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
    /// The user's playlists as name and URI, once fetched for the Medya page.
    static LISTS: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    /// The playlists are being fetched or one started.
    static LISTS_BUSY: Cell<bool> = const { Cell::new(false) };
    /// What the last playlist step did or why it failed.
    static LISTS_NOTE: RefCell<String> = const { RefCell::new(String::new()) };
    /// Counts disconnects, so a fetch that ends after one is dropped.
    static LISTS_GEN: Cell<u64> = const { Cell::new(0) };
}

/// Reads the Client ID kept at `prefs`.
pub fn start(prefs: PathBuf) {
    CLIENT_ID.set(HubPrefs::load(&prefs).spotify);
    PREFS.set(Some(prefs));
    // The kept tokens are read off the UI thread; until then Spotify counts as not connected.
    background("nyx-spotify-load", || {
        nyx_spotify::preload();
        Ok(())
    });
}

/// Runs `job` on a thread and shows its error, if any, in the settings line.
fn background(name: &str, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
    if crate::gate::pass(name).is_err() {
        return;
    }
    let spawned = thread::Builder::new().name(name.into()).spawn(move || {
        let result = job();
        let _ = slint::invoke_from_event_loop(move || {
            NOTE.set(result.err().unwrap_or_default());
            crate::shell::voice_changed();
        });
    });
    if let Err(e) = spawned {
        NOTE.set(e.to_string());
        crate::shell::voice_changed();
    }
}

pub fn client_id() -> String {
    CLIENT_ID.with_borrow(Clone::clone)
}

/// The settings line: connected or not, and why the last step failed.
pub fn status() -> String {
    let state = if CONNECTING.get() {
        "Tarayıcıda onay bekleniyor…"
    } else if nyx_spotify::connected() {
        "Bağlı."
    } else {
        "Bağlı değil."
    };
    let mut line = state.to_owned();
    let unsaved = nyx_spotify::unsaved().map(|e| {
        format!("Yenilenen bağlantı kaydedilemedi ({e}); Nyx yeniden açılınca yeniden bağlanman gerekebilir.")
    });
    for part in [NOTE.with_borrow(Clone::clone), unsaved.unwrap_or_default()] {
        if !part.is_empty() {
            line.push(' ');
            line.push_str(&part);
        }
    }
    line
}

/// Keeps `text` as the Client ID when it is one; an empty field forgets it.
pub fn set_client_id(text: &str) -> bool {
    let id = text.trim().to_owned();
    if !id.is_empty() && !nyx_spotify::valid_client_id(&id) {
        NOTE.set("Client ID 32 karakterlik bir onaltılık sayı olmalı.".into());
        crate::shell::voice_changed();
        return false;
    }
    NOTE.set(String::new());
    if id != client_id() {
        CLIENT_ID.set(id.clone());
        let saved = PREFS.with_borrow(Clone::clone).map_or(Ok(()), |path| {
            let mut prefs = HubPrefs::load(&path);
            prefs.spotify = id.clone();
            prefs.save(&path)
        });
        if let Err(e) = saved {
            NOTE.set(format!("Client ID kaydedilemedi: {e}"));
        }
    }
    crate::shell::voice_changed();
    !id.is_empty()
}

/// Keeps `text` as the Client ID, then opens Spotify's sign-in in the browser and waits for it
/// off the UI thread. One sign-in at a time.
pub fn connect(text: &str) {
    if CONNECTING.get() {
        return;
    }
    if !set_client_id(text) {
        // An id that is no id keeps the note that says so.
        if text.trim().is_empty() {
            NOTE.set("Önce Client ID'yi yapıştır.".into());
            crate::shell::voice_changed();
        }
        return;
    }
    if crate::gate::pass("spotify login").is_err() {
        return;
    }
    let id = client_id();
    CONNECTING.set(true);
    let done = |result: Result<(), nyx_spotify::Error>| {
        CONNECTING.set(false);
        NOTE.set(result.err().map(|e| e.to_string()).unwrap_or_default());
        crate::shell::voice_changed();
    };
    let spawned = thread::Builder::new()
        .name("nyx-spotify-login".into())
        .spawn(move || {
            let result = nyx_spotify::connect(&id, crate::command::open_url);
            let _ = slint::invoke_from_event_loop(move || done(result));
        });
    match spawned {
        Ok(_) => crate::shell::voice_changed(),
        Err(e) => done(Err(nyx_spotify::Error::Other(e.to_string()))),
    }
}

/// Forgets the tokens; the Client ID stays for the next connection.
/// The file is deleted off the UI thread; a refresh running then is waited for.
pub fn disconnect() {
    LISTS.take();
    LISTS_NOTE.take();
    LISTS_GEN.set(LISTS_GEN.get() + 1);
    background("nyx-spotify-disconnect", || {
        nyx_spotify::disconnect().map_err(|e| format!("Bağlantı silinemedi: {e}"))
    });
}

/// The playlists' names, whether a step runs, and what the last one did.
pub fn playlists() -> (Vec<String>, bool, String) {
    let names = LISTS.with_borrow(|lists| lists.iter().map(|(n, _)| n.clone()).collect());
    (
        names,
        LISTS_BUSY.get(),
        LISTS_NOTE.with_borrow(Clone::clone),
    )
}

/// Fetches the user's playlists off the UI thread; one step at a time.
pub fn load_playlists() {
    let generation = LISTS_GEN.get();
    lists_step(
        "nyx-spotify-lists",
        nyx_spotify::playlists,
        move |result| match result {
            _ if LISTS_GEN.get() != generation => {}
            Ok(lists) => {
                LISTS_NOTE.set(if lists.is_empty() {
                    "Hiç çalma listen yok.".into()
                } else {
                    String::new()
                });
                LISTS.set(lists);
            }
            Err(e) => LISTS_NOTE.set(e),
        },
    );
}

/// Plays the playlist in row `index` of the fetched ones.
pub fn play_playlist(index: i32) {
    let Some((name, uri)) = usize::try_from(index)
        .ok()
        .and_then(|i| LISTS.with_borrow(|lists| lists.get(i).cloned()))
    else {
        return;
    };
    lists_step(
        "nyx-spotify-play",
        move || nyx_spotify::play_uri(&uri),
        move |result| {
            LISTS_NOTE.set(match result {
                Ok(()) => format!("Çalıyor: {name}"),
                Err(e) => e,
            });
        },
    );
}

/// Runs `job` on a thread unless a step runs, then `done` on the UI thread and shows the page.
fn lists_step<T: Send + 'static>(
    name: &str,
    job: impl FnOnce() -> Result<T, nyx_spotify::Error> + Send + 'static,
    done: impl FnOnce(Result<T, String>) + Send + 'static,
) {
    if crate::gate::pass(name).is_err() || LISTS_BUSY.replace(true) {
        return;
    }
    let spawned = thread::Builder::new().name(name.into()).spawn(move || {
        let result = job().map_err(|e| e.to_string());
        let _ = slint::invoke_from_event_loop(move || {
            LISTS_BUSY.set(false);
            done(result);
            crate::shell::voice_changed();
        });
    });
    match spawned {
        Ok(_) => crate::shell::voice_changed(),
        Err(e) => {
            LISTS_BUSY.set(false);
            LISTS_NOTE.set(e.to_string());
            crate::shell::voice_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_id_is_told_apart_from_a_missing_one() {
        connect("abc");
        assert!(status().contains("32 karakterlik"), "{}", status());
        connect("  ");
        assert!(status().contains("yapıştır"), "{}", status());
        assert!(!CONNECTING.get());
    }
}
