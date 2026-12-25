use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use sha2::{Digest, Sha256};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::{VoiceError, job};

pub const MODEL_URL: &str = "https://alphacephei.com/vosk/models/vosk-model-small-tr-0.3.zip";

/// A pinned download: `root` names the folder inside an archive to keep, `None` keeps a plain file
/// or the whole unpacked archive when `archive` is set.
#[derive(Debug, Clone, Copy)]
pub struct Artifact {
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub archive: bool,
    pub root: Option<&'static str>,
}

pub(crate) const VOSK: Artifact = Artifact {
    url: MODEL_URL,
    size: 36_855_784,
    sha256: "8c8d07cec1bce31add14967c16891c84152cdf76d391e33c08278119b9ea96e5",
    archive: true,
    root: Some("vosk-model-small-tr-0.3"),
};

pub(crate) const LIBRARY: Artifact = Artifact {
    url: "https://github.com/alphacep/vosk-api/releases/download/v0.3.45/vosk-win64-0.3.45.zip",
    size: 14_882_445,
    sha256: "f1dcc9cca460630f81ea8f71794f69c80bed6556d2a4e6237b5785e1d2dff34b",
    archive: true,
    root: Some("vosk-win64-0.3.45"),
};

/// Downloads libvosk and its runtime DLLs into the folder of `library` unless it is already there.
pub fn ensure_library(library: &Path) -> Result<(), VoiceError> {
    let dest = library
        .parent()
        .ok_or_else(|| VoiceError::Download(format!("üst klasör yok: {}", library.display())))?;
    ensure(&LIBRARY, dest, library)
}

/// Downloads and unpacks the Turkish model into `dir` unless it is already there.
pub fn ensure_model(dir: &Path) -> Result<(), VoiceError> {
    ensure(&VOSK, dir, &dir.join("final.mdl"))
}

/// Fetches `artifact` to `dest` unless `marker`, a file inside it (or `dest` itself), exists.
pub fn ensure(artifact: &Artifact, dest: &Path, marker: &Path) -> Result<(), VoiceError> {
    ensure_all(std::slice::from_ref(artifact), dest, marker)
}

/// Like `ensure`, for several archives unpacked together into `dest`; a single artifact keeps
/// `ensure`'s rules for plain files and `root`.
pub fn ensure_all(artifacts: &[Artifact], dest: &Path, marker: &Path) -> Result<(), VoiceError> {
    if artifacts.is_empty() || (artifacts.len() > 1 && artifacts.iter().any(|a| !a.archive)) {
        return Err(VoiceError::Download(
            "birden çok indirme yalnızca arşiv olabilir".into(),
        ));
    }
    if marker.is_file() {
        return Ok(());
    }
    if dest.exists() {
        return Err(VoiceError::Download(format!(
            "klasör var ama içinde {} yok, silip tekrar dene: {}",
            marker.file_name().unwrap_or_default().to_string_lossy(),
            dest.display()
        )));
    }
    let parent = dest
        .parent()
        .ok_or_else(|| VoiceError::Download(format!("üst klasör yok: {}", dest.display())))?;
    fs::create_dir_all(parent).map_err(|error| VoiceError::Download(error.to_string()))?;
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    sweep(parent, &name);
    // Unique per call, so two downloads running at once never share a folder.
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let work = parent.join(format!(
        ".nyx-voice-download-{name}-{}-{call}",
        std::process::id()
    ));
    let result = download(artifacts, dest, marker, &work);
    // Leftovers would only waste disk; the outcome is already in `result`.
    let _ = fs::remove_dir_all(&work);
    result
}

/// Removes the work folders of `name` in `parent` that a Nyx which ended in the middle of its
/// download left behind. One whose process number is still in use stays, whoever has it now.
fn sweep(parent: &Path, name: &str) {
    let start = format!(".nyx-voice-download-{name}-");
    for entry in fs::read_dir(parent).into_iter().flatten().flatten() {
        let file = entry.file_name();
        let owner = file
            .to_str()
            .and_then(|file| file.strip_prefix(&start)?.split_once('-'))
            .and_then(|(pid, call)| call.parse::<u32>().ok().and(pid.parse::<u32>().ok()));
        // A link is no folder here, so nothing outside is ever emptied.
        if owner.is_some_and(|pid| !alive(pid)) && entry.file_type().is_ok_and(|t| t.is_dir()) {
            // What cannot go now waits for the next download.
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether a process has the number `pid`; one that cannot be looked at counts as there.
fn alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: the handle is used only here and closed once.
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(process) => {
                let ended = WaitForSingleObject(process, 0) == WAIT_OBJECT_0;
                let _ = CloseHandle(process);
                !ended
            }
            Err(error) => error.code() != ERROR_INVALID_PARAMETER.to_hresult(),
        }
    }
}

