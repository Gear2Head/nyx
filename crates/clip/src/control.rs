//! Which control lies under a point of the screen, for the frame that is offered. The overlay
//! covers the screen and `ElementFromPoint` would only find that, so the window under it is looked
//! up by its place in the stack and its controls are followed down to the point.

use std::{
    sync::mpsc::{self, Sender},
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::{
        Accessibility::{
            CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
            IUIAutomationElement, TreeScope_Children, UIA_BoundingRectanglePropertyId,
        },
        WindowsAndMessaging::{
            GW_HWNDNEXT, GWL_EXSTYLE, GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowRect,
            IsIconic, IsWindowVisible, WS_EX_TRANSPARENT,
        },
    },
};

/// How long another program may take to answer one question, in ms.
const ANSWER_MS: u32 = 300;
/// The time for one point; after it the control found so far is offered.
const PATIENCE: Duration = Duration::from_millis(400);
const MAX_DEPTH: usize = 40;
/// The most children of one control that are looked at.
const MAX_CHILDREN: i32 = 500;
/// A smaller part is no control of its own to the eye.
const MIN_SIDE: i32 = 8;

/// Looks for controls on a thread of its own, which ends when this is dropped.
pub struct Finder(Sender<(i32, i32)>);

impl Finder {
    /// `found` is called on that thread with the frame for the newest point asked for. The window
    /// `over`, which lies over all of them, is passed over.
    pub fn start(over: isize, found: impl Fn(Option<RECT>) + Send + 'static) -> Option<Self> {
        let (ask, asked) = mpsc::channel::<(i32, i32)>();
        let run = move || {
            // SAFETY: COM is started and ended on this thread, around every object made with it.
            let started = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            let tree = Tree::new().ok();
            while let Ok(mut point) = asked.recv() {
                while let Ok(newer) = asked.try_recv() {
                    point = newer;
                }
                found(control_at(tree.as_ref(), over, point));
            }
            drop(tree);
            if started {
                unsafe { CoUninitialize() };
            }
        };
        let spawned = thread::Builder::new().name("nyx-clip-control".into());
        spawned.spawn(run).ok().map(|_| Self(ask))
    }

    pub fn ask(&self, x: i32, y: i32) {
        // Without the thread nothing is offered.
        let _ = self.0.send((x, y));
    }
}

fn holds(rect: &RECT, (x, y): (i32, i32)) -> bool {
    (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
}

fn control_at(tree: Option<&Tree>, over: isize, point: (i32, i32)) -> Option<RECT> {
    let (window, rect) = window_at(over, point)?;
    let deeper = tree.and_then(|tree| {
        // SAFETY: a stale handle only fails.
        let root = unsafe { tree.automation.ElementFromHandle(window) }.ok()?;
        let until = Instant::now() + PATIENCE;
        descend(root, point, |element| {
            if Instant::now() < until {
                tree.children(element)
            } else {
                Vec::new()
            }
        })
    });
    // Never larger than what shows of the window.
    let inner = deeper.map(|r| RECT {
        left: r.left.max(rect.left),
        top: r.top.max(rect.top),
        right: r.right.min(rect.right),
        bottom: r.bottom.min(rect.bottom),
    });
    Some(inner.unwrap_or(rect))
}

/// The frame of the innermost control at `point` below `root`; `None` when it has none there. Of
/// several that lie over one another the smallest is taken.
fn descend<T>(root: T, point: (i32, i32), children: impl Fn(&T) -> Vec<(T, RECT)>) -> Option<RECT> {
    let (mut at, mut frame) = (root, None);
    for _ in 0..MAX_DEPTH {
        let area = |r: &RECT| i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
        let next = children(&at)
            .into_iter()
            .filter(|(_, r)| {
                holds(r, point) && (r.right - r.left).min(r.bottom - r.top) >= MIN_SIDE
            })
            .min_by_key(|(_, r)| area(r));
        let Some((child, rect)) = next else { break };
        (at, frame) = (child, Some(rect));
    }
    frame
}

/// The uppermost window at `point` that is seen and takes clicks, and its visible frame.
fn window_at(over: isize, point: (i32, i32)) -> Option<(HWND, RECT)> {
    // SAFETY: plain queries; a window that goes away meanwhile only makes them fail.
    unsafe {
        let mut next = GetTopWindow(None).ok();
        while let Some(window) = next {
            if window.0 as isize != over
                && IsWindowVisible(window).as_bool()
                && !IsIconic(window).as_bool()
                && GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 == 0
                && let Some(rect) = frame_of(window)
                && holds(&rect, point)
            {
                return Some((window, rect));
            }
            next = GetWindow(window, GW_HWNDNEXT).ok();
        }
    }
    None
}

/// The window's frame without its invisible borders; `None` for one Windows hides.
fn frame_of(window: HWND) -> Option<RECT> {
    let mut cloaked = 0u32;
    let mut rect = RECT::default();
    // SAFETY: each value is a live local of the size given.
    unsafe {
        let hidden = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        if hidden.is_ok() && cloaked != 0 {
            return None;
        }
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        )
        .or_else(|_| GetWindowRect(window, &mut rect))
        .ok()?;
    }
    Some(rect)
}

