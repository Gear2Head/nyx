//! What a sentence asks for, if it is one of these commands.

/// The longest sentence looked at, in words.
const MAX_WORDS: usize = 12;
/// The longest app name asked about, in words.
const MAX_APP: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    WifiList,
    /// To a saved network by this name; empty for whichever saved one is there.
    WifiConnect(String),
    /// A network password was said; none is ever taken.
    WifiPassword,
    BluetoothConnect {
        /// Empty when only the kind of device was said.
        name: String,
        kind: Device,
    },
    ScreenTime {
        period: Period,
        app: Option<String>,
    },
    /// Turns the counting of screen time on or off.
    ScreenTimeSwitch(bool),
    ScreenTimeDelete,
    RainSwitch(bool),
    Screenshot,
    /// Keeps the window in front over the others, or lets go of those that are kept.
    KeepOnTop(bool),
    /// The USB drive with this letter; without one the only one there is.
    Eject(Option<char>),
    /// Shows or hides the icons of the desktop.
    DesktopIcons(bool),
    /// How full the batteries of the devices are.
    Batteries,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Any,
    Headset,
    Speaker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Today,
    Yesterday,
    /// Today and the six days before, day by day.
    Week,
}

/// The command `text` is; `None` for any other sentence, a negated one among them.
pub fn parse(text: &str) -> Option<Command> {
    let mut folded = folded(text);
    // "2027'de … hatırlat": the year of a reminder is no password.
    if folded.contains("hatirlat") {
        folded = self::folded(&undated(text));
    }
    understand(&folded)
}

fn folded(text: &str) -> String {
    nyx_intent::fold(text)
        .replace("wi fi", "wifi")
        .replace("vay fay", "wifi")
        .replace("vayfay", "wifi")
        .replace("blue tooth", "bluetooth")
}

fn understand(folded: &str) -> Option<Command> {
    let mut words: Vec<&str> = folded.split(' ').filter(|w| !w.is_empty()).collect();
    while words
        .first()
        .is_some_and(|w| ["hadi", "lutfen"].contains(w))
    {
        words.remove(0);
    }
    while words.last() == Some(&"lutfen") {
        words.pop();
    }
    // A spoken password is caught wherever it stands and however long the sentence runs, so it
    // goes on to no model.
    if password(&words) {
        return Some(Command::WifiPassword);
    }
    if words.is_empty() || words.len() > MAX_WORDS {
        return None;
    }
    screenshot(&words)
        .or_else(|| wifi_list(&words))
        .or_else(|| connect(&words))
        .or_else(|| rain(&words))
        .or_else(|| screen_time(&words))
        .or_else(|| on_top(&words))
        .or_else(|| eject(&words))
        .or_else(|| desktop_icons(&words))
        .or_else(|| batteries(&words))
}

/// `words` without one of the verb forms at its end; longer forms are listed first.
fn without<'a, 'w>(words: &'a [&'w str], verbs: &[&str]) -> Option<&'a [&'w str]> {
    let said = words.join(" ");
    verbs.iter().find_map(|verb| {
        let head = said.strip_suffix(verb)?;
        if !head.is_empty() && !head.ends_with(' ') {
            return None;
        }
        Some(&words[..words.len() - verb.split(' ').count()])
    })
}

fn screenshot(words: &[&str]) -> Option<Command> {
    const VERBS: &[&str] = &[
        "alir misin",
        "alabilir misin",
        "alsana",
        "al",
        "ceker misin",
        "ceksene",
        "cek",
        "kaydet",
    ];
    let what = without(words, VERBS)?.join(" ");
    [
        "ekran goruntusu",
        "bir ekran goruntusu",
        "ekranin goruntusunu",
        "ekran goruntusunu",
        "ekran resmi",
        "ekranin resmini",
        "screenshot",
    ]
    .contains(&what.as_str())
    .then_some(Command::Screenshot)
}

