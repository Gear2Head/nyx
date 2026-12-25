//! Which sentences with a word like "şifre" may still leave: a question about passwords, or the
//! name of a film or a game, that surely holds no password itself. Every word of a question has to
//! be a known one, as any other could be the password; so in doubt the sentence stays.

/// What begins the words for a secret, folded.
const KEYS: &[&str] = &[
    "sifre", "parola", "token", "password", "passwd", "secret", "apikey", "otp", "bearer",
    "anahtar",
];
/// The short ones, whole.
const SHORT_KEYS: &[&str] = &[
    "pinim", "pinimi", "pinimiz", "key", "kod", "kodu", "kodunu", "pin", "pini",
];
/// "Şifrem": what follows it may be the password, unless it asks.
const MINE: &[&str] = &[
    "pinim",
    "pinimiz",
    "sifrem",
    "sifremiz",
    "parolam",
    "parolamiz",
    "tokenim",
    "anahtarim",
    "password",
    "passwd",
];
const ASKS: &[&str] = &[
    "ne", "nedir", "neden", "nicin", "niye", "nasil", "nerede", "nereden", "nereye", "kac",
    "hangi", "neydi",
];
/// Words that may stand right after one for a secret, beside verbs.
const AFTER: &[&str] = &[
    "yonetici",
    "yoneticim",
    "yoneticileri",
    "yoneticisini",
    "ile",
    "arasinda",
    "arasindaki",
    "ve",
    "veya",
    "ya",
    "icin",
    "hakkinda",
    "gerekli",
    "gerekir",
    "mi",
    "mu",
    "midir",
    "mudur",
    "yoneticisi",
    "guvenligi",
    "yapmaliyim",
    "yapilir",
    "yapabilirim",
    "yaparim",
];
/// "… şifre mi?" asks whether what was said before is one, so only these may stand there.
const IS_IT: &[&str] = &["mi", "mu", "midir", "mudur"];
const BEFORE_IS_IT: &[&str] = &[
    "bir", "iyi", "guclu", "guvenli", "zayif", "bu", "hey", "nyx",
];
const VERBS: &[&str] = &[
    "kaldir", "unut", "degistir", "degis", "olustur", "sifirla", "kurtar", "yenile", "guncelle",
    "sakla", "koru", "calin", "calis", "uret", "alin", "ogren", "kullan", "gel", "kiril",
    "belirle", "hatirla",
];
const ENDINGS: &[&str] = &[
    "",
    "dim",
    "dum",
    "tim",
    "tum",
    "di",
    "du",
    "ti",
    "tu",
    "ir",
    "ur",
    "ar",
    "er",
    "r",
    "ilir",
    "ulur",
    "nir",
    "irim",
    "urum",
    "arim",
    "erim",
    "rim",
    "maliyim",
    "meliyim",
    "mali",
    "meli",
    "abilirim",
    "ebilirim",
    "yabilirim",
    "yebilirim",
    "iyor",
    "uyor",
    "miyor",
    "muyor",
    "iyorum",
    "uyorum",
    "miyorum",
    "muyorum",
    "ma",
    "me",
    "mak",
    "mek",
    "masi",
    "mesi",
    "madi",
    "medi",
];
/// The other words of such questions.
const OTHERS: &[&str] = &[
    "yonetici",
    "bir",
    "bu",
    "guclu",
    "guvenli",
    "iyi",
    "zayif",
    "kolay",
    "zor",
    "uzun",
    "yeni",
    "eski",
    "wifi",
    "wi",
    "fi",
    "internet",
    "modem",
    "telefon",
    "telefonun",
    "telefonumun",
    "bilgisayar",
    "bilgisayarin",
    "bilgisayarimin",
    "hesap",
    "hesabin",
    "hesabimin",
    "mail",
    "e",
    "posta",
    "eposta",
    "instagram",
    "facebook",
    "google",
    "gmail",
    "twitter",
    "netflix",
    "steam",
    "epic",
    "spotify",
    "windows",
    "discord",
    "whatsapp",
    "youtube",
    "apple",
    "icloud",
    "microsoft",
    "banka",
    "kart",
    "kartin",
    "kartimin",
    "sim",
    "api",
    "jwt",
    "erisim",
    "guvenlik",
    "dogrulama",
    "onay",
    "sms",
    "iki",
    "faktorlu",
    "adimli",
    "fark",
    "farki",
    "ise",
    "yarar",
    "demek",
    "anlama",
    "site",
    "sitenin",
    "program",
    "uygulama",
    "ag",
    "agin",
    "agimin",
    "ekran",
    "kilit",
    "kimlik",
    "nyx",
    "hey",
    "lutfen",
    "acaba",
    "peki",
    "bana",
    "anlat",
    "soyle",
    "sik",
    "kadar",
    "olmali",
    "karakter",
    "nin",
    "nun",
    "in",
    "un",
    "i",
    "u",
    "yi",
    "yu",
];
const TITLES: &[&str] = &[
    "film",
    "filmi",
    "filmini",
    "filminin",
    "dizisi",
    "dizisini",
    "dizisinin",
    "sarkisi",
    "sarkisini",
    "sarkisinin",
    "kitabi",
    "kitabini",
    "kitabinin",
    "oyunu",
    "oyununu",
    "oyununun",
    "albumu",
    "albumunu",
    "romani",
    "romanini",
];
/// English words for a secret that titles have.
const TITLE_KEYS: &[&str] = &["secret", "secrets", "token", "tokens"];
const BEFORE_TITLE: &[&str] = &["hey", "nyx", "bana", "lutfen", "the", "bir"];
/// What may follow a title.
const WANTS: &[&str] = &[
    "ac",
    "cal",
    "bul",
    "ara",
    "izle",
    "oyna",
    "baslat",
    "zaman",
    "cikti",
    "konusu",
    "kimin",
    "kim",
    "yonetmeni",
    "oyunculari",
    "guzel",
    "var",
];
/// The most words from the one for a secret to the end of the title.
const TITLE_WORDS: usize = 4;

