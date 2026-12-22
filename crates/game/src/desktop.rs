//! The ambient light outside games: follows the monitor the user works or watches on.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, RECT};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, POWERBROADCAST_SETTING,
    PowerSettingRegisterNotification, PowerSettingUnregisterNotification,
};
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTSFreeMemory, WTSINFOEXW,
    WTSQuerySessionInformationW, WTSSessionInfoEx,
};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK;
use windows::core::PWSTR;

use crate::ambient::AmbientPicker;
use crate::foreground;
use crate::screen::Screen;
use crate::watcher::{CaptureState, Output};

/// A quick click on the other monitor does not move the light there.
const FOLLOW_AFTER: Duration = Duration::from_secs(2);
/// A picture that stood still this long is asked for changes less often.
const STILL_AFTER: Duration = Duration::from_secs(2);
/// Short, because new motion is seen this late. An unchanged picture costs one empty question.
const STILL_EVERY: Duration = Duration::from_millis(200);

pub(crate) struct Desktop {
    monitor: HMONITOR,
    candidate: Option<(HMONITOR, Instant)>,
    screen: Screen,
    picker: AmbientPicker,
    changed_at: Instant,
    next_tick: Instant,
    away: bool,
}

impl Desktop {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            monitor: foreground::active_monitor().unwrap_or_else(foreground::primary_monitor),
            candidate: None,
            screen: Screen::default(),
            picker: AmbientPicker::desktop(),
            changed_at: now,
            next_tick: now,
            away: false,
        }
    }

    /// When [`Desktop::tick`] must run, or `None` while nobody can see the screen.
    pub(crate) fn due(&self) -> Option<Instant> {
        (!self.away).then_some(self.next_tick)
    }

    /// Runs about once a second.
    pub(crate) fn check(&mut self, now: Instant, out: &Output) {
        self.set_away(is_away(), now, out);
        if !self.away {
            self.follow(foreground::active_monitor(), now);
        }
    }

    fn set_away(&mut self, away: bool, now: Instant, out: &Output) {
        if away == self.away {
            return;
        }
        self.away = away;
        self.next_tick = now;
        if away {
            self.screen = Screen::default();
            out.status(|s| s.desktop = Some(CaptureState::Idle));
            out.release_ambient();
        }
    }

    fn follow(&mut self, active: Option<HMONITOR>, now: Instant) {
        let Some(active) = active.filter(|m| *m != self.monitor) else {
            self.candidate = None;
            return;
        };
        match self.candidate {
            Some((m, since)) if m == active => {
                if now - since >= FOLLOW_AFTER {
                    self.monitor = active;
                    self.candidate = None;
                    (self.changed_at, self.next_tick) = (now, now);
                }
            }
            _ => self.candidate = Some((active, now)),
        }
    }

    /// Area of the monitor, or of the primary one once it is unplugged.
    fn area(&mut self) -> Option<RECT> {
        foreground::monitor_rect(self.monitor).or_else(|| {
            self.monitor = foreground::primary_monitor();
            foreground::monitor_rect(self.monitor)
        })
    }

    pub(crate) fn tick(&mut self, hz: u8, now: Instant, out: &Output) {
        let area = self.area();
        if let Some((fresh, state)) = self.screen.sample(self.monitor, area, now) {
            if fresh {
                self.changed_at = now;
                // A short black, like a cut in a video, gives the warm rest of a dark screen.
                if state != CaptureState::Black
                    && let Some(thumb) = &self.screen.thumb
                {
                    out.ambient(self.picker.pick(thumb));
                }
            }
            // Protected video arrives black. Holding the last colour or black would be wrong.
            if state == CaptureState::Black || self.screen.keeps_failing() {
                out.release_ambient();
            }
            out.status(|s| s.desktop = Some(state));
        }
        self.next_tick = now + pause(now - self.changed_at, hz);
    }
}

/// How long to wait for the next sample of a picture that last changed `still_for` ago.
fn pause(still_for: Duration, hz: u8) -> Duration {
    if still_for >= STILL_AFTER {
        STILL_EVERY
    } else {
        Duration::from_secs(1) / u32::from(hz)
    }
}

/// Whether nobody can see the screen. Needs a [`DisplayWatch`] to know about the display.
pub(crate) fn is_away() -> bool {
    DISPLAY_OFF.load(Ordering::Relaxed) || is_locked()
}