fn wifi_list(words: &[&str]) -> Option<Command> {
    const NETWORKS: &[&str] = &[
        "wifi aglari",
        "wifi aglarini",
        "kablosuz aglari",
        "kablosuz aglarini",
        "aglari",
        "cevredeki aglari",
        "cevredeki wifi aglarini",
        "kayitli aglari",
    ];
    const VERBS: &[&str] = &[
        "listeler misin",
        "listele",
        "goster",
        "tara",
        "say",
        "soyle",
    ];
    let asked = [
        "hangi wifi aglari var",
        "hangi aglar var",
        "wifi aglari neler",
        "hangi wifi var",
    ]
    .contains(&words.join(" ").as_str());
    let ordered =
        without(words, VERBS).is_some_and(|what| NETWORKS.contains(&what.join(" ").as_str()));
    (asked || ordered).then_some(Command::WifiList)
}

fn wireless(word: &str) -> bool {
    word.starts_with("wifi") || word.starts_with("kablosuz")
}

/// Whether `word` may be a password itself: it holds a digit and is no hour or small number with
/// its ending ("10da", "9").
fn value(word: &str) -> bool {
    let rest = word.trim_start_matches(|c: char| c.is_ascii_digit());
    let number = word.len() - rest.len();
    let small = (1..=2).contains(&number)
        && rest.len() <= 4
        && !rest.contains(|c: char| c.is_ascii_digit());
    word.contains(|c: char| c.is_ascii_digit()) && !small
}

/// A network's password said together with the network, to join it or with the password in it; a
/// question or a reminder about one is neither.
fn password(words: &[&str]) -> bool {
    const NETWORK: &[&str] = &[
        "ag", "aga", "agi", "agin", "agim", "agina", "agima", "aginin", "agimin", "agimiz",
        "agimizin", "aginda", "agimda",
    ];
    let named = words
        .iter()
        .any(|w| w.starts_with("sifre") || w.starts_with("parola"))
        && words.iter().any(|w| wireless(w) || NETWORK.contains(w));
    let join = words.iter().any(|w| w.starts_with("baglan"))
        && !words.iter().any(|w| w.starts_with("hatirlat"));
    // Digits said one by one or in short groups: "12 34 56 78".
    let spelled = words.windows(3).any(|run| {
        run.iter()
            .all(|w| (1..=3).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_digit()))
    });
    named && (join || spelled || words.iter().any(|w| value(w)))
}

/// `text` without the years that say when: "2027'de", "2027 de", "2027 yılında". A bare "2027"
/// may be the password, and so stays. Read before folding, which drops what follows an apostrophe.
fn undated(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let year =
        |w: &str| w.len() == 4 && w.starts_with("20") && w.bytes().all(|b| b.is_ascii_digit());
    let ends = |w: &str| ["de", "da", "te", "ta", "ye", "ya"].contains(&w);
    let dated = |at: usize| {
        let word = words[at];
        match word.split_once(['\'', '’']) {
            Some((number, ending)) => year(number) && ends(ending),
            None => {
                year(word)
                    && words.get(at + 1).is_some_and(|next| {
                        let next = nyx_intent::fold(next);
                        ends(&next) || next.starts_with("yili")
                    })
            }
        }
    };
    let kept: Vec<&str> = (0..words.len())
        .filter(|&at| !dated(at))
        .map(|at| words[at])
        .collect();
    kept.join(" ")
}