fn key(word: &str) -> bool {
    SHORT_KEYS.contains(&word) || KEYS.iter().any(|key| word.starts_with(key))
}

fn verb(word: &str) -> bool {
    VERBS.iter().any(|verb| {
        word.strip_prefix(verb)
            .is_some_and(|end| ENDINGS.contains(&end))
    })
}

fn known(word: &str) -> bool {
    [ASKS, AFTER, OTHERS].iter().any(|all| all.contains(&word)) || verb(word)
}

/// The endings a word for a secret has here; "şifremavi" is none.
fn plain_key(word: &str) -> bool {
    const ENDS: &[&str] = &[
        "leme", "", "m", "mi", "min", "me", "miz", "mizi", "n", "ni", "nin", "ne", "si", "sini",
        "sinin", "yi", "ye", "ler", "leri", "lerim", "lerimi", "lar", "lari", "larim", "larimi",
        "i", "in", "im", "imi", "ini", "a", "e", "yla", "yle", "s",
    ];
    SHORT_KEYS.contains(&word)
        || KEYS.iter().any(|key| {
            word.strip_prefix(key)
                .is_some_and(|end| ENDS.contains(&end))
        })
}

/// Whether `text`, which has a word for a secret, surely holds none.
pub(super) fn open(text: &str) -> bool {
    let marks = |c: char| c.is_whitespace() || "'’-,.?!".contains(c);
    if !text.chars().all(|c| c.is_alphabetic() || marks(c)) {
        return false;
    }
    let words: Vec<&str> = text.split(marks).filter(|w| !w.is_empty()).collect();
    // "gaRden" is mixed.
    let mixed = |word: &&str| {
        let rest = word.chars().skip(1);
        rest.clone().any(char::is_uppercase) && !word.chars().all(char::is_uppercase)
    };
    if words.iter().any(mixed) {
        return false;
    }
    let words: Vec<String> = words.iter().map(|w| nyx_intent::fold(w)).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    ["sifremi", "parolami"]
        .iter()
        .any(|key| words == [*key, "unuttum"])
        || (super::asks(text) && question(&words))
        || (!text.contains(',') && title(&words))
}

