//! What the Start menu holds and what of it may be opened: shells and system tools are refused by
//! name, folder and target, so neither a model nor a misheard sentence reaches a prompt.

use std::path::{Path, PathBuf};

use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Programs, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::HSTRING;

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
    // MSYS2, Git for Windows and Cygwin launchers.
    "msys2.exe",
    "mingw32.exe",
    "mingw64.exe",
    "ucrt64.exe",
    "clang32.exe",
    "clang64.exe",
    "clangarm64.exe",
    "git-bash.exe",
    "git-cmd.exe",
    "sh.exe",
    "zsh.exe",
    "fish.exe",
    "nu.exe",
    // Terminals and remote shells.
    "mintty.exe",
    "alacritty.exe",
    "wezterm.exe",
    "wezterm-gui.exe",
    "conemu.exe",
    "conemu64.exe",
    "cmder.exe",
    "ssh.exe",
    "putty.exe",
    "plink.exe",
    "telnet.exe",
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

/// Starts of the distro launchers' names, such as `ubuntu2204.exe`; each opens a shell.
const DENIED_STARTS: &[&str] = &[
    "ubuntu",
    "debian",
    "kali",
    "opensuse",
    "sles",
    "suse",
    "fedora",
    "almalinux",
    "oraclelinux",
    "archlinux",
    "alpine",
];

/// Script files; one named in a shortcut's arguments would be run by its program.
const SCRIPTS: &[&str] = &[
    ".bat", ".cmd", ".ps1", ".vbs", ".vbe", ".js", ".jse", ".wsf", ".hta",
];

/// Whether `key` (from [`key`]) names a shell, an uninstaller or a system tool.
pub fn denied(key: &str) -> bool {
    DENIED.contains(&key)
        || key.split(' ').any(|word| DENIED_WORDS.contains(&word))
        || DENIED_FOLDERS.iter().any(|folder| key.contains(folder))
}

/// A shortcut's name or path in [`key`]'s form, with an apostrophe as a space: "Steam'i
/// Kaldır" stays "steam i kaldir", so its suffix is not cut away.
pub fn plain(name: &str) -> String {
    key(&name.replace(['\'', '’'], " "))
}

/// Whether a shortcut that starts `target` with `arguments` may be opened: an `.exe` that is no
/// shell or script host, with none named in its arguments either. A shortcut with no target file
/// (a web page, a shell folder, a Store app) cannot be checked, so it is refused.
pub fn target_allowed(target: &str, arguments: &str) -> bool {
    let file = |path: &str| {
        path.rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let shell = |program: &str| {
        DENIED_TARGETS.contains(&program)
            || (program.ends_with(".exe") && DENIED_STARTS.iter().any(|s| program.starts_with(s)))
    };
    let program = file(target);
    let mut words = arguments
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | ',' | ';' | '&' | '|'))
        .map(file);
    program.ends_with(".exe")
        && !shell(&program)
        && !words.any(|word| {
            shell(&word)
                || shell(&format!("{word}.exe"))
                || SCRIPTS.iter().any(|script| word.ends_with(script))
        })
}

/// The built-in program for `key`, if it names one.
pub fn built_in(key: &str) -> Option<&'static str> {
    BUILT_IN
        .iter()
        .find(|(names, _)| names.contains(&key))
        .map(|(_, exe)| *exe)
}

/// The program a shortcut starts and its arguments. Needs COM on the calling thread.
pub fn link_target(path: &Path) -> Result<(String, String), String> {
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

/// The shortcuts of the user's own Start menu, then those of all users.
pub fn start_menu() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in [&FOLDERID_Programs, &FOLDERID_CommonPrograms] {
        if let Ok(dir) = known_folder(folder) {
            shortcuts(&dir, 0, &mut found);
        }
    }
    found
}

/// The `.lnk` files under `dir`, bounded in depth and count.
pub(crate) fn shortcuts(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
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

pub fn system_dir() -> Result<PathBuf, String> {
    let mut buf = [0u16; 260];
    // SAFETY: the buffer's length goes with it.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("sistem klasörü okunamadı".into());
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

pub(crate) fn known_folder(id: &windows::core::GUID) -> Result<PathBuf, String> {
    // SAFETY: the returned string is copied, then freed once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| e.to_string())?;
        let text = path.to_string().map_err(|e| e.to_string());
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0.cast()));
        text.map(PathBuf::from)
    }
}
