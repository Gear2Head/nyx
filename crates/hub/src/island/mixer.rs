//! The apps that play through the default speakers, each with its own volume and mute, for the
//! panel's mixer. Read on the volume thread, and only while the mixer shows.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Media::Audio::{
            AudioSessionStateActive, AudioSessionStateExpired, IAudioSessionControl2,
            IAudioSessionManager2, IMMDevice, ISimpleAudioVolume,
        },
        System::{
            Com::{CLSCTX_ALL, CoTaskMemFree},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
    },
    core::{GUID, Interface, PWSTR},
};

use super::volume::{percent, scalar};

/// The mixer shows at most this many apps: two rows of four.
pub const MAX_APPS: usize = 8;
/// Live sessions read at most; far more than the mixer shows.
const MAX_SESSIONS: usize = 64;
/// Names are kept for this many processes at most, and forgotten all at once past it.
const NAMES: usize = 32;

/// One audio session as Windows reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub pid: u32,
    pub name: String,
    pub percent: i32,
    pub muted: bool,
    /// Plays now; a paused or silent app's session is only inactive.
    pub active: bool,
}

/// One app in the mixer: all its sessions under one slider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub pid: u32,
    pub name: String,
    pub percent: i32,
    pub muted: bool,
}

/// The mixer's apps from the last list and the sessions now. An app stays while any of its
/// sessions lives, so one that pauses does not jump away under the pointer; a new one comes in
/// only while it plays, after the old ones, until [`MAX_APPS`].
pub fn apps(before: &[App], sessions: &[Session]) -> Vec<App> {
    let mut groups: Vec<(App, bool)> = Vec::new();
    for s in sessions {
        match groups.iter_mut().find(|(app, _)| app.pid == s.pid) {
            Some((app, active)) => {
                // The app is muted only when every session is.
                app.muted &= s.muted;
                *active |= s.active;
            }
            None => groups.push((
                App {
                    pid: s.pid,
                    name: s.name.clone(),
                    percent: s.percent,
                    muted: s.muted,
                },
                s.active,
            )),
        }
    }
    let kept = before
        .iter()
        .filter_map(|old| groups.iter().find(|(app, _)| app.pid == old.pid));
    let new = groups
        .iter()
        .filter(|(app, active)| *active && !before.iter().any(|old| old.pid == app.pid));
    kept.chain(new)
        .map(|(app, _)| app.clone())
        .take(MAX_APPS)
        .collect()
}

/// A row the pointer changed this recently keeps what the pointer set: a list read just before
/// the change would pull a drag back.
pub const HOLD: Duration = Duration::from_secs(1);

/// Puts `changed`, the volume and mute the pointer set at its time, back over a list read
/// before it.
pub fn hold(apps: &mut [App], changed: Option<(u32, i32, bool, Instant)>, now: Instant) {
    let Some((pid, percent, muted, at)) = changed else {
        return;
    };
    if now.saturating_duration_since(at) >= HOLD {
        return;
    }
    if let Some(app) = apps.iter_mut().find(|app| app.pid == pid) {
        app.percent = percent;
        app.muted = muted;
    }
}

/// The sessions of `device`; `names` keeps what each process is called between reads.
pub fn sessions(
    device: &IMMDevice,
    names: &mut HashMap<u32, String>,
) -> windows::core::Result<Vec<Session>> {
    // SAFETY: plain COM calls in this thread's apartment.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let all = manager.GetSessionEnumerator()?;
        let count = all.GetCount()?.max(0);
        if names.len() > NAMES {
            names.clear();
        }
        let mut found = Vec::new();
        // Windows keeps the expired sessions too, so all are walked and only the live ones count.
        for i in 0..count {
            if found.len() >= MAX_SESSIONS {
                break;
            }
            let Ok(control) = all.GetSession(i) else {
                continue;
            };
            let Ok(control) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let state = control.GetState()?;
            if state == AudioSessionStateExpired {
                continue;
            }
            let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            let pid = control.GetProcessId().unwrap_or(0);
            let system = control.IsSystemSoundsSession().0 == 0;
            let name = if system {
                "Sistem sesleri".to_owned()
            } else {
                names
                    .entry(pid)
                    .or_insert_with(|| display_name(&control).unwrap_or_else(|| exe_name(pid)))
                    .clone()
            };
            found.push(Session {
                pid,
                name,
                percent: percent(volume.GetMasterVolume()?),
                muted: volume.GetMute()?.as_bool(),
                active: state == AudioSessionStateActive,
            });
        }
        Ok(found)
    }
}

