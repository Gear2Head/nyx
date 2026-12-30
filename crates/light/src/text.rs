//! Every sentence that depends on state. Plain functions, so they are testable.

use lantern_audio::{Levels, Status};
use lantern_core::{
    action::{GradientStyle, LightAction},
    ble::Radio,
    engine::{ApplyOutcome, DeviceStatus, EngineError, LinkState, OverlaySource, Snapshot},
    schedule::Schedule,
};
use lantern_game::{CaptureState, GameConfig, GameStatus, HealthSource, Reaction, valorant::Look};

pub const STYLES: [(GradientStyle, &str); 13] = [
    (GradientStyle::Loop, "Döngü"),
    (GradientStyle::Breathe, "Nefes"),
    (GradientStyle::Candle, "Mum"),
    (GradientStyle::Fire, "Ateş"),
    (GradientStyle::Ocean, "Okyanus"),
    (GradientStyle::Storm, "Fırtına"),
    (GradientStyle::Zen, "4-7-8 nefes"),
    (GradientStyle::Rainbow, "Gökkuşağı"),
    (GradientStyle::Pulse, "Nabız"),
    (GradientStyle::Strobe, "Çakar"),
    (GradientStyle::Aurora, "Kutup ışığı"),
    (GradientStyle::Plasma, "Plazma"),
    (GradientStyle::Twinkle, "Pırıltı"),
];

/// What the animation at `index` of the Light page is called.
pub fn style_name(index: i32) -> Option<&'static str> {
    let index = usize::try_from(index).ok()?;
    STYLES.get(index).map(|(_, name)| *name)
}

/// The animation after the one at `index`. One that flashes is left out, because whoever goes
/// through them all did not ask for it.
pub fn next_style(index: i32) -> i32 {
    let count = STYLES.len() as i32;
    let after = (1..=count).map(|by| (index + by).rem_euclid(count));
    after
        .into_iter()
        .find(|&next| STYLES[next as usize].0 != GradientStyle::Strobe)
        .unwrap_or(0)
}

/// In the order of the Game page: name and one-line description.
pub const REACTIONS: [(Reaction, &str, &str); 13] = [
    (
        Reaction::LowHealth,
        "Can düşük",
        "Can azaldıkça renk derinleşir",
    ),
    (
        Reaction::Heartbeat,
        "Kalp atışı",
        "Düşük can sınırının yarısında: önce adrenalin, sonra yavaşlar",
    ),
    (Reaction::Damage, "Hasar", "Vurulunca kısa bir parlama"),
    (Reaction::Heal, "İyileşme", "Can artınca yumuşak bir geçiş"),
    (
        Reaction::Achievement,
        "Başarım",
        "Başarım açılınca parlar ve söner",
    ),
    (
        Reaction::Flash,
        "Flaş bombası",
        "Gözün kamaştığı kadar parlar (CS2)",
    ),
    (Reaction::Bomb, "Bomba", "Kurulunca hızlanan nabız (CS2)"),
    (
        Reaction::RoundWin,
        "Raunt kazanıldı",
        "Raunt sonunda kısa bir renk (CS2, Valorant)",
    ),
    (
        Reaction::RoundLoss,
        "Raunt kaybedildi",
        "Raunt sonunda kısa bir renk (CS2, Valorant)",
    ),
    (
        Reaction::Kill,
        "Öldürme",
        "Her öldürmede kısa bir parlama (CS2, Valorant)",
    ),
    (
        Reaction::Ultimate,
        "Ulti hazır",
        "Dolunca bir kez yumuşakça parlar (Valorant)",
    ),
    (Reaction::Death, "Ölüm", "Işık birkaç saniye kararır"),
    (
        Reaction::Ambient,
        "Ekran rengi",
        "Işık ekrana hâkim olan rengi izler",
    ),
];

pub fn reaction_name(reaction: Reaction) -> &'static str {
    REACTIONS
        .iter()
        .find(|(r, ..)| *r == reaction)
        .map_or("", |(_, name, _)| name)
}

pub fn radio(radio: Radio) -> &'static str {
    match radio {
        Radio::Unknown => "",
        Radio::Ready => "Bluetooth açık.",
        Radio::Off => "Bluetooth kapalı. Windows ayarlarından aç.",
        Radio::NoAdapter => "Bu bilgisayarda Bluetooth LE yok. Bir Bluetooth adaptörü tak.",
        Radio::AccessDenied => {
            "Windows Bluetooth izni vermedi. Ayarlar, Gizlilik ve güvenlik, Radyolar bölümünden izin ver."
        }
    }
}

