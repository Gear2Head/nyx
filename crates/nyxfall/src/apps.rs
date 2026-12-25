//! The `open` action: an app named by the model is resolved to a few built-in Windows apps or to
//! a shortcut in the Start menu, never to a command line. Shells and system tools are refused, so
//! the model cannot reach a prompt this way.

use std::path::{Path, PathBuf};

use nyx_apps::gate::{built_in, denied, link_target, start_menu, system_dir, target_allowed};
pub use nyx_apps::gate::{key, plain};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

/// The longest app name the model may give.
pub const MAX_NAME: usize = 64;

/// An app the model may open, as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    path: PathBuf,
    /// The program the shortcut starts.
    target: String,
    /// One of [`built_in`] in System32, which opens without a question.
    pub built_in: bool,
}

/// The longest target path shown; the hub drops a question over its length limit.
const MAX_SHOWN: usize = 200;

impl App {
    /// The name and what it really starts, for the approval: the program's file name first, so a
    /// cut line keeps it, the whole path after the question.
    pub fn question(&self) -> String {
        let program = self.target.rsplit(['\\', '/']).next().unwrap_or_default();
        let skipped = self.target.chars().count().saturating_sub(MAX_SHOWN);
        let cut = if skipped > 0 { "…" } else { "" };
        let path: String = self.target.chars().skip(skipped).collect();
        format!(
            "\"{}\" ({program}) açılsın mı? Hedef: {cut}{path}",
            self.name
        )
    }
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
                target: path.to_string_lossy().into_owned(),
                path,
                built_in: true,
            });
        }
    }
    let found = start_menu();
    let path =
        pick(&wanted, &found).ok_or_else(|| format!("\"{name}\" adlı bir uygulama bulunamadı"))?;
    shortcut(path)
}

/// The app behind the shortcut at `path`, or why it may not be opened; one that cannot be read
/// is not.
fn shortcut(path: &Path) -> Result<App, String> {
    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (target, arguments) =
        link_target(path).map_err(|e| format!("\"{name}\" kısayolu okunamadı: {e}"))?;
    if !target_allowed(&target, &arguments) {
        return Err(format!(
            "\"{name}\" açılamaz: kısayolun hedefi izin verilen bir program değil"
        ));
    }
    Ok(App {
        name,
        path: path.to_owned(),
        target,
        built_in: false,
    })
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
        assert!(notepad.path.ends_with("notepad.exe") && notepad.built_in);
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
    fn the_question_shows_what_the_shortcut_starts() {
        let app = |target: &str| App {
            name: "Spotify".into(),
            path: PathBuf::new(),
            target: target.into(),
            built_in: false,
        };
        assert_eq!(
            app(r"C:\Apps\Other.exe").question(),
            "\"Spotify\" (Other.exe) açılsın mı? Hedef: C:\\Apps\\Other.exe"
        );
        let long = app(&format!(r"C:\{}\x.exe", "ş".repeat(1000))).question();
        assert!(long.chars().count() < MAX_SHOWN + 80 && long.ends_with(r"\x.exe"));
    }

    #[test]
    fn a_shortcut_is_judged_by_its_target_not_its_name() {
        use windows::Win32::System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            IPersistFile,
        };
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        use windows::core::Interface;
        let dir = std::env::temp_dir().join(format!("nyxfall-lnk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: COM on this test's own thread, with strings that live across the calls.
        let link = |name: &str, exe: &str| unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let path = dir.join(name);
            let target = system_dir().unwrap().join(exe);
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Save(&HSTRING::from(path.as_os_str()), true)
                .unwrap();
            path
        };
        let shell = shortcut(&link("Music.lnk", "cmd.exe"));
        let app = shortcut(&link("Notes.lnk", "notepad.exe"));
        let missing = shortcut(&dir.join("Gone.lnk"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(shell.unwrap_err().contains("açılamaz"));
        let app = app.unwrap();
        assert_eq!(app.name, "Notes");
        assert!(!app.built_in, "a shortcut asks, whatever it starts");
        assert!(app.target.to_lowercase().ends_with(r"\notepad.exe"));
        assert!(missing.unwrap_err().contains("okunamadı"));
    }

    #[test]
    fn only_plain_programs_are_started_by_a_shortcut() {
        assert!(target_allowed(r"C:\Program Files\Spotify\Spotify.exe", ""));
        assert!(target_allowed(
            r"C:\Program Files\Steam\steam.exe",
            "-silent"
        ));
        assert!(target_allowed(
            r"C:\Users\a\AppData\Local\Discord\Discord.exe",
            "--processStart Discord.exe"
        ));
        for (target, arguments) in [
            (r"C:\Windows\System32\cmd.exe", "/k vcvars64.bat"),
            (r"C:\Program Files\nodejs\node.exe", ""),
            (r"C:\Windows\explorer.exe", ""),
            (r"C:\msys64\ucrt64.exe", ""),
            (r"C:\msys64\msys2.exe", ""),
            (r"C:\Program Files\Git\git-bash.exe", "--cd-to-home"),
            (r"C:\Windows\System32\OpenSSH\ssh.exe", "user@host"),
            (
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                "",
            ),
            (r"C:\Tools\install.bat", ""),
            (r"C:\Windows\System32\mmc.exe", "compmgmt.msc"),
            ("", "--something"),
            ("", ""),
            (r"C:\Start\Other.lnk", ""),
            (r"C:\Tools\run.ps1", ""),
            (r"C:\Tools\run.vbs", ""),
            (r"C:\Tools\run.js", ""),
            (r"C:\Apps\ubuntu2204.exe", ""),
            (r"C:\Apps\openSUSE-Leap-15.6.exe", ""),
            (r"C:\Apps\start.exe", "cmd /c calc"),
            (
                r"C:\Apps\start.exe",
                r#"--run="C:\Windows\System32\CMD.EXE" /k"#,
            ),
            (
                r"C:\Windows\System32\forfiles.exe",
                "/c \"powershell -c calc\"",
            ),
            (r"C:\Apps\start.exe", r#""C:\My Tools\setup.bat""#),
        ] {
            assert!(!target_allowed(target, arguments), "{target} {arguments}");
        }
    }
}
