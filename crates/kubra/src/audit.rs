//! The audit log: one JSON line per Kübra request, decision and result, in
//! `%LOCALAPPDATA%\GearTech\Nyx\log\kubra.jsonl`. It never holds the code nor what was said for
//! it, nor a request's transcript: only the action, its target and how it went. At [`CAP`] bytes
//! the file moves to `kubra.1.jsonl`, replacing the older one, so the log stays under twice that.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetLocalTime;

pub const CAP: u64 = 256 << 10;
/// The longest detail kept, in characters.
const MAX_DETAIL: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Request,
    Decision,
    Result,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Local time, `YYYY-MM-DD HH:MM:SS`.
    pub at: String,
    pub step: Step,
    pub action: String,
    pub detail: String,
}

impl Entry {
    /// One line for the settings page.
    pub fn line(&self) -> String {
        let step = match self.step {
            Step::Request => "istek",
            Step::Decision => "karar",
            Step::Result => "sonuç",
        };
        let mut line = format!("{} · {step} · {}", self.at, self.action);
        if !self.detail.is_empty() {
            line.push_str(" · ");
            line.push_str(&self.detail);
        }
        line
    }
}

pub struct Audit {
    path: PathBuf,
    cap: u64,
}

impl Audit {
    pub fn new(path: PathBuf) -> Self {
        Self { path, cap: CAP }
    }

    #[cfg(test)]
    fn with_cap(path: PathBuf, cap: u64) -> Self {
        Self { path, cap }
    }

    fn old(&self) -> PathBuf {
        self.path.with_extension("1.jsonl")
    }

    /// Appends one entry; `detail` is cut to [`MAX_DETAIL`] and stripped of control characters.
    pub fn write(&self, step: Step, action: &str, detail: &str) -> io::Result<()> {
        let entry = Entry {
            at: now(),
            step,
            action: clean(action, 32),
            detail: clean(detail, MAX_DETAIL),
        };
        let mut line = serde_json::to_string(&entry)?;
        line.push('\n');
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let size = fs::metadata(&self.path).map_or(0, |m| m.len());
        if size > 0 && size + line.len() as u64 > self.cap {
            fs::rename(&self.path, self.old())?;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?
            .write_all(line.as_bytes())
    }

    /// The last `count` entries, newest first; lines that do not read are skipped.
    pub fn recent(&self, count: usize) -> Vec<Entry> {
        let read = |path: &Path| fs::read_to_string(path).unwrap_or_default();
        let (old, new) = (read(&self.old()), read(&self.path));
        old.lines()
            .chain(new.lines())
            .rev()
            .filter_map(|line| serde_json::from_str(line).ok())
            .take(count)
            .collect()
    }

    pub fn clear(&self) -> io::Result<()> {
        for path in [self.path.clone(), self.old()] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

fn clean(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

fn now() -> String {
    // SAFETY: a plain query.
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_rotates_and_clears() {
        let dir = std::env::temp_dir().join(format!("nyx-kubra-audit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let audit = Audit::with_cap(dir.join("log").join("kubra.jsonl"), 600);
        for i in 0..20 {
            audit
                .write(Step::Request, "lock", &format!("deneme {i}\nikinci satır"))
                .unwrap();
        }
        let size = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
        assert!(size(&audit.path) <= 600);
        assert!(size(&audit.old()) <= 600);
        let recent = audit.recent(3);
        assert_eq!(recent.len(), 3);
        assert_eq!(
            recent[0].detail, "deneme 19 ikinci satır",
            "newest first, one line"
        );
        assert!(recent[0].line().contains("istek · lock"));
        let long = "x".repeat(1000);
        audit.write(Step::Result, &long, &long).unwrap();
        let last = &audit.recent(1)[0];
        assert_eq!(last.detail.chars().count(), MAX_DETAIL);
        assert_eq!(last.action.len(), 32);
        audit.clear().unwrap();
        assert!(audit.recent(10).is_empty());
        audit.clear().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
