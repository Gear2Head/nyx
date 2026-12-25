//! Nyxfall: a local vision model clicks and types on the screen toward one goal, step by step,
//! with a calm glow at the screen's edges while it works. Esc stops it at once; the user's own mouse
//! or keys pause it until they are left alone.
//!
//! ```text
//! nyxfall.exe "<hedef>" [--model holo2|uitars|qwen]
//! nyxfall.exe --unload          (ya da: nyxfall.exe kapan)
//! nyxfall.exe --nyx [--owner PID]   (Nyx'ın alt süreci; bkz. nyx.rs)
//! nyxfall.exe --dictate [--owner PID]   (Nyx yazdırır; bkz. dictate.rs)
//! nyxfall.exe --select [--owner PID]    (Nyx seçili metni sorar; bkz. select.rs)
//! nyxfall.exe --marks [--owner PID]     (Nyx numaralar ya da bir çerçeve koyar; bkz. marks.rs)
//! nyxfall.exe --bench [model...]
//! nyxfall.exe --download [model]
//! ```

mod action;
mod apps;
mod bench;
mod daemon;
mod dictate;
mod guard;
mod instant;
mod marks;
mod nyx;
mod overlay;
mod run;
mod screen;
mod select;
mod server;
mod settle;
mod token;

use std::process::ExitCode;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Console::GetConsoleWindow;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, SW_RESTORE, ShowWindow};

fn main() -> ExitCode {
    // Screen pixels everywhere: screenshots, clicks and the frame agree on any scaling.
    // SAFETY: called once, before any window exists.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    match cli(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(why) => {
            eprintln!("nyxfall: {why}");
            ExitCode::from(2)
        }
    }
}

fn cli(args: &[String]) -> Result<bool, String> {
    let mut model = None;
    let mut owner = None;
    let mut rest = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--model" {
            model = Some(iter.next().ok_or("--model bir ad ister")?.clone());
        } else if arg == "--owner" {
            let pid = iter.next().and_then(|p| p.parse::<u32>().ok());
            owner = Some(pid.ok_or("--owner bir süreç numarası ister")?);
        } else {
            rest.push(arg.as_str());
        }
    }
    match rest.as_slice() {
        ["--nyx"] => {
            // Nyx reads only stdout; a start that failed must still reach it.
            nyx::serve(owner).inspect_err(|why| nyx::fail(why))?;
            Ok(true)
        }
        // How it went is in its line; Nyx reads only that.
        ["--dictate"] => Ok(dictate::serve(owner)),
        ["--marks"] => Ok(marks::serve(owner)),
        ["--select"] => Ok(select::serve(owner)),
        ["--serve"] => {
            daemon::serve(model.as_deref().unwrap_or(server::DEFAULT))?;
            Ok(true)
        }
        ["--unload"] => daemon::send(&unload()),
        ["--bench", names @ ..] => {
            // The resident model would share the VRAM being measured.
            daemon::send(&unload())?;
            let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
            let rows = bench::bench(&names)?;
            println!("\n{}", bench::table(&rows));
            Ok(true)
        }
        ["--download", names @ ..] => {
            let dir = server::models_dir()?;
            let names = if names.is_empty() { &[server::DEFAULT][..] } else { names };
            for name in names {
                server::model(name)?.ensure(&dir)?;
                println!("{name}: hazır");
            }
            Ok(true)
        }
        [goal] if !goal.starts_with("--") => {
            if daemon::is_unload(goal) {
                return daemon::send(&unload());
            }
            // The terminal goes out of the way before the first screenshot, so the model neither
            // sees nor types into it; it comes back with the result.
            let console = minimise_console();
            let reached = daemon::send(&daemon::Request {
                goal: Some((*goal).to_owned()),
                model,
                unload: false,
            });
            if let Some(console) = console {
                // SAFETY: a stale handle only fails.
                let _ = unsafe { ShowWindow(console, SW_RESTORE) };
            }
            reached
        }
        _ => Err("kullanım: nyxfall \"<hedef>\" [--model ad] | --unload | --bench [ad...] | --download [ad]".into()),
    }
}

/// Minimises this process's console window, if it has one; the handle restores it later.
fn minimise_console() -> Option<HWND> {
    // SAFETY: plain queries; no console gives a null handle.
    unsafe {
        let console = GetConsoleWindow();
        if console.is_invalid() {
            return None;
        }
        let _ = ShowWindow(console, SW_MINIMIZE);
        Some(console)
    }
}

fn unload() -> daemon::Request {
    daemon::Request {
        goal: None,
        model: None,
        unload: true,
    }
}
