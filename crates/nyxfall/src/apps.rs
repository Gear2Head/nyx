//! The `open` action: an app named by the model is resolved to a few built-in Windows apps or to
//! a shortcut in the Start menu, never to a command line. Shells and system tools are refused, so
//! the model cannot reach a prompt this way.

use std::path::{Path, PathBuf};

use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Programs, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

/// The longest app name the model may give.
pub const MAX_NAME: usize = 64;
/// Bounds on the Start menu walk.
const MAX_DEPTH: usize = 4;
const MAX_ENTRIES: usize = 4000;

/// Apps every Windows has, by the names a user or the model may give, and their program in
/// System32. Windows 11 keeps these stubs, which start the Store versions.
const BUILT_IN: &[(&[&str], &str)] = &[
    (&["notepad", "not defteri"], "notepad.exe"),
    (&["calculator", "calc", "hesap makinesi"], "calc.exe"),
    (&["paint", "mspaint"], "mspaint.exe"),
    (
        &["snipping tool", "ekran alintisi araci"],
        "SnippingTool.exe",
    ),
];

/// Names that would hand the model a prompt or the system's controls; refused whatever they
/// resolve to.
const DENIED: &[&str] = &[
    "cmd",
    "command prompt",
    "komut istemi",
    "powershell",
    "windows powershell",
    "windows powershell ise",
    "pwsh",
    "terminal",
    "windows terminal",
    "wt",
    "run",
    "calistir",
    "regedit",
    "registry editor",
    "kayit defteri duzenleyicisi",
    "task manager",
    "gorev yoneticisi",
    "control panel",
    "denetim masasi",
    "computer management",
    "bilgisayar yonetimi",
    "services",
    "hizmetler",
    "task scheduler",
    "gorev zamanlayicisi",
    "git bash",
    // Its address bar runs commands; its shortcut points at a shell item, not a program.
    "file explorer",
    "explorer",
    "dosya gezgini",
    "this pc",
    "bu bilgisayar",
    "developer command prompt",
    "developer powershell",
];

/// An app the model may open, as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    path: PathBuf,
}

/// A name in one comparable form: lower case with Turkish letters folded, a suffix after an
/// apostrophe dropped ("Not Defteri'ni"), only letters, digits, `+`, `#` and single spaces.
pub fn key(name: &str) -> String {
    let name = name.split(['\'', '’']).next().unwrap_or_default();
    let folded: String = name
        .chars()
        .flat_map(char::to_lowercase)
        // "İ" lowers to "i" and a combining dot.
        .filter(|c| *c != '\u{307}')
        .map(|c| match c {
            'ı' => 'i',
            'ş' => 's',
            'ğ' => 'g',
            'ü' => 'u',
            'ö' => 'o',
            'ç' => 'c',
            // "Notepad++" is not Notepad.
            c if c.is_alphanumeric() || c == '+' || c == '#' => c,
            _ => ' ',
        })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Words that mark a shell or an uninstaller anywhere in a name or a shortcut's path.
const DENIED_WORDS: &[&str] = &[
    "cmd",
    "powershell",
    "pwsh",
    "terminal",
    "bash",
    "wsl",
    "console",
    "uninstall",
    "uninstaller",
    "kaldir",
];

/// Start menu folders of system and developer tools; nothing in them is opened.
const DENIED_FOLDERS: &[&str] = &[
    "administrative tools",
    "windows tools",
    "system tools",
    "visual studio tools",
    "command prompt",
];

/// Programs a shortcut may not start: shells, script hosts and system consoles, whatever the
/// shortcut is called. Only `.exe` targets are opened at all.
const DENIED_TARGETS: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "powershell_ise.exe",
    "pwsh.exe",
    "wt.exe",
    "windowsterminal.exe",
    "conhost.exe",
    "bash.exe",
    "wsl.exe",
    "wslhost.exe",
    "node.exe",
    "python.exe",
    "pythonw.exe",
    "py.exe",
    "wscript.exe",
    "cscript.exe",
    "mshta.exe",
    "rundll32.exe",
    "regsvr32.exe",
    "mmc.exe",
    "control.exe",
    "explorer.exe",
    "msiexec.exe",
    "regedit.exe",
    "taskmgr.exe",
    "msconfig.exe",
    "mdsched.exe",
    "psql.exe",
    "java.exe",
    "javaw.exe",
];

/// Whether `key` (from [`key`]) names a shell, an uninstaller or a system tool.
fn denied(key: &str) -> bool {
    DENIED.contains(&key)
        || key.split(' ').any(|word| DENIED_WORDS.contains(&word))
        || DENIED_FOLDERS.iter().any(|folder| key.contains(folder))
}

