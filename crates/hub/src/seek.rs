//! The search over the settings in the menu of Klasik: which settings there are, and which of them
//! the words typed name. The way of matching is after search.ts of a project under the MIT license;
//! its notice is in THIRD_PARTY_NOTICES.md.

use nyx_light::ui::{AppWindow, Hub, SeekRow};
use slint::{ComponentHandle, ModelRc, VecModel};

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
        "üst şerit panel ekranın üstü",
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

fn place(page: i32) -> &'static str {
    match page {
        LIGHT_PAGE => "Işık",
        ASSISTANT_PAGE => "Asistan",
        MEDIA_PAGE => "Medya",
        SYSTEM_PAGE => "Sistem",
        CLIP_PAGE => "Pano",
        SETTINGS_PAGE => "Ayarlar",
        USAGE_PAGE => "Kullanım",
        MEMORY_PAGE => "Hafıza",
        PRIVACY_PAGE => "Gizlilik",
        LEDGER_PAGE => "İstek defteri",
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
    let mut found: Vec<(bool, &Setting)> = SETTINGS
        .iter()
        .filter_map(|s| {
            let title = nyx_intent::fold(s.title);
            let all = format!(
                "{title} {} {}",
                nyx_intent::fold(place(s.page)),
                nyx_intent::fold(s.terms)
            );
            has(&all).then(|| (!has(&title), s))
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
                title: s.title.into(),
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
    use super::*;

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
