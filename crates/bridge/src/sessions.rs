//! The agent sessions heard of, kept in memory only, and the quota the newest status line
//! reported, which [`crate::limits`] keeps.

use serde_json::Value;

use crate::{
    hook,
    limits::{self, Asked, Limit},
    place::Place,
};

const MAX_SESSIONS: usize = 12;
const MAX_RESET_EPOCH: u64 = 10_000_000_000;
const MAX_INPUT_PERCENT: f64 = 200.0;
/// Two reset times this close, in seconds, are one: the sources round them each in its way.
const SAME_RESET: u64 = 60;

/// A turn shorter than this, in seconds, ends without news: the user is still looking at it.
const LONG_TURN: u64 = 20;
/// A session silent this long, in seconds, that neither works nor waits leaves the island.
const SILENT: u64 = 30 * 60;
/// The same for one that works: a single tool may take long and say nothing meanwhile.
const LOST: u64 = 2 * 60 * 60;
/// The most characters of a plan that are kept.
const MAX_PLAN: usize = 20_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub id: String,
    pub cwd: String,
    pub state: &'static str,
    /// What its agent did last in this turn, in a few words.
    pub step: String,
    /// When its turn began and when it was last heard of, in Unix seconds; 0 when not known.
    pub since: u64,
    pub heard: u64,
    /// The window it runs in, when its hook found it.
    pub place: Option<Place>,
    /// The plan its agent last put to the user in this turn; empty when none.
    pub plan: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Done,
    Failed,
    /// A plan waits for the user in the terminal.
    Plan,
}

/// What a turn came to while the user was likely elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct News {
    pub id: String,
    pub cwd: String,
    pub kind: Kind,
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

