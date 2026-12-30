//! The Windows clipboard. Everything read from it is untrusted: sizes are checked before any copy,
//! and nothing read is ever logged.

use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    thread,
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND},
        Graphics::Gdi::{
            DeleteEnhMetaFile, GetEnhMetaFileBits, HBITMAP, HENHMETAFILE, SetEnhMetaFileBits,
        },
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
                GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
                KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
                VK_SHIFT,
            },
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
    },
    core::{PWSTR, w},
};

use crate::{
    history::MAX_TEXT,
    ocr, prefs,
    rich::{self, Copy, Html, MAX_RICH},
    select::Copied,
};

const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_METAFILEPICT: u32 = 3;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_PALETTE: u32 = 9;
const CF_UNICODETEXT: u32 = 13;
const CF_ENHMETAFILE: u32 = 14;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
/// The most of the clipboard that is kept: a 4K screenshot is 33 MB.
const MAX_KEPT: usize = 256 << 20;
/// The most bytes looked at of what an editor or a program copied by itself.
const MAX_COPIED: usize = 16 << 20;
/// Another program may hold the clipboard for a moment.
const OPEN_TRIES: u32 = 10;
const OPEN_WAIT: Duration = Duration::from_millis(15);

/// Closes the clipboard when dropped.
struct Open;

impl Open {
    fn new(owner: Option<HWND>) -> Option<Self> {
        for _ in 0..OPEN_TRIES {
            // SAFETY: a failed open changes nothing.
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Some(Self);
            }
            thread::sleep(OPEN_WAIT);
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard.
        let _ = unsafe { CloseClipboard() };
    }
}

