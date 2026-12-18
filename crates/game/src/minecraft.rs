//! Reads advancement lines from Minecraft's own log file.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Most bytes read per poll. A larger backlog is skipped, as old unlocks are not news.
const MAX_READ: u64 = 256 * 1024;

pub fn default_log_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(".minecraft\\logs\\latest.log"))
}

/// Follows a log from its current end. Poll it about once per second.
#[derive(Debug)]
pub struct LogTail {
    path: PathBuf,
    position: u64,
    player: Option<String>,
}

impl LogTail {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut head = Vec::new();
        (&mut file).take(MAX_READ).read_to_end(&mut head)?;
        Ok(Self {
            path: path.to_path_buf(),
            position: file.metadata()?.len(),
            player: String::from_utf8_lossy(&head)
                .lines()
                .rev()
                .find_map(player_name),
        })
    }

    /// Number of advancements the local player unlocked since the last call.
    pub fn poll(&mut self) -> io::Result<usize> {
        let mut file = File::open(&self.path)?;
        let len = file.metadata()?.len();
        if len < self.position {
            // The game rotated the log, so this is a new file.
            self.position = 0;
        }
        if len == self.position {
            return Ok(0);
        }
        self.position = self.position.max(len.saturating_sub(MAX_READ));
        file.seek(SeekFrom::Start(self.position))?;
        let mut bytes = Vec::new();
        file.take(MAX_READ).read_to_end(&mut bytes)?;
        // A half-written last line is read again next time, unless it fills the whole buffer.
        let complete = match bytes.iter().rposition(|&b| b == b'\n') {
            Some(i) => i + 1,
            None if bytes.len() as u64 == MAX_READ => bytes.len(),
            None => 0,
        };
        self.position += complete as u64;
        // Older Java versions write the system code page; the parts matched here are ASCII.
        let text = String::from_utf8_lossy(&bytes[..complete]);
        let mut unlocked = 0;
        for line in text.lines() {
            if let Some(player) = player_name(line) {
                self.player = Some(player);
            } else if self
                .player
                .as_deref()
                .is_some_and(|p| is_advancement(line, p))
            {
                unlocked += 1;
            }
        }
        Ok(unlocked)
    }
}

/// `[12:00:00] [Render thread/INFO]: Setting user: Steve`
fn player_name(line: &str) -> Option<String> {
    let name = message(line)?.strip_prefix("Setting user: ")?.trim();
    (!name.is_empty() && name.len() <= 64).then(|| name.to_owned())
}

/// The text after the first `]: ` of a log line.
fn message(line: &str) -> Option<&str> {
    line.starts_with('[')
        .then(|| line.split_once("]: "))?
        .map(|(_, m)| m)
}

/// Only the client's chat line counts: single player logs the same unlock again on the
/// server thread. The name must come first, which a message typed by a player cannot fake.
fn is_advancement(line: &str, player: &str) -> bool {
    let Some(text) = message(line) else {
        return false;
    };
    let text = text.strip_prefix("[System] ").unwrap_or(text);
    let Some(rest) = text
        .strip_prefix("[CHAT] ")
        .and_then(|t| t.strip_prefix(player))
    else {
        return false;
    };
    let english = [
        " has made the advancement [",
        " has completed the challenge [",
        " has reached the goal [",
    ];
    if english.iter().any(|p| rest.starts_with(p)) {
        return true;
    }
    // Turkish word order puts the title first, so the stem is looked for after the bracket.
    rest.starts_with([' ', ','])
        && rest.trim_start_matches([' ', ',']).starts_with('[')
        && rest.rsplit_once(']').is_some_and(|(_, tail)| {
            ["ilerleme", "meydan okuma", "hedef"]
                .iter()
                .any(|w| tail.contains(w))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn only_own_chat_lines_count() {
        let chat = |m: &str| format!("[12:00:00] [Render thread/INFO]: {m}");
        for yes in [
            "[System] [CHAT] Steve has made the advancement [Stone Age]",
            "[CHAT] Steve has completed the challenge [Adventuring Time]",
            "[CHAT] Steve has reached the goal [Monsters Hunted]",
            "[CHAT] Steve, [Taş Devri] ilerlemesini kaydetti",
        ] {
            assert!(is_advancement(&chat(yes), "Steve"), "{yes}");
        }
        for no in [
            "[CHAT] Alex has made the advancement [Stone Age]",
            "[CHAT] Steven has made the advancement [Stone Age]",
            "[CHAT] <Alex> Steve has made the advancement [Stone Age]",
            "[CHAT] <Steve> Steve has made the advancement [Stone Age]",
            "Steve has made the advancement [Stone Age]",
            "[CHAT] Steve joined the game",
        ] {
            assert!(!is_advancement(&chat(no), "Steve"), "{no}");
        }
        assert!(!is_advancement("garbage", "Steve"));
    }

    #[test]
    fn tail_starts_at_the_end_and_survives_rotation() {
        let path = std::env::temp_dir().join(format!("lantern-mc-{}.log", std::process::id()));
        let user = "[1] [Render thread/INFO]: Setting user: Steve\r\n";
        let unlock = "[1] [Render thread/INFO]: [CHAT] Steve has made the advancement [A]\r\n";
        fs::write(&path, format!("{user}{unlock}")).unwrap();
        let append = |text: &[u8]| {
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(text)
                .unwrap();
        };
        let mut tail = LogTail::open(&path).unwrap();
        assert_eq!(tail.poll().unwrap(), 0);
        append(unlock.as_bytes());
        assert_eq!(tail.poll().unwrap(), 1);
        let (a, b) = unlock.split_at(40);
        append(a.as_bytes());
        assert_eq!(tail.poll().unwrap(), 0);
        append(b.as_bytes());
        append(b"\xff\xfe broken\n");
        assert_eq!(tail.poll().unwrap(), 1);
        fs::write(&path, format!("{}{unlock}", user.replace("Steve", "Alex"))).unwrap();
        assert_eq!(tail.poll().unwrap(), 0);
        append(unlock.replace("Steve", "Alex").as_bytes());
        assert_eq!(tail.poll().unwrap(), 1);
        append(&vec![b'x'; MAX_READ as usize * 2]);
        append(b"\n");
        assert_eq!(tail.poll().unwrap(), 0);
        fs::remove_file(&path).unwrap();
        assert!(tail.poll().is_err());
    }
}
