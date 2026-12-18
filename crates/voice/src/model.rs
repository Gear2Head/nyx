use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::VoiceError;

pub const MODEL_URL: &str = "https://alphacephei.com/vosk/models/vosk-model-small-tr-0.3.zip";
const MODEL_ROOT: &str = "vosk-model-small-tr-0.3";
const MODEL_SIZE: u64 = 36_855_784;
const MODEL_SHA256: &str = "8c8d07cec1bce31add14967c16891c84152cdf76d391e33c08278119b9ea96e5";

/// Downloads and unpacks the Turkish model into `dir` unless it is already there.
pub fn ensure_model(dir: &Path) -> Result<(), VoiceError> {
    if dir.join("final.mdl").is_file() {
        return Ok(());
    }
    let parent = dir
        .parent()
        .ok_or_else(|| VoiceError::Download(format!("üst klasör yok: {}", dir.display())))?;
    let work = parent.join(".nyx-voice-download");
    let result = download(dir, &work);
    // Leftovers would only waste disk; the outcome is already in `result`.
    let _ = fs::remove_dir_all(&work);
    result
}

fn download(dir: &Path, work: &Path) -> Result<(), VoiceError> {
    let failed = |error: io::Error| VoiceError::Download(error.to_string());
    let _ = fs::remove_dir_all(work);
    let unpacked = work.join("unpacked");
    fs::create_dir_all(&unpacked).map_err(failed)?;
    let archive = work.join("model.zip");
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
        ])
        .args(["--max-filesize", &MODEL_SIZE.to_string(), "--output"])
        .arg(&archive)
        .arg(MODEL_URL))?;
    verify(&archive)?;
    run(Command::new(system_tool("tar.exe"))
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&unpacked))?;
    fs::rename(unpacked.join(MODEL_ROOT), dir).map_err(failed)?;
    if dir.join("final.mdl").is_file() {
        Ok(())
    } else {
        Err(VoiceError::Download("arşivde final.mdl yok".into()))
    }
}

fn system_tool(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

fn run(command: &mut Command) -> Result<(), VoiceError> {
    let output = command
        .output()
        .map_err(|error| VoiceError::Download(error.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(VoiceError::Download(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

fn verify(archive: &Path) -> Result<(), VoiceError> {
    let failed = |error: io::Error| VoiceError::Download(error.to_string());
    let mut file = File::open(archive).map_err(failed)?;
    let size = file.metadata().map_err(failed)?.len();
    if size != MODEL_SIZE {
        return Err(VoiceError::Download(format!(
            "boyut {size}, beklenen {MODEL_SIZE}"
        )));
    }
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher).map_err(failed)?;
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if digest == MODEL_SHA256 {
        Ok(())
    } else {
        Err(VoiceError::Download(format!("özet uyuşmuyor: {digest}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads 35 MB"]
    fn downloads_verifies_and_unpacks() {
        let root = std::env::temp_dir().join("nyx-voice-model-test");
        let _ = fs::remove_dir_all(&root);
        let dir = root.join(MODEL_ROOT);
        fs::create_dir_all(&root).expect("temp dir");
        ensure_model(&dir).expect("download");
        assert!(dir.join("final.mdl").is_file());
        assert!(!root.join(".nyx-voice-download").exists());
        ensure_model(&dir).expect("already there");
        fs::remove_dir_all(&root).expect("cleanup");
    }
}
