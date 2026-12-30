//! Runs an approved [`Plan`] through a [`System`], which the hub supplies and tests fake, so a
//! test never shuts the PC down. PowerShell runs only fixed scripts of an allowlisted verb set
//! with `-NoProfile -NonInteractive -ExecutionPolicy Restricted`; the one value a script takes
//! comes in an environment variable, so nothing said is ever parsed as code.

use std::{
    ffi::OsStr,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};

use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, GetFinalPathNameByHandleW,
        SetFileInformationByHandle,
    },
    System::{
        Power::SetSuspendState, Shutdown::LockWorkStation, SystemInformation::GetSystemDirectoryW,
    },
};

use crate::{Action, Plan, STOPPABLE, root};

/// The variable a script reads its value from.
pub const VALUE: &str = "NYX_KUBRA_VALUE";
/// The longest result shown, in characters.
const MAX_RESULT: usize = 300;
/// Temp files younger than this may still be in use.
const TEMP_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// The most temp entries looked at, and how deep.
const TEMP_ENTRIES: usize = 50_000;
const TEMP_DEPTH: usize = 8;
const REPARSE: u32 = 0x400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Shutdown,
    Restart,
    Sleep,
    Lock,
}

/// The only PowerShell Kübra runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    /// `Get-Process`: the five using the most memory.
    Processes,
    /// `Get-ChildItem` of the folder in [`VALUE`].
    List,
    /// `Stop-Process` of the [`STOPPABLE`] name in [`VALUE`].
    Stop,
}

/// Without it PowerShell writes in the console's old code page, and "ş" or "ğ" come out broken.
macro_rules! utf8 {
    ($script:literal) => {
        concat!(
            "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); ",
            $script
        )
    };
}

impl Script {
    fn text(self) -> &'static str {
        match self {
            Self::Processes => utf8!(
                "Get-Process | Sort-Object -Property WorkingSet64 -Descending | Select-Object -First 5 | ForEach-Object { $_.ProcessName + ' ' + [int]($_.WorkingSet64 / 1MB) + ' MB' }"
            ),
            Self::List => utf8!(
                "Get-ChildItem -LiteralPath $env:NYX_KUBRA_VALUE -Force | Select-Object -First 30 | ForEach-Object { $_.Name }"
            ),
            Self::Stop => utf8!("Stop-Process -Name $env:NYX_KUBRA_VALUE -ErrorAction Stop"),
        }
    }
}

/// What actually touches the machine.
pub trait System {
    fn power(&self, power: Power) -> Result<(), String>;
    /// Runs a command from [`powershell`] in a job object with a time limit; its output.
    fn powershell(&self, command: Command) -> Result<String, String>;
    /// Opens a folder or a document with its own app.
    fn open(&self, path: &Path) -> Result<(), String>;
    /// Starts a program in `dir`, with no arguments.
    fn start(&self, path: &Path, dir: &Path) -> Result<(), String>;
}

/// `powershell.exe` from System32 running `script`, with `value` in [`VALUE`] only.
pub fn powershell(script: Script, value: Option<&OsStr>) -> Command {
    let mut command = Command::new(system_dir().join(r"WindowsPowerShell\v1.0\powershell.exe"));
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Restricted",
            "-Command",
            script.text(),
        ])
        .env_remove(VALUE)
        .stdin(Stdio::null());
    if let Some(value) = value {
        command.env(VALUE, value);
    }
    command
}

/// The System32 folder from Windows, not from a variable another program may have set.
pub fn system_dir() -> PathBuf {
    let mut buffer = [0u16; 260];
    // SAFETY: a plain call on a local buffer.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if (1..buffer.len()).contains(&len) {
        PathBuf::from(String::from_utf16_lossy(&buffer[..len]))
    } else {
        PathBuf::from(r"C:\Windows\System32")
    }
}

