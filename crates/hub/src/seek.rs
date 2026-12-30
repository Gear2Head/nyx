//! The search over the settings in the menu of Klasik: which settings there are, and which of them
//! the words typed name. The way of matching is after search.ts of a project under the MIT license;
//! its notice is in THIRD_PARTY_NOTICES.md.

use nyx_light::ui::{AppWindow, Hub, SeekRow};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::interface::pick;
use crate::shell::{
    ASSISTANT_PAGE, CLIP_PAGE, LEDGER_PAGE, LIGHT_PAGE, MEDIA_PAGE, MEMORY_PAGE, PRIVACY_PAGE,
    SETTINGS_PAGE, SYSTEM_PAGE, USAGE_PAGE,
};

/// The most settings listed at once; the menu holds no more at the window's least height.
const MOST: usize = 9;

struct Setting {
    title: &'static str,
    page: i32,
    /// Its `Spot` in pages.slint, or 0 for the top of the page.
    spot: i32,
    /// Other words for it.
    terms: &'static str,
}

const fn at(page: i32, spot: i32, title: &'static str, terms: &'static str) -> Setting {
    Setting {
        title,
        page,
        spot,
        terms,
    }
}

const SETTINGS: &[Setting] = &[
    at(
        SETTINGS_PAGE,
        31,
        "Windows ile başlat",
        "otomatik açılış başlangıç",
    ),
    at(
        SETTINGS_PAGE,
        32,
        "Karşılama",
        "tanışma sohbeti yeniden aç ad hobi",
    ),
    at(
        SETTINGS_PAGE,
        33,
        "Dinamik ada",
        "üst şerit panel ekranın üstü saat kota odak sayacı tıklayınca aç kapanma süresi monitör oled cam bulanık arka plan ekran kaydı gizle",
    ),
    at(
        SETTINGS_PAGE,
        34,
        "Görünüm",
        "tema klasik gelişmiş oda gün konsol sohbet pencere",
    ),
    at(
        SETTINGS_PAGE,
        40,
        "Dil · Language",
        "türkçe ingilizce english",
    ),
    at(SETTINGS_PAGE, 35, "Maskot", "hilal nyx kız karakter"),
    at(
        SETTINGS_PAGE,
        36,
        "Uyarılar",
        "sessiz saatler bildirim günde en çok disk bellek",
    ),
    at(
        SETTINGS_PAGE,
        37,
        "Mola hatırlatıcısı",
        "ara dinlenme dakika",
    ),
    at(
        SETTINGS_PAGE,
        38,
        "Oyun kayıtları",
        "ludusavi yedek yedekleme save",
    ),
    at(
        SETTINGS_PAGE,
        39,
        "Sahibimi tanı",
        "kimlik ses yüz misafir modu gizli kod güvenlik",
    ),
    at(
        ASSISTANT_PAGE,
        1,
        "Sesli komut",
        "mikrofon uyandırma kısayol model indir tanıma",
    ),
    at(ASSISTANT_PAGE, 2, "Yankı giderme", "hoparlör mikrofon"),
    at(
        ASSISTANT_PAGE,
        3,
        "Sesli yanıt",
        "konuşma sesi hız ton dinle",
    ),
    at(
        ASSISTANT_PAGE,
        4,
        "Dinlerken diğer sesleri kıs",
        "ses azalt müzik",
    ),
    at(
        ASSISTANT_PAGE,
        5,
        "Sohbet",
        "yapay zeka konuşma yerel model",
    ),
    at(
        ASSISTANT_PAGE,
        6,
        "Komuttan sonra kısa süre dinle",
        "biraz daha devam",
    ),
    at(
        ASSISTANT_PAGE,
        7,
        "Şarkı tanıma",
        "bu şarkı ne shazam müzik",
    ),
    at(
        ASSISTANT_PAGE,
        8,
        "Bulut yardımı",
        "agy claude internet önce sor",
    ),
    at(ASSISTANT_PAGE, 9, "Hesaplar", "giriş yap oturum agy claude"),
    at(ASSISTANT_PAGE, 10, "Siteler", "bağlantı adres web kısayol"),
    at(
        ASSISTANT_PAGE,
        11,
        "Dosya klasörleri",
        "kopya dosyalar belge izin",
    ),
    at(
        ASSISTANT_PAGE,
        12,
        "Rutinler",
        "komut dizisi kendi sözün otomasyon",
    ),
    at(
        ASSISTANT_PAGE,
        13,
        "Kendi araçların (MCP)",
        "sunucu anahtar eklenti",
    ),
    at(ASSISTANT_PAGE, 14, "Hava durumu", "şehir konum"),
    at(ASSISTANT_PAGE, 15, "Takvim", "ics etkinlik hatırlatıcı"),
    at(ASSISTANT_PAGE, 17, "Hafıza", "hatırla unut bellek"),
    at(ASSISTANT_PAGE, 18, "Komut kaydı", "günlük geçmiş kayıt sil"),
    at(
        LEDGER_PAGE,
        0,
        "İstek defteri",
        "yapılamayan istekler düzeltmeler öğren",
    ),
    at(
        MEDIA_PAGE,
        0,
        "Ses düzeyi",
        "uygulamalar karıştırıcı hoparlör çalıyor",
    ),
    at(
        MEDIA_PAGE,
        16,
        "Spotify",
        "client id bağlan çalma listeleri müzik",
    ),
    at(
        CLIP_PAGE,
        21,
        "Pano geçmişi",
        "kopyala ekrandan metin ocr temizle",
    ),
    at(
        CLIP_PAGE,
        22,
        "Seçince yapıştır",
        "pano kopyala hariç programlar",
    ),
    at(
        LIGHT_PAGE,
        0,
        "Işık",
        "ışığı şerit renk parlaklık müzik oyun zamanlama cihaz oda bluetooth",
    ),
    at(
        SYSTEM_PAGE,
        0,
        "Sistem",
        "denetim kübra sınav sürüm sorun kontrol",
    ),
    at(
        USAGE_PAGE,
        0,
        "Kullanım",
        "istatistik sayaç grafik seviye maskot bakımı kullanımı say veriyi sil",
    ),
    at(MEMORY_PAGE, 0, "Hatırlananlar", "hafıza notlar düzelt sil"),
    at(PRIVACY_PAGE, 0, "Gizlilik", "veri internet gönderilen izin"),
];

