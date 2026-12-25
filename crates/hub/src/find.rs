//! The window that finds words on the screen with Windows' own text recognition, and asks for a
//! receiver's PIN. The picture and its words stay in memory and go with the window.

use std::{cell::RefCell, rc::Rc};

use nyx_light::ui::{TextMark, ToolWindow};
use nyx_share::find::{Area, Word, find};
use slint::{ComponentHandle, Image, ModelRc, VecModel};

thread_local! {
    static OPEN: RefCell<Option<ToolWindow>> = const { RefCell::new(None) };
}

fn open(window: ToolWindow) -> Result<(), String> {
    window.show().map_err(|e| e.to_string())?;
    if let Some(old) = OPEN.replace(Some(window)) {
        let _ = old.hide();
    }
    Ok(())
}

pub fn close() {
    if let Some(window) = OPEN.take() {
        let _ = window.hide();
    }
}

fn window(heading: &str, note: &str) -> Result<ToolWindow, String> {
    let window = ToolWindow::new().map_err(|e| e.to_string())?;
    window.set_heading(heading.into());
    window.set_note(note.into());
    window
        .window()
        .on_close_requested(|| slint::CloseRequestResponse::HideWindow);
    Ok(window)
}

/// Takes a picture of the screen, reads its words and opens the window to search them. `failed`
/// is told on the main thread when that cannot be done.
pub fn text(failed: fn(String)) {
    let shot = match nyx_clip::capture() {
        Ok(shot) => shot,
        Err(e) => return failed(e),
    };
    let area = nyx_clip::Area {
        x: 0,
        y: 0,
        width: shot.width(),
        height: shot.height(),
    };
    let Some((gray, width, height)) = nyx_clip::cut(&shot, area, nyx_clip::max_side()) else {
        return failed("Ekran okunamadı.".into());
    };
    // Recognition may work on every second pixel; the marks go back to the picture's own.
    let step = shot.width() as f32 / width.max(1) as f32;
    let pixels = shot.pixels.clone();
    let spawned = std::thread::Builder::new()
        .name("nyx-find".into())
        .spawn(move || {
            let words = nyx_clip::words(&gray, width, height);
            let _ = slint::invoke_from_event_loop(move || {
                let shown = words.and_then(|words| {
                    let words = words
                        .into_iter()
                        .map(|(line, text, [x, y, w, h])| Word {
                            line,
                            text,
                            area: Area {
                                x: x * step,
                                y: y * step,
                                width: w * step,
                                height: h * step,
                            },
                        })
                        .collect();
                    show_search(Image::from_rgba8(pixels), words)
                });
                if let Err(e) = shown {
                    failed(e);
                }
            });
        });
    if let Err(e) = spawned {
        failed(e.to_string());
    }
}

fn show_search(picture: Image, words: Vec<Word>) -> Result<(), String> {
    let window = window("Ekranda yazı bul", "Aradığın yazıyı yaz.")?;
    window.set_finding(true);
    window.set_picture_width(picture.size().width as f32);
    window.set_picture_height(picture.size().height as f32);
    window.set_picture(picture);
    let words = Rc::new(words);
    let weak = window.as_weak();
    window.on_edited(move |query| {
        let Some(window) = weak.upgrade() else { return };
        let marks: Vec<TextMark> = find(&words, &query)
            .into_iter()
            .map(|a| TextMark {
                x: a.x,
                y: a.y,
                width: a.width,
                height: a.height,
            })
            .collect();
        window.set_note(
            match marks.len() {
                0 if query.trim().is_empty() => "Aradığın yazıyı yaz.".to_owned(),
                0 => "Ekranda bulunamadı.".to_owned(),
                n => format!("{n} yerde bulundu."),
            }
            .into(),
        );
        window.set_marks(ModelRc::new(VecModel::from(marks)));
    });
    open(window)
}

/// Asks for the PIN of `name`; `give` gets what was typed.
pub fn pin(name: &str, give: impl Fn(String) + 'static) -> Result<(), String> {
    let window = window(
        "LocalSend PIN",
        &format!("«{name}» PIN istiyor. Yazıp Enter'a bas."),
    )?;
    window.on_accepted(move |pin| {
        give(pin.into());
        // Not here: the window is still running this call.
        slint::Timer::single_shot(std::time::Duration::ZERO, close);
    });
    open(window)
}