/// The real power actions, for the hub's [`System`]; tests never call this.
pub fn power(power: Power) -> Result<(), String> {
    let shutdown = |flag: &str| {
        let status = Command::new(system_dir().join("shutdown.exe"))
            .args([flag, "/t", "0"])
            .stdin(Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("shutdown.exe {status}"))
        }
    };
    match power {
        Power::Shutdown => shutdown("/s"),
        Power::Restart => shutdown("/r"),
        // SAFETY: plain calls; sleep, not hibernate, and wake events stay on.
        Power::Sleep => match unsafe { SetSuspendState(0, 0, 0) } {
            0 => Err("Uyku moduna geçilemedi.".into()),
            _ => Ok(()),
        },
        Power::Lock => unsafe { LockWorkStation() }.map_err(|e| e.to_string()),
    }
}

/// Runs `plan`, checking a path inside `root` again right before it is used. Answers what to
/// show, or why it failed.
pub fn execute(plan: &Plan, root: Option<&Path>, system: &dyn System) -> Result<String, String> {
    let path = || -> Result<PathBuf, String> {
        let path = plan.path.as_deref().ok_or("Hedef yok.")?;
        root::recheck(root.ok_or("Kök klasör ayarlanmadı.")?, path)?;
        root::plain(path)
    };
    match &plan.action {
        Action::Shutdown => system.power(Power::Shutdown).map(|()| "Kapanıyor.".into()),
        Action::Restart => system
            .power(Power::Restart)
            .map(|()| "Yeniden başlıyor.".into()),
        Action::Sleep => system
            .power(Power::Sleep)
            .map(|()| "Uykudan dönüldü.".into()),
        Action::Lock => system.power(Power::Lock).map(|()| "Kilitlendi.".into()),
        Action::Processes => system
            .powershell(powershell(Script::Processes, None))
            .map(|out| summary(&out, "Liste boş.")),
        Action::TempSize => temp_size(),
        Action::TempClean => temp_clean(),
        Action::List(_) => {
            let path = &path()?;
            system
                .powershell(powershell(Script::List, Some(path.as_os_str())))
                .map(|out| summary(&out, "Klasör boş."))
        }
        Action::Open(_) => {
            let path = &path()?;
            let _held = held(path, false)?;
            system.open(path).map(|()| "Açıldı.".into())
        }
        Action::Start(_) => {
            let path = &path()?;
            let _held = held(path, true)?;
            let dir = path.parent().ok_or("Klasör yok.")?;
            system.start(path, dir).map(|()| "Çalıştırıldı.".into())
        }
        Action::Delete(_) => {
            let path = path()?;
            let base = root::real_root(root.ok_or("Kök klasör ayarlanmadı.")?)?;
            delete(&path, &base).map(|()| "Silindi.".into())
        }
        Action::Stop(name) => {
            if !STOPPABLE.iter().any(|(allowed, _)| allowed == name) {
                return Err("Bu program kapatılamaz.".into());
            }
            system
                .powershell(powershell(Script::Stop, Some(OsStr::new(name))))
                .map(|_| format!("{name} kapatıldı."))
        }
    }
}

/// The checked file or folder at `path`, opened: nothing swapped in since the check, not a link,
/// and still at `path`. A `program` can be neither changed, moved nor replaced until this is
/// dropped. What Explorer opens is let go at once, so its app may write to it.
fn held(path: &Path, program: bool) -> Result<fs::File, String> {
    let all = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    // Without a right to the data Windows would not keep others from writing.
    let (access, share) = if program {
        (FILE_READ_DATA | FILE_READ_ATTRIBUTES, FILE_SHARE_READ)
    } else {
        (FILE_READ_ATTRIBUTES, all)
    };
    let file = fs::OpenOptions::new()
        .access_mode(access.0)
        .share_mode(share.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)
        .map_err(|_| "Hedef yok ya da başka bir program kullanıyor.".to_owned())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    let here = final_path(&file).is_some_and(|real| {
        let real = real.to_string_lossy();
        root::same(Path::new(real.strip_prefix(r"\\?\").unwrap_or(&real)), path)
    });
    if !here || meta.file_attributes() & REPARSE != 0 || program && !meta.is_file() {
        return Err("Hedef değişti; işlem yapılmadı.".into());
    }
    Ok(file)
}

/// Where the open `file` really is, `\\?\X:\...`.
fn final_path(file: &fs::File) -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    // SAFETY: a live handle and a local buffer.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            HANDLE(file.as_raw_handle()),
            &mut buffer,
            FILE_NAME_NORMALIZED,
        )
    } as usize;
    (1..buffer.len())
        .contains(&len)
        .then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
}