/// The English of a setting's name and the other words for it.
fn english(title: &str) -> Option<(&'static str, &'static str)> {
    Some(match title {
        "Windows ile başlat" => ("Start with Windows", "startup autostart boot"),
        "Karşılama" => ("Welcome", "introduction name hobbies again"),
        "Dinamik ada" => (
            "Island",
            "top panel notch clock quota focus timer open on click closing time monitor oled glass blur background hide screen capture",
        ),
        "Görünüm" => (
            "Look",
            "theme classic advanced room day console chat window",
        ),
        "Dil · Language" => ("Language · Dil", "turkish english türkçe"),
        "Maskot" => ("Mascot", "crescent nyx girl character"),
        "Uyarılar" => (
            "Alerts",
            "quiet hours notification at most per day disk memory",
        ),
        "Mola hatırlatıcısı" => ("Break reminder", "rest pause minutes"),
        "Oyun kayıtları" => ("Game saves", "ludusavi backup"),
        "Sahibimi tanı" => (
            "Recognize me",
            "identity voice face guest mode secret code security",
        ),
        "Sesli komut" => (
            "Voice commands",
            "microphone wake word shortcut model download recognition",
        ),
        "Yankı giderme" => ("Echo cancellation", "speaker microphone"),
        "Sesli yanıt" => ("Spoken replies", "speech voice speed pitch listen"),
        "Dinlerken diğer sesleri kıs" => (
            "Lower other sounds while listening",
            "volume quiet music duck",
        ),
        "Sohbet" => ("Chat", "ai talk local model conversation"),
        "Komuttan sonra kısa süre dinle" => (
            "Listen briefly after a command",
            "a bit more continue follow up",
        ),
        "Şarkı tanıma" => ("Song recognition", "what song is this shazam music"),
        "Bulut yardımı" => ("Cloud help", "agy claude internet ask first"),
        "Hesaplar" => ("Accounts", "sign in login session agy claude"),
        "Siteler" => ("Sites", "link address web shortcut"),
        "Dosya klasörleri" => ("File folders", "duplicate files document permission"),
        "Rutinler" => ("Routines", "command sequence own phrase automation"),
        "Kendi araçların (MCP)" => ("Your tools (MCP)", "server key plugin"),
        "Hava durumu" => ("Weather", "city location"),
        "Takvim" => ("Calendar", "ics event reminder"),
        "Hafıza" => ("Memory", "remember forget notes"),
        "Komut kaydı" => ("Command log", "history record delete"),
        "İstek defteri" => ("Request log", "requests couldn't do corrections learn"),
        "Ses düzeyi" => ("Volume", "apps mixer speaker playing sound"),
        "Spotify" => ("Spotify", "client id connect playlists music"),
        "Pano geçmişi" => ("Clipboard history", "copy text from screen ocr clear"),
        "Seçince yapıştır" => ("Paste on select", "clipboard copy excluded programs"),
        "Işık" => (
            "Light",
            "led strip color brightness music game schedule device room bluetooth",
        ),
        "Sistem" => ("System", "audit kübra exam version problem self-check"),
        "Kullanım" => (
            "Usage",
            "statistics counter chart level mascot care count usage delete data",
        ),
        "Hatırlananlar" => ("Remembered", "memory notes correct delete"),
        "Gizlilik" => ("Privacy", "data internet sent permission"),
        _ => return None,
    })
}

