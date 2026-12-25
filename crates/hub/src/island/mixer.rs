//! The apps that play through the default speakers, each with its own volume and mute, for the
//! panel's mixer. Read on the volume thread, and only while the mixer shows.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::S_FALSE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
        },
        Media::Audio::{AudioSessionStateActive, IMMDevice, ISimpleAudioVolume},
        UI::{
            Shell::SHDefExtractIconW,
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
        },
    },
    core::{GUID, Interface, PCWSTR},
};

use super::volume::{percent, scalar};
use crate::sessions::{display_name, exe_path, walk};

/// The mixer shows at most this many apps: two rows of four.
pub const MAX_APPS: usize = 8;
/// Names are kept for this many processes at most, and forgotten all at once past it.
const NAMES: usize = 32;
/// Icons are kept for this many programs at most, and forgotten all at once past it.
const ICONS: usize = 32;
/// The icon's side in pixels: a row shows it at 14 px, sharp up to a scale of two.
pub const ICON: i32 = 32;

/// An app's icon: [ICON] rows of RGBA, top row first.
pub type Icon = Arc<[u8]>;

/// One audio session as Windows reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub pid: u32,
    pub name: String,
    pub icon: Option<Icon>,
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
    pub icon: Option<Icon>,
    pub percent: i32,
    pub muted: bool,
}

/// What each process is called and what its program looks like, kept between reads.
#[derive(Default)]
pub struct Known {
    /// A process's name and the path of its program, when it could be read.
    who: HashMap<u32, (String, Option<String>)>,
    /// A program's icon, shared by all its processes; `None` when it has none.
    icons: HashMap<String, Option<Icon>>,
}

impl Known {
    /// The icon of the program at `path`, made by `extract` until it answers: `Ok(None)` is a
    /// program without one, kept; an `Err` is tried again at the next read.
    fn icon(
        &mut self,
        path: &str,
        extract: impl FnOnce(&str) -> Result<Option<Icon>, ()>,
    ) -> Option<Icon> {
        if let Some(icon) = self.icons.get(path) {
            return icon.clone();
        }
        let icon = extract(path).ok()?;
        if self.icons.len() >= ICONS {
            self.icons.clear();
        }
        self.icons.insert(path.to_owned(), icon.clone());
        icon
    }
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
                    icon: s.icon.clone(),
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

/// The sessions of `device`; `known` keeps what each process is called and looks like between
/// reads.
pub fn sessions(device: &IMMDevice, known: &mut Known) -> windows::core::Result<Vec<Session>> {
    if known.who.len() > NAMES {
        known.who.clear();
    }
    let mut found = Vec::new();
    walk(device, |control, state| {
        let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
            return Ok(());
        };
        // SAFETY: plain queries.
        let (pid, system) = unsafe {
            let system = control.IsSystemSoundsSession().0 == 0;
            (control.GetProcessId().unwrap_or(0), system)
        };
        let (name, icon) = if system {
            ("Sistem sesleri".to_owned(), None)
        } else {
            let (name, path) = known
                .who
                .entry(pid)
                .or_insert_with(|| {
                    let path = exe_path(pid);
                    let name = display_name(control)
                        .or_else(|| path.as_deref().and_then(stem))
                        .unwrap_or_else(|| "Uygulama".into());
                    (name, path)
                })
                .clone();
            (name, path.and_then(|p| known.icon(&p, extract_icon)))
        };
        // SAFETY: plain queries.
        let (level, muted) = unsafe { (volume.GetMasterVolume()?, volume.GetMute()?) };
        found.push(Session {
            pid,
            name,
            icon,
            percent: percent(level),
            muted: muted.as_bool(),
            active: state == AudioSessionStateActive,
        });
        Ok(())
    })?;
    Ok(found)
}

/// Sets the volume or the mute of every session of `pid`, marked with `context`.
pub fn change(
    device: &IMMDevice,
    pid: u32,
    level: Option<i32>,
    mute: Option<bool>,
    context: &GUID,
) -> windows::core::Result<()> {
    walk(device, |control, _| {
        // SAFETY: a plain query.
        if unsafe { control.GetProcessId() }.unwrap_or(0) != pid {
            return Ok(());
        }
        let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
            return Ok(());
        };
        // SAFETY: plain calls; the context outlives them.
        unsafe {
            if let Some(level) = level {
                volume.SetMasterVolume(scalar(level), context)?;
            }
            if let Some(mute) = mute {
                volume.SetMute(mute, context)?;
            }
        }
        Ok(())
    })
}