/// The plan in `input`, an agent's hook asking about one, without what could disguise it.
fn plan(input: &Value) -> Option<String> {
    let asks = input["hook_event_name"] == "PermissionRequest" && input["tool_name"] == hook::PLAN;
    let plan = input["tool_input"]["plan"].as_str().filter(|_| asks)?;
    let mut clean = plan.trim().chars().filter(|c| !hook::hidden(*c));
    let mut plan: String = clean.by_ref().take(MAX_PLAN).collect();
    if clean.next().is_some() {
        plan.push('…');
    }
    (!plan.is_empty()).then_some(plan)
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

impl Quota {
    pub fn merge(self, incoming: Self) -> Self {
        Self {
            five_hour: merge_window(self.five_hour, incoming.five_hour),
            seven_day: merge_window(self.seven_day, incoming.seven_day),
        }
    }
}

fn merge_window(old: Option<Window>, new: Option<Window>) -> Option<Window> {
    match (old, new) {
        (None, other) => other,
        (Some(old), None) => Some(old),
        (Some(old), Some(new)) => Some(match (old.resets_at > 0, new.resets_at > 0) {
            (true, true) => {
                if new.resets_at.abs_diff(old.resets_at) <= SAME_RESET {
                    Window {
                        used: old.used.max(new.used),
                        resets_at: old.resets_at,
                    }
                } else if new.resets_at < old.resets_at {
                    old
                } else {
                    new
                }
            }
            (true, false) => old,
            (false, true) => new,
            (false, false) => Window {
                used: old.used.max(new.used),
                resets_at: 0,
            },
        }),
    }
}

/// The windows in a status line's input; the agent leaves out what it does not know.
pub fn quota(input: &Value) -> Quota {
    let window = |name: &str| {
        let w = input.get("rate_limits")?.get(name)?;
        let used = w
            .get("used_percentage")?
            .as_f64()
            .filter(|u| u.is_finite() && (0.0..=MAX_INPUT_PERCENT).contains(u))?
            .clamp(0.0, 100.0);
        let resets_at = match w.get("resets_at") {
            None | Some(Value::Null) => 0,
            Some(v) => v.as_u64().filter(|&t| t <= MAX_RESET_EPOCH)?,
        };
        Some(Window { used, resets_at })
    };
    Quota {
        five_hour: window("five_hour"),
        seven_day: window("seven_day"),
    }
}

pub fn active_percent(window: Option<Window>, now: u64) -> Option<f64> {
    window
        .filter(|w| w.resets_at == 0 || w.resets_at > now)
        .map(|w| w.used.clamp(0.0, 100.0))
}

pub fn dominant_percent(quota: Quota, now: u64) -> Option<f64> {
    match (
        active_percent(quota.five_hour, now),
        active_percent(quota.seven_day, now),
    ) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

pub fn quota_tier(used: Option<f64>) -> i32 {
    match used.filter(|u| u.is_finite()) {
        None => -1,
        Some(u) if u < 50.0 => 0,
        Some(u) if u < 80.0 => 1,
        Some(_) => 2,
    }
}

pub fn reset_text(resets_at: u64, now: u64) -> String {
    // Unknown, or a window that already started over: nothing to count down.
    if resets_at == 0 || resets_at <= now {
        return "—".into();
    }
    let rem = resets_at - now;
    if rem < 60 {
        return "<1 dk".into();
    }
    if rem < 3600 {
        return format!("{} dk", rem / 60);
    }
    if rem < 86_400 {
        let h = rem / 3600;
        let m = (rem % 3600) / 60;
        return if m == 0 {
            format!("{h} sa")
        } else {
            format!("{h} sa {m} dk")
        };
    }
    let d = rem / 86_400;
    let h = (rem % 86_400) / 3600;
    if h == 0 {
        format!("{d} gün")
    } else {
        format!("{d} gün {h} sa")
    }
}

fn state_rank(state: &str) -> u8 {
    match state {
        "onay bekliyor" => 0,
        "hata verdi" => 1,
        "çalışıyor" => 2,
        _ => 3,
    }
}

/// Those the island shows at `now`: one long silent was most likely closed without a word.
pub fn lively(list: &[Session], now: u64) -> Vec<Session> {
    let gone = |s: &Session| match s.state {
        "onay bekliyor" => false,
        "çalışıyor" => now.saturating_sub(s.heard) >= LOST,
        _ => now.saturating_sub(s.heard) >= SILENT,
    };
    list.iter()
        .filter(|s| s.heard == 0 || !gone(s))
        .cloned()
        .collect()
}

pub fn ordered_sessions(list: &[Session]) -> Vec<Session> {
    let mut out: Vec<Session> = list.iter().rev().cloned().collect();
    out.sort_by_key(|s| state_rank(s.state));
    out
}

pub fn summary_pill(list: &[Session], quota: Quota, now: u64) -> (String, i32) {
    let waiting = list.iter().filter(|s| s.state == "onay bekliyor").count();
    let working = list.iter().any(|s| s.state == "çalışıyor");
    let dominant = dominant_percent(quota, now);
    let tier = quota_tier(dominant);
    let tone = if waiting > 0 {
        1
    } else if tier == 2 {
        2
    } else if tier == 1 {
        1
    } else if tier == 0 || working {
        0
    } else {
        -1
    };
    let sessions_part = if waiting > 0 {
        Some(format!("{waiting} onay"))
    } else if !list.is_empty() {
        Some(format!("{} ajan", list.len()))
    } else {
        None
    };
    let text = match (dominant, sessions_part) {
        (Some(pct), Some(part)) => format!("%{pct:.0} · {part}"),
        (Some(pct), None) => format!("Kota %{pct:.0}"),
        (None, Some(part)) => part,
        (None, None) => "Kota —".into(),
    };
    (text, tone)
}

/// What the island's pill says of [`summary_pill`]'s: what is left of the tighter window, in
/// words, beside the sessions.
pub fn left_pill(list: &[Session], quota: Quota, now: u64) -> (String, i32) {
    let (summary, tone) = summary_pill(list, quota, now);
    let Some(used) = dominant_percent(quota, now) else {
        return (summary, tone);
    };
    let left = limits::left(used);
    let text = match summary.split_once(" · ") {
        Some((_, sessions)) => format!("{left} · {sessions}"),
        None => left,
    };
    (text, tone)
}

/// "5 saat %23 · 7 gün %41" used of the windows that have not started over; empty when none.
pub fn quota_line(quota: Quota, now: u64) -> String {
    [("5 saat", quota.five_hour), ("7 gün", quota.seven_day)]
        .iter()
        .filter_map(|(name, window)| {
            let used = active_percent(*window, now)?;
            Some(format!("{name} %{used:.0}"))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[derive(Debug, Default)]
pub struct Sessions {
    /// The newest heard of last.
    pub list: Vec<Session>,
    pub quota: Quota,
    /// When the two windows of `quota` were last heard of, in Unix seconds.
    pub heard: [u64; 2],
    /// The limits beyond them.
    pub more: Vec<Limit>,
    /// How asking each [`limits::Provider`] went.
    pub asked: [Asked; 2],
    /// The newest turn that ended, until it is told.
    pub news: Option<News>,
}

impl Sessions {
    /// Takes in a hook's or the status line's input.
    pub fn hear(&mut self, input: &Value) {
        let _ = self.hear_changed(input);
    }

    /// [`Self::hear_at`] where the time does not count.
    pub fn hear_changed(&mut self, input: &Value) -> bool {
        self.hear_at(input, 0)
    }

    /// Takes in `input`, come at `now` in Unix seconds; says whether anything changed. A window
    /// that has started over by then neither stays nor comes in.
    pub fn hear_at(&mut self, input: &Value, now: u64) -> bool {
        let prev_quota = self.quota;
        let mut new = quota(input);
        if now > 0 {
            self.drop_over(now);
            new.five_hour =
                (new.five_hour).filter(|w| limits::runs(*w, now, limits::FIVE_HOURS, now));
            new.seven_day =
                (new.seven_day).filter(|w| limits::runs(*w, now, limits::SEVEN_DAYS, now));
        }
        self.quota = self.quota.merge(new);
        // One that an idle session still tells is no news of what is known better.
        for (heard, new, kept) in [
            (0, new.five_hour, self.quota.five_hour),
            (1, new.seven_day, self.quota.seven_day),
        ] {
            if let (Some(new), Some(kept)) = (new, kept)
                && new.used >= kept.used
                && new.resets_at.abs_diff(kept.resets_at) <= SAME_RESET
            {
                self.heard[heard] = now;
            }
        }
        let (Some(id), Some(cwd)) = (input["session_id"].as_str(), input["cwd"].as_str()) else {
            return self.quota != prev_quota;
        };
        let event = input["hook_event_name"].as_str();
        if event == Some("SessionEnd") {
            let removed = self
                .list
                .iter()
                .position(|s| s.id == id)
                .map(|i| self.list.remove(i))
                .is_some();
            return removed || self.quota != prev_quota;
        }
        let pos = self.list.iter().position(|s| s.id == id);
        let old_state = pos.map(|i| self.list[i].state);
        let state = match event {
            // The agent's own question waits for the user until PostToolUse.
            Some("PreToolUse") if input["tool_name"] == "AskUserQuestion" => "onay bekliyor",
            Some("UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "SubagentStart") => {
                "çalışıyor"
            }
            Some("PermissionRequest") => "onay bekliyor",
            Some("StopFailure") => "hata verdi",
            Some("Stop" | "Interrupt" | "SessionStart") => "boşta",
            // Its end tells nothing of the session: one in the background may outlast its turn.
            Some("SubagentStop") => old_state.unwrap_or("boşta"),
            Some("Notification") => match input["notification_type"].as_str() {
                Some("permission_prompt") => "onay bekliyor",
                Some("idle_prompt") if old_state != Some("hata verdi") => "boşta",
                _ => old_state.unwrap_or("boşta"),
            },
            _ => old_state.unwrap_or("boşta"),
        };
        let busy = |state| matches!(state, "çalışıyor" | "onay bekliyor");
        let old = pos.map(|i| &self.list[i]);
        let was_busy = old.is_some_and(|s| busy(s.state));
        let since = match old {
            // Antigravity tells of each call of its model, not of the turn alone.
            Some(old)
                if was_busy
                    && (event != Some("UserPromptSubmit") || id.starts_with("antigravity:")) =>
            {
                old.since
            }
            _ if busy(state) => now,
            _ => 0,
        };
        let step = match (input["step"].as_str(), old) {
            _ if !busy(state) || event == Some("UserPromptSubmit") => String::new(),
            (Some(step), _) => step.to_owned(),
            (None, Some(old)) => old.step.clone(),
            (None, None) => String::new(),
        };
        let long = since > 0 && now.saturating_sub(since) >= LONG_TURN;
        let new_plan = plan(input);
        let kind = match event {
            _ if new_plan.is_some() => Some(Kind::Plan),
            Some("StopFailure") if was_busy => Some(Kind::Failed),
            Some("Stop") if was_busy && long => Some(Kind::Done),
            _ => None,
        };
        if let Some(kind) = kind {
            self.news = Some(News {
                id: id.to_owned(),
                cwd: cwd.to_owned(),
                kind,
            });
        }
        let plan = match (new_plan, old) {
            (Some(plan), _) => plan,
            (None, Some(old)) if event != Some("UserPromptSubmit") => old.plan.clone(),
            _ => String::new(),
        };
        let next = Session {
            id: id.to_owned(),
            cwd: cwd.to_owned(),
            state,
            step,
            since,
            heard: now,
            place: Place::of(input).or(old.and_then(|old| old.place)),
            plan,
        };
        if let Some(i) = pos {
            let last = i + 1 == self.list.len();
            let old = std::mem::replace(&mut self.list[i], next);
            let now = &self.list[i];
            if last && (&old.cwd, old.state, &old.step) == (&now.cwd, now.state, &now.step) {
                return self.quota != prev_quota;
            }
            let session = self.list.remove(i);
            self.list.push(session);
        } else {
            self.list.push(next);
        }
        if self.list.len() > MAX_SESSIONS {
            self.list.remove(0);
        }
        true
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
        assert!(s.hear_changed(&event("UserPromptSubmit")));
        assert_eq!((s.list[0].project(), s.list[0].state), ("nyx", "çalışıyor"));
        assert!(!s.hear_changed(&event("Notification")));
        assert_eq!(s.list[0].state, "çalışıyor");
        assert!(s.hear_changed(&event("SessionEnd")));
        assert!(s.list.is_empty());
        assert!(!s.hear_changed(&event("SessionEnd")));
    }

    #[test]
    fn the_later_events_move_the_state() {
        let mut s = Sessions::default();
        for (event, kind, state) in [
            ("UserPromptSubmit", "", "çalışıyor"),
            ("PermissionRequest", "", "onay bekliyor"),
            ("PostToolUse", "", "çalışıyor"),
            ("Notification", "permission_prompt", "onay bekliyor"),
            ("Notification", "auth_success", "onay bekliyor"),
            ("SubagentStart", "", "çalışıyor"),
            ("StopFailure", "", "hata verdi"),
            ("SubagentStop", "", "hata verdi"),
            ("Notification", "idle_prompt", "hata verdi"),
            ("SubagentStart", "", "çalışıyor"),
            ("SubagentStop", "", "çalışıyor"),
            ("Notification", "idle_prompt", "boşta"),
        ] {
            s.hear(
                &json!({"session_id": "1", "cwd": "/p", "hook_event_name": event,
                "notification_type": kind}),
            );
            assert_eq!(s.list[0].state, state, "{event} {kind}");
        }
    }

    #[test]
    fn a_long_turn_that_ends_and_any_that_fails_is_news() {
        let mut s = Sessions::default();
        let mut hear = |event: &str, now: u64| {
            s.hear_at(
                &json!({"session_id": "1", "cwd": "/p", "hook_event_name": event}),
                now,
            );
            s.news.take().map(|news| news.kind)
        };
        hear("UserPromptSubmit", 1000);
        hear("PostToolUse", 1015);
        assert_eq!(hear("Stop", 1019), None, "a short one");
        hear("UserPromptSubmit", 1100);
        assert_eq!(hear("Stop", 1120), Some(Kind::Done));
        assert_eq!(hear("Stop", 1200), None, "told once");
        hear("UserPromptSubmit", 1300);
        assert_eq!(hear("Interrupt", 1400), None, "the user stopped it");
        hear("UserPromptSubmit", 1500);
        assert_eq!(hear("StopFailure", 1501), Some(Kind::Failed));
        assert_eq!(hear("StopFailure", 1502), None);
    }

    #[test]
    fn a_step_stays_for_its_turn() {
        let mut s = Sessions::default();
        let event = |name: &str, step: Option<&str>| json!({"session_id": "1", "cwd": "/p", "hook_event_name": name, "step": step});
        s.hear(&event("UserPromptSubmit", None));
        assert!(s.hear_changed(&event("PostToolUse", Some("okudu · a.rs"))));
        assert!(!s.hear_changed(&event("PostToolUse", Some("okudu · a.rs"))));
        s.hear(&event("PermissionRequest", None));
        assert_eq!(s.list[0].step, "okudu · a.rs");
        s.hear(&event("Stop", None));
        assert_eq!(s.list[0].step, "");
    }

    #[test]
    fn a_plan_is_news_and_stays_until_the_next_prompt() {
        let mut s = Sessions::default();
        let event = |name: &str| json!({"session_id": "1", "cwd": "/p", "hook_event_name": name});
        let mut asks = event("PermissionRequest");
        asks["tool_name"] = json!("ExitPlanMode");
        asks["tool_input"] = json!({"plan": "# Plan\n1. a\u{202e}b\n"});
        s.hear(&event("UserPromptSubmit"));
        s.hear(&asks);
        assert_eq!(s.news.take().unwrap().kind, Kind::Plan);
        assert_eq!(s.list[0].plan, "# Plan\n1. ab");
        assert_eq!(s.list[0].state, "onay bekliyor");
        s.hear(&event("Stop"));
        assert!(!s.list[0].plan.is_empty());
        s.hear(&event("UserPromptSubmit"));
        assert_eq!(s.list[0].plan, "");
        asks["tool_input"]["plan"] = json!("x".repeat(MAX_PLAN + 1));
        s.hear(&asks);
        assert_eq!(s.list[0].plan.chars().count(), MAX_PLAN + 1);
        s.news = None;
        // What another tool runs with is no plan.
        asks["tool_name"] = json!("Bash");
        s.hear(&event("UserPromptSubmit"));
        s.hear(&asks);
        assert_eq!((s.news.take(), s.list[0].plan.as_str()), (None, ""));
    }

    #[test]
    fn a_session_keeps_the_window_it_was_seen_in() {
        let mut s = Sessions::default();
        let mut event = json!({"session_id": "1", "cwd": "/p", "hook_event_name": "SessionStart",
            "place": {"window": 5, "process": 7}});
        s.hear(&event);
        event.as_object_mut().unwrap().remove("place");
        s.hear(&event);
        let place = Place {
            window: 5,
            process: 7,
        };
        assert_eq!(s.list[0].place, Some(place));
    }

    #[test]
    fn a_silent_session_leaves_unless_it_works_or_waits() {
        let session = |state, heard| Session {
            state,
            heard,
            ..Session::default()
        };
        let list = [
            session("boşta", 100),
            session("hata verdi", 100),
            session("çalışıyor", 100),
            session("onay bekliyor", 100),
            session("boşta", 2000),
            session("boşta", 0),
        ];
        assert_eq!(lively(&list, 100 + SILENT - 1).len(), 6);
        assert_eq!(lively(&list, 100 + SILENT).len(), 4);
        // One that works may be busy with a single long tool, but not for ever.
        assert_eq!(lively(&list, 100 + LOST).len(), 2);
    }

    #[test]
    fn a_session_waits_until_the_tool_it_asked_for_has_run() {
        let mut s = Sessions::default();
        let event = |name, tool| json!({"session_id": "1", "cwd": "nyx", "hook_event_name": name, "tool_name": tool});
        for (asks, tool) in [
            ("PreToolUse", "AskUserQuestion"),
            ("PermissionRequest", "Bash"),
        ] {
            s.hear(&event(asks, tool));
            assert_eq!(s.list[0].state, "onay bekliyor");
            s.hear(&event("PostToolUse", tool));
            assert_eq!(s.list[0].state, "çalışıyor");
        }
    }

    #[test]
    fn the_quota_is_kept_until_it_starts_over() {
        let mut s = Sessions::default();
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 23.4, "resets_at": 100}}}));
        s.hear(&json!({}));
        assert_eq!(quota_line(s.quota, 50), "5 saat %23");
        assert_eq!(quota_line(s.quota, 100), "");
    }

    #[test]
    fn a_window_that_is_over_neither_stays_nor_comes_in() {
        const NOW: u64 = 1_800_000_000;
        let mut s = Sessions::default();
        let told = |used: f64, resets_at: u64| json!({"rate_limits": {"five_hour": {"used_percentage": used, "resets_at": resets_at}}});
        assert!(s.hear_at(&told(80.0, NOW + 600), NOW));
        assert_eq!(s.heard, [NOW, 0]);
        // The same window a second apart is one, and an idle session's old number no news.
        assert!(!s.hear_at(&told(70.0, NOW + 601), NOW + 60));
        assert_eq!(s.heard, [NOW, 0]);
        assert!(!s.hear_at(&told(80.0, NOW + 599), NOW + 60));
        assert_eq!(s.heard, [NOW + 60, 0]);
        assert!(!s.hear_at(&told(95.0, NOW + 300), NOW + 90));
        assert_eq!(s.heard, [NOW + 60, 0]);
        // Over, and then told once more by a session that has not heard.
        assert!(s.hear_at(&json!({}), NOW + 600));
        assert!(!s.hear_at(&told(80.0, NOW + 600), NOW + 601));
        assert_eq!(s.quota, Quota::default());
        // No five hours end in a month.
        assert!(!s.hear_at(&told(1.0, NOW + 30 * 86_400), NOW));
        assert_eq!(s.quota, Quota::default());
    }

    #[test]
    fn the_pill_tells_what_is_left() {
        let quota = Quota {
            five_hour: Some(Window {
                used: 23.0,
                resets_at: 200,
            }),
            seven_day: Some(Window {
                used: 82.0,
                resets_at: 900,
            }),
        };
        let one = [Session {
            id: "1".into(),
            cwd: "nyx".into(),
            state: "boşta",
            ..Session::default()
        }];
        assert_eq!(
            left_pill(&one, quota, 100),
            ("%18 kaldı · 1 ajan".into(), 2)
        );
        assert_eq!(left_pill(&[], quota, 100), ("%18 kaldı".into(), 2));
        assert_eq!(left_pill(&one, quota, 900), ("1 ajan".into(), -1));
        assert_eq!(left_pill(&[], quota, 900), ("Kota —".into(), -1));
    }

    #[test]
    fn partial_quota_updates_preserve_the_other_window() {
        let mut s = Sessions::default();
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 25.0, "resets_at": 200}}}));
        s.hear(&json!({"rate_limits": {"seven_day": {"used_percentage": 60.0, "resets_at": 900}}}));
        assert_eq!(
            s.quota,
            Quota {
                five_hour: Some(Window {
                    used: 25.0,
                    resets_at: 200,
                }),
                seven_day: Some(Window {
                    used: 60.0,
                    resets_at: 900,
                }),
            }
        );
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 31.0, "resets_at": 200}}}));
        assert_eq!(
            s.quota.seven_day,
            Some(Window {
                used: 60.0,
                resets_at: 900,
            })
        );
    }

    #[test]
    fn older_reset_epoch_is_rejected_and_same_epoch_is_monotonic() {
        let mut s = Sessions::default();
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 45.0, "resets_at": 500}}}));
        assert!(!s.hear_changed(
            &json!({"rate_limits": {"five_hour": {"used_percentage": 90.0, "resets_at": 400}}})
        ));
        assert_eq!(
            s.quota.five_hour,
            Some(Window {
                used: 45.0,
                resets_at: 500,
            })
        );
        assert!(!s.hear_changed(
            &json!({"rate_limits": {"five_hour": {"used_percentage": 20.0, "resets_at": 500}}})
        ));
        assert_eq!(
            s.quota.five_hour,
            Some(Window {
                used: 45.0,
                resets_at: 500,
            })
        );
        assert!(s.hear_changed(
            &json!({"rate_limits": {"five_hour": {"used_percentage": 52.0, "resets_at": 500}}})
        ));
        assert_eq!(
            s.quota.five_hour,
            Some(Window {
                used: 52.0,
                resets_at: 500,
            })
        );
        assert!(!s.hear_changed(&json!({"rate_limits": {"five_hour": {"used_percentage": 80.0}}})));
        assert_eq!(
            s.quota.five_hour,
            Some(Window {
                used: 52.0,
                resets_at: 500,
            })
        );
    }

    #[test]
    fn newer_reset_epoch_rolls_over_to_lower_usage_and_upgrades_untimed() {
        let mut s = Sessions::default();
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 30.0}}}));
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 12.0}}}));
        assert_eq!(
            s.quota.five_hour,
            Some(Window {
                used: 30.0,
                resets_at: 0,
            })
        );
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 88.0, "resets_at": 500}}}));
        assert_eq!(
            s.quota.five_hour,
            Some(Window {
                used: 88.0,
                resets_at: 500,
            })
        );
        s.hear(&json!({"rate_limits": {"five_hour": {"used_percentage": 4.0, "resets_at": 1000}}}));
        assert_eq!(
            s.quota.five_hour,
            Some(Window {
                used: 4.0,
                resets_at: 1000,
            })
        );
    }

    #[test]
    fn invalid_quota_inputs_are_rejected_and_overlimit_clamps_to_hundred() {
        let parsed = serde_json::from_str::<Value>(
            r#"{"rate_limits":{"five_hour":{"used_percentage":135.0,"resets_at":600}}}"#,
        )
        .ok()
        .map(|v| quota(&v));
        assert_eq!(
            parsed,
            Some(Quota {
                five_hour: Some(Window {
                    used: 100.0,
                    resets_at: 600,
                }),
                seven_day: None,
            })
        );
        for bad in [
            json!({"rate_limits": {"five_hour": {"used_percentage": -0.1, "resets_at": 600}}}),
            json!({"rate_limits": {"five_hour": {"used_percentage": 200.1, "resets_at": 600}}}),
            json!({"rate_limits": {"five_hour": {"used_percentage": "40", "resets_at": 600}}}),
            json!({"rate_limits": {"five_hour": {"used_percentage": null, "resets_at": 600}}}),
            json!({"rate_limits": {"five_hour": {"used_percentage": 40.0, "resets_at": -5}}}),
            json!({"rate_limits": {"five_hour": {"used_percentage": 40.0, "resets_at": 1_735_245_307_000_u64}}}),
        ] {
            assert_eq!(quota(&bad), Quota::default(), "{bad}");
        }
        assert_eq!(quota_tier(Some(f64::NAN)), -1);
        assert_eq!(quota_tier(Some(f64::INFINITY)), -1);
    }

    #[test]
    fn reset_countdown_tiers_and_session_ordering_match_display_rules() {
        assert_eq!(reset_text(0, 1_000), "—");
        assert_eq!(reset_text(1_000, 1_000), "—");
        assert_eq!(reset_text(950, 1_000), "—");
        assert_eq!(reset_text(1_045, 1_000), "<1 dk");
        assert_eq!(reset_text(1_000 + 42 * 60 + 19, 1_000), "42 dk");
        assert_eq!(reset_text(1_000 + 2 * 3600, 1_000), "2 sa");
        assert_eq!(
            reset_text(1_000 + 2 * 3600 + 14 * 60 + 9, 1_000),
            "2 sa 14 dk"
        );
        assert_eq!(reset_text(1_000 + 3 * 86_400, 1_000), "3 gün");
        assert_eq!(
            reset_text(1_000 + 3 * 86_400 + 4 * 3600 + 120, 1_000),
            "3 gün 4 sa"
        );

        assert_eq!(quota_tier(None), -1);
        assert_eq!(quota_tier(Some(0.0)), 0);
        assert_eq!(quota_tier(Some(49.9)), 0);
        assert_eq!(quota_tier(Some(50.0)), 1);
        assert_eq!(quota_tier(Some(79.9)), 1);
        assert_eq!(quota_tier(Some(80.0)), 2);
        assert_eq!(quota_tier(Some(100.0)), 2);

        let q = Quota {
            five_hour: Some(Window {
                used: 35.0,
                resets_at: 2_000,
            }),
            seven_day: Some(Window {
                used: 82.0,
                resets_at: 5_000,
            }),
        };
        assert_eq!(dominant_percent(q, 1_500), Some(82.0));
        assert_eq!(dominant_percent(q, 5_000), None);

        let sessions = vec![
            Session {
                id: "1".into(),
                cwd: r"C:\work\old-idle".into(),
                state: "boşta",
                ..Session::default()
            },
            Session {
                id: "2".into(),
                cwd: r"C:\work\old-wait".into(),
                state: "onay bekliyor",
                ..Session::default()
            },
            Session {
                id: "3".into(),
                cwd: r"C:\work\run-a".into(),
                state: "çalışıyor",
                ..Session::default()
            },
            Session {
                id: "4".into(),
                cwd: r"C:\work\new-wait".into(),
                state: "onay bekliyor",
                ..Session::default()
            },
            Session {
                id: "5".into(),
                cwd: r"C:\work\new-idle".into(),
                state: "boşta",
                ..Session::default()
            },
        ];
        let ordered = ordered_sessions(&sessions);
        let names: Vec<&str> = ordered.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(names, vec!["4", "2", "3", "5", "1"]);
        assert_eq!(
            summary_pill(&sessions, q, 1_500),
            ("%82 · 2 onay".into(), 1)
        );
        assert_eq!(
            summary_pill(&sessions[..1], q, 1_500),
            ("%82 · 1 ajan".into(), 2)
        );
        assert_eq!(
            summary_pill(&[], Quota::default(), 1_500),
            ("Kota —".into(), -1)
        );
    }
}
