//! What a screen reader gets of the island: Slint paints its window as a plain picture, so this is
//! a small UI Automation provider with the window's name and a text of what it shows. It offers no
//! pattern at all: nothing here can press a button, least of all an approval.

use std::sync::{Arc, Mutex};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::Variant::VARIANT,
        UI::Accessibility::{
            IRawElementProviderSimple, IRawElementProviderSimple_Impl, NotificationKind_Other,
            NotificationProcessing_All, NotificationProcessing_MostRecent, ProviderOptions,
            ProviderOptions_ServerSideProvider, UIA_ControlTypePropertyId,
            UIA_FullDescriptionPropertyId, UIA_HelpTextPropertyId, UIA_NamePropertyId,
            UIA_PATTERN_ID, UIA_PROPERTY_ID, UIA_PaneControlTypeId, UiaClientsAreListening,
            UiaDisconnectProvider, UiaHostProviderFromHwnd, UiaRaiseNotificationEvent,
            UiaReturnRawElementProvider,
        },
    },
    core::{BSTR, Error, IUnknown, Result, implement},
};

use super::hover::IslandState;

/// The island's state, as far as a screen reader is told of it.
#[derive(Clone, Copy, Debug)]
pub struct State<'a> {
    pub view: IslandState,
    /// Nyx listens, thinks or answers, with `line` to show for it.
    pub busy: bool,
    pub line: &'a str,
    /// A track is there, whether or not the view shows it.
    pub media: bool,
    pub title: &'a str,
    pub artist: &'a str,
    pub playing: bool,
    /// 1 the light's brightness, 2 a device's battery, 3 and 4 an agent's turn that ended or
    /// failed, else the volume.
    pub hud_kind: i32,
    /// The device, or the agent's project.
    pub hud_name: &'a str,
    pub hud_level: i32,
    pub hud_muted: bool,
    /// The screenshot whose picture shows went to the clipboard.
    pub shot_copied: bool,
    pub ask_title: &'a str,
    pub ask_text: &'a str,
    pub countdown: bool,
    /// The keyboard's button on the sheet: 0 "İptal".
    pub focus: i32,
}

/// What the island shows now, part by part.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parts {
    /// The sheet's title with what it asks, and its chosen button.
    sheet: Option<(String, &'static str)>,
    pill: Option<String>,
    hud: Option<String>,
    track: Option<String>,
    no_track: bool,
}

impl Parts {
    pub fn of(state: &State) -> Self {
        let mut parts = Self {
            no_track: !state.media,
            ..Default::default()
        };
        let track = || {
            state.media.then(|| {
                let plays = if state.playing {
                    "Çalıyor"
                } else {
                    "Duraklatıldı"
                };
                if state.artist.is_empty() {
                    format!("{plays}: {}", state.title)
                } else {
                    format!("{plays}: {}, {}", state.title, state.artist)
                }
            })
        };
        let pill = || (state.busy && !state.line.is_empty()).then(|| state.line.to_owned());
        match state.view {
            IslandState::Sheet => {
                let title = if state.countdown {
                    "KÜBRA · GERİ SAYIM"
                } else {
                    state.ask_title
                };
                let button = if state.focus == 1 && !state.countdown {
                    "Seçili: Onayla"
                } else {
                    "Seçili: İptal"
                };
                parts.sheet = Some((format!("{title}. {}", state.ask_text), button));
            }
            IslandState::Live => parts.pill = pill(),
            IslandState::Shot => {
                let done = if state.shot_copied {
                    "Ekran görüntüsü panoda"
                } else {
                    "Ekran görüntüsü panoya konamadı"
                };
                parts.pill = Some(done.to_owned());
            }
            IslandState::Hud => {
                let what = match state.hud_kind {
                    1 => "Parlaklık",
                    2 => "Bağlanan cihazın pili",
                    _ => "Ses",
                };
                parts.hud = Some(if state.hud_kind == 3 {
                    format!("{} bitti", state.hud_name)
                } else if state.hud_kind == 4 {
                    format!("{} hata verdi", state.hud_name)
                } else if state.hud_kind == 0 && state.hud_muted {
                    format!("{what} kapalı")
                } else {
                    format!("{what} %{}", state.hud_level)
                });
            }
            IslandState::Panel => {
                parts.pill = pill();
                parts.track = track();
            }
            IslandState::Peek | IslandState::Compact | IslandState::Music => parts.track = track(),
            _ => {}
        }
        parts
    }