/// Sets the volume or the mute of every session of `pid`, marked with `context`.
pub fn change(
    device: &IMMDevice,
    pid: u32,
    level: Option<i32>,
    mute: Option<bool>,
    context: &GUID,
) -> windows::core::Result<()> {
    // SAFETY: plain COM calls in this thread's apartment; the context outlives them.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let all = manager.GetSessionEnumerator()?;
        for i in 0..all.GetCount()?.max(0) {
            let Ok(control) = all.GetSession(i) else {
                continue;
            };
            let Ok(control) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            if control.GetProcessId().unwrap_or(0) != pid {
                continue;
            }
            let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            if let Some(level) = level {
                volume.SetMasterVolume(scalar(level), context)?;
            }
            if let Some(mute) = mute {
                volume.SetMute(mute, context)?;
            }
        }
        Ok(())
    }
}

/// The name the app gave its session, unless it is empty or a resource reference.
fn display_name(control: &IAudioSessionControl2) -> Option<String> {
    // SAFETY: Windows hands over a string the caller frees once.
    unsafe {
        let raw: PWSTR = control.GetDisplayName().ok()?;
        let name = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as _));
        name.map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty() && !n.starts_with('@'))
    }
}

/// "Spotify" from the process's file name, or "Uygulama" when it cannot be read.
fn exe_name(pid: u32) -> String {
    let mut buffer = [0u16; 260];
    let mut len = buffer.len() as u32;
    // SAFETY: the handle is closed below; the buffer and its length are live locals.
    let read = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).and_then(|process: HANDLE| {
            let read = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(process);
            read
        })
    };
    read.ok()
        .and_then(|()| stem(&String::from_utf16_lossy(&buffer[..len as usize])))
        .unwrap_or_else(|| "Uygulama".into())
}

/// The file name without its folder and extension, its first letter capital.
fn stem(path: &str) -> Option<String> {
    let file = path.rsplit(['\\', '/']).next()?;
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let mut chars = stem.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(pid: u32, percent: i32, muted: bool, active: bool) -> Session {
        Session {
            pid,
            name: format!("app{pid}"),
            percent,
            muted,
            active,
        }
    }

    fn pids(apps: &[App]) -> Vec<u32> {
        apps.iter().map(|a| a.pid).collect()
    }

    #[test]
    fn playing_apps_come_in_and_stay_in_their_place() {
        let first = apps(
            &[],
            &[session(4, 50, false, true), session(9, 20, false, false)],
        );
        assert_eq!(pids(&first), [4], "a silent session does not come in");
        let second = apps(
            &first,
            &[
                session(9, 20, false, true),
                session(4, 50, false, false),
                session(7, 80, false, true),
            ],
        );
        assert_eq!(pids(&second), [4, 9, 7], "a paused app keeps its place");
        let third = apps(&second, &[session(9, 30, false, true)]);
        assert_eq!(pids(&third), [9], "closed sessions leave");
        assert_eq!(third[0].percent, 30);
    }

    #[test]
    fn sessions_of_one_app_share_a_row_and_the_list_is_bounded() {
        let one = apps(
            &[],
            &[session(3, 40, true, false), session(3, 90, false, true)],
        );
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].percent, 40, "the first session's volume");
        assert!(!one[0].muted, "muted only when all sessions are");
        let many: Vec<Session> = (0..20).map(|p| session(p, 10, false, true)).collect();
        assert_eq!(apps(&[], &many).len(), MAX_APPS);
        assert_eq!(apps(&one, &[]), [], "nothing plays");
    }

    #[test]
    fn a_row_just_changed_keeps_what_the_pointer_set() {
        let t0 = Instant::now();
        let read = || {
            apps(
                &[],
                &[session(4, 50, false, true), session(9, 20, false, true)],
            )
        };
        let mut list = read();
        hold(
            &mut list,
            Some((4, 80, true, t0)),
            t0 + Duration::from_millis(300),
        );
        assert_eq!((list[0].percent, list[0].muted), (80, true), "a stale read");
        assert_eq!(list[1].percent, 20, "other rows as read");
        let mut list = read();
        hold(&mut list, Some((4, 80, true, t0)), t0 + HOLD);
        assert_eq!(list[0].percent, 50, "a later read is the truth");
        let mut list = read();
        hold(&mut list, None, t0);
        hold(&mut list, Some((77, 1, false, t0)), t0);
        assert_eq!(list, read(), "nothing held, or an app that left");
    }

    #[test]
    fn names_come_from_the_file() {
        assert_eq!(
            stem(r"C:\Program Files\Spotify\spotify.exe").as_deref(),
            Some("Spotify")
        );
        assert_eq!(stem("chrome").as_deref(), Some("Chrome"));
        assert_eq!(stem(r"C:\x\"), None);
    }
}