/// Link and scan errors arrive as fixed English texts or as Windows messages.
pub fn link_error(raw: &str) -> String {
    match raw {
        "Bluetooth is off" => radio(Radio::Off),
        "no Bluetooth LE adapter" => radio(Radio::NoAdapter),
        "Bluetooth access denied" => radio(Radio::AccessDenied),
        "Bluetooth is not available" => {
            "Bluetooth kullanılamıyor. Windows ayarlarından kontrol et."
        }
        "device unreachable" | "link lost" | "timed out" | "write timed out" | "not found"
        | "not connected" => "Işığa ulaşılamıyor. Fişini ve uzaklığını kontrol et.",
        "device access denied" => {
            "Işık başka bir uygulamaya bağlı. Telefondaki ışık uygulamasını kapat."
        }
        "unsupported device name" | "required write characteristic is missing" => {
            "Bu kumanda modeli desteklenmiyor."
        }
        "the device list is full" => "Işık listesi dolu. Kullanmadığın bir ışığı unut.",
        _ => {
            return format!("Bağlantı hatası: {raw}. Işığın fişini çekip tak, sonra yeniden dene.");
        }
    }
    .into()
}

pub fn engine_error(error: &EngineError) -> String {
    match error {
        EngineError::Busy => "Çok fazla komut birikti. Birkaç saniye sonra yeniden dene.".into(),
        EngineError::Stopped => "Işık denetimi durdu. Uygulamadan çıkıp yeniden aç.".into(),
        EngineError::Invalid("name must be 1 to 256 bytes" | "name is too long") => {
            "Ad boş veya çok uzun. Daha kısa bir ad yaz.".into()
        }
        EngineError::Invalid("too many entries") => "Liste dolu. Önce bir kaydı sil.".into(),
        EngineError::Invalid(text) => format!("Bu değer kullanılamıyor: {text}."),
    }
}

/// Names one entry of the list returned by `Store::open`.
pub fn store_problem(raw: &str) -> String {
    let (place, reason) = raw.split_once(": ").unwrap_or((raw, ""));
    if place == "old settings" {
        return "Eski uygulamanın ayarları okunamadı, aktarılmadı.".into();
    }
    if place == "settings" {
        return format!("Dosya bozuk olduğu için varsayılan ayarlar açıldı ({reason}).");
    }
    let (kind, number) = place.split_once(' ').unwrap_or((place, ""));
    let kind = match kind {
        "devices" => "Işık kaydı",
        "scenes" => "Sahne kaydı",
        "schedules" => "Zamanlama kaydı",
        "light" => "Son ışık durumu",
        "game" => "Oyun ayarları",
        "audio" => "Müzik ayarları",
        other => other,
    };
    let gap = if number.is_empty() { "" } else { " " };
    format!("{kind}{gap}{number} okunamadı, atlandı ({reason}).")
}

pub fn device_name(d: &DeviceStatus) -> &str {
    d.alias.as_deref().unwrap_or(&d.name)
}

pub fn device_state(d: &DeviceStatus) -> String {
    let error = || d.error.as_deref().map(link_error);
    match d.state {
        LinkState::Ready => match &d.firmware {
            Some(firmware) => format!("Bağlı, {firmware}"),
            None => "Bağlı".into(),
        },
        LinkState::Connecting => "Bağlanıyor".into(),
        LinkState::Reconnecting => match error() {
            Some(e) => format!("Yeniden deneniyor. {e}"),
            None => "Yeniden bağlanıyor".into(),
        },
        LinkState::Idle => "Bağlı değil".into(),
        LinkState::Unsupported => error().unwrap_or_else(|| "Desteklenmiyor".into()),
    }
}

pub fn look(action: Option<&LightAction>) -> String {
    match action {
        Some(LightAction::Color { color }) => format!("renk {}", color.hex()),
        Some(LightAction::White { kelvin }) => format!("beyaz {kelvin} K"),
        Some(LightAction::Effect { effect, .. }) => format!("kumanda efekti: {}", effect.name),
        Some(LightAction::Gradient { style, .. }) => {
            let name = STYLES.iter().find(|(s, _)| s == style).map_or("", |s| s.1);
            format!("animasyon: {name}")
        }
        Some(LightAction::Fade { .. }) => "yavaş geçiş".into(),
        _ => "rengi bilinmiyor, bir renk seç".into(),
    }
}

