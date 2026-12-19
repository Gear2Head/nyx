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
    let spawned = thread::Builder::new().name(name.into()).spawn(move || {
        let result = job();
        let _ = slint::invoke_from_event_loop(move || {
            NOTE.set(result.err().unwrap_or_default());
            crate::shell::voice_changed();
        });
    });
    if let Err(e) = spawned {
        NOTE.set(e.to_string());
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
    let note = NOTE.with_borrow(Clone::clone);
    if note.is_empty() {
        state.to_owned()
    } else {
        format!("{state} {note}")
    }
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
    if CONNECTING.get() || !set_client_id(text) {
        if client_id().is_empty() {
            NOTE.set("Önce Client ID'yi yapıştır.".into());
            crate::shell::voice_changed();
        }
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
    background("nyx-spotify-disconnect", || {
        nyx_spotify::disconnect().map_err(|e| format!("Bağlantı silinemedi: {e}"))
    });
}