    /// All of it, as the window's description.
    pub fn text(&self) -> String {
        let sheet = self
            .sheet
            .as_ref()
            .map(|(ask, button)| format!("{ask}\n{button}"));
        [&sheet, &self.pill, &self.hud, &self.track]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// What a screen reader was last told, so it hears each thing once.
#[derive(Debug, Default)]
pub struct Told {
    sheet: Option<(String, &'static str)>,
    pill: Option<String>,
    track: Option<String>,
    /// The level of a HUD that still shows: it is said when the pill goes, not at every step.
    hud: Option<String>,
    /// The last news only goes on from the one before, so it must not cut it off.
    more: bool,
}

/// What `line` adds after `before`, when it is that line grown by whole words.
fn added<'a>(line: &'a str, before: &str) -> Option<&'a str> {
    let before = bare(before);
    if before.is_empty() || !bare(line).starts_with(&before) {
        return None;
    }
    let mut letters = line.char_indices().filter(|(_, c)| c.is_alphanumeric());
    let (at, last) = letters.nth(before.chars().count() - 1)?;
    let rest = &line[at + last.len_utf8()..];
    (!rest.starts_with(char::is_alphanumeric))
        .then(|| rest.trim_start_matches(|c: char| !c.is_alphanumeric()))
}

/// Letters and digits only, so how the sentences were cut and joined does not matter.
pub fn bare(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

impl Told {
    /// What is new in `now`, to be said; `aloud` is what Nyx's own voice says, [`bare`].
    pub fn news(&mut self, now: &Parts, aloud: &str) -> Option<String> {
        let mut news = Vec::new();
        let mut more = false;
        if let Some((ask, button)) = &now.sheet
            && now.sheet != self.sheet
        {
            if self.sheet.as_ref().is_some_and(|(before, _)| before == ask) {
                news.push((*button).to_owned());
            } else {
                news.push(format!("{ask}\n{button}"));
            }
        }
        self.sheet.clone_from(&now.sheet);
        if let Some(line) = &now.pill
            && now.pill != self.pill
            && !aloud.contains(&bare(line))
        {
            match self.pill.as_deref().and_then(|before| added(line, before)) {
                Some("") => {}
                Some(rest) => {
                    more = news.is_empty();
                    news.push(rest.to_owned());
                }
                None => news.push(line.clone()),
            }
        }
        self.pill.clone_from(&now.pill);
        if now.hud.is_some() {
            self.hud.clone_from(&now.hud);
        } else if let Some(hud) = self.hud.take()
            && now.sheet.is_none()
            && now.pill.is_none()
        {
            news.push(hud);
        }
        if now.track.is_some() {
            if now.track != self.track {
                news.extend(now.track.clone());
            }
            self.track.clone_from(&now.track);
        } else if now.no_track {
            self.track = None;
        }
        self.more = more && news.len() == 1;
        (!news.is_empty()).then(|| news.join("\n"))
    }
}

/// The provider COM calls, on a thread of its own: it only ever reads the snapshot.
#[implement(IRawElementProviderSimple)]
struct Provider {
    hwnd: isize,
    text: Arc<Mutex<String>>,
}

impl IRawElementProviderSimple_Impl for Provider_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<IUnknown> {
        // Success with no pattern.
        Err(Error::empty())
    }

    #[allow(non_upper_case_globals)]
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        Ok(match id {
            UIA_NamePropertyId => VARIANT::from("Nyx"),
            UIA_ControlTypePropertyId => VARIANT::from(UIA_PaneControlTypeId.0),
            UIA_HelpTextPropertyId | UIA_FullDescriptionPropertyId => {
                let text = self.text.lock().unwrap_or_else(|e| e.into_inner());
                VARIANT::from(text.as_str())
            }
            _ => VARIANT::default(),
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        // SAFETY: a window that is gone only fails.
        unsafe { UiaHostProviderFromHwnd(HWND(self.hwnd as *mut _)) }
    }
}

/// A window's provider and what it was told; dropping it disconnects the provider.
pub struct Access {
    hwnd: HWND,
    provider: IRawElementProviderSimple,
    text: Arc<Mutex<String>>,
    told: std::cell::RefCell<Told>,
}

impl Access {
    pub fn new(hwnd: HWND) -> Self {
        let text = Arc::new(Mutex::new(String::new()));
        let provider = Provider {
            hwnd: hwnd.0 as isize,
            text: text.clone(),
        }
        .into();
        Self {
            hwnd,
            provider,
            text,
            told: Default::default(),
        }
    }

    /// The answer to `WM_GETOBJECT` for the window's root.
    pub fn object(&self, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: the arguments come straight from the system, for this window.
        unsafe { UiaReturnRawElementProvider(self.hwnd, wparam, lparam, &self.provider) }
    }

    /// The pill's line counts as not told yet.
    pub fn forget_line(&self) {
        self.told.borrow_mut().pill = None;
    }

    /// Takes what the island shows now, and has a listening screen reader say what is new.
    pub fn tell(&self, now: &Parts, aloud: &str) {
        *self.text.lock().unwrap_or_else(|e| e.into_inner()) = now.text();
        let mut told = self.told.borrow_mut();
        let news = told.news(now, aloud);
        let processing = if told.more {
            NotificationProcessing_All
        } else {
            NotificationProcessing_MostRecent
        };
        // Raising may let other messages in, and another telling with them.
        drop(told);
        let Some(news) = news else {
            return;
        };
        // SAFETY: no arguments.
        if unsafe { UiaClientsAreListening() }.as_bool() {
            // Fails on Windows before 10 1709, where the text can still be read.
            // SAFETY: a live provider and two live strings.
            let _ = unsafe {
                UiaRaiseNotificationEvent(
                    &self.provider,
                    NotificationKind_Other,
                    processing,
                    &BSTR::from(news),
                    &BSTR::from("nyx.island"),
                )
            };
        }
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        // Both only fail when no client ever asked. SAFETY: the window still lives.
        unsafe {
            UiaReturnRawElementProvider(self.hwnd, WPARAM(0), LPARAM(0), None);
            let _ = UiaDisconnectProvider(&self.provider);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: State = State {
        view: IslandState::Notch,
        busy: false,
        line: "",
        media: false,
        title: "",
        artist: "",
        playing: false,
        hud_kind: 0,
        hud_name: "",
        hud_level: 0,
        hud_muted: false,
        shot_copied: true,
        ask_title: "",
        ask_text: "",
        countdown: false,
        focus: 0,
    };

    fn text(state: State) -> String {
        Parts::of(&state).text()
    }

    fn pill(line: &str) -> State<'_> {
        State {
            view: IslandState::Live,
            busy: true,
            line,
            ..IDLE
        }
    }

    const PLAYING: State = State {
        view: IslandState::Music,
        media: true,
        title: "Gece",
        artist: "Ay",
        playing: true,
        ..IDLE
    };

    #[test]
    fn each_state_has_its_text() {
        assert_eq!(text(IDLE), "");
        for line in ["Dinliyorum…", "Düşünüyorum…", "Saat üç."] {
            assert_eq!(text(pill(line)), line);
        }
        assert_eq!(text(PLAYING), "Çalıyor: Gece, Ay");
        let paused = State {
            playing: false,
            artist: "",
            ..PLAYING
        };
        assert_eq!(text(paused), "Duraklatıldı: Gece");
        let hud = State {
            view: IslandState::Hud,
            hud_level: 40,
            ..IDLE
        };
        assert_eq!(text(hud), "Ses %40");
        let muted = State {
            hud_muted: true,
            ..hud
        };
        assert_eq!(text(muted), "Ses kapalı");
        let light = State {
            hud_kind: 1,
            ..muted
        };
        assert_eq!(text(light), "Parlaklık %40");
        for (hud_kind, says) in [(3, "nyx bitti"), (4, "nyx hata verdi")] {
            let hud_name = "nyx";
            assert_eq!(
                text(State {
                    hud_kind,
                    hud_name,
                    ..hud
                }),
                says
            );
        }
        let sheet = State {
            view: IslandState::Sheet,
            ask_title: "EKRAN · ONAY",
            ask_text: "Gönder'e basayım mı?",
            ..IDLE
        };
        assert_eq!(
            text(sheet),
            "EKRAN · ONAY. Gönder'e basayım mı?\nSeçili: İptal"
        );
        let yes = State { focus: 1, ..sheet };
        assert!(text(yes).ends_with("Seçili: Onayla"));
        let countdown = State {
            countdown: true,
            ..yes
        };
        assert_eq!(
            text(countdown),
            "KÜBRA · GERİ SAYIM. Gönder'e basayım mı?\nSeçili: İptal"
        );
    }

    #[test]
    fn what_the_island_does_not_show_is_not_read() {
        // A line kept from before, a sheet's words after it closed and a track under the pill.
        let gone = State {
            line: "gizli",
            ask_text: "gizli",
            view: IslandState::Notch,
            ..PLAYING
        };
        assert_eq!(text(gone), "");
        let idle_panel = State {
            view: IslandState::Panel,
            line: "gizli",
            ..PLAYING
        };
        assert_eq!(text(idle_panel), "Çalıyor: Gece, Ay");
        let covered_by_pill = State {
            view: IslandState::Live,
            busy: true,
            line: "Tamam.",
            ..PLAYING
        };
        assert_eq!(text(covered_by_pill), "Tamam.");
    }

    #[test]
    fn a_line_is_said_once_however_often_it_is_looked_at() {
        let mut told = Told::default();
        let line = Parts::of(&pill("Yarın yağmur var."));
        assert_eq!(told.news(&line, "").as_deref(), Some("Yarın yağmur var."));
        // The typing effect, the growing pill and the pulse change nothing that matters.
        for _ in 0..50 {
            assert_eq!(told.news(&line, ""), None);
        }
        assert_eq!(told.news(&Parts::of(&IDLE), ""), None);
        assert!(
            told.news(&line, "").is_some(),
            "said again when it comes again"
        );
    }

    #[test]
    fn a_streamed_answer_is_said_only_where_it_grew() {
        let mut told = Told::default();
        let mut news = |line| {
            let news = told.news(&Parts::of(&pill(line)), "");
            (news, told.more)
        };
        let said = |text: &str, more| (Some(text.to_owned()), more);
        assert_eq!(news("Saat üç."), said("Saat üç.", false));
        assert_eq!(news("Saat üç. Hava güzel."), said("Hava güzel.", true));
        assert_eq!(news("Saat üç.\nHava güzel!"), (None, false));
        assert_eq!(news("Saat 1"), said("Saat 1", false));
        assert_eq!(news("Saat 10"), said("Saat 10", false), "no half words");
    }

    #[test]
    fn what_her_voice_says_is_not_said_twice() {
        let mut told = Told::default();
        let aloud = bare("Saat üç. Hava güzel.");
        assert_eq!(told.news(&Parts::of(&pill("Saat üç.")), &aloud), None);
        assert_eq!(
            told.news(&Parts::of(&pill("Saat üç. Hava güzel.")), &aloud),
            None
        );
        assert!(
            told.news(&Parts::of(&pill("Dinliyorum…")), &aloud)
                .is_some()
        );
    }

    #[test]
    fn a_volume_change_is_said_when_it_is_done_and_the_track_not_again() {
        let mut told = Told::default();
        let music = Parts::of(&PLAYING);
        assert_eq!(told.news(&music, "").as_deref(), Some("Çalıyor: Gece, Ay"));
        for level in [10, 12, 14] {
            let hud = State {
                view: IslandState::Hud,
                hud_level: level,
                ..PLAYING
            };
            assert_eq!(told.news(&Parts::of(&hud), ""), None);
        }
        assert_eq!(told.news(&music, "").as_deref(), Some("Ses %14"));
        let paused = State {
            playing: false,
            ..PLAYING
        };
        assert_eq!(
            told.news(&Parts::of(&paused), "").as_deref(),
            Some("Duraklatıldı: Gece, Ay")
        );
    }

    #[test]
    fn a_new_button_on_the_same_sheet_says_only_the_button() {
        let mut told = Told::default();
        let sheet = State {
            view: IslandState::Sheet,
            ask_title: "ARAÇ · ONAY",
            ask_text: "Sil?",
            ..IDLE
        };
        assert!(told.news(&Parts::of(&sheet), "").is_some());
        assert_eq!(
            told.news(&Parts::of(&State { focus: 1, ..sheet }), "")
                .as_deref(),
            Some("Seçili: Onayla")
        );
    }
}