/// What the chosen Valorant light does, next to the choice.
pub fn valorant(look: Look, screen_color: bool) -> &'static str {
    match look {
        Look::Screen if screen_color => "Işık ekranın rengini izler. Tepkiler üstünde parlar.",
        Look::Screen => "Ekran rengi aşağıda kapalı, ışık değişmez.",
        Look::Agent => "Ajanın renkleri yavaşça akar, karanlık sahnede kısılır.",
        Look::Combat => "Sakin ve loş. Can azaldıkça ısınır, tepkiler öne çıkar.",
    }
}

/// The line under the strip: which light, and what it does right now. `own_look` tells that a
/// Valorant light takes the place of the screen colour.
pub fn status(
    snap: &Snapshot,
    reaction: Option<Reaction>,
    own_look: bool,
    wire_test: bool,
) -> String {
    let ready: Vec<_> = snap
        .devices
        .iter()
        .filter(|d| d.state == LinkState::Ready)
        .collect();
    let doing = doing(snap, reaction, own_look, wire_test);
    match ready[..] {
        [] => {}
        [one] => return format!("{} bağlı, {doing}", device_name(one)),
        _ => return format!("{} ışık bağlı, {doing}", ready.len()),
    }
    let trying =
        |d: &&DeviceStatus| matches!(d.state, LinkState::Connecting | LinkState::Reconnecting);
    let mut text = match snap.devices.iter().find(trying).or(snap.devices.first()) {
        Some(d) => format!("{}: {}", device_name(d), lower_first(&device_state(d))),
        None if snap.scanning => "Işık aranıyor".into(),
        None => "Kayıtlı ışık yok".into(),
    };
    if snap.last_apply == Some(ApplyOutcome::Remembered) {
        text.push_str(" Son seçimin bağlanınca uygulanacak.");
    }
    text
}

/// What the light does right now, without which light it is.
pub fn doing(
    snap: &Snapshot,
    reaction: Option<Reaction>,
    own_look: bool,
    wire_test: bool,
) -> String {
    match (snap.light.power, snap.overlay) {
        (Some(false), _) => "kapalı".into(),
        (_, Some(OverlaySource::Game)) if wire_test => "kablo sırası deneniyor".into(),
        (_, Some(OverlaySource::Game)) => match reaction {
            Some(Reaction::Ambient) if own_look => "Valorant ışığı".into(),
            Some(Reaction::Ambient) => "ekran rengi".into(),
            Some(r) => format!("oyun tepkisi: {}", lower_first(reaction_name(r))),
            None => "oyun tepkisi".into(),
        },
        (_, Some(OverlaySource::Audio)) => "müzik ritmi".into(),
        (_, Some(OverlaySource::Measure)) => "şerit ayarı yapılıyor".into(),
        _ => look(snap.light.look.as_ref()),
    }
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some('I') => format!("ı{}", chars.as_str()),
        Some('İ') => format!("i{}", chars.as_str()),
        Some(c) => c.to_lowercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

pub fn days(mask: u8) -> String {
    const NAMES: [&str; 7] = ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"];
    match mask & 0x7F {
        0 => "Bir kez".into(),
        0x7F => "Her gün".into(),
        0x1F => "Hafta içi".into(),
        0x60 => "Hafta sonu".into(),
        mask => (0..7)
            .filter(|i| mask >> i & 1 == 1)
            .map(|i| NAMES[i])
            .collect::<Vec<_>>()
            .join(", "),
    }
}

pub fn schedule_action(s: &Schedule) -> String {
    match s.actions[..] {
        [LightAction::Power { on: true }] => "Işığı aç".into(),
        [LightAction::Power { on: false }] => "Işığı kapat".into(),
        _ => s.name.clone(),
    }
}

/// Accepts `22:30`, `22.30`, `2230` and `22`.
pub fn parse_time(text: &str) -> Option<(u8, u8)> {
    let text = text.trim();
    let (hour, minute) = match text.split_once([':', '.']) {
        Some(parts) => parts,
        None if text.len() > 2 => text.split_at_checked(text.len() - 2)?,
        None => (text, "0"),
    };
    let number = |t: &str| {
        let ok = (1..=2).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| t.parse::<u8>().ok()).flatten()
    };
    let (hour, minute) = (number(hour)?, number(minute)?);
    (hour < 24 && minute < 60).then_some((hour, minute))
}