/// A shortcut's name or path in [`key`]'s form, with an apostrophe as a space: "Steam'i
/// Kaldır" stays "steam i kaldir", so its suffix is not cut away.
fn plain(name: &str) -> String {
    key(&name.replace(['\'', '’'], " "))
}

/// Whether a shortcut that starts `target` with `arguments` may be opened: an `.exe` that is no
/// shell or script host. An empty target is a Store app, which only its name can deny.
fn target_allowed(target: &str, arguments: &str) -> bool {
    if target.is_empty() {
        return arguments.is_empty();
    }
    let program = target
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    program.ends_with(".exe") && !DENIED_TARGETS.contains(&program.as_str())
}

/// The built-in program for `key`, if it names one.
fn built_in(key: &str) -> Option<&'static str> {
    BUILT_IN
        .iter()
        .find(|(names, _)| names.contains(&key))
        .map(|(_, exe)| *exe)
}

/// Checks the name the model gave; the shape only, nothing on disk.
pub fn check(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '/' | ':' | '"' | '%'))
    {
        return Err("uygulama adı boş, uzun ya da yol gibi".into());
    }
    if key(name).is_empty() {
        return Err("uygulama adı okunamadı".into());
    }
    Ok(name.to_owned())
}

/// The installed app called `name`, or why it may not be opened.
pub fn resolve(name: &str) -> Result<App, String> {
    let wanted = key(name);
    if denied(&wanted) {
        return Err(format!(
            "\"{name}\" açılamaz: komut ve sistem araçları kapalı"
        ));
    }
    if let Some(exe) = built_in(&wanted) {
        let path = system_dir()?.join(exe);
        if path.is_file() {
            return Ok(App {
                name: name.trim().to_owned(),
                path,
            });
        }
    }
    let mut found = Vec::new();
    for folder in [&FOLDERID_Programs, &FOLDERID_CommonPrograms] {
        if let Ok(dir) = known_folder(folder) {
            shortcuts(&dir, 0, &mut found);
        }
    }
    pick(&wanted, &found)
        .filter(|path| match link_target(path) {
            Ok((target, arguments)) => target_allowed(&target, &arguments),
            // A shortcut that cannot be read is not opened.
            Err(_) => false,
        })
        .map(|path| App {
            name: path
                .file_stem()
                .map_or_else(|| name.to_owned(), |s| s.to_string_lossy().into_owned()),
            path: path.to_owned(),
        })
        .ok_or_else(|| format!("\"{name}\" adlı bir uygulama bulunamadı"))
}

/// The one shortcut whose name is `wanted`; one in a denied folder or with a denied word in its
/// path is skipped.
fn pick<'a>(wanted: &str, shortcuts: &'a [PathBuf]) -> Option<&'a Path> {
    shortcuts
        .iter()
        .filter(|p| {
            p.file_stem()
                .is_some_and(|s| plain(&s.to_string_lossy()) == wanted)
        })
        .find(|p| !denied(&plain(&p.to_string_lossy())))
        .map(PathBuf::as_path)
}

/// The program a shortcut starts and its arguments. Needs COM on the calling thread.
fn link_target(path: &Path) -> Result<(String, String), String> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::Interface;
    let mut target = [0u16; 1024];
    let mut arguments = [0u16; 1024];
    // SAFETY: COM calls on owned buffers whose lengths go with them.
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        link.cast::<IPersistFile>()
            .and_then(|file| file.Load(&HSTRING::from(path.as_os_str()), STGM_READ))
            .map_err(|e| e.to_string())?;
        link.GetPath(&mut target, std::ptr::null_mut(), 0)
            .map_err(|e| e.to_string())?;
        link.GetArguments(&mut arguments)
            .map_err(|e| e.to_string())?;
    }
    let text = |buf: &[u16]| {
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    };
    Ok((text(&target), text(&arguments)))
}

/// The `.lnk` files under `dir`, bounded in depth and count.
fn shortcuts(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if found.len() >= MAX_ENTRIES {
            return;
        }
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // Links and junctions are not followed, so the walk stays in the Start menu.
        if kind.is_dir() && depth < MAX_DEPTH {
            shortcuts(&path, depth + 1, found);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            found.push(path);
        }
    }
}

/// Starts `app` the way the Start menu would.
pub fn launch(app: &App) -> Result<(), String> {
    // SAFETY: owned strings live across the call; no window owns the launch.
    let done = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(app.path.as_os_str()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute reports success as a value above 32.
    if done.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("{} açılamadı", app.name))
    }
}