fn connect(words: &[&str]) -> Option<Command> {
    const VERBS: &[&str] = &[
        "baglanabilir misin",
        "baglanir misin",
        "baglansana",
        "baglan",
        "baglar misin",
        "baglasana",
        "bagla",
    ];
    let head = without(words, VERBS)?;
    let (&last, before) = head.split_last()?;
    let bluetooth = head
        .iter()
        .any(|w| w.starts_with("bluetooth") || w.starts_with("blutut"));
    let kind = match last {
        "kulakliga" | "kulakligima" | "kulakligimi" | "kulakligi" | "kulaklik" => {
            Some(Device::Headset)
        }
        "hoparlore" | "hoparlorume" | "hoparlorumu" | "hoparloru" | "hoparlor" => {
            Some(Device::Speaker)
        }
        "cihazina" | "cihazima" | "cihazini" | "aygitina" | "aygitima" | "aygitini" => {
            Some(Device::Any)
        }
        _ => None,
    };
    if bluetooth || kind.is_some() {
        let name = head
            .iter()
            .take(head.len() - usize::from(kind.is_some()))
            .filter(|w| {
                !["bluetooth", "blutut", "kablosuz"]
                    .iter()
                    .any(|b| w.starts_with(b))
            })
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        return Some(Command::BluetoothConnect {
            name,
            kind: kind.unwrap_or(Device::Any),
        });
    }
    let network = [
        "agina",
        "aga",
        "wifi",
        "wifiye",
        "wifisine",
        "kablosuza",
        "kablosuzuna",
    ];
    if !network.contains(&last) {
        return None;
    }
    let name = before
        .iter()
        .skip_while(|w| wireless(w))
        .copied()
        .filter(|w| *w != "wifi")
        .collect::<Vec<_>>()
        .join(" ");
    Some(Command::WifiConnect(name))
}

fn rain(words: &[&str]) -> Option<Command> {
    let (&verb, head) = words.split_last()?;
    let on = match verb {
        "ac" => true,
        "kapat" => false,
        _ => return None,
    };
    [
        "yagmur uyarisi",
        "yagmur uyarisini",
        "yagmur uyarilarini",
        "yagis uyarisini",
    ]
    .contains(&head.join(" ").as_str())
    .then_some(Command::RainSwitch(on))
}

fn on_top(words: &[&str]) -> Option<Command> {
    const WINDOW: &[&str] = &[
        "pencereyi",
        "bu pencereyi",
        "bunu",
        "ondeki pencereyi",
        "pencere",
    ];
    let said = words.join(" ");
    let does = |verbs: &[&str]| {
        verbs.iter().any(|verb| {
            let head = said.strip_suffix(verb).map(str::trim_end);
            head.is_some_and(|head| WINDOW.contains(&head))
        })
    };
    if does(&[
        "hep ustte tut",
        "her zaman ustte tut",
        "surekli ustte tut",
        "ustte tut",
        "ustte tutar misin",
        "ustte sabitle",
    ]) {
        return Some(Command::KeepOnTop(true));
    }
    let bare = ["ustte tutmayi birak", "ustte tutma"].contains(&said.as_str());
    let gone = does(&[
        "ustte tutmayi birak",
        "artik ustte tutma",
        "ustte tutma",
        "ustten indir",
    ]);
    (bare || gone).then_some(Command::KeepOnTop(false))
}

fn eject(words: &[&str]) -> Option<Command> {
    const VERBS: &[&str] = &[
        "guvenli bir sekilde cikar",
        "guvenli sekilde cikar",
        "guvenle cikar",
        "guvenli cikar",
        "guvenle kaldir",
        "cikarir misin",
        "cikarsana",
        "cikar",
    ];
    const DRIVE: &[&str] = &[
        "usb",
        "usbyi",
        "usb yi",
        "usb bellegi",
        "usb bellegimi",
        "usb surucusunu",
        "usb diski",
        "flash bellegi",
        "flash bellegimi",
        "flash diski",
        "harici diski",
        "harici diskimi",
        "tasinabilir diski",
    ];
    let what = without(words, VERBS)?;
    if DRIVE.contains(&what.join(" ").as_str()) {
        return Some(Command::Eject(None));
    }
    let [letter, "surucusunu" | "surucuyu" | "diskini"] = what else {
        return None;
    };
    let mut letters = letter.chars();
    let letter = letters.next().filter(char::is_ascii_lowercase)?;
    let one = letters.next().is_none();
    one.then(|| Command::Eject(Some(letter.to_ascii_uppercase())))
}