pub fn audio(on: bool, usable: bool, levels: Levels) -> String {
    if !on {
        return "Işık müziği izlemiyor".into();
    }
    match levels.status {
        Status::Running if !usable => "Ses geliyor ama bağlı ve açık bir ışık yok".into(),
        Status::Running if levels.db <= -90.0 => "Ses bekleniyor, bir şey çal".into(),
        Status::Running => "Işık sesi izliyor".into(),
        Status::Starting => "Ses kaynağı açılıyor".into(),
        Status::NoDevice => "Ses aygıtı yok. Hoparlör veya mikrofon bağla.".into(),
        Status::MicrophoneDenied => {
            "Mikrofon izni yok. Windows ayarları, Gizlilik ve güvenlik, Mikrofon bölümünden izin ver."
                .into()
        }
        Status::UnsupportedFormat => {
            "Ses aygıtının biçimi desteklenmiyor. Windows ses ayarlarında 48000 Hz seç.".into()
        }
        Status::Error(code) => format!(
            "Ses okunamadı ({code:#010X}), yeniden deneniyor. Sürerse ses aygıtını değiştir."
        ),
        Status::Stopped => "Ses dinleme durdu. Kapatıp yeniden aç.".into(),
    }
}

/// What the Game page says next to its switch.
pub fn game_state(
    on: bool,
    usable: bool,
    playing: bool,
    desktop: Option<&CaptureState>,
) -> &'static str {
    match (on, usable, playing, desktop) {
        (false, ..) => "Oyunlar izlenmiyor",
        (_, false, ..) => "Bağlı ve açık bir ışık olmadan oyunlar izlenmez",
        (.., Some(CaptureState::Running)) => "Oyun dışında, ışık ekranı izliyor",
        (.., Some(CaptureState::Black)) => "Görüntü korumalı veya siyah, ekran rengi bekliyor",
        (.., Some(CaptureState::Failed(_))) => "Ekran okunamıyor, yeniden deneniyor",
        (_, _, true, _) => "Oyun izleniyor",
        _ => "Oyun bekleniyor",
    }
}

/// Where health comes from and what was read last.
pub fn health(status: &GameStatus, playing: bool, health: Option<f32>) -> String {
    if status.capture == CaptureState::Covered {
        return "oyunun üstünde başka pencere var, can okunmuyor".into();
    }
    if !playing {
        return "son algılanan, şu an açık değil".into();
    }
    if status.spectating {
        return "izleyici modunda, can okunmuyor".into();
    }
    let source = match status.health_source {
        HealthSource::Telemetry => "oyunun kendi verisinden",
        HealthSource::Region => "işaretlediğin göstergeden",
        HealthSource::Preset => "hazır konumdan",
        HealthSource::Vignette => return "can okunmuyor, kızaran ekran kenarı izleniyor".into(),
        HealthSource::None => return "can izlenmiyor".into(),
    };
    match (status.health_points, health) {
        (Some(points), Some(_)) => format!("can: {points}, {source}"),
        (None, Some(h)) => format!("can: %{:.0}, {source}", h * 100.0),
        (_, None) => format!("can şu an okunamıyor, {source} bekleniyor"),
    }
}

