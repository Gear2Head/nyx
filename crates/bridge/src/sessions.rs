//! The agent sessions heard of, and the quota the newest status line reported. Kept in memory
//! only.

use serde_json::Value;

const MAX_SESSIONS: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub cwd: String,
    pub state: &'static str,
}

impl Session {
    /// The folder's name.
    pub fn project(&self) -> &str {
        project(&self.cwd)
    }
}

pub fn project(cwd: &str) -> &str {
    cwd.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
}

/// One quota window: percent used, and when it starts over in Unix seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub used: f64,
    pub resets_at: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quota {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}

/// The windows in a status line's input; the agent leaves out what it does not know.
pub fn quota(input: &Value) -> Quota {
    let window = |name: &str| {
        let w = &input["rate_limits"][name];
        Some(Window {
            used: w["used_percentage"].as_f64()?,
            resets_at: w["resets_at"].as_u64().unwrap_or(0),
        })
    };
    Quota {
        five_hour: window("five_hour"),
        seven_day: window("seven_day"),
    }
}

/// "5 saat %23 · 7 gün %41" of the windows that have not started over; empty when none.
pub fn quota_line(quota: Quota, now: u64) -> String {
    [("5 saat", quota.five_hour), ("7 gün", quota.seven_day)]
        .iter()
        .filter_map(|(name, window)| {
            let w = window.filter(|w| w.resets_at == 0 || w.resets_at > now)?;
            Some(format!("{name} %{:.0}", w.used))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[derive(Debug, Default)]
pub struct Sessions {
    /// The newest heard of last.
    pub list: Vec<Session>,
    pub quota: Quota,
}

impl Sessions {
    /// Takes in a hook's or the status line's input.
    pub fn hear(&mut self, input: &Value) {
        let quota = quota(input);
        if quota != Quota::default() {
            self.quota = quota;
        }
        let (Some(id), Some(cwd)) = (input["session_id"].as_str(), input["cwd"].as_str()) else {
            return;
        };
        let event = input["hook_event_name"].as_str();
        let old = self.list.iter().position(|s| s.id == id);
        let old = old.map(|i| self.list.remove(i));
        let state = match event {
            Some("SessionEnd") => return,
            Some("UserPromptSubmit" | "PreToolUse" | "PostToolUse") => "çalışıyor",
            Some("PermissionRequest") => "onay bekliyor",
            Some("Stop" | "SessionStart") => "boşta",
            _ => old.map_or("boşta", |s| s.state),
        };
        self.list.push(Session {
            id: id.to_owned(),
            cwd: cwd.to_owned(),
            state,
        });
        if self.list.len() > MAX_SESSIONS {
            self.list.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_session_is_listed_until_it_ends() {
        let mut s = Sessions::default();
        let event = |name| json!({"session_id": "1", "cwd": r"C:\x\nyx\", "hook_event_name": name});
        s.hear(&event("UserPromptSubmit"));
        assert_eq!((s.list[0].project(), s.list[0].state), ("nyx", "çalışıyor"));
        s.hear(&event("Notification"));
        assert_eq!(s.list[0].state, "çalışıyor");
        s.hear(&event("SessionEnd"));
        assert!(s.list.is_empty());
    }

    #[test]
    fn the_quota_is_kept_until_it_starts_over() {
        let mut s = Sessions::default();
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 23.4, "resets_at": 100}}}));
        s.hear(&json!({}));
        assert_eq!(quota_line(s.quota, 50), "5 saat %23");
        assert_eq!(quota_line(s.quota, 100), "");
    }
}