fn desktop_icons(words: &[&str]) -> Option<Command> {
    const ICONS: &[&str] = &[
        "masaustu simgelerini",
        "masaustu simgeleri",
        "masaustundeki simgeleri",
        "masaustu ikonlarini",
        "masaustundeki ikonlari",
    ];
    let does = |verbs| without(words, verbs).is_some_and(|w| ICONS.contains(&w.join(" ").as_str()));
    if does(&["gizle", "gizler misin", "sakla", "kapat"]) {
        Some(Command::DesktopIcons(false))
    } else if does(&["goster", "gosterir misin", "geri getir", "ac"]) {
        Some(Command::DesktopIcons(true))
    } else {
        None
    }
}

/// The batteries of the devices; "pil kaç" alone is the computer's own and is answered elsewhere.
fn batteries(words: &[&str]) -> Option<Command> {
    const WHOSE: &[&str] = &[
        "cihazlarin",
        "cihazlarimin",
        "aygitlarin",
        "bluetooth cihazlarinin",
        "bluetooth cihazlarimin",
        "kulakligin",
        "kulakligimin",
        "farenin",
        "faremin",
        "mouseun",
        "klavyenin",
        "klavyemin",
        "kolun",
        "kolumun",
        "xbox kolunun",
        "oyun kolunun",
    ];
    const ASKED: &[&str] = &[
        "pili ne kadar kaldi",
        "pili ne kadar",
        "pili kac",
        "pili yuzde kac",
        "sarji ne kadar kaldi",
        "sarji ne kadar",
        "sarji kac",
        "sarji yuzde kac",
        "pil durumu",
        "pilleri ne durumda",
        "pilleri",
        "pili",
    ];
    let whole = ["cihaz pilleri", "aygit pilleri"].contains(&words.join(" ").as_str());
    let asked = without(words, ASKED).is_some_and(|w| WHOSE.contains(&w.join(" ").as_str()));
    (whole || asked).then_some(Command::Batteries)
}

fn screen_time(words: &[&str]) -> Option<Command> {
    const ASKING: &[&str] = &[
        "ne",
        "kadar",
        "kac",
        "saat",
        "benim",
        "goster",
        "soyle",
        "oldu",
        "nedir",
        "rapor",
        "raporu",
        "listele",
        "toplam",
        "uygulama",
        "uygulamalara",
        "gore",
    ];
    const WHEN: &[&str] = &[
        "bugun", "bugunku", "dun", "dunku", "bu", "hafta", "haftaki", "haftalik", "son", "7",
        "yedi", "gun", "gunde", "gunluk", "gunlere",
    ];
    const COMPUTER: &[&str] = &[
        "bilgisayar",
        "bilgisayari",
        "bilgisayarimi",
        "bilgisayarda",
        "bilgisayarimda",
        "bilgisayar basinda",
        "bilgisayarin basinda",
        "bilgisayarimin basinda",
        "ekran basinda",
    ];
    let time = words
        .windows(2)
        .position(|w| w[0] == "ekran" && w[1].starts_with("sure"));
    if let Some(at) = time {
        let after = &words[at + 2..];
        let only = |verbs: &[&str]| {
            at == 0 && after.last().is_some_and(|v| verbs.contains(v)) && {
                let between = &after[..after.len() - 1];
                between.iter().all(|w| {
                    ["takibi", "takibini", "kaydini", "kayitlarini", "gecmisini"].contains(w)
                })
            }
        };
        if only(&["sil", "temizle"]) {
            return Some(Command::ScreenTimeDelete);
        }
        if only(&["ac"]) {
            return Some(Command::ScreenTimeSwitch(true));
        }
        if only(&["kapat", "durdur"]) {
            return Some(Command::ScreenTimeSwitch(false));
        }
    }
    let used = without(words, &["kullandim", "zaman gecirdim", "vakit gecirdim"]);
    if let Some(head) = used {
        if !head.windows(2).any(|w| w == ["ne", "kadar"]) {
            return None;
        }
        let app = app_of(head, ASKING, WHEN)?;
        // Without a name it is a question about something else.
        return app.map(|app| Command::ScreenTime {
            period: period(words),
            app: Some(app).filter(|app| !COMPUTER.contains(&app.as_str())),
        });
    }
    let at = time?;
    // A name stands before "ekran süresi"; after it come only the question's own words.
    let asks = |w: &&str| ASKING.contains(w) || WHEN.contains(w);
    if !words[at + 2..].iter().all(asks) {
        return None;
    }
    let rest: Vec<&str> = words[..at]
        .iter()
        .chain(&words[at + 2..])
        .copied()
        .collect();
    Some(Command::ScreenTime {
        period: period(words),
        app: app_of(&rest, ASKING, WHEN)?,
    })
}

