//! A sentence as numbers and folded words.

use nyx_intent::fold;

use crate::number::{self, Part};

/// The case a number was said in; it tells which number the others work on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    None,
    /// "250'nin"
    Of,
    /// "18'i", also the possessive after "yüzde".
    The,
    /// "3'e"
    To,
    /// "10'dan"
    From,
    /// "3'le"
    With,
}

const CASES: &[(&str, Case)] = &[
    ("nin", Case::Of),
    ("nun", Case::Of),
    ("in", Case::Of),
    ("un", Case::Of),
    ("dan", Case::From),
    ("den", Case::From),
    ("tan", Case::From),
    ("ten", Case::From),
    ("yla", Case::With),
    ("yle", Case::With),
    ("la", Case::With),
    ("le", Case::With),
    ("yi", Case::The),
    ("yu", Case::The),
    ("si", Case::The),
    ("su", Case::The),
    ("i", Case::The),
    ("u", Case::The),
    ("ya", Case::To),
    ("ye", Case::To),
    ("a", Case::To),
    ("e", Case::To),
];

pub fn case(suffix: &str) -> Option<Case> {
    CASES.iter().find(|(s, _)| *s == suffix).map(|(_, c)| *c)
}

/// A folded word that ends in a case, as every way to cut it.
pub fn cuts(word: &str) -> impl Iterator<Item = (&str, Case)> {
    CASES
        .iter()
        .filter_map(move |(s, case)| Some((word.strip_suffix(s)?, *case)))
}