fn download(
    artifacts: &[Artifact],
    dest: &Path,
    marker: &Path,
    work: &Path,
) -> Result<(), VoiceError> {
    let failed = |error: io::Error| VoiceError::Download(error.to_string());
    let _ = fs::remove_dir_all(work);
    let unpacked = work.join("unpacked");
    fs::create_dir_all(&unpacked).map_err(failed)?;
    let mut file = PathBuf::new();
    for (index, artifact) in artifacts.iter().enumerate() {
        file = work.join(format!("download-{index}"));
        fetch(artifact, &file)?;
        if artifact.archive {
            check_entries(&file)?;
            run(Command::new(system_tool("tar.exe"))
                .arg("-xf")
                .arg(&file)
                .arg("-C")
                .arg(&unpacked))?;
        }
    }
    let source = match artifacts {
        [one] if !one.archive => file,
        [one] => match one.root {
            Some(root) => unpacked.join(root),
            None => unpacked,
        },
        _ => unpacked,
    };
    // A concurrent download of the same artifact may have finished first; its copy is as good.
    if let Err(error) = fs::rename(source, dest)
        && !marker.is_file()
    {
        return Err(failed(error));
    }
    if marker.is_file() {
        Ok(())
    } else {
        Err(VoiceError::Download(format!(
            "indirilende {} yok",
            marker.display()
        )))
    }
}

/// Downloads one pinned file to `file` and checks its size and digest.
pub fn fetch(artifact: &Artifact, file: &Path) -> Result<(), VoiceError> {
    // The system curl and bsdtar ship with Windows 10 and later, so no HTTP or zip code is bundled.
    run(Command::new(system_tool("curl.exe"))
        .args([
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "20",
            "--speed-limit",
            "1024",
            "--speed-time",
            "30",
        ])
        .args(["--max-filesize", &artifact.size.to_string(), "--output"])
        .arg(file)
        .arg(artifact.url))?;
    verify(file, artifact.size, artifact.sha256)
}

/// Refuses an archive with an entry that is absolute, climbs out of the folder it unpacks to, or
/// is anything but a plain file or folder: a link could point the next entry anywhere.
fn check_entries(archive: &Path) -> Result<(), VoiceError> {
    let list = |flag: &str| {
        let output = output(Command::new(system_tool("tar.exe")).arg(flag).arg(archive))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(VoiceError::Download(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ))
        }
    };
    let unsafe_entry = |entry: &str| {
        Err(VoiceError::Download(format!(
            "arşivde güvensiz giriş: {}",
            entry.chars().take(200).collect::<String>()
        )))
    };
    if let Some(entry) = list("-tf")?.lines().find(|entry| !safe_entry(entry)) {
        return unsafe_entry(entry);
    }
    // The verbose listing starts each line with the entry's type: `-` file, `d` folder, `l` and
    // `h` links, others devices.
    match list("-tvf")?
        .lines()
        .find(|line| !line.starts_with(['-', 'd']))
    {
        Some(line) => unsafe_entry(line),
        None => Ok(()),
    }
}

/// A relative path that stays inside the folder: no root, drive, `..` or control character.
fn safe_entry(entry: &str) -> bool {
    !entry.is_empty()
        && !entry.starts_with(['/', '\\'])
        && !entry.contains(':')
        && !entry.chars().any(char::is_control)
        && entry.split(['/', '\\']).all(|part| part != "..")
}

pub fn system_tool(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

/// The most memory curl or tar may commit; both take far less.
const RAM_LIMIT: usize = 1 << 30;

/// Runs `command` to its end, without the console window Windows would give it, whose close would
/// break a download. It ends with Nyx.
fn output(command: &mut Command) -> Result<Output, VoiceError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (child, _job) =
        job::spawn(command, CREATE_NO_WINDOW, RAM_LIMIT).map_err(VoiceError::Download)?;
    child
        .wait_with_output()
        .map_err(|error| VoiceError::Download(error.to_string()))
}