fn question(words: &[&str]) -> bool {
    words.iter().enumerate().all(|(i, word)| {
        if !key(word) {
            return known(word);
        }
        plain_key(word)
            && words.get(i + 1).is_none_or(|next| {
                // The ending in "token'ı" is a word of its own here.
                let next = match words.get(i + 2) {
                    Some(after) if ["i", "u", "yi", "yu", "in", "nin"].contains(next) => after,
                    _ => next,
                };
                if IS_IT.contains(next) {
                    return words[..i].iter().all(|w| BEFORE_IS_IT.contains(w));
                }
                ASKS.contains(next)
                    || !MINE.contains(word)
                        && (AFTER.contains(next) || verb(next) || plain_key(next))
            })
    })
}

/// "Secret Garden filmi". Any other word before the one for a secret may tell whose it is, and what
/// follows is then the password.
fn title(words: &[&str]) -> bool {
    let keys: Vec<usize> = (0..words.len()).filter(|i| key(words[*i])).collect();
    let (&[at], Some(end)) = (&keys[..], words.iter().position(|w| TITLES.contains(w))) else {
        return false;
    };
    let near = end == at + 1 && ["sifre", "parola"].contains(&words[at]);
    let english = TITLE_KEYS.contains(&words[at]) && end > at && end - at <= TITLE_WORDS;
    (near || english)
        && words[..at].iter().all(|w| BEFORE_TITLE.contains(w))
        && words[end + 1..]
            .iter()
            .all(|w| known(w) || WANTS.contains(w))
}

#[cfg(test)]
mod tests {
    use super::super::{held_back, secret};

    #[test]
    fn a_question_about_passwords_or_a_title_may_leave() {
        for text in [
            "şifremi unuttum ne yapmalıyım?",
            "Şifremi unuttum, ne yapmalıyım?",
            "token nedir?",
            "güçlü bir şifre nasıl oluşturulur?",
            "wifi şifresi nasıl değiştirilir?",
            "Wi-Fi şifresini nasıl değiştiririm",
            "OTP nedir?",
            "API key nedir?",
            "token ile şifre arasındaki fark nedir?",
            "Instagram şifremi nasıl sıfırlarım?",
            "şifrem neden çalışmıyor?",
            "Secret Garden filmi",
            "Secret Garden filmini aç",
            "The Secret Life filmi ne zaman çıktı?",
            "şifremi unuttum",
            "Şifre filmi",
            "şifre yöneticisi nedir?",
            "yönetici şifresi nasıl kaldırılır?",
            "şifreleme nedir?",
            "API anahtarı nasıl alınır?",
            "bu güçlü bir şifre mi?",
            "bugün hava nasıl?",
        ] {
            assert!(!held_back(text), "{text}");
        }
        // The memory and the log stay strict.
        assert!(secret("şifremi unuttum ne yapmalıyım?"));
    }

    #[test]
    fn what_may_hold_the_password_stays() {
        let key = format!("token nedir ghp_{}", "a1B2".repeat(9));
        for text in [
            "şifrem mavi kedi, bunu nasıl değiştiririm",
            "şifrem mavi kedi bunu nasıl değiştiririm?",
            "şifrem kedi1234 güçlü mü?",
            "mavi kedi iyi bir şifre mi?",
            "şifre mavikedi nasıl?",
            "şifremi telefon olarak değiştirebilir misin?",
            "şifre telefon mu?",
            "şifrem saklambaç, nasıl?",
            "şifrem güçlü, nasıl değiştiririm?",
            "şifremavi nedir?",
            "wifi şifresi pamuk nasıl değiştirilir?",
            "wifi password mavi kedi filmi",
            "şifrem mavi kedi filmi",
            "secret gaRden filmi",
            "şifrem mavi",
            "exxen password kaplan film aç",
            "blutv password kaplan filmi",
            "benim password pamuk filmi",
            "hesabım password kedi filmi",
            "otp kaplan filmi",
            "hesabım secret kedi filmi",
            "Da Vinci Şifresi filmi",
            "iki iki iki güçlü bir şifre mi?",
            "yeni telefon güçlü bir şifre mi?",
            "netflix iyi bir şifre mi?",
            "kart pinim 1234, nasıl değiştiririm?",
            "şifremi unuttum pamuk",
            "şifrem kaldırım, nasıl değişir?",
            "token nedir a_b?",
            "482913 doğrulama kodu nedir?",
            key.as_str(),
        ] {
            assert!(held_back(text), "{text}");
        }
    }
}