impl Setting {
    /// Its name and the other words for it in the language of the windows.
    fn told(&self) -> (&'static str, &'static str) {
        match english(self.title) {
            Some((title, terms)) => (pick(self.title, title), pick(self.terms, terms)),
            None => (self.title, self.terms),
        }
    }
}

fn place(page: i32) -> &'static str {
    match page {
        LIGHT_PAGE => pick("Işık", "Light"),
        ASSISTANT_PAGE => pick("Asistan", "Assistant"),
        MEDIA_PAGE => pick("Medya", "Media"),
        SYSTEM_PAGE => pick("Sistem", "System"),
        CLIP_PAGE => pick("Pano", "Clipboard"),
        SETTINGS_PAGE => pick("Ayarlar", "Settings"),
        USAGE_PAGE => pick("Kullanım", "Usage"),
        MEMORY_PAGE => pick("Hafıza", "Memory"),
        PRIVACY_PAGE => pick("Gizlilik", "Privacy"),
        LEDGER_PAGE => pick("İstek defteri", "Request log"),
        _ => "Hub",
    }
}

/// The settings that have every word of `query`, whatever its case and Turkish letters. Those
/// whose name has them come first, then those whose page or other words do.
fn find(query: &str) -> Vec<&'static Setting> {
    let query = nyx_intent::fold(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let has = |text: &str| words.iter().all(|word| text.contains(word));
    // "led" is a word of its own before it is the end of "oled".
    let begins = |text: &str| {
        words
            .iter()
            .all(|word| text.split_whitespace().any(|w| w.starts_with(word)))
    };
    let mut found: Vec<((bool, bool), &Setting)> = SETTINGS
        .iter()
        .filter_map(|s| {
            let (title, terms) = s.told();
            let title = nyx_intent::fold(title);
            let all = format!(
                "{title} {} {}",
                nyx_intent::fold(place(s.page)),
                nyx_intent::fold(terms)
            );
            has(&all).then(|| ((!has(&title), !begins(&all)), s))
        })
        .collect();
    found.sort_by_key(|&(other, _)| other);
    found.into_iter().take(MOST).map(|(_, s)| s).collect()
}

/// Hooks the search field up.
pub fn bind(window: &AppWindow) {
    let weak = window.as_weak();
    window.global::<Hub>().on_find_setting(move |query| {
        let Some(window) = weak.upgrade() else { return };
        let rows: Vec<SeekRow> = find(&query)
            .into_iter()
            .map(|s| SeekRow {
                title: s.told().0.into(),
                place: place(s.page).into(),
                page: s.page,
                spot: s.spot,
            })
            .collect();
        window
            .global::<Hub>()
            .set_seek_rows(ModelRc::new(VecModel::from(rows)));
    });
}

#[cfg(test)]
mod tests {
    use nyx_lang::Language;

    use super::*;
    use crate::language;

    fn titles(query: &str) -> Vec<&'static str> {
        find(query).into_iter().map(|s| s.title).collect()
    }

    #[test]
    fn words_are_found_whatever_their_case_and_letters() {
        assert_eq!(titles("yanki"), ["Yankı giderme"]);
        assert_eq!(titles("  YANKI   Gid "), ["Yankı giderme"]);
        assert_eq!(titles("IŞIK")[0], "Işık");
        assert_eq!(titles("ludusavi"), ["Oyun kayıtları"]);
        assert_eq!(titles("istek"), ["İstek defteri"]);
    }

    #[test]
    fn a_name_comes_before_other_words_and_every_word_counts() {
        assert_eq!(titles("maskot")[0], "Maskot");
        assert!(titles("maskot").contains(&"Kullanım"));
        assert!(titles("maskot takvim").is_empty());
        assert!(titles("").is_empty() && titles(" ").is_empty());
        assert!(titles("a").len() == MOST);
    }

    #[test]
    fn every_setting_is_found_in_english() {
        for s in SETTINGS {
            assert!(english(s.title).is_some(), "{}", s.title);
        }
        language::apply(Language::English);
        let first = |query: &str| find(query)[0].told().0;
        assert_eq!(first("echo"), "Echo cancellation");
        assert_eq!(first("LED"), "Light");
        assert_eq!(first("OLED"), "Island");
        assert_eq!(first("backup"), "Game saves");
        assert_eq!(first("türkçe"), "Language · Dil");
        assert!(find("yankı").is_empty());
        language::apply(Language::Turkish);
    }

    #[test]
    fn every_setting_leads_to_a_spot_that_is_there_once() {
        let pages = concat!(
            include_str!("../../light/ui/pages.slint"),
            include_str!("../../light/ui/identity.slint")
        );
        for s in SETTINGS.iter().filter(|s| s.spot != 0) {
            let spot = format!("Spot {{ id: {};", s.spot);
            assert_eq!(pages.matches(&spot).count(), 1, "{}", s.title);
        }
        let wanted = SETTINGS.iter().filter(|s| s.spot != 0).count();
        assert_eq!(pages.matches("Spot { id: ").count(), wanted);
    }
}
