//! Fixed Turkish rules for the sentences Kübra hears most; what they miss goes to the models in
//! [`crate::model`].

use crate::{Action, stoppable};

/// Words around a name that are not part of it.
const FILLERS: &[&str] = &[
    "klasor", "dosya", "program", "uygulama", "kok", "lutfen", "bana", "su", "bu", "icin", "icini",
    "icindeki", "hemen", "simdi", "kubra", "misin", "musun", "mi",
];

/// Builds an action on a name inside the root.
type Named = fn(String) -> Action;

/// The action a sentence asks for, or `None` when no rule fits.
pub fn parse(text: &str) -> Option<Action> {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded.split_whitespace().collect();
    let has = |stems: &[&str]| words.iter().any(|w| stems.iter().any(|s| w.starts_with(s)));
    let verb = |stems: &[&str]| {
        words
            .iter()
            .position(|w| stems.iter().any(|s| w.starts_with(s)))
    };
    let pc = has(&["bilgisayar", "pc", "sistem"]);

    if (has(&["yeniden"]) && has(&["baslat"])) || has(&["restart", "resetle"]) {
        return Some(Action::Restart);
    }
    if has(&["uyku", "uyut"]) {
        return Some(Action::Sleep);
    }
    if has(&["kilitle", "kilit"]) {
        return Some(Action::Lock);
    }
    if has(&["gecici", "temp"]) {
        return Some(if has(&["temizle", "sil", "bosalt"]) {
            Action::TempClean
        } else {
            Action::TempSize
        });
    }
    if let Some(at) = verb(&["kapat", "kapan", "sonlandir", "durdur"]) {
        let named = words[..at]
            .iter()
            .chain(&words[at + 1..])
            .find_map(|w| stoppable(w));
        return match named {
            Some(name) => Some(Action::Stop(name)),
            None if pc => Some(Action::Shutdown),
            None => None,
        };
    }
    if has(&["islem", "surec", "gorev"]) || (has(&["ne"]) && has(&["calisiyor"])) {
        return Some(Action::Processes);
    }
    let root_verbs: [(&[&str], Named); 4] = [
        (&["sil"], Action::Delete),
        (&["calistir", "baslat"], Action::Start),
        (&["listele", "neler", "goster"], Action::List),
        (&["ac"], Action::Open),
    ];
    for (stems, action) in root_verbs {
        let Some(at) = words.iter().position(|w| {
            stems
                .iter()
                .any(|s| *w == *s || (w.starts_with(s) && w.len() > s.len() + 1))
        }) else {
            continue;
        };
        let name = |part: &[&str]| -> String {
            part.iter()
                .filter(|w| {
                    !FILLERS
                        .iter()
                        .any(|f| **w == *f || (f.len() > 2 && w.starts_with(f)))
                })
                .copied()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let before = name(&words[..at]);
        let said = if before.is_empty() {
            name(&words[at + 1..])
        } else {
            before
        };
        // Only a folder may go unnamed: the root itself.
        if said.is_empty() && stems[0] != "listele" {
            return None;
        }
        return Some(action(said));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_and_lock() {
        assert_eq!(parse("bilgisayarı kapat"), Some(Action::Shutdown));
        assert_eq!(parse("sistemi kapatır mısın"), Some(Action::Shutdown));
        assert_eq!(parse("bilgisayarı yeniden başlat"), Some(Action::Restart));
        assert_eq!(parse("bilgisayarı uyut"), Some(Action::Sleep));
        assert_eq!(parse("uyku moduna geç"), Some(Action::Sleep));
        assert_eq!(parse("ekranı kilitle"), Some(Action::Lock));
        assert_eq!(parse("kapat"), None, "closing what is not said");
        assert_eq!(parse("ışıkları kapat"), None);
    }

    #[test]
    fn programs_and_temp() {
        assert_eq!(parse("chrome'u kapat"), Some(Action::Stop("chrome")));
        assert_eq!(parse("discordu kapat"), Some(Action::Stop("discord")));
        assert_eq!(parse("explorer'ı kapat"), None, "only listed programs");
        assert_eq!(parse("çalışan işlemleri göster"), Some(Action::Processes));
        assert_eq!(parse("ne çalışıyor"), Some(Action::Processes));
        assert_eq!(parse("geçici dosyaları temizle"), Some(Action::TempClean));
        assert_eq!(parse("temp ne kadar yer kaplıyor"), Some(Action::TempSize));
    }

    #[test]
    fn names_inside_the_root() {
        assert_eq!(
            parse("raporlar klasörünü aç"),
            Some(Action::Open("raporlar".into()))
        );
        assert_eq!(
            parse("aç bütçe dosyasını"),
            Some(Action::Open("butce".into()))
        );
        assert_eq!(
            parse("rapor dosyasını sil"),
            Some(Action::Delete("rapor".into()))
        );
        assert_eq!(
            parse("yedekleme programını çalıştır"),
            Some(Action::Start("yedekleme".into()))
        );
        assert_eq!(
            parse("kök klasörü listele"),
            Some(Action::List(String::new()))
        );
        assert_eq!(parse("sil"), None, "a delete must name its file");
        assert_eq!(parse("bugün hava nasıl"), None);
    }
}