pub fn run(command: &mut Command) -> Result<(), VoiceError> {
    let output = output(command)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(VoiceError::Download(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

/// Checks a file against its pinned size and SHA-256.
pub fn verify(path: &Path, expected: u64, sha256: &str) -> Result<(), VoiceError> {
    let failed = |error: io::Error| VoiceError::Download(error.to_string());
    let mut file = File::open(path).map_err(failed)?;
    let size = file.metadata().map_err(failed)?.len();
    if size != expected {
        return Err(VoiceError::Download(format!(
            "boyut {size}, beklenen {expected}"
        )));
    }
    let digest = digest(&mut file).map_err(failed)?;
    if digest == sha256 {
        Ok(())
    } else {
        Err(VoiceError::Download(format!("özet uyuşmuyor: {digest}")))
    }
}

/// The lowercase hex SHA-256 of everything `reader` holds.
pub fn digest(reader: &mut impl io::Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(reader, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads 35 MB"]
    fn downloads_verifies_and_unpacks() {
        let root = std::env::temp_dir().join("nyx-voice-model-test");
        let _ = fs::remove_dir_all(&root);
        let dir = root.join(VOSK.root.expect("root"));
        fs::create_dir_all(&root).expect("temp dir");
        ensure_model(&dir).expect("download");
        assert!(dir.join("final.mdl").is_file());
        assert_eq!(fs::read_dir(&root).expect("listing").count(), 1);
        ensure_model(&dir).expect("already there");
        fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn only_a_dead_download_s_own_folder_is_swept() {
        let root = std::env::temp_dir().join(format!("nyx-voice-sweep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut child = Command::new(system_tool("cmd.exe"))
            .args(["/c", "exit"])
            .spawn()
            .expect("cmd");
        child.wait().expect("end");
        let (dead, us) = (child.id(), std::process::id());
        let stale = format!(".nyx-voice-download-a.gguf-{dead}-0");
        let kept = [
            format!(".nyx-voice-download-a.gguf-{us}-0"),
            ".nyx-voice-download-a.gguf-4-0".to_owned(),
            format!(".nyx-voice-download-b.gguf-{dead}-0"),
            format!(".nyx-voice-download-a.gguf-{dead}-0-1"),
            format!(".nyx-voice-download-a.gguf-{dead}"),
            format!(".nyx-voice-download-a.gguf-{dead}-x"),
            "a.gguf".to_owned(),
        ];
        for name in kept.iter().chain([&stale]) {
            fs::create_dir_all(root.join(name).join("unpacked")).expect("temp dir");
        }
        let file = root.join(format!(".nyx-voice-download-a.gguf-{dead}-7"));
        fs::write(&file, "x").expect("write");
        sweep(&root, "a.gguf");
        // The child's number may have gone to another program by now; then its folder stays.
        assert!(!root.join(&stale).exists() || alive(dead));
        for name in &kept {
            assert!(root.join(name).is_dir(), "{name}");
        }
        assert!(file.is_file(), "no work folder");
        sweep(&root.join("missing"), "a.gguf");
        fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn verify_rejects_wrong_size_and_wrong_digest() {
        let root = std::env::temp_dir().join(format!("nyx-voice-verify-{}", std::process::id()));
        fs::create_dir_all(&root).expect("temp dir");
        let archive = root.join("model.zip");
        fs::write(&archive, b"not a model").expect("write");
        assert!(
            matches!(verify(&archive, VOSK.size, VOSK.sha256), Err(VoiceError::Download(message)) if message.starts_with("boyut 11"))
        );
        File::create(&archive)
            .and_then(|file| file.set_len(VOSK.size))
            .expect("sized file");
        assert!(
            matches!(verify(&archive, VOSK.size, VOSK.sha256), Err(VoiceError::Download(message)) if message.starts_with("özet"))
        );
        fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn archive_entries_must_stay_inside() {
        for good in ["a.dll", "lib/a.dll", "dir/", "a..b/c", r"lib\a.dll"] {
            assert!(safe_entry(good), "{good}");
        }
        for bad in [
            "",
            "/etc/x",
            r"\x",
            r"C:\x",
            "C:x",
            "../x",
            "a/../../x",
            r"a\..\x",
            "..",
            "a\nb",
        ] {
            assert!(!safe_entry(bad), "{bad:?}");
        }
    }

    /// A zip of empty stored files with these names, which no archiver here would write.
    fn zip(names: &[&str]) -> Vec<u8> {
        zip_with(&names.iter().map(|name| (*name, 0)).collect::<Vec<_>>())
    }

    /// Like `zip`, each entry with a Unix mode when it is not 0, such as a symlink's.
    fn zip_with(entries: &[(&str, u32)]) -> Vec<u8> {
        let (mut body, mut directory) = (Vec::new(), Vec::new());
        for &(name, mode) in entries {
            let offset = body.len() as u32;
            // Version 20, no flags, stored, no time, CRC 0 and sizes 0: right for empty data.
            let fields = [&20u16.to_le_bytes()[..], &[0; 22]].concat();
            let length = (name.len() as u16).to_le_bytes();
            body.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            body.extend_from_slice(&fields[..22]);
            body.extend_from_slice(&length);
            body.extend_from_slice(&[0, 0]);
            body.extend_from_slice(name.as_bytes());
            directory.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            // Made by Unix (3) when there is a mode, else MS-DOS.
            let made_by: u16 = if mode == 0 { 20 } else { 0x0314 };
            directory.extend_from_slice(&made_by.to_le_bytes());
            directory.extend_from_slice(&fields[..22]);
            directory.extend_from_slice(&length);
            directory.extend_from_slice(&[0; 8]);
            directory.extend_from_slice(&(mode << 16).to_le_bytes());
            directory.extend_from_slice(&offset.to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
        }
        let count = (entries.len() as u16).to_le_bytes();
        let mut end = 0x0605_4b50u32.to_le_bytes().to_vec();
        end.extend_from_slice(&[0; 4]);
        end.extend_from_slice(&count);
        end.extend_from_slice(&count);
        end.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        end.extend_from_slice(&(body.len() as u32).to_le_bytes());
        end.extend_from_slice(&[0, 0]);
        [body, directory, end].concat()
    }

    /// A ustar archive of empty entries: (name, type flag, link target).
    fn tar_with(entries: &[(&str, u8, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        for &(name, kind, link) in entries {
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            for (at, field) in [
                (100, &b"0000644\0"[..]),
                (108, b"0000000\0"),
                (116, b"0000000\0"),
                (124, b"00000000000\0"),
                (136, b"00000000000\0"),
                (257, b"ustar\x0000"),
            ] {
                header[at..at + field.len()].copy_from_slice(field);
            }
            header[156] = kind;
            header[157..157 + link.len()].copy_from_slice(link.as_bytes());
            header[148..156].copy_from_slice(b"        ");
            let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
            header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            out.extend_from_slice(&header);
        }
        out.extend_from_slice(&[0; 1024]);
        out
    }

    #[test]
    fn archives_with_unsafe_entries_are_refused() {
        let root = std::env::temp_dir().join(format!("nyx-voice-entries-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("temp dir");
        let good = root.join("good.zip");
        fs::write(&good, zip(&["lib/a.dll", "b.txt"])).expect("write");
        check_entries(&good).expect("safe archive");
        for (index, bad) in ["../a.dll", "lib/../../a.dll", "C:/a.dll", "/a.dll"]
            .into_iter()
            .enumerate()
        {
            let archive = root.join(format!("bad-{index}.zip"));
            fs::write(&archive, zip(&["ok.txt", bad])).expect("write");
            assert!(
                matches!(check_entries(&archive), Err(VoiceError::Download(message)) if message.contains("güvensiz")),
                "{bad}"
            );
        }
        // A symlink with a harmless name, which a later entry could write through.
        let linked = root.join("link.zip");
        fs::write(&linked, zip_with(&[("sub", 0o120_777), ("sub/a.dll", 0)])).expect("write");
        assert!(
            matches!(check_entries(&linked), Err(VoiceError::Download(message)) if message.contains("sub"))
        );
        // Unix modes of plain files and folders still pass.
        let unix = root.join("unix.zip");
        fs::write(
            &unix,
            zip_with(&[("d/", 0o040_755), ("d/a.dll", 0o100_644)]),
        )
        .expect("write");
        check_entries(&unix).expect("plain entries");
        // A tar with a hard link.
        let tar = root.join("hard.tar");
        fs::write(
            &tar,
            tar_with(&[("ok.txt", b'0', ""), ("hard", b'1', "ok.txt")]),
        )
        .expect("write");
        assert!(
            matches!(check_entries(&tar), Err(VoiceError::Download(message)) if message.contains("hard"))
        );
        fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn library_without_a_folder_or_in_a_partial_one_is_reported() {
        assert!(matches!(
            ensure_library(Path::new("libvosk.dll")),
            Err(VoiceError::Download(message)) if message.starts_with("üst klasör yok")
        ));
        let dir = std::env::temp_dir().join(format!("nyx-voice-lib-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        assert!(matches!(
            ensure_library(&dir.join("libvosk.dll")),
            Err(VoiceError::Download(message)) if message.contains("libvosk.dll yok")
        ));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn folder_without_model_is_reported_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("nyx-voice-partial-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        assert!(
            matches!(ensure_model(&dir), Err(VoiceError::Download(message)) if message.contains("final.mdl yok"))
        );
        fs::remove_dir_all(&dir).expect("cleanup");
    }
}