fn system_dir() -> Result<PathBuf, String> {
    let mut buf = [0u16; 260];
    // SAFETY: the buffer's length goes with it.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("sistem klasörü okunamadı".into());
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

fn known_folder(id: &windows::core::GUID) -> Result<PathBuf, String> {
    // SAFETY: the returned string is copied, then freed once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| e.to_string())?;
        let text = path.to_string().map_err(|e| e.to_string());
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0.cast()));
        text.map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fold_to_one_form() {
        assert_eq!(key("Not Defteri'ni"), "not defteri");
        assert_eq!(key("  NOTEPAD "), "notepad");
        assert_eq!(key("Hesap  Makinesi"), "hesap makinesi");
        assert_eq!(key("Görev Yöneticisi"), "gorev yoneticisi");
        assert_eq!(key("İnternet-Explorer"), "internet explorer");
        assert_eq!(key("'"), "");
    }

    #[test]
    fn names_are_checked_before_anything_is_looked_up() {
        assert_eq!(check(" Not Defteri ").unwrap(), "Not Defteri");
        for bad in [
            "",
            "   ",
            "C:\\Windows\\System32\\cmd.exe",
            "cmd /c calc",
            "a\nb",
            "%COMSPEC%",
            "\"notepad\"",
            "..",
            &"a".repeat(MAX_NAME + 1),
        ] {
            // "cmd /c calc" has a slash; ".." folds to nothing.
            assert!(check(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn shells_and_system_tools_are_refused() {
        for name in [
            "cmd",
            "Komut İstemi",
            "PowerShell",
            "Windows Terminal",
            "Görev Yöneticisi",
            "Regedit",
            "Uninstall Steam",
        ] {
            let err = resolve(name).unwrap_err();
            assert!(err.contains("açılamaz"), "{name}: {err}");
        }
    }

    #[test]
    fn built_in_apps_resolve_by_either_language() {
        assert_eq!(built_in(&key("Not Defteri'ni")), Some("notepad.exe"));
        assert_eq!(built_in(&key("Notepad")), Some("notepad.exe"));
        assert_eq!(built_in(&key("hesap makinesi")), Some("calc.exe"));
        assert_eq!(built_in(&key("notepad++")), None);
        let notepad = resolve("Not Defteri").unwrap();
        assert!(notepad.path.ends_with("notepad.exe"));
    }

    #[test]
    fn only_an_exact_shortcut_name_is_picked() {
        let links: Vec<PathBuf> = [
            r"C:\Start\Programs\Spotify.lnk",
            r"C:\Start\Programs\Steam\Steam.lnk",
            r"C:\Start\Programs\Steam\Uninstall Steam.lnk",
            r"C:\Start\Programs\Windows PowerShell\Windows PowerShell.lnk",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        assert_eq!(
            pick("spotify", &links),
            Some(Path::new(r"C:\Start\Programs\Spotify.lnk"))
        );
        assert_eq!(
            pick("steam", &links),
            Some(Path::new(r"C:\Start\Programs\Steam\Steam.lnk"))
        );
        assert_eq!(pick("spot", &links), None, "no partial names");
        // Reaching a shell through its folder is refused by the path too.
        assert_eq!(pick("windows powershell", &links), None);
        let tools: Vec<PathBuf> = [
            r"C:\Start\Programs\Steam\Steam'i Kaldır.lnk",
            r"C:\Start\Programs\Administrative Tools\Memory Diagnostics Tool.lnk",
            r"C:\Start\Programs\Visual Studio 2022\Visual Studio Tools\Developer Command Prompt for VS 2022.lnk",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        assert_eq!(pick("steam", &tools), None, "an uninstaller is not Steam");
        assert_eq!(pick("memory diagnostics tool", &tools), None);
        assert_eq!(
            pick(&key("Developer Command Prompt for VS 2022"), &tools),
            None
        );
    }

    #[test]
    fn only_plain_programs_are_started_by_a_shortcut() {
        assert!(target_allowed(r"C:\Program Files\Spotify\Spotify.exe", ""));
        assert!(target_allowed(
            r"C:\Program Files\Steam\steam.exe",
            "-silent"
        ));
        assert!(target_allowed("", ""), "a Store app");
        for (target, arguments) in [
            (r"C:\Windows\System32\cmd.exe", "/k vcvars64.bat"),
            (r"C:\Program Files\nodejs\node.exe", ""),
            (r"C:\Windows\explorer.exe", ""),
            (
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                "",
            ),
            (r"C:\Tools\install.bat", ""),
            (r"C:\Windows\System32\mmc.exe", "compmgmt.msc"),
            ("", "--something"),
        ] {
            assert!(!target_allowed(target, arguments), "{target} {arguments}");
        }
    }
}