/// Problems the watcher reports, each with a way out.
pub fn game_problems(status: &GameStatus, config: &GameConfig) -> String {
    let mut out = Vec::new();
    match &status.capture {
        CaptureState::Black => out.push(
            "Oyun ekranı siyah geliyor. Oyunu tam ekran yerine kenarlıksız pencerede çalıştır."
                .to_owned(),
        ),
        CaptureState::Failed(e) => out.push(format!(
            "Ekran okunamadı, yeniden deneniyor ({e}). Sürerse oyunu kenarlıksız pencereye al."
        )),
        CaptureState::Idle | CaptureState::Running | CaptureState::Covered => {}
    }
    if status.region_error.is_some() {
        let instead = match status.health_source {
            HealthSource::Preset => "Yerine hazır konum kullanılıyor; işareti silebilirsin.",
            _ => "Yalnızca can sayısını veya barını yeniden işaretle.",
        };
        out.push(format!(
            "Can işaretin geçersiz veya bir sayı için fazla geniş, kullanılmıyor. {instead}"
        ));
    }
    if let Some(e) = status.cs2_error.as_ref().filter(|_| config.cs2.enabled) {
        out.push(format!(
            "CS2 verisi için {} numaralı bağlantı noktası açılamadı ({e}). Onu kullanan programı kapat.",
            config.cs2.port
        ));
    }
    if status.ocr_error.is_some() {
        out.push(
            "Windows yazı tanıma çalışmıyor. Windows dil ayarlarından bir dilin yazı tanıma özelliğini yükle."
                .into(),
        );
    }
    if status.minecraft_error.is_some() {
        out.push(
            "Minecraft günlüğü okunamadı. Başarımlar için oyunu resmî başlatıcıyla aç.".into(),
        );
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use lantern_core::{ble::Address, color::rgb, store::LightState};

    #[test]
    fn light_page_lists_the_styles_in_order() {
        let page = include_str!("../ui/light.slint");
        let line = page
            .lines()
            .find(|l| l.trim_start().starts_with("options: [@tr(\"Döngü\")"))
            .expect("style choice on the light page");
        let shown: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
        let names: Vec<&str> = STYLES.iter().map(|s| s.1).collect();
        assert_eq!(shown, names);
    }

    fn device(state: LinkState, error: Option<&str>) -> DeviceStatus {
        DeviceStatus {
            address: Address(1),
            name: "ELK-BLEDOM".into(),
            alias: None,
            auto_connect: true,
            state,
            error: error.map(Into::into),
            firmware: None,
        }
    }

    #[test]
    fn the_status_line_names_the_light_and_what_it_does() {
        let mut snap = Snapshot::default();
        assert_eq!(status(&snap, None, false, false), "Kayıtlı ışık yok");
        snap.devices = vec![device(LinkState::Reconnecting, Some("link lost"))];
        assert!(
            status(&snap, None, false, false).starts_with("ELK-BLEDOM: yeniden deneniyor. Işığa")
        );
        snap.devices = vec![device(LinkState::Ready, None)];
        snap.light = LightState {
            power: Some(true),
            brightness: None,
            look: Some(LightAction::Color {
                color: rgb(255, 136, 0),
            }),
        };
        assert_eq!(
            status(&snap, None, false, false),
            "ELK-BLEDOM bağlı, renk #FF8800"
        );
        snap.overlay = Some(OverlaySource::Game);
        assert_eq!(
            status(&snap, Some(Reaction::LowHealth), false, false),
            "ELK-BLEDOM bağlı, oyun tepkisi: can düşük"
        );
        assert_eq!(
            status(&snap, Some(Reaction::Ambient), true, false),
            "ELK-BLEDOM bağlı, Valorant ışığı"
        );
        snap.light.power = Some(false);
        assert_eq!(
            status(&snap, None, false, false),
            "ELK-BLEDOM bağlı, kapalı"
        );
    }

    #[test]
    fn the_health_line_names_the_value_and_its_source() {
        let mut s = GameStatus {
            health_source: HealthSource::Preset,
            health_points: Some(20),
            ..GameStatus::default()
        };
        assert_eq!(health(&s, true, Some(0.2)), "can: 20, hazır konumdan");
        s.region_error = Some("too large".into());
        let problem = game_problems(&s, &GameConfig::default());
        assert!(problem.contains("hazır konum"), "{problem}");
        s.health_points = None;
        assert!(health(&s, true, None).contains("okunamıyor"));
        s.health_source = HealthSource::Telemetry;
        assert_eq!(
            health(&s, true, Some(0.5)),
            "can: %50, oyunun kendi verisinden"
        );
        s.spectating = true;
        assert!(health(&s, true, None).starts_with("izleyici modunda"));
        s.capture = CaptureState::Covered;
        assert!(health(&s, false, None).contains("başka pencere"));
    }

    #[test]
    fn the_state_outside_games_names_a_protected_picture() {
        let state = |desktop| game_state(true, true, false, desktop);
        assert_eq!(state(None), "Oyun bekleniyor");
        assert!(state(Some(&CaptureState::Running)).contains("ekranı izliyor"));
        assert!(state(Some(&CaptureState::Black)).contains("korumalı"));
        let off = game_state(false, true, false, Some(&CaptureState::Running));
        assert_eq!(off, "Oyunlar izlenmiyor");
    }

    #[test]
    fn times() {
        for (text, time) in [
            ("22:30", (22, 30)),
            ("7.05", (7, 5)),
            ("2230", (22, 30)),
            ("730", (7, 30)),
            (" 6 ", (6, 0)),
        ] {
            assert_eq!(parse_time(text), Some(time), "{text}");
        }
        for text in [
            "", "24:00", "12:60", "a", "1:2:3", "+1:00", "12345", "ş30", ":",
        ] {
            assert_eq!(parse_time(text), None, "{text}");
        }
    }

    #[test]
    fn weekdays() {
        assert_eq!(days(0), "Bir kez");
        assert_eq!(days(0x7F), "Her gün");
        assert_eq!(days(0b101), "Pzt, Çar");
    }

    #[test]
    fn every_reaction_has_a_row_and_store_problems_are_readable() {
        assert!(Reaction::ALL.iter().all(|r| !reaction_name(*r).is_empty()));
        assert_eq!(
            store_problem("scenes 2: unsupported effect"),
            "Sahne kaydı 2 okunamadı, atlandı (unsupported effect)."
        );
        assert!(store_problem("settings: EOF").contains("varsayılan"));
    }
}