/// The icon of the program at `path` at [`ICON`] pixels, `Ok(None)` when it has none, or
/// `Err` when it could not be read now.
pub(super) fn extract_icon(path: &str) -> Result<Option<Icon>, ()> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut icon = HICON::default();
    // SAFETY: the path is a live, terminated string; the icon is destroyed below.
    unsafe {
        let found = SHDefExtractIconW(
            PCWSTR(wide.as_ptr()),
            0,
            0,
            Some(&mut icon),
            None,
            ICON as u32,
        );
        if found == S_FALSE {
            return Ok(None);
        }
        found.ok().map_err(|_| ())?;
        let pixels = icon_pixels(icon);
        let _ = DestroyIcon(icon);
        pixels.ok_or(()).map(Some)
    }
}

/// The colours of `icon`, with its alpha, or the mask's for an old icon without one.
///
/// # Safety
/// `icon` must be a live icon.
unsafe fn icon_pixels(icon: HICON) -> Option<Icon> {
    let mut info = ICONINFO::default();
    // SAFETY: the bitmaps GetIconInfo makes are deleted below.
    unsafe {
        GetIconInfo(icon, &mut info).ok()?;
        let dc = CreateCompatibleDC(None);
        let pixels = bgra(dc, info.hbmColor).and_then(|mut color| {
            if color.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                // Black in the mask is drawn; white is see-through.
                // Without the mask the icon would be a solid square; it is not shown then.
                let mask = bgra(dc, info.hbmMask)?;
                let pairs = color.as_chunks_mut::<4>().0.iter_mut();
                for (p, m) in pairs.zip(mask.as_chunks::<4>().0) {
                    p[3] = if m[0] != 0 { 0 } else { 255 };
                }
            }
            for p in color.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            Some(Icon::from(color))
        });
        let _ = DeleteDC(dc);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        pixels
    }
}

/// The 32-bit pixels of `bitmap`, top row first, when it is [`ICON`] pixels square.
///
/// # Safety
/// `dc` and `bitmap`, when not null, must be live.
unsafe fn bgra(dc: HDC, bitmap: HBITMAP) -> Option<Vec<u8>> {
    if bitmap.is_invalid() {
        return None;
    }
    let mut size = BITMAP::default();
    // SAFETY: `size` is a live local of the size given.
    let read = unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut size).cast()),
        )
    };
    if read == 0 || size.bmWidth != ICON || size.bmHeight != ICON {
        return None;
    }
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON,
            // Negative: top row first.
            biHeight: -ICON,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; (ICON * ICON * 4) as usize];
    // SAFETY: the buffer holds the 32-bit rows the header asks for.
    let lines = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            ICON as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        )
    };
    (lines == ICON).then_some(pixels)
}

/// The program's file name for people, its first letter capital.
fn stem(path: &str) -> Option<String> {
    let mut chars = crate::sessions::stem(path)?.chars();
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
            icon: None,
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
    fn icons_are_made_once_per_program_and_the_cache_is_bounded() {
        let mut known = Known::default();
        let mut made = 0;
        let mut extract = |_: &str| {
            made += 1;
            Ok(Some(Icon::from([0u8; 4])))
        };
        assert!(known.icon("a.exe", &mut extract).is_some());
        assert!(known.icon("a.exe", &mut extract).is_some());
        assert_eq!(made, 1, "the second process of a program reuses its icon");
        assert_eq!(known.icon("none.exe", |_| Ok(None)), None);
        assert_eq!(
            known.icon("none.exe", |_| panic!("kept")),
            None,
            "no icon is kept too"
        );
        assert_eq!(known.icon("busy.exe", |_| Err(())), None);
        assert!(
            known
                .icon("busy.exe", |_| Ok(Some(Icon::from([0u8; 4]))))
                .is_some(),
            "a failed read is tried again"
        );
        for i in 0..3 * ICONS {
            known.icon(&format!("{i}.exe"), |_| Ok(None));
            assert!(known.icons.len() <= ICONS);
        }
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