#[derive(Debug)]
pub enum Token {
    /// Digits and at most one dot, as Rust reads them.
    Digits(String, Case),
    Named(Part, Case),
    /// "3/4" written tight.
    Ratio(String, String, Case),
    Word(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item<'a> {
    Num(f64, Case),
    /// "üçte iki", "3/4"
    Fraction(f64, Case),
    /// A folded word, or an operator or bracket: "+", "-", "*", "/", "^", "(" or ")".
    Word(&'a str),
}

pub struct Said {
    pub tokens: Vec<Token>,
    /// A dash or a slash between two digits, which may as well be a date, a score or a phone
    /// number: arithmetic only when it is asked for.
    pub unsure: bool,
}

/// Said to be polite or to her, wherever they stand.
const FILLERS: &str = "\
    hey nyx peki acaba lutfen bana bize simdi hesapla hesaplar hesaplasana hesaplayabilir soyle \
    soyler soylesene soyleyebilir misin musun bakalim sence biliyor tam olarak";

/// `sentence` in its parts; `None` when it holds a sign no calculation has.
pub fn read(sentence: &str) -> Option<Said> {
    let chars: Vec<char> = sentence.chars().collect();
    let mut tokens = Vec::new();
    let mut unsure = false;
    // "$100" is said "100 dolar".
    let mut sign: Option<&str> = None;
    // A "parantez içinde" that the next comma closes.
    let mut inside = false;
    let mut i = 0;
    let digit = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
    let apostrophe = |i: usize| matches!(chars.get(i), Some('\'' | '’' | '‘'));
    while let Some(&c) = chars.get(i) {
        if c.is_ascii_digit() {
            let start = i;
            while digit(i) || (matches!(chars.get(i), Some('.' | ',')) && digit(i + 1)) {
                i += 1;
            }
            let mut digits = plain(&chars[start..i].iter().collect::<String>())?;
            // A tight "3/4" is one number; a longer chain is a date or plain division.
            let mut below = None;
            let raised = |i: usize| matches!(chars.get(i), Some('^' | '²' | '³'));
            if chars.get(i) == Some(&'/')
                && digit(i + 1)
                && !start
                    .checked_sub(1)
                    .is_some_and(|i| chars[i] == '/' || raised(i))
            {
                let end = (i + 1..).find(|&i| !digit(i)).unwrap_or(i + 1);
                let under: String = chars[i + 1..end].iter().collect();
                if !matches!(chars.get(end), Some('/' | '.' | ',') if digit(end + 1))
                    && !raised(end)
                    && under.parse::<f64>().is_ok_and(|under| under != 0.0)
                {
                    below = Some(under);
                    i = end;
                }
            }
            // "250'nin", and "250nin" without its apostrophe
            let from = i + usize::from(apostrophe(i));
            let end = letters(&chars, from);
            let suffix = fold(&chars[from..end].iter().collect::<String>());
            let case = match case(&suffix) {
                Some(case) => {
                    i = end;
                    case
                }
                None => {
                    i = from;
                    Case::None
                }
            };
            if let Some(under) = below {
                let over = std::mem::take(&mut digits);
                tokens.push(Token::Ratio(over, under, case));
            } else {
                tokens.push(Token::Digits(digits, case));
            }
            tokens.extend(sign.take().map(|s| Token::Word(s.into())));
            continue;
        }
        if c.is_alphabetic() {
            let start = i;
            while chars.get(i).is_some_and(|c| c.is_alphabetic())
                || (apostrophe(i) && letters(&chars, i + 1) > i + 1)
                || ('\u{300}'..='\u{36f}').contains(chars.get(i).unwrap_or(&' '))
            {
                i += 1;
            }
            let word: String = chars[start..i]
                .iter()
                .filter(|c| c.is_alphabetic())
                .collect();
            let mut word = fold(&word);
            // "km/h" and "m²"
            if chars.get(i) == Some(&'/') && letters(&chars, i + 1) > i + 1 {
                let end = letters(&chars, i + 1);
                word.push('/');
                word += &fold(&chars[i + 1..end].iter().collect::<String>());
                i = end;
            } else if word.ends_with('m')
                && let Some(power) = chars.get(i).and_then(|c| power(*c))
                && !digit(i + 1)
            {
                word.push(power);
                i += 1;
            }
            push(&mut tokens, word);
            if let [.., Token::Word(first), Token::Word(then)] = tokens.as_slice()
                && first == "parantez"
            {
                let bracket = match then.as_str() {
                    "ac" => "(",
                    "icinde" => {
                        inside = true;
                        "("
                    }
                    "kapa" | "kapat" => ")",
                    _ => continue,
                };
                tokens.truncate(tokens.len() - 2);
                tokens.push(Token::Word(bracket.into()));
            }
            continue;
        }
        let before = i.checked_sub(1).is_some_and(digit);
        let word = match c {
            '+' => "+",
            '*' | '×' | '·' => "*",
            '÷' => "/",
            '^' => "^",
            '(' => "(",
            ')' => ")",
            ',' if inside => {
                inside = false;
                ")"
            }
            '%' => "yuzde",
            '√' => "karekok",
            '°' => "derece",
            '=' => "eder",
            '²' if before => "karesi",
            '³' if before => "kupu",
            '-' | '−' | '–' | '/' => {
                unsure |= before;
                if c == '/' { "/" } else { "-" }
            }
            '$' | '€' | '£' | '₺' => {
                let name = match c {
                    '$' => "dolar",
                    '€' => "euro",
                    '£' => "sterlin",
                    _ => "lira",
                };
                if digit(i + 1) {
                    sign = Some(name);
                    ""
                } else {
                    name
                }
            }
            '.' | ',' | '?' | '!' | '…' | ';' | '"' | '“' | '”' | '«' | '»' => "",
            _ if c.is_whitespace() => "",
            _ => return None,
        };
        if !word.is_empty() {
            tokens.push(Token::Word(word.into()));
        }
        i += 1;
    }
    Some(Said { tokens, unsure })
}

fn letters(chars: &[char], from: usize) -> usize {
    let rest = chars.iter().skip(from);
    from + rest.take_while(|c| c.is_alphabetic()).count()
}

fn power(c: char) -> Option<char> {
    match c {
        '2' | '²' => Some('2'),
        '3' | '³' => Some('3'),
        _ => None,
    }
}

/// "1.250,5" as "1250.5". A dot parts thousands only before three digits, so "3.5" is a half more
/// than three.
fn plain(digits: &str) -> Option<String> {
    let (whole, part) = match digits.split_once(',') {
        Some((whole, part)) => (whole, Some(part)),
        None => (digits, None),
    };
    if part.is_some_and(|part| !number::digits(part)) {
        return None;
    }
    let groups: Vec<&str> = whole.split('.').collect();
    let thousands = (1..=3).contains(&groups[0].len())
        && !groups[0].starts_with('0')
        && groups[1..].iter().all(|g| g.len() == 3);
    match (groups.as_slice(), part) {
        ([whole], None) => Some((*whole).to_owned()),
        ([whole], Some(part)) => Some(format!("{whole}.{part}")),
        (groups, None) if thousands => Some(groups.concat()),
        (groups, Some(part)) if thousands => Some(format!("{}.{part}", groups.concat())),
        ([whole, part], None) => Some(format!("{whole}.{part}")),
        _ => None,
    }
}

fn push(tokens: &mut Vec<Token>, word: String) {
    if FILLERS.split(' ').any(|filler| filler == word) {
        return;
    }
    if let Some((part, case)) = number::part(&word) {
        return tokens.push(Token::Named(part, case));
    }
    let word = match word.as_str() {
        "arti" => "+",
        "eksi" => "-",
        "carpi" | "kere" | "x" => "*",
        "bolu" => "/",
        "uzeri" | "ussu" => "^",
        _ => return tokens.push(Token::Word(word)),
    };
    tokens.push(Token::Word(word.into()));
}

impl Said {
    /// Numbers of several words put together.
    pub fn items(&self) -> Vec<Item<'_>> {
        let mut items = Vec::new();
        let mut rest = self.tokens.as_slice();
        while let Some(first) = rest.first() {
            let after_number = matches!(items.last(), Some(Item::Num(_, Case::None)));
            let fraction = match first {
                Token::Ratio(over, under, case) => over
                    .parse::<f64>()
                    .ok()
                    .zip(under.parse::<f64>().ok())
                    .map(|(over, under)| (over / under, *case, 1)),
                _ if after_number => None,
                _ => spoken_fraction(rest),
            };
            if let Some((value, case, taken)) = fraction {
                items.push(Item::Fraction(value, case));
                rest = &rest[taken..];
                continue;
            }
            let taken = match (number::number(rest), first) {
                (Some((value, case, taken)), _) => {
                    items.push(Item::Num(value, case));
                    taken
                }
                (None, Token::Word(word)) => {
                    items.push(Item::Word(word));
                    1
                }
                // A number word that makes no number, which no rule knows.
                (None, _) => {
                    items.push(Item::Word("?"));
                    1
                }
            };
            rest = &rest[taken..];
        }
        items
    }
}

/// "üçte iki" and "3'te 2": the value, its case and the tokens taken. Only a part of the whole,
/// and not "ikide bir", which is "every now and then".
fn spoken_fraction(tokens: &[Token]) -> Option<(f64, Case, usize)> {
    const AT: [&str; 4] = ["de", "da", "te", "ta"];
    let (under, at) = match tokens {
        [Token::Word(word), ..] => {
            let stem = AT.iter().find_map(|end| word.strip_suffix(end))?;
            match number::part(stem)? {
                (Part::Small(n), Case::None) => (f64::from(n), 1),
                (Part::Scale(n), Case::None) => (n, 1),
                _ => return None,
            }
        }
        [Token::Digits(digits, Case::None), Token::Word(word), ..] if AT.contains(&&**word) => {
            (digits.parse().ok()?, 2)
        }
        _ => return None,
    };
    let (over, case, taken) = match (number::number(&tokens[at..]), tokens.get(at)) {
        (Some(found), _) => found,
        // "üçte biri", which alone is "somebody"
        (None, Some(Token::Named(Part::Small(1), case))) => (1.0, *case, 1),
        _ => return None,
    };
    let idiom = under == 2.0 && over == 1.0 && case == Case::None;
    (under >= 2.0 && over >= 1.0 && over <= under && over.fract() == 0.0 && !idiom).then_some((
        over / under,
        case,
        at + taken,
    ))
}
