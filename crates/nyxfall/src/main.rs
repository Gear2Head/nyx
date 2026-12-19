//! Nyxfall: a local vision model clicks and types on the screen toward one goal, step by step,
//! with a red frame while it works. Esc or moving the mouse stops it at once.
//!
//! ```text
//! nyxfall.exe "<hedef>" [--model holo2|uitars|qwen]
//! nyxfall.exe --unload          (ya da: nyxfall.exe kapan)
//! nyxfall.exe --bench [model...]
//! nyxfall.exe --download [model]
//! ```

mod action;
mod bench;
mod daemon;
mod guard;
mod overlay;
mod run;
mod screen;
mod server;
mod token;

use std::process::ExitCode;

use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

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
    let mut rest = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--model" {
            model = Some(iter.next().ok_or("--model bir ad ister")?.clone());
        } else {
            rest.push(arg.as_str());
        }
    }
    match rest.as_slice() {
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
            daemon::send(&daemon::Request {
                goal: Some((*goal).to_owned()),
                model,
                unload: false,
            })
        }
        _ => Err("kullanım: nyxfall \"<hedef>\" [--model ad] | --unload | --bench [ad...] | --download [ad]".into()),
    }
}

fn unload() -> daemon::Request {
    daemon::Request {
        goal: None,
        model: None,
        unload: true,
    }
}