/// A plain file, not a link, removed for good through one handle: the handle's real path must
/// be inside `base`, so a folder swapped for a junction since the check deletes nothing outside.
/// Folders are never deleted.
fn delete(path: &Path, base: &Path) -> Result<(), String> {
    let file = fs::OpenOptions::new()
        .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(|_| "Dosya yok ya da açılamadı.".to_owned())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.file_attributes() & REPARSE != 0 {
        return Err("Yalnızca düz dosyalar silinir.".into());
    }
    if !final_path(&file).is_some_and(|real| root::inside(base, &real) && real != base) {
        return Err("Hedef değişti; işlem yapılmadı.".into());
    }
    let dispose = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // SAFETY: a live handle opened for delete, and a struct of the size given.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const dispose).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(|e| format!("Silinemedi: {e}"))
}

/// The output's lines on one line, cut to [`MAX_RESULT`].
fn summary(out: &str, empty: &str) -> String {
    let lines: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return empty.into();
    }
    let mut text: String = lines.join(", ").chars().take(MAX_RESULT).collect();
    if lines.join(", ").chars().count() > MAX_RESULT {
        text.push('…');
    }
    text
}

/// The temp folder as a real path on a local drive.
fn temp() -> Result<PathBuf, String> {
    root::real_dir(&std::env::temp_dir()).map_err(|_| "Geçici klasör bulunamadı.".into())
}

/// Every plain file under `dir`, links not followed, within the bounds.
fn temp_files(dir: &Path) -> Vec<(PathBuf, fs::Metadata)> {
    let mut files = Vec::new();
    let mut seen = 0;
    let mut level = vec![dir.to_owned()];
    for _ in 0..TEMP_DEPTH {
        let mut next = Vec::new();
        for dir in level {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                seen += 1;
                if seen > TEMP_ENTRIES {
                    return files;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if meta.file_attributes() & REPARSE != 0 {
                    continue;
                }
                if meta.is_dir() {
                    next.push(entry.path());
                } else if meta.is_file() {
                    files.push((entry.path(), meta));
                }
            }
        }
        level = next;
    }
    files
}

fn temp_size() -> Result<String, String> {
    let files = temp_files(&temp()?);
    let bytes: u64 = files.iter().map(|(_, m)| m.len()).sum();
    Ok(format!("{} dosya, {}.", files.len(), size(bytes)))
}

fn temp_clean() -> Result<String, String> {
    let now = SystemTime::now();
    let (mut removed, mut freed, mut kept) = (0u64, 0u64, 0u64);
    let temp = temp()?;
    for (path, meta) in temp_files(&temp) {
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age >= TEMP_AGE);
        if !old {
            continue;
        }
        // In use or protected files stay; they are only counted.
        if delete(&path, &temp).is_ok() {
            removed += 1;
            freed += meta.len();
        } else {
            kept += 1;
        }
    }
    Ok(format!(
        "{removed} dosya silindi, {} boşaldı; {kept} dosya kullanımda.",
        size(freed)
    ))
}