struct Tree {
    automation: IUIAutomation2,
    all: IUIAutomationCondition,
    asked: IUIAutomationCacheRequest,
}

impl Tree {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: plain COM calls on objects made here.
        unsafe {
            let automation: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            automation.SetConnectionTimeout(ANSWER_MS)?;
            automation.SetTransactionTimeout(ANSWER_MS)?;
            let asked = automation.CreateCacheRequest()?;
            asked.AddProperty(UIA_BoundingRectanglePropertyId)?;
            Ok(Self {
                all: automation.ControlViewCondition()?,
                automation,
                asked,
            })
        }
    }

    /// What lies in `element`, with the frames; nothing where the program does not answer.
    fn children(&self, element: &IUIAutomationElement) -> Vec<(IUIAutomationElement, RECT)> {
        // SAFETY: COM calls on live objects; the index stays below the array's length.
        unsafe {
            let found = element.FindAllBuildCache(TreeScope_Children, &self.all, &self.asked);
            let Ok(found) = found else { return Vec::new() };
            (0..found.Length().unwrap_or(0).min(MAX_CHILDREN))
                .filter_map(|i| {
                    let child = found.GetElement(i).ok()?;
                    let rect = child.CachedBoundingRectangle().ok()?;
                    Some((child, rect))
                })
                .collect()
        }
    }
}

/// The pointer, in screen pixels.
pub fn pointer() -> Option<(i32, i32)> {
    let mut at = POINT::default();
    // SAFETY: `at` is a live local.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at) }.ok()?;
    Some((at.x, at.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn the_innermost_control_at_the_point_is_offered() {
        // Each control is known by its number; its children follow from it.
        let children = |at: &u32| match at {
            0 => vec![
                (1, rect(0, 0, 100, 30)),
                (2, rect(0, 30, 100, 200)),
                // Lies over both, as an app's empty layer does.
                (3, rect(0, 0, 100, 200)),
            ],
            2 => vec![(4, rect(10, 40, 60, 70)), (5, rect(10, 40, 12, 70))],
            _ => Vec::new(),
        };
        let at = |x, y| descend(0u32, (x, y), children);
        assert_eq!(at(20, 50), Some(rect(10, 40, 60, 70)), "the button");
        assert_eq!(at(11, 50), Some(rect(10, 40, 60, 70)), "not its edge line");
        assert_eq!(at(80, 100), Some(rect(0, 30, 100, 200)), "the pane");
        assert_eq!(at(100, 50), None, "the right edge is outside");
        assert_eq!(at(300, 300), None);
    }

    #[test]
    fn a_tree_without_an_end_is_left() {
        let endless = |at: &u32| vec![(at + 1, rect(0, 0, 50, 50))];
        assert_eq!(descend(0, (5, 5), endless), Some(rect(0, 0, 50, 50)));
    }
}