/// The words that name an app, once those of the question are gone; `None` when they are too many
/// to be a name, are an order, or name a time that is not told.
fn app_of(words: &[&str], asking: &[&str], when: &[&str]) -> Option<Option<String>> {
    let name: Vec<&str> = words
        .iter()
        .filter(|w| !asking.contains(w) && !when.contains(w))
        .copied()
        .collect();
    let order = name
        .iter()
        .any(|w| ["ac", "kapat", "sil", "temizle", "yap", "ayarla"].contains(w));
    let other_time = name
        .iter()
        .any(|w| ["gecen", "onceki", "evvelsi", "ay", "ayki", "yil", "yilki"].contains(w));
    (name.len() <= MAX_APP && !order && !other_time)
        .then(|| (!name.is_empty()).then(|| name.join(" ")))
}

fn period(words: &[&str]) -> Period {
    if words.iter().any(|w| ["dun", "dunku"].contains(w)) {
        Period::Yesterday
    } else if words
        .iter()
        .any(|w| w.starts_with("hafta") || *w == "gunlere" || *w == "7" || *w == "yedi")
    {
        Period::Week
    } else {
        Period::Today
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(said: &[&str], want: Option<Command>) {
        for text in said {
            assert_eq!(parse(text), want, "{text}");
        }
    }

    #[test]
    fn screenshots() {
        check(
            &[
                "Ekran görüntüsü al.",
                "ekran görüntüsü alır mısın",
                "Lütfen ekranın resmini çek",
                "screenshot al",
            ],
            Some(Command::Screenshot),
        );
        check(&["ekran görüntüsü alma", "ekran görüntüsü nerede"], None);
    }

    #[test]
    fn wifi_networks_are_listed_and_joined_by_name() {
        check(
            &[
                "Wi-Fi ağlarını listele",
                "hangi wifi ağları var",
                "kablosuz ağları göster",
            ],
            Some(Command::WifiList),
        );
        check(
            &["Ev Ağım ağına bağlan", "wi-fi ev ağım ağına bağlanır mısın"],
            Some(Command::WifiConnect("ev agim".into())),
        );
        check(
            &["Wi-Fi'ye bağlan", "kablosuz ağa bağlan"],
            Some(Command::WifiConnect(String::new())),
        );
        check(
            &[
                "wifi ev ağına şifre 1234 ile bağlan",
                "ofis wifisine parolayla bağlan",
                "wifi'ye bağlan, şifre abcd1234",
                "wi-fi şifresi abcd1234",
                "wifi şifresi 1 2 3 4 5 6 7 8",
                "wifi'ye şifre a b c 1 2 3 4 5 6 7 8 ile bağlan",
                "evdeki ağın şifresi abcd1234 onunla bağlanmanı istiyorum hadi bakalım bir dene lütfen",
            ],
            Some(Command::WifiPassword),
        );
        // The radio's own orders stay with the rules.
        check(
            &[
                "wifi aç",
                "wifi'yi kapat",
                "wifi'ye bağlanma",
                "bağlan",
                "Ali'ye bağlan",
                "ağır bir şifre öner",
                "yarın wifi şifresini değiştirmeyi hatırlat",
                "yarın saat 10'da wifi şifresini değiştirmeyi hatırlat",
                "yarın 9'da wifi parolasını yenile",
                "wifi şifresiyle bağlanmayı hatırlat",
                "wifi şifresi nasıl değiştirilir",
                "wifi şifremi unuttum ne yapmalıyım",
                "google'da wifi şifresi kırma ara",
            ],
            None,
        );
    }

    #[test]
    fn the_computer_and_other_times_are_no_app() {
        let all = |period| Some(Command::ScreenTime { period, app: None });
        check(
            &[
                "bugün bilgisayarda ne kadar zaman geçirdim",
                "bugün bilgisayar başında ne kadar vakit geçirdim",
                "ekran başında ne kadar zaman geçirdim",
                "bilgisayarımı ne kadar kullandım",
            ],
            all(Period::Today),
        );
        // Only today, yesterday and the last week are told.
        check(
            &[
                "geçen hafta ekran sürem ne kadar",
                "bu ay ekran sürem",
                "geçen ay ekran sürem",
                "evvelsi gün ekran sürem",
                "geçen hafta Discord'u ne kadar kullandım",
            ],
            None,
        );
    }

    #[test]
    fn a_wireless_headset_is_no_name() {
        let headset = |name: &str| {
            Some(Command::BluetoothConnect {
                name: name.into(),
                kind: Device::Headset,
            })
        };
        check(&["kablosuz kulaklığıma bağlan"], headset(""));
        check(&["kablosuz Sony kulaklığa bağlan"], headset("sony"));
    }

    #[test]
    fn bluetooth_devices_are_joined() {
        let join = |name: &str, kind| {
            Some(Command::BluetoothConnect {
                name: name.into(),
                kind,
            })
        };
        check(
            &["kulaklığıma bağlan", "Kulaklığı bağla"],
            join("", Device::Headset),
        );
        check(&["Sony kulaklığa bağlan"], join("sony", Device::Headset));
        check(&["hoparlörü bağla"], join("", Device::Speaker));
        check(
            &["bluetooth JBL Flip'e bağlan"],
            join("jbl flip", Device::Any),
        );
        check(&["JBL Flip cihazına bağlan"], join("jbl flip", Device::Any));
        check(
            &[
                "bluetooth'u aç",
                "bluetooth bağlantısını kapat",
                "kulaklığı bağlama",
            ],
            None,
        );
    }

    #[test]
    fn screen_time_is_asked_switched_and_deleted() {
        let asked = |period, app: Option<&str>| {
            Some(Command::ScreenTime {
                period,
                app: app.map(str::to_owned),
            })
        };
        check(
            &["ekran sürem ne kadar", "bugünkü ekran süresi"],
            asked(Period::Today, None),
        );
        check(
            &["dün ekran sürem kaç saat"],
            asked(Period::Yesterday, None),
        );
        check(
            &["bu haftaki ekran süremi göster"],
            asked(Period::Week, None),
        );
        check(
            &["Chrome ekran süresi"],
            asked(Period::Today, Some("chrome")),
        );
        check(
            &["dün Discord'da ne kadar zaman geçirdim"],
            asked(Period::Yesterday, Some("discord")),
        );
        check(
            &["bilgisayarı ne kadar kullandım"],
            asked(Period::Today, None),
        );
        check(
            &["ekran süresini aç"],
            Some(Command::ScreenTimeSwitch(true)),
        );
        check(
            &["ekran süresi takibini kapat"],
            Some(Command::ScreenTimeSwitch(false)),
        );
        check(
            &["ekran süresi kayıtlarını sil", "ekran süremi sil"],
            Some(Command::ScreenTimeDelete),
        );
        check(
            &[
                "ekran parlaklığını artır",
                "ne kadar kullandım",
                "ekran süresini silme",
            ],
            None,
        );
    }

    #[test]
    fn the_rain_warning_is_switched_and_weather_questions_are_left_alone() {
        check(&["yağmur uyarısını aç"], Some(Command::RainSwitch(true)));
        check(
            &["Yağmur uyarılarını kapat"],
            Some(Command::RainSwitch(false)),
        );
        check(&["yarın yağmur yağacak mı", "uyarıları kapat"], None);
    }

    #[test]
    fn none_of_the_table_of_commands_is_taken_over() {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../intent/data/phrases.tr.json")).unwrap();
        for entry in table.as_array().unwrap() {
            for phrase in entry["phrases"].as_array().unwrap() {
                let phrase = phrase.as_str().unwrap();
                if !phrase.contains('{') {
                    assert_eq!(parse(phrase), None, "{phrase}");
                }
            }
        }
    }

    #[test]
    fn a_password_said_in_groups_is_one() {
        check(
            &[
                "wifi şifresi 12 34 56 78",
                "ağımın parolası 123 45 67",
                "wifi şifresi 12 34 56 78 bunu aklında tut",
            ],
            Some(Command::WifiPassword),
        );
        check(&["wifi şifresi 12 34", "wifi ağları 1 2"], None);
    }

    #[test]
    fn a_year_in_a_reminder_is_no_password() {
        check(
            &[
                "2027'de wifi şifresini değiştirmeyi hatırlat",
                "2027 yılında wifi şifresini değiştirmeyi hatırlat",
            ],
            None,
        );
        // Anything that may be the password itself wins over the year.
        check(
            &[
                "2027'de wifi şifresi abcd1234 bunu hatırlat",
                "wifi şifresi 2027 bunu hatırlat",
                "wifi şifresini 2027 yap ve hatırlat",
                "wifi şifresi 2027'de",
            ],
            Some(Command::WifiPassword),
        );
    }

    #[test]
    fn a_window_is_kept_on_top() {
        check(
            &[
                "Pencereyi üstte tut.",
                "bu pencereyi hep üstte tut",
                "lütfen bunu üstte tutar mısın",
            ],
            Some(Command::KeepOnTop(true)),
        );
        check(
            &[
                "pencereyi üstte tutmayı bırak",
                "üstte tutmayı bırak",
                "bu pencereyi üstte tutma",
            ],
            Some(Command::KeepOnTop(false)),
        );
        check(&["sesi üstte tut", "üstte tut", "pencereyi kapat"], None);
    }

    #[test]
    fn a_usb_drive_is_ejected() {
        check(
            &[
                "USB'yi çıkar",
                "usb belleği güvenle çıkar",
                "Harici diski çıkar",
            ],
            Some(Command::Eject(None)),
        );
        check(&["E sürücüsünü çıkar"], Some(Command::Eject(Some('E'))));
        check(
            &[
                "çöpü çıkar",
                "abc sürücüsünü çıkar",
                "usb'yi çıkarma",
                "çıkar",
            ],
            None,
        );
    }

    #[test]
    fn desktop_icons_go_and_come() {
        check(
            &["Masaüstü simgelerini gizle", "masaüstü ikonlarını kapat"],
            Some(Command::DesktopIcons(false)),
        );
        check(
            &[
                "masaüstü simgelerini göster",
                "masaüstü simgelerini geri getir",
            ],
            Some(Command::DesktopIcons(true)),
        );
        check(&["masaüstünü göster", "simgeleri gizle"], None);
    }

    #[test]
    fn the_batteries_of_devices_are_not_the_computers() {
        check(
            &[
                "kulaklığımın pili ne kadar?",
                "cihazların pili",
                "farenin şarjı kaç",
                "cihaz pilleri",
            ],
            Some(Command::Batteries),
        );
        check(&["pil kaç", "pil ne kadar kaldı", "telefonumun pili"], None);
    }
}
