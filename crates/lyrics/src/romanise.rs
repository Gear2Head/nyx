//! Letter-by-letter transliteration; no dictionaries, so results are approximate.

/// Latin spelling of Cyrillic, Greek, Hangul and kana; other characters pass through.
/// `None` when there is nothing to convert, or when Han characters are present,
/// since their reading cannot be known without a dictionary.
pub fn romanise(text: &str) -> Option<String> {
    if text.chars().any(is_han) {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut converted = false;
    let mut i = 0;
    while i < chars.len() {
        let used = cyrillic(&chars, i, &mut out)
            .or_else(|| greek(&chars, i, &mut out))
            .or_else(|| hangul(&chars, i, &mut out))
            .or_else(|| kana(&chars, i, &mut out));
        match used {
            Some(n) => {
                converted = true;
                i += n;
            }
            None => {
                match chars[i] {
                    '、' => out.push_str(", "),
                    '。' => out.push_str(". "),
                    '・' => out.push(' '),
                    c => out.push(c),
                }
                i += 1;
            }
        }
    }
    converted.then(|| out.trim_end().to_string())
}

fn is_han(c: char) -> bool {
    matches!(c, '々' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Appends `latin`, capitalised the Turkish way (i to İ) if `source` was uppercase.
fn push_cased(out: &mut String, source: char, latin: &str) {
    let mut rest = latin.chars();
    match rest.next() {
        Some(first) if source.is_uppercase() => {
            if first == 'i' {
                out.push('İ');
            } else {
                out.extend(first.to_uppercase());
            }
            out.push_str(rest.as_str());
        }
        _ => out.push_str(latin),
    }
}

fn cyrillic(chars: &[char], i: usize, out: &mut String) -> Option<usize> {
    let latin = match lower(chars[i]) {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' | 'ґ' => "g",
        'д' => "d",
        // Iotated at the start of a word and after vowels or signs.
        'е' => {
            let after = i.checked_sub(1).map(|p| lower(chars[p]));
            match after {
                Some(p) if p.is_alphabetic() && !"аеёиоуыэюяъьіїє".contains(p) => {
                    "e"
                }
                _ => "ye",
            }
        }
        // The hushing consonants already carry the glide.
        'ё' if i
            .checked_sub(1)
            .is_some_and(|p| "жчшщ".contains(lower(chars[p]))) =>
        {
            "o"
        }
        'ё' => "yo",
        'ж' => "j",
        'з' => "z",
        'и' | 'і' => "i",
        'й' | 'ј' => "y",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' | 'ў' => "u",
        'ф' => "f",
        'х' => "h",
        'ц' => "ts",
        'ч' => "ç",
        'ш' => "ş",
        'щ' => "şç",
        'ъ' | 'ь' => "",
        'ы' => "ı",
        'э' => "e",
        'ю' => "yu",
        'я' => "ya",
        'є' => "ye",
        'ї' => "yi",
        'ђ' => "đ",
        'љ' => "ly",
        'њ' => "ny",
        'ћ' => "ç",
        'џ' => "c",
        _ => return None,
    };
    push_cased(out, chars[i], latin);
    Some(1)
}

/// Lowercase letter without its accent, and whether it had one.
fn greek_base(c: char) -> (char, bool) {
    match lower(c) {
        'ά' => ('α', true),
        'έ' => ('ε', true),
        'ή' => ('η', true),
        'ί' | 'ϊ' | 'ΐ' => ('ι', true),
        'ό' => ('ο', true),
        'ύ' | 'ϋ' | 'ΰ' => ('υ', true),
        'ώ' => ('ω', true),
        c => (c, false),
    }
}

fn greek(chars: &[char], i: usize, out: &mut String) -> Option<usize> {
    let (a, accented) = greek_base(chars[i]);
    if !matches!(a, 'α'..='ω') {
        return None;
    }
    let b = chars.get(i + 1).map_or(' ', |&c| greek_base(c).0);
    let word_start = i == 0 || !chars[i - 1].is_alphabetic();
    // An accent on the first vowel, or a diaeresis on the second, splits a digraph.
    let second_splits = chars
        .get(i + 1)
        .is_some_and(|&c| matches!(lower(c), 'ϊ' | 'ϋ' | 'ΐ' | 'ΰ'));
    let pair = match (a, b) {
        _ if accented || second_splits => None,
        ('ο', 'υ') => Some("u"),
        ('ε' | 'ο', 'ι') => Some("i"),
        ('α', 'ι') => Some("e"),
        ('α' | 'ε', 'υ') => {
            let voiceless = chars
                .get(i + 2)
                .is_some_and(|&c| "θκξπσςτφχψ".contains(greek_base(c).0));
            Some(match (a, voiceless) {
                ('α', false) => "av",
                ('α', true) => "af",
                (_, false) => "ev",
                (_, true) => "ef",
            })
        }
        ('μ', 'π') => Some(if word_start { "b" } else { "mb" }),
        ('ν', 'τ') => Some(if word_start { "d" } else { "nd" }),
        ('γ', 'κ') => Some(if word_start { "g" } else { "ng" }),
        ('γ', 'γ') => Some("ng"),
        ('τ', 'ζ') => Some("c"),
        _ => None,
    };
    if let Some(latin) = pair {
        push_cased(out, chars[i], latin);
        return Some(2);
    }
    let latin = match a {
        'α' => "a",
        'β' => "v",
        'γ' => "g",
        'δ' => "d",
        'ε' => "e",
        'ζ' => "z",
        'η' | 'ι' | 'υ' => "i",
        'θ' => "th",
        'κ' => "k",
        'λ' => "l",
        'μ' => "m",
        'ν' => "n",
        'ξ' => "ks",
        'ο' | 'ω' => "o",
        'π' => "p",
        'ρ' => "r",
        'σ' | 'ς' => "s",
        'τ' => "t",
        'φ' => "f",
        'χ' => "h",
        'ψ' => "ps",
        _ => return None,
    };
    push_cased(out, chars[i], latin);
    Some(1)
}

/// Initial, vowel and final indices of a precomposed Hangul syllable.
fn syllable(c: char) -> Option<(usize, usize, usize)> {
    let n = match c {
        '\u{AC00}'..='\u{D7A3}' => c as usize - 0xAC00,
        _ => return None,
    };
    Some((n / 588, n % 588 / 28, n % 28))
}

fn hangul(chars: &[char], i: usize, out: &mut String) -> Option<usize> {
    const INITIAL: [&str; 19] = [
        "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t",
        "p", "h",
    ];
    const VOWEL: [&str; 21] = [
        "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo",
        "we", "wi", "yu", "eu", "ui", "i",
    ];
    const FINAL: [&str; 28] = [
        "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "l", "l", "l", "p", "l", "m", "p",
        "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
    ];
    // A final before a silent initial carries over: (what stays, what moves).
    const LINKED: [(&str, &str); 28] = [
        ("", ""),
        ("", "g"),
        ("", "kk"),
        ("k", "s"),
        ("", "n"),
        ("n", "j"),
        ("", "n"),
        ("", "d"),
        ("", "r"),
        ("l", "g"),
        ("l", "m"),
        ("l", "b"),
        ("l", "s"),
        ("l", "t"),
        ("l", "p"),
        ("", "r"),
        ("", "m"),
        ("", "b"),
        ("p", "s"),
        ("", "s"),
        ("", "ss"),
        ("ng", ""),
        ("", "j"),
        ("", "ch"),
        ("", "k"),
        ("", "t"),
        ("", "p"),
        ("", ""),
    ];
    const SILENT: usize = 11;
    const RIEUL: (usize, usize) = (5, 8);

    let (initial, vowel, last) = syllable(chars[i])?;
    let previous = i.checked_sub(1).and_then(|p| syllable(chars[p]));
    out.push_str(match previous {
        Some((_, _, f)) if initial == SILENT => LINKED[f].1,
        Some((_, _, f)) if initial == RIEUL.0 && f == RIEUL.1 => "l",
        _ => INITIAL[initial],
    });
    out.push_str(VOWEL[vowel]);
    let linked = chars
        .get(i + 1)
        .and_then(|&c| syllable(c))
        .is_some_and(|next| next.0 == SILENT);
    out.push_str(if linked { LINKED[last].0 } else { FINAL[last] });
    Some(1)
}

/// Katakana shares hiragana's layout 0x60 code points higher.
fn hiragana(c: char) -> char {
    match c {
        '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        c => c,
    }
}

/// Hepburn readings of U+3041..=U+3096, in code point order.
const KANA: [&str; 86] = [
    "a", "a", "i", "i", "u", "u", "e", "e", "o", "o", "ka", "ga", "ki", "gi", "ku", "gu", "ke",
    "ge", "ko", "go", "sa", "za", "shi", "ji", "su", "zu", "se", "ze", "so", "zo", "ta", "da",
    "chi", "ji", "", "tsu", "zu", "te", "de", "to", "do", "na", "ni", "nu", "ne", "no", "ha", "ba",
    "pa", "hi", "bi", "pi", "fu", "bu", "pu", "he", "be", "pe", "ho", "bo", "po", "ma", "mi", "mu",
    "me", "mo", "ya", "ya", "yu", "yu", "yo", "yo", "ra", "ri", "ru", "re", "ro", "wa", "wa", "i",
    "e", "o", "n", "vu", "ka", "ke",
];

fn reading(c: char) -> Option<&'static str> {
    let index = (hiragana(c) as u32).checked_sub(0x3041)?;
    KANA.get(index as usize).copied()
}

fn kana(chars: &[char], i: usize, out: &mut String) -> Option<usize> {
    let c = hiragana(chars[i]);
    let next = chars.get(i + 1).map(|&c| hiragana(c));
    if c == 'ー' {
        // Only a long mark when it follows a vowel sound.
        let vowel = out.chars().last().filter(|v| "aiueo".contains(*v))?;
        out.push(vowel);
        return Some(1);
    }
    if c == 'っ' {
        // Doubles the next consonant; "ch" doubles as "tch" in Hepburn.
        if let Some(r) = next.and_then(reading) {
            match r.chars().next() {
                Some('c') => out.push('t'),
                Some(first) if !"aiueo".contains(first) => out.push(first),
                _ => {}
            }
        }
        return Some(1);
    }
    let base = reading(c)?;
    if c == 'ん'
        && next
            .and_then(reading)
            .is_some_and(|r| r.starts_with(['a', 'i', 'u', 'e', 'o', 'y']))
    {
        out.push_str("n'");
        return Some(1);
    }
    match next {
        Some(small @ ('ゃ' | 'ゅ' | 'ょ')) if base.len() > 1 && base.ends_with('i') => {
            let stem = &base[..base.len() - 1];
            let glide = reading(small)?;
            out.push_str(stem);
            let palatal = matches!(stem, "sh" | "ch" | "j");
            out.push_str(if palatal { &glide[1..] } else { glide });
            Some(2)
        }
        Some(small @ ('ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ'))
            if matches!(c, 'う' | 'ふ' | 'ゔ' | 'て' | 'で' | 'し' | 'じ' | 'ち') =>
        {
            let stem = if c == 'う' {
                "w"
            } else {
                &base[..base.len() - 1]
            };
            out.push_str(stem);
            out.push_str(reading(small)?);
            Some(2)
        }
        _ => {
            out.push_str(base);
            Some(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::romanise;

    fn check(cases: &[(&str, &str)]) {
        for (from, to) in cases {
            assert_eq!(romanise(from).as_deref(), Some(*to), "{from}");
        }
    }

    #[test]
    fn cyrillic() {
        check(&[
            ("Привет, мир!", "Privet, mir!"),
            ("Ещё щи и чай", "Yeşço şçi i çay"),
            ("Ёлка", "Yolka"),
            ("Если мы", "Yesli mı"),
            ("Июнь", "İyun"),
            ("объект", "obyekt"),
        ]);
    }

    #[test]
    fn greek() {
        check(&[
            ("Καλημέρα κόσμε", "Kalimera kosme"),
            ("μπαμπάς", "bambas"),
            ("Ουρανός αυτός ευγενία", "Uranos aftos evgenia"),
            ("Μάιος καϊκι", "Maios kaiki"),
        ]);
    }

    #[test]
    fn hangul() {
        check(&[
            ("안녕하세요", "annyeonghaseyo"),
            ("한국어", "hangugeo"),
            ("사랑해 you", "saranghae you"),
            ("빨래 좋아", "ppallae joa"),
            ("없어", "eopseo"),
        ]);
    }

    #[test]
    fn kana() {
        check(&[
            ("こんにちは", "konnichiha"),
            ("きょうしゃちゅ", "kyoushachu"),
            ("がっこう まっちゃ", "gakkou matcha"),
            ("コーヒー", "koohii"),
            ("ファイル ティー ウィ", "fairu tii wi"),
            ("しんや", "shin'ya"),
            ("はい、そう。", "hai, sou."),
        ]);
    }

    #[test]
    fn nothing_to_do_or_han() {
        for text in ["", "Merhaba dünya", "123 ♪ 。ー", "君の名は", "時々"] {
            assert_eq!(romanise(text), None, "{text}");
        }
    }
}