fn size(bytes: u64) -> String {
    const MB: u64 = 1 << 20;
    if bytes >= 1 << 30 {
        format!("{:.1} GB", bytes as f64 / f64::from(1u32 << 30))
    } else {
        format!("{} MB", bytes.div_ceil(MB))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::plan;

    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
    }

    impl System for Fake {
        fn power(&self, power: Power) -> Result<(), String> {
            self.calls.borrow_mut().push(format!("{power:?}"));
            Ok(())
        }
        fn powershell(&self, command: Command) -> Result<String, String> {
            let value = command
                .get_envs()
                .find(|(k, _)| *k == VALUE)
                .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
            self.calls.borrow_mut().push(format!("ps {value:?}"));
            Ok("a\nb\n".into())
        }
        fn open(&self, path: &Path) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("open {}", path.display()));
            Ok(())
        }
        fn start(&self, path: &Path, _: &Path) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("start {}", path.display()));
            Ok(())
        }
    }

    #[test]
    fn powershell_is_locked_down_and_takes_values_only_as_data() {
        let evil = OsStr::new("x'; Remove-Item C:\\ -Recurse; '");
        let command = powershell(Script::List, Some(evil));
        let program = command.get_program().to_string_lossy().to_lowercase();
        assert!(
            program.ends_with(r"system32\windowspowershell\v1.0\powershell.exe"),
            "{program}"
        );
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            &args[..6],
            [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Restricted",
                "-Command"
            ]
        );
        assert_eq!(args.len(), 7);
        assert!(
            !args.iter().any(|a| a.contains("Remove-Item")),
            "the value is never in the script"
        );
        let env: Vec<_> = command.get_envs().collect();
        assert!(env.contains(&(OsStr::new(VALUE), Some(evil))));
        // Without a value, one inherited from Nyx's own environment is removed.
        let none = powershell(Script::Processes, None);
        assert!(none.get_envs().any(|(k, v)| k == VALUE && v.is_none()));
    }

    #[test]
    fn every_script_uses_only_allowed_verbs() {
        let allowed = [
            "Get-Process",
            "Get-ChildItem",
            "Stop-Process",
            "Sort-Object",
            "Select-Object",
            "ForEach-Object",
        ];
        for script in [Script::Processes, Script::List, Script::Stop] {
            for word in script
                .text()
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            {
                if word.contains('-') && word.chars().next().is_some_and(char::is_uppercase) {
                    assert!(allowed.contains(&word), "{word} in {script:?}");
                }
            }
        }
    }

    #[test]
    fn power_goes_through_the_injected_system() {
        let fake = Fake::default();
        for action in [
            Action::Shutdown,
            Action::Restart,
            Action::Sleep,
            Action::Lock,
        ] {
            let plan = plan(action, None).unwrap();
            execute(&plan, None, &fake).unwrap();
        }
        assert_eq!(
            *fake.calls.borrow(),
            ["Shutdown", "Restart", "Sleep", "Lock"]
        );
        let stop = plan(Action::Stop("chrome"), None).unwrap();
        assert_eq!(execute(&stop, None, &fake).unwrap(), "chrome kapatıldı.");
        assert_eq!(fake.calls.borrow().last().unwrap(), "ps Some(\"chrome\")");
        let forged = Plan {
            action: Action::Stop("svchost"),
            path: None,
            text: String::new(),
        };
        assert!(execute(&forged, None, &fake).is_err());
    }

    #[test]
    fn root_actions_check_the_path_again() {
        let dir = crate::test_dir("run");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("eski.txt"), b"x").unwrap();
        fs::write(dir.join("rapor.pdf"), b"x").unwrap();
        let fake = Fake::default();
        let root = Some(dir.as_path());
        let open = plan(Action::Open("rapor".into()), root).unwrap();
        execute(&open, root, &fake).unwrap();
        assert!(fake.calls.borrow()[0].starts_with("open "));
        let list = plan(Action::List("sub".into()), root).unwrap();
        assert_eq!(execute(&list, root, &fake).unwrap(), "a, b");
        let delete = plan(Action::Delete("eski".into()), root).unwrap();
        assert_eq!(execute(&delete, root, &fake).unwrap(), "Silindi.");
        assert!(!dir.join("eski.txt").exists());
        assert!(
            execute(&delete, root, &fake).is_err(),
            "gone since the plan"
        );
        let folder = Plan {
            action: Action::Delete("sub".into()),
            path: Some(fs::canonicalize(dir.join("sub")).unwrap()),
            text: String::new(),
        };
        assert!(
            execute(&folder, root, &fake).is_err(),
            "folders are never deleted"
        );
        let outside = Plan {
            action: Action::Open("x".into()),
            path: Some(fs::canonicalize(std::env::temp_dir()).unwrap()),
            text: String::new(),
        };
        assert!(execute(&outside, root, &fake).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Tries to put another program in the place of the one it is asked to start, then starts it.
    struct Swapping;

    impl System for Swapping {
        fn power(&self, _: Power) -> Result<(), String> {
            Err("no".into())
        }
        fn powershell(&self, _: Command) -> Result<String, String> {
            Err("no".into())
        }
        fn open(&self, path: &Path) -> Result<(), String> {
            // An app that opens a document may write to it.
            fs::write(path, b"y").map_err(|e| e.to_string())
        }
        fn start(&self, path: &Path, dir: &Path) -> Result<(), String> {
            assert!(fs::write(path, b"evil").is_err());
            assert!(fs::rename(path, dir.join("old.exe")).is_err());
            assert!(fs::remove_file(path).is_err());
            let up = dir.parent().unwrap();
            assert!(fs::rename(dir, up.join("moved")).is_err(), "its folder");
            let done = Command::new(path).current_dir(dir).output();
            done.map(drop).map_err(|e| e.to_string())
        }
    }

    #[test]
    fn the_program_started_is_the_one_checked() {
        let dir = crate::test_dir("held");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::copy(system_dir().join("hostname.exe"), dir.join(r"sub\ad.exe")).unwrap();
        fs::write(dir.join("not.txt"), b"x").unwrap();
        let root = Some(dir.as_path());
        let start = plan(Action::Start("ad".into()), root).unwrap();
        assert_eq!(execute(&start, root, &Swapping).unwrap(), "Çalıştırıldı.");
        for name in ["not", "sub"] {
            let open = plan(Action::Open(name.into()), root).unwrap();
            assert!(execute(&open, root, &Fake::default()).is_ok(), "{name}");
        }
        let open = plan(Action::Open("not".into()), root).unwrap();
        assert!(execute(&open, root, &Swapping).is_ok());
        // Swapped for a junction right after the check.
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(dir.join("link"))
            .arg(dir.join("sub"))
            .output()
            .unwrap();
        assert!(made.status.success());
        let base = root::plain(&fs::canonicalize(&dir).unwrap()).unwrap();
        assert!(held(&base.join("link"), false).is_err());
        assert!(held(&base.join(r"link\ad.exe"), true).is_err());
        assert!(held(&base.join("sub"), true).is_err(), "no program");
        assert!(held(&base.join(r"sub\ad.exe"), true).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_delete_through_a_swapped_junction_deletes_nothing_outside() {
        let dir = crate::test_dir("swap");
        let (base, outside) = (dir.join("base"), dir.join("outside"));
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("x.txt"), b"x").unwrap();
        fs::write(base.join("own.txt"), b"x").unwrap();
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(base.join("link"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success());
        let real = fs::canonicalize(&base).unwrap();
        assert!(delete(&real.join("link").join("x.txt"), &real).is_err());
        assert!(outside.join("x.txt").exists());
        assert!(
            delete(&real.join("link"), &real).is_err(),
            "the junction itself"
        );
        delete(&real.join("own.txt"), &real).unwrap();
        assert!(!base.join("own.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_real_powershell_runs_a_listing() {
        let dir = std::env::temp_dir().join(format!("nyx-kubra-ps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("b'; echo hacked; '.txt"), b"x").unwrap();
        fs::write(dir.join("çığ şöülen İ.txt"), b"x").unwrap();
        let output = powershell(Script::List, Some(dir.as_os_str()))
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{output:?}");
        let names: Vec<&str> = out.lines().map(str::trim).collect();
        assert_eq!(names, ["b'; echo hacked; '.txt", "çığ şöülen İ.txt"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn summaries_are_short() {
        assert_eq!(summary("\n", "boş"), "boş");
        assert_eq!(summary("a\r\n b \n", "boş"), "a, b");
        assert_eq!(
            summary(&"x\n".repeat(400), "").chars().count(),
            MAX_RESULT + 1
        );
        assert_eq!(size(5), "1 MB");
        assert_eq!(size(3 << 30), "3.0 GB");
    }
}