fn available(format: u32) -> bool {
    // SAFETY: only asks.
    format != 0 && unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

/// Copies the bytes behind a clipboard handle, at most `max`; None when there are more.
fn bytes(handle: HANDLE, max: usize) -> Option<Vec<u8>> {
    let global = HGLOBAL(handle.0);
    // SAFETY: the clipboard is open, so the handle stays valid until it closes; only `size`
    // bytes are read and the lock is released before returning.
    unsafe {
        let size = GlobalSize(global);
        if size > max {
            return None;
        }
        let ptr = GlobalLock(global).cast::<u8>();
        if ptr.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(ptr, size).to_vec();
        let _ = GlobalUnlock(global);
        Some(out)
    }
}

/// Nyx copies a selection right now, and the number of the clipboard when she last put it back.
static HUSHED: AtomicBool = AtomicBool::new(false);
static PUT_BACK: AtomicU32 = AtomicU32::new(0);

/// While it lives, copies are Nyx's own and stay out of the history.
pub struct Hush;

impl Hush {
    pub fn new() -> Self {
        HUSHED.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for Hush {
    fn drop(&mut self) {
        HUSHED.store(false, Ordering::SeqCst);
    }
}

/// Whether the clipboard, at `number` now, holds what Nyx copied or put back. The news of a change
/// may come late, so the number tells it from the user's next copy.
fn hers(number: u32) -> bool {
    HUSHED.load(Ordering::SeqCst) || (number != 0 && number == PUT_BACK.load(Ordering::SeqCst))
}

/// Stands on the clipboard with a text of Nyx that was only lent to it. Unlike the clipboard's
/// number, which can only be read for sure while it is open, it tells at any time whose copy it is.
fn loan() -> u32 {
    // SAFETY: the name is a static string.
    unsafe { RegisterClipboardFormatW(w!("Nyx Loan")) }
}

/// Stands with what the user had once Nyx put it back after a loan. The history, in another process,
/// has seen that before; the mark goes with the next copy.
fn put_back() -> u32 {
    // SAFETY: the name is a static string.
    unsafe { RegisterClipboardFormatW(w!("Nyx Put Back")) }
}

pub fn number() -> u32 {
    // SAFETY: plain query.
    unsafe { GetClipboardSequenceNumber() }
}

/// Whether what is on the open clipboard is marked as nothing for others to keep.
fn private() -> bool {
    // SAFETY: the names are static strings.
    let (private, ignore, history) = unsafe {
        (
            RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
            RegisterClipboardFormatW(w!("Clipboard Viewer Ignore")),
            RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
        )
    };
    if available(private) || available(ignore) {
        return true;
    }
    available(history) && {
        // SAFETY: the clipboard is open.
        let allowed = unsafe { GetClipboardData(history) }
            .ok()
            .and_then(|h| bytes(h, 64))
            .and_then(|b| Some(u32::from_ne_bytes(b.get(..4)?.try_into().ok()?)));
        allowed != Some(1)
    }
}

/// The open clipboard's text, unless it is longer than `max` bytes.
fn text(max: usize) -> Option<String> {
    // SAFETY: the clipboard is open.
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) }.ok()?;
    let raw = bytes(handle, max)?;
    let units: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_ne_bytes(c))
        .take_while(|&u| u != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// The clipboard's names for HTML and RTF.
fn rich_formats() -> (u32, u32) {
    // SAFETY: the names are static strings.
    unsafe {
        (
            RegisterClipboardFormatW(w!("HTML Format")),
            RegisterClipboardFormatW(w!("Rich Text Format")),
        )
    }
}

/// The text just copied with its formatting, unless it is marked private, comes from a program on
/// `exclude`, or is longer than [`MAX_TEXT`].
pub fn read(owner: HWND, exclude: &[String]) -> Option<Copy> {
    // Every check runs while the clipboard is held, so nobody can swap its content in between.
    let _open = Open::new(Some(owner))?;
    if hers(number()) || available(put_back()) || !available(CF_UNICODETEXT) || private() {
        return None;
    }
    if prefs::blocked(source_exe().as_deref(), exclude) {
        return None;
    }
    // UTF-16 never takes more units than UTF-8 takes bytes, plus the closing zero.
    let text = text((MAX_TEXT + 1) * 2)?;
    let (html, rtf) = rich_formats();
    let raw = |format| {
        // SAFETY: the clipboard is open.
        let handle = available(format).then(|| unsafe { GetClipboardData(format) })?;
        bytes(handle.ok()?, MAX_RICH)
    };
    Some(Copy {
        text,
        html: raw(html).and_then(|raw| Html::read(&raw)),
        rtf: raw(rtf).and_then(rich::rtf),
        at: 0,
    })
}

/// What the user had on the clipboard could not be put back whole.
#[derive(Debug)]
pub struct Lost;

/// All of the clipboard, to be put back with [`restore`].
#[derive(Default)]
pub struct Kept(Vec<Part>);

struct Part {
    format: u32,
    bytes: Vec<u8>,
}

/// Which of the clipboard's `formats`, in its order, are kept: not those Windows makes of another
/// one, nor what only means something to the program that copied. `None` when that leaves nothing.
fn worth(formats: &[u32]) -> Option<Vec<u32>> {
    let has = |format| formats.contains(&format);
    let picture = formats
        .iter()
        .copied()
        .find(|f| [CF_DIB, CF_DIBV5].contains(f));
    let kept: Vec<u32> = formats
        .iter()
        .copied()
        .filter(|&format| match format {
            CF_TEXT | CF_OEMTEXT => !has(CF_UNICODETEXT),
            CF_DIB | CF_DIBV5 => picture == Some(format),
            CF_BITMAP | CF_PALETTE => picture.is_none(),
            CF_METAFILEPICT => !has(CF_ENHMETAFILE),
            0x80..=0x8F | 0x200..=0x3FF => false,
            _ => true,
        })
        .collect();
    (formats.is_empty() || !kept.is_empty()).then_some(kept)
}

/// Whether the format called `name` is only a live tie to the program that copied; it can be asked
/// for no more once that program lost the clipboard, and what is pasted stays the same.
fn tie(name: &str) -> bool {
    [
        "DataObject",
        "Ole Private Data",
        "Link Source",
        "Link Source Descriptor",
        "ObjectLink",
        "OwnerLink",
        "Embed Source",
    ]
    .contains(&name)
}

fn name(format: u32) -> String {
    let mut name = [0u16; 64];
    // SAFETY: the buffer's length goes with it; a format of Windows' own has no name and gives 0.
    let len = unsafe { GetClipboardFormatNameW(format, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..len])
}

/// The clipboard and its number; `None` when a part of it could not be put back, or when it is
/// marked private: a password manager clears its own copy only while it is the last one.
pub fn keep() -> Option<(Kept, u32)> {
    let _open = Open::new(None)?;
    if private() {
        return None;
    }
    let mut formats = Vec::new();
    let mut format = 0;
    loop {
        // SAFETY: the clipboard is open.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            break;
        }
        formats.push(format);
    }
    formats.retain(|&format| !tie(&name(format)));
    let mut left = MAX_KEPT;
    let mut parts = Vec::new();
    for format in worth(&formats)? {
        // SAFETY: the clipboard is open.
        let handle = unsafe { GetClipboardData(format) }.ok()?;
        let bytes = match format {
            CF_ENHMETAFILE => drawing(HENHMETAFILE(handle.0), left)?,
            CF_BITMAP | CF_PALETTE | CF_METAFILEPICT => return None,
            _ => bytes(handle, left)?,
        };
        left -= bytes.len();
        parts.push(Part { format, bytes });
    }
    Some((Kept(parts), number()))
}

/// A drawing is no memory block but an object of its own.
fn drawing(handle: HENHMETAFILE, max: usize) -> Option<Vec<u8>> {
    // SAFETY: the handle is the open clipboard's; the buffer has the size that was asked for.
    unsafe {
        let size = GetEnhMetaFileBits(handle, None) as usize;
        if size == 0 || size > max {
            return None;
        }
        let mut bits = vec![0; size];
        (GetEnhMetaFileBits(handle, Some(&mut bits)) as usize == size).then_some(bits)
    }
}

/// What Ctrl+C put there, and the clipboard's number.
pub fn copied() -> Option<(Copied, u32)> {
    let _open = Open::new(None)?;
    let copied = if private() {
        Copied::Private
    } else if !available(CF_UNICODETEXT) || whole_line() {
        Copied::Nothing
    } else {
        text(MAX_COPIED).map_or(Copied::Nothing, Copied::Text)
    };
    Some((copied, number()))
}

/// The picture on the clipboard, unless it is marked private; Windows makes a bitmap of any kind.
pub fn picture() -> Option<ocr::Shot> {
    let _open = Open::new(None)?;
    if !available(CF_BITMAP) || private() {
        return None;
    }
    // SAFETY: the clipboard is open, so the bitmap stays valid until it was read.
    let bitmap = unsafe { GetClipboardData(CF_BITMAP) }.ok()?;
    ocr::of_bitmap(HBITMAP(bitmap.0))
}

/// The file on the clipboard, as copied in Explorer; `None` for several and for one that is marked
/// private.
pub fn file() -> Option<PathBuf> {
    let _open = Open::new(None)?;
    if !available(CF_HDROP) || private() {
        return None;
    }
    // SAFETY: the clipboard is open.
    let data = unsafe { GetClipboardData(CF_HDROP) }.ok()?;
    only_file(&bytes(data, MAX_COPIED)?)
}

/// The path in `data`, a `DROPFILES` with one file; it names where the list begins and whether it
/// is in UTF-16, as every Windows of today writes it.
fn only_file(data: &[u8]) -> Option<PathBuf> {
    let number = |at: usize| {
        let four = data.get(at..at + 4)?;
        Some(u32::from_le_bytes(four.try_into().ok()?))
    };
    let (list, wide) = (number(0)?, number(16)?);
    if wide == 0 {
        return None;
    }
    let units: Vec<u16> = data
        .get(list as usize..)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    let mut names = units.split(|unit| *unit == 0);
    let first = names.next().filter(|name| !name.is_empty())?;
    // An empty name ends the list.
    names
        .next()
        .is_none_or(<[u16]>::is_empty)
        .then(|| OsString::from_wide(first).into())
}

/// Whether an editor copied the line the cursor is in because nothing was selected.
fn whole_line() -> bool {
    // SAFETY: the names are static strings.
    let (studio, web) = unsafe {
        (
            RegisterClipboardFormatW(w!("MSDEVLineSelect")),
            RegisterClipboardFormatW(w!("Chromium Web Custom MIME Data Format")),
        )
    };
    if available(studio) {
        return true;
    }
    if !available(web) {
        return false;
    }
    // SAFETY: the clipboard is open.
    let data = unsafe { GetClipboardData(web) }.ok();
    data.and_then(|h| bytes(h, MAX_COPIED))
        .is_some_and(|data| line_mark(&data))
}

/// Whether VS Code's own `data` says so.
fn line_mark(data: &[u8]) -> bool {
    let mark: Vec<u8> = "\"isFromEmptySelection\":true"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    data.windows(mark.len()).any(|part| part == mark)
}

/// Whether the clipboard may be put back: nothing came after the copy read at `read`, or only more
/// of the same from the program that copied.
fn untouched(read: u32, now: u32, owner: u32, copier: u32) -> bool {
    read == now || (owner != 0 && owner == copier)
}

fn process(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: a stale handle only leaves the 0.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

/// Puts `kept` back, unless another program than that of `window` copied since `read`. Whether the
/// clipboard is now as the user left it.
pub fn restore(kept: Kept, read: u32, window: isize) -> bool {
    let Some(open) = Open::new(None) else {
        return false;
    };
    // SAFETY: plain query.
    let owner = unsafe { GetClipboardOwner() }.map_or(0, process);
    if !untouched(read, number(), owner, process(HWND(window as *mut _))) {
        return true;
    }
    let whole = kept.fill();
    drop(open);
    PUT_BACK.store(number(), Ordering::SeqCst);
    whole
}

/// Whether the text of [`lend`] still is what is on the clipboard.
pub fn lent() -> bool {
    available(loan())
}

/// Puts `kept` back after [`lend`], unless something was copied since. Whether the clipboard is now
/// as the user left it.
pub fn give_back(kept: Kept) -> bool {
    let Some(_open) = Open::new(None) else {
        return false;
    };
    !lent() || kept.fill_marked()
}

impl Kept {
    /// Makes this all there is on the open clipboard. Whether all of it is there.
    fn fill(&self) -> bool {
        // SAFETY: the clipboard is open.
        let mut whole = unsafe { EmptyClipboard() }.is_ok();
        if whole {
            for part in &self.0 {
                whole &= part.put().is_ok();
            }
        }
        whole
    }

    /// [`Kept::fill`], told to the history as nothing new. Tried twice, as nobody else has it any
    /// more.
    fn fill_marked(&self) -> bool {
        let whole = self.fill() || self.fill();
        if !self.0.is_empty() {
            // Without it the history only gets the same text once more.
            let _ = put(put_back(), &[1]);
        }
        whole
    }
}

impl Part {
    /// Puts it on the open clipboard.
    fn put(&self) -> windows::core::Result<()> {
        if self.format != CF_ENHMETAFILE {
            return put(self.format, &self.bytes);
        }
        // SAFETY: the clipboard is open and owns the drawing once it took it, else it is freed here.
        unsafe {
            let drawing = SetEnhMetaFileBits(&self.bytes);
            SetClipboardData(self.format, Some(HANDLE(drawing.0)))
                .map(|_| ())
                .inspect_err(|_| {
                    let _ = DeleteEnhMetaFile(Some(drawing));
                })
        }
    }
}

/// Puts `bytes` on the open clipboard as `format`.
fn put(format: u32, bytes: &[u8]) -> windows::core::Result<()> {
    // SAFETY: the clipboard is open; the memory is filled within its size, and Windows owns it
    // once SetClipboardData succeeds, else it is freed here.
    unsafe {
        let global = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let ptr = GlobalLock(global).cast::<u8>();
        let done = if ptr.is_null() {
            Err(windows::core::Error::from_thread())
        } else {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            let _ = GlobalUnlock(global);
            SetClipboardData(format, Some(HANDLE(global.0))).map(|_| ())
        };
        done.inspect_err(|_| {
            let _ = GlobalFree(Some(global));
        })
    }
}

/// The program that put the text on the clipboard, else the one in front; None when Windows
/// does not say, for example for a program running as administrator.
fn source_exe() -> Option<String> {
    // SAFETY: plain queries; a stale handle only fails, and the process handle is closed.
    unsafe {
        let window = GetClipboardOwner()
            .ok()
            .filter(|h| !h.is_invalid())
            .unwrap_or_else(|| GetForegroundWindow());
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        let done = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(name.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        done.ok()?;
        Some(String::from_utf16_lossy(&name[..len as usize]))
    }
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_ne_bytes)
        .collect()
}

/// Puts `text` on the clipboard in place of `kept`, marked so that neither its history, the cloud nor
/// another program keeps it. Gives `kept` back for [`give_back`]; `None`, with the clipboard as it
/// was, when it could not be opened, is no longer the one numbered `before` or did not take it all.
/// Fails when it did not even take `kept` again.
pub fn lend(text: &str, kept: Kept, before: u32) -> Result<Option<Kept>, Lost> {
    // SAFETY: the names are static strings.
    let marks = unsafe {
        [
            RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
            RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
            RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
            loan(),
        ]
    };
    if marks.contains(&0) {
        return Ok(None);
    }
    let Some(_open) = Open::new(None) else {
        return Ok(None);
    };
    if number() != before {
        return Ok(None);
    }
    // SAFETY: the clipboard is open.
    if unsafe { EmptyClipboard() }.is_err() {
        return Ok(None);
    }
    let no = 0u32.to_ne_bytes();
    // The marks first: the text never stands there without them.
    let marked = marks.into_iter().all(|mark| put(mark, &no).is_ok());
    if marked && put(CF_UNICODETEXT, &utf16(text)).is_ok() {
        return Ok(Some(kept));
    }
    // Before anyone else can open it, as half of the text is nothing to get.
    kept.fill_marked().then_some(None).ok_or(Lost)
}

/// Puts `text` on the clipboard.
pub fn write_text(text: &str) -> Result<(), String> {
    write(&text.into())
}

/// Puts `copy` on the clipboard with its formatting.
pub fn write(copy: &Copy) -> Result<(), String> {
    let bytes = utf16(&copy.text);
    let _open = Open::new(None).ok_or("Pano başka bir programda açık.")?;
    // SAFETY: the clipboard is open.
    unsafe { EmptyClipboard() }.map_err(|e| e.to_string())?;
    put(CF_UNICODETEXT, &bytes).map_err(|e| e.to_string())?;
    let (html, rtf) = rich_formats();
    // The text is there; without its formatting it still pastes.
    if let Some(copy) = &copy.html {
        let _ = put(html, &copy.write());
    }
    if let Some(copy) = &copy.rtf {
        let _ = put(rtf, &[copy.as_bytes(), &[0]].concat());
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Go,
    Wait,
    GiveUp,
}

/// Ctrl+V goes out only to the right window and without other keys held, which would turn it
/// into another shortcut.
pub fn paste_step(in_front: bool, keys_held: bool, tries_left: u32) -> Step {
    if in_front && !keys_held {
        Step::Go
    } else if tries_left == 0 {
        Step::GiveUp
    } else {
        Step::Wait
    }
}

pub fn in_front(window: isize) -> bool {
    // SAFETY: plain query.
    window != 0 && unsafe { GetForegroundWindow() }.0 as isize == window
}

/// Whether Win, Alt, Shift or Ctrl is down.
pub fn keys_held() -> bool {
    [VK_LWIN, VK_RWIN, VK_MENU, VK_SHIFT, VK_CONTROL]
        .iter()
        // SAFETY: plain query; the high bit is set while the key is down.
        .any(|k| unsafe { GetAsyncKeyState(i32::from(k.0)) } < 0)
}

/// Presses Ctrl+V in the window in front.
pub fn press_paste() {
    press_ctrl(b'V');
}

/// Presses Ctrl+C in the window in front.
pub fn press_copy() {
    press_ctrl(b'C');
}

fn press_ctrl(letter: u8) {
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    };
    let letter = VIRTUAL_KEY(u16::from(letter));
    let inputs = [
        key(VK_CONTROL, false),
        key(letter, false),
        key(letter, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: the inputs are complete keyboard events.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn paste_waits_for_the_window_and_the_keys() {
        assert_eq!(paste_step(true, false, 5), Step::Go);
        assert_eq!(paste_step(true, false, 0), Step::Go);
        assert_eq!(paste_step(false, false, 5), Step::Wait);
        assert_eq!(
            paste_step(true, true, 5),
            Step::Wait,
            "Win or Alt still down"
        );
        assert_eq!(paste_step(false, false, 0), Step::GiveUp);
        assert_eq!(paste_step(true, true, 0), Step::GiveUp);
        assert!(!in_front(0));
    }

    #[test]
    fn only_a_single_copied_file_is_taken() {
        let list = |names: &str, start: u32, wide: u32| {
            let mut data = vec![0u8; 20];
            data[..4].copy_from_slice(&start.to_le_bytes());
            data[16..20].copy_from_slice(&wide.to_le_bytes());
            data.extend(names.encode_utf16().flat_map(u16::to_le_bytes));
            data
        };
        let one = "C:\\Resimler\\fiş.png\0\0";
        assert_eq!(
            only_file(&list(one, 20, 1)),
            Some(PathBuf::from("C:\\Resimler\\fiş.png"))
        );
        assert_eq!(only_file(&list("C:\\a.png\0C:\\b.png\0\0", 20, 1)), None);
        for bad in [
            Vec::new(),
            vec![0; 19],
            list("\0\0", 20, 1),
            list(one, 5000, 1),
            list(one, u32::MAX, 1),
            list(one, 20, 0),
        ] {
            assert_eq!(only_file(&bad), None);
        }
    }

    #[test]
    fn what_windows_can_make_again_is_not_kept_twice() {
        assert_eq!(worth(&[]), Some(vec![]));
        assert_eq!(worth(&[13, 16, 1, 7]), Some(vec![13, 16]));
        assert_eq!(worth(&[2, 8, 17]), Some(vec![8]), "a screenshot");
        assert_eq!(worth(&[17, 2, 8]), Some(vec![17]));
        assert_eq!(worth(&[0xC123, 14, 3]), Some(vec![0xC123, 14]));
        assert_eq!(worth(&[15, 0x201]), Some(vec![15]));
        assert_eq!(worth(&[0x81, 0x300]), None, "nothing of it can be put back");
        assert!(tie("DataObject") && !tie("HTML Format") && !tie(""));
    }

    #[test]
    fn a_line_copied_without_a_selection_is_known() {
        let data = |json: &str| -> Vec<u8> {
            let mut data = vec![7];
            data.extend(json.encode_utf16().flat_map(u16::to_le_bytes));
            data
        };
        assert!(line_mark(&data(
            r#"{"version":1,"isFromEmptySelection":true,"mode":"rust"}"#
        )));
        assert!(!line_mark(&data(
            r#"{"version":1,"isFromEmptySelection":false}"#
        )));
        assert!(!line_mark(&[]));
    }

    #[test]
    fn only_another_program_s_copy_keeps_the_old_one_from_coming_back() {
        assert!(untouched(5, 5, 0, 42));
        assert!(untouched(5, 6, 42, 42), "the program wrote once more");
        assert!(!untouched(5, 6, 43, 42));
        assert!(!untouched(5, 6, 0, 0));
    }

    /// The tests share the one clipboard there is.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Puts the clipboard of whoever runs the tests back at the end.
    pub struct Lent(
        Option<Kept>,
        #[expect(dead_code)] std::sync::MutexGuard<'static, ()>,
    );

    impl Lent {
        /// `None` when what is there could not be put back; then it is left alone.
        pub fn new() -> Option<Self> {
            let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let (users, _) = keep()?;
            Some(Self(Some(users), one))
        }
    }

    /// Copies `text` as the program that `window` belongs to.
    pub fn copy_as(window: HWND, text: &str) {
        let _open = Open::new(Some(window)).unwrap();
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard() }.unwrap();
        put(CF_UNICODETEXT, &utf16(text)).unwrap();
    }

    /// Adds a format of this `name` to what is on the clipboard.
    pub fn add(name: &str, bytes: &[u8]) {
        let _open = Open::new(None).unwrap();
        // SAFETY: the name lives through the call.
        let format = unsafe { RegisterClipboardFormatW(&windows::core::HSTRING::from(name)) };
        put(format, bytes).unwrap();
    }

    impl Drop for Lent {
        fn drop(&mut self) {
            if let Some(kept) = self.0.take() {
                restore(kept, number(), 0);
            }
        }
    }

    #[test]
    fn the_clipboard_comes_back_whole_and_only_the_user_s_copies_are_read() {
        let html = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
        let there = |format| {
            let _open = Open::new(None).unwrap();
            // SAFETY: the clipboard is open.
            unsafe { GetClipboardData(format) }
                .ok()
                .and_then(|h| bytes(h, 1000))
        };
        // One that could not come back is left alone.
        let Some(_lent) = Lent::new() else {
            return eprintln!("skipped: the clipboard could not be put back");
        };
        write_text("eski ğüş").unwrap();
        {
            let _open = Open::new(None).unwrap();
            put(html, b"<b>eski</b>").unwrap();
        }
        let user = number();
        assert!(!hers(user));
        let (kept, before) = keep().unwrap();
        assert_eq!(before, user);
        {
            let _hush = Hush::new();
            write_text("seçili").unwrap();
            assert_ne!(number(), before);
            assert!(hers(number()), "her own copy");
            let (copied, read) = copied().unwrap();
            assert_eq!(copied, Copied::Text("seçili".into()));
            assert!(restore(kept, read, 0));
        }
        assert!(hers(number()), "nor what she put back");
        let (back, _) = copied().unwrap();
        assert_eq!(back, Copied::Text("eski ğüş".into()));
        assert!(there(html).unwrap().starts_with(b"<b>eski</b>"));
        // The user's next copy counts again, and stays although an older one was kept.
        let (kept, read) = keep().unwrap();
        write_text("yeni").unwrap();
        assert!(!hers(number()));
        assert!(restore(kept, read, 0));
        assert_eq!(copied().unwrap().0, Copied::Text("yeni".into()));
        let news = || super::read(HWND::default(), &[]).map(|copy| copy.text);
        assert_eq!(news().as_deref(), Some("yeni"));
        // Lent, it holds Nyx's text for a paste, and neither that nor the way back is news.
        let (kept, read) = keep().unwrap();
        let kept = lend("dikte", kept, read).unwrap().unwrap();
        assert!(lent());
        assert!(there(CF_UNICODETEXT).unwrap().starts_with(&utf16("dikte")));
        assert_eq!(news(), None);
        assert!(keep().is_none(), "no second loan");
        assert!(give_back(kept));
        assert!(!lent());
        assert_eq!(copied().unwrap().0, Copied::Text("yeni".into()));
        assert_eq!(news(), None);
        // What the user copies meanwhile stays, and is news.
        let (kept, read) = keep().unwrap();
        let kept = lend("dikte", kept, read).unwrap().unwrap();
        write_text("araya giren").unwrap();
        assert!(!lent());
        assert!(give_back(kept));
        assert_eq!(news().as_deref(), Some("araya giren"));
        // Nothing is lent once something newer than what was kept is there.
        let (kept, read) = keep().unwrap();
        write_text("yeni").unwrap();
        assert!(lend("dikte", kept, read).unwrap().is_none());
        assert_eq!(news().as_deref(), Some("yeni"));
        // A picture comes back as it was copied, and is read top row first.
        let (width, height) = (3i32, 2i32);
        let mut dib = Vec::new();
        dib.extend(40u32.to_le_bytes());
        dib.extend(width.to_le_bytes());
        dib.extend(height.to_le_bytes());
        dib.extend([1, 0, 24, 0]);
        dib.extend([0; 24]);
        // The bottom row, blue, and the top one, red; each filled up to twelve bytes.
        for color in [[255, 0, 0], [0, 0, 255]] {
            dib.extend(color.repeat(3));
            dib.extend([0; 3]);
        }
        assert!(picture().is_none(), "there is only text");
        {
            let _open = Open::new(None).unwrap();
            // SAFETY: the clipboard is open.
            unsafe { EmptyClipboard() }.unwrap();
            put(CF_DIB, &dib).unwrap();
        }
        let (kept, _) = keep().unwrap();
        write_text("seçili").unwrap();
        assert!(restore(kept, number(), 0));
        assert_eq!(there(CF_DIB).unwrap()[..dib.len()], dib);
        let shot = picture().unwrap();
        assert_eq!((shot.width(), shot.height()), (3, 2));
        let [top, bottom] = [0, 5].map(|i| shot.pixels.as_slice()[i]);
        assert_eq!([top.r, top.g, top.b], [255, 0, 0]);
        assert_eq!([bottom.r, bottom.g, bottom.b], [0, 0, 255]);
        write_text("yeni").unwrap();
        // What is marked private is neither read nor touched.
        {
            let _open = Open::new(None).unwrap();
            // SAFETY: a static string.
            let mark = unsafe {
                RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"))
            };
            put(mark, &[1]).unwrap();
        }
        assert_eq!(copied().unwrap().0, Copied::Private);
        assert!(keep().is_none());
        // Nothing at all is kept and put back as nothing.
        {
            let _open = Open::new(None).unwrap();
            // SAFETY: the clipboard is open.
            unsafe { EmptyClipboard() }.unwrap();
        }
        let (kept, _) = keep().unwrap();
        write_text("seçili").unwrap();
        assert!(restore(kept, number(), 0));
        assert_eq!(copied().unwrap().0, Copied::Nothing);
    }

    #[test]
    fn a_copy_goes_round_with_its_formatting() {
        let Some(_lent) = Lent::new() else {
            return eprintln!("skipped: the clipboard could not be put back");
        };
        let raw = b"StartFragment:0038\r\nEndFragment:0046\r\n<b>a</b>";
        let copy = Copy {
            html: Html::read(raw),
            rtf: Some("{\\rtf1\\b a}".into()),
            ..Copy::from("a")
        };
        assert!(copy.html.is_some());
        write(&copy).unwrap();
        let back = read(HWND::default(), &[]).unwrap();
        assert_eq!((&back.text, &back.rtf), (&copy.text, &copy.rtf));
        assert!(back.html.unwrap().text.contains("<b>a</b>"));
        // Too much of it leaves the text.
        write(&Copy {
            rtf: Some(format!("{{\\rtf1 {}}}", "x".repeat(MAX_RICH))),
            ..Copy::from("b")
        })
        .unwrap();
        assert_eq!(read(HWND::default(), &[]), Some("b".into()));
    }
}