/// False when the question cannot be answered.
fn is_locked() -> bool {
    let (mut buffer, mut size) = (PWSTR::null(), 0);
    // SAFETY: on success the buffer holds `size` bytes until it is freed below, and level 1 is
    // the only layout of the union.
    unsafe {
        if WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut size,
        )
        .is_err()
        {
            return false;
        }
        let info = buffer.0.cast::<WTSINFOEXW>();
        let locked = size as usize >= size_of::<WTSINFOEXW>()
            && (*info).Level == 1
            && (*info).Data.WTSInfoExLevel1.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK;
        WTSFreeMemory(buffer.0.cast());
        locked
    }
}

/// Shared by every watcher, so a late callback never meets freed memory.
static DISPLAY_OFF: AtomicBool = AtomicBool::new(false);

/// Keeps [`DISPLAY_OFF`] up to date while it lives.
pub(crate) struct DisplayWatch(Option<HPOWERNOTIFY>);

impl DisplayWatch {
    pub(crate) fn start() -> Self {
        let parameters = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(display_changed),
            Context: std::ptr::null_mut(),
        };
        let mut handle = std::ptr::null_mut();
        // SAFETY: the pointers refer to live locals, and the callback uses no context.
        let result = unsafe {
            PowerSettingRegisterNotification(
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_CALLBACK,
                HANDLE((&raw const parameters).cast_mut().cast()),
                &mut handle,
            )
        };
        // Without the notice the light stays on with the display, which harms nothing.
        Self((result == ERROR_SUCCESS).then_some(HPOWERNOTIFY(handle as _)))
    }
}

impl Drop for DisplayWatch {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            // SAFETY: registered by `start` and released once.
            let _ = unsafe { PowerSettingUnregisterNotification(handle) };
        }
    }
}

unsafe extern "system" fn display_changed(_: *const c_void, _: u32, setting: *const c_void) -> u32 {
    // SAFETY: Windows passes a valid setting or null for the duration of the call.
    if let Some(setting) = unsafe { setting.cast::<POWERBROADCAST_SETTING>().as_ref() }
        && setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE
    {
        // 0 is off, 1 on, 2 dimmed.
        DISPLAY_OFF.store(setting.Data[0] == 0, Ordering::Relaxed);
    }
    0
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use super::*;
    use crate::GameEvent;

    #[test]
    fn new_motion_after_a_still_picture_is_seen_soon() {
        assert!(pause(Duration::from_secs(3), 10) <= Duration::from_millis(200));
        assert_eq!(pause(Duration::ZERO, 10), Duration::from_millis(100));
    }

    #[test]
    fn the_light_moves_to_another_monitor_only_after_a_while() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let [left, right] = [1, 2].map(|i| HMONITOR(i as *mut c_void));
        let mut d = Desktop::new(start);
        d.monitor = left;
        d.follow(Some(right), at(0));
        d.follow(Some(left), at(1000));
        d.follow(Some(right), at(2000));
        d.follow(Some(right), at(3000));
        assert!(d.monitor == left, "a quick click");
        // The window of this app counts as no window.
        d.follow(None, at(3500));
        d.follow(Some(right), at(4000));
        d.follow(Some(right), at(5900));
        assert!(d.monitor == left);
        d.follow(Some(right), at(6000));
        assert!(d.monitor == right);
    }

    #[test]
    fn an_unplugged_monitor_is_replaced_by_the_primary_one_at_once() {
        let mut d = Desktop::new(Instant::now());
        d.monitor = HMONITOR(std::ptr::dangling_mut());
        let area = d.area();
        assert!(d.monitor == foreground::primary_monitor());
        assert_eq!(area, foreground::monitor_rect(d.monitor));
    }

    #[test]
    fn the_light_is_given_back_while_nobody_can_see_the_screen() {
        let (tx, events) = mpsc::channel();
        let out = Output::new(Box::new(move |e| tx.send(e).unwrap()), Arc::default());
        let now = Instant::now();
        let mut d = Desktop::new(now);
        out.ambient([10, 20, 30]);
        d.set_away(true, now, &out);
        d.set_away(true, now, &out);
        assert_eq!(d.due(), None);
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [
                vec![GameEvent::Ambient([10, 20, 30])],
                vec![GameEvent::GameStopped]
            ]
        );
        d.set_away(false, now, &out);
        assert_eq!(d.due(), Some(now));
        // The same colour counts as new again.
        out.ambient([10, 20, 30]);
        assert_eq!(events.try_iter().count(), 1);
    }

    #[test]
    fn the_lock_state_of_a_session_in_use_can_be_read() {
        // Whatever the answer, the call must neither crash nor leak.
        (0..100).for_each(|_| {
            is_locked();
        });
    }
}
