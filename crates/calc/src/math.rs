//! Arithmetic with the usual order of operations, percentages, powers and roots.

use crate::{
    money,
    number::{TOO_BIG, WHOLE, about, sentence, settled, tiny},
    words::{
        Case,
        Item::{self, Num, Word},
    },
};

pub const HUGE: &str = "Sonuç söyleyemeyeceğim kadar büyük.";
pub const TINY: &str = "Sonuç sıfıra çok yakın.";

/// Why there is no result.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    /// Not arithmetic at all.
    Other,
    Zero,
    Root,
    Huge,
}

/// Words that ask for a result, at the end of the sentence.
const ASKS: &[&str] = &[
    "kac", "kactir", "ne", "nedir", "eder", "ediyor", "yapar", "yapiyor", "olur", "oluyor",
    "kadar", "sonucu", "sonuc", "cevabi", "esittir", "esit",
];

/// Brackets inside brackets.
const MAX_DEPTH: u8 = 5;

/// The answer to arithmetic; `unsure` arithmetic must be asked for.
pub fn answer(items: &[Item], unsure: bool) -> Option<String> {
    // "250 liranın yüzde 18'i kaç lira": worked out without the lira.
    if let [Num(whole, Case::None), Word(of), rest @ ..] = items
        && let [Word("yuzde"), Num(..), ..] = rest
        && of.ends_with('n')
    {
        let name = money::name(of)?;
        let same = |item: &&Item| matches!(item, Word(word) if money::name(word) == Some(name));
        let mut plain = vec![Num(*whole, Case::Of)];
        plain.extend(rest.iter().filter(|item| !same(item)));
        let line = answer(&plain, unsure)?;
        return Some(match line.strip_suffix(" eder.") {
            Some(result) => format!("{result} {name} eder."),
            None => line,
        });
    }
    // A fraction alone asks nothing: "beşte iki" may be about the time.
    if matches!(items, [Item::Fraction(..)]) {
        return None;
    }
    let mut asked = items;
    while let [rest @ .., Word(last)] = asked
        && ASKS.contains(last)
    {
        asked = rest;
    }
    if unsure && asked.len() == items.len() {
        return None;
    }
    // A number too long to be held to its last digit.
    let mut rough = items
        .iter()
        .any(|i| matches!(i, Num(v, _) if v.abs() > WHOLE));
    let percent = |part: f64, whole: f64| finite(part / whole * 100.0, whole == 0.0);
    let (result, percent) = match *asked {
        // "30, 120'nin yüzde kaçı"
        [
            Num(part, _),
            Num(whole, Case::Of),
            Word("yuzde"),
            Word("kaci" | "kacidir"),
        ]
        | [
            Num(whole, Case::Of),
            Word("yuzde"),
            Word("kaci" | "kacidir"),
            Num(part, _),
        ] => (percent(part, whole), true),
        _ => (
            pair(asked).unwrap_or_else(|| whole(asked, &mut rough)),
            false,
        ),
    };
    Some(match result {
        Ok(value) if tiny(value) => TINY.into(),
        Ok(value) => {
            let value = about(value, 2, rough);
            sentence(&match value.strip_prefix("yaklaşık ") {
                _ if !percent => format!("{value} eder."),
                Some(value) => format!("yaklaşık yüzde {value} eder."),
                None => format!("yüzde {value} eder."),
            })
        }
        Err(Fault::Other) => return None,
        Err(Fault::Zero) => "Sıfıra bölünmez.".into(),
        Err(Fault::Root) => "Eksi bir sayının gerçek kökü yok.".into(),
        Err(Fault::Huge) => HUGE.into(),
    })
}

fn finite(value: f64, by_zero: bool) -> Result<f64, Fault> {
    match value {
        _ if by_zero => Err(Fault::Zero),
        _ if value.is_nan() => Err(Fault::Root),
        _ if value.abs() >= TOO_BIG => Err(Fault::Huge),
        _ => Ok(value),
    }
}

/// Two numbers and what is done with them behind: "12'yi 4'e böl", "3 ile 5'in toplamı".
fn pair(items: &[Item]) -> Option<Result<f64, Fault>> {
    let (a, a_case, b, b_case, verb) = match *items {
        [Num(a, ac), Num(b, bc), Word(verb)] if (ac, bc) != (Case::None, Case::None) => {
            (a, ac, b, bc, verb)
        }
        [Num(a, ac), Word("ile" | "ve"), Num(b, bc), Word(verb)] => (a, ac, b, bc, verb),
        _ => return None,
    };
    let is = |stem: &str, forms: &[&str]| {
        verb.strip_prefix(stem)
            .is_some_and(|end| forms.contains(&end))
    };
    let value = if is("topla", &["", "rsak", "sak", "yinca", "mi", "r"]) {
        a + b
    } else if is("carp", &["", "arsak", "sak", "inca", "imi", "ar"]) {
        a * b
    } else if is("bol", &["", "ersek", "sek", "unce", "umu", "er"]) {
        return Some(if a_case == Case::To {
            finite(b / a, a == 0.0)
        } else {
            finite(a / b, b == 0.0)
        });
    } else if is("ekle", &["", "rsek", "sek", "yince", "r"]) && a_case != Case::Of {
        a + b
    } else if is("cikar", &["", "irsak", "sak", "inca", "ir"]) {
        let less = if b_case == Case::From { b - a } else { a - b };
        settled(less, a, b)
    } else if is("fark", &["i"]) {
        // How far apart they are, whichever is said first.
        settled(a - b, a, b).abs()
    } else {
        return None;
    };
    Some(finite(value, false))
}

/// All of `items` as one expression that works out something.
fn whole(items: &[Item], rough: &mut bool) -> Result<f64, Fault> {
    let mut reader = Reader {
        rest: items,
        worked: false,
        fault: None,
        rough: false,
        depth: 0,
    };
    let value = reader.sum().ok_or(Fault::Other)?;
    *rough |= reader.rough;
    match reader.fault {
        _ if !reader.rest.is_empty() || !reader.worked => Err(Fault::Other),
        Some(fault) => Err(fault),
        None => Ok(value),
    }
}

/// Reads on after a fault: "5 bölü 0 elma" is no calculation at all. `None` is what is not one.
struct Reader<'a> {
    rest: &'a [Item<'a>],
    worked: bool,
    fault: Option<Fault>,
    /// A step on the way was above [`WHOLE`].
    rough: bool,
    /// Brackets still open.
    depth: u8,
}

impl Reader<'_> {
    fn takes(&mut self, word: &str) -> bool {
        let found = matches!(self.rest, [Word(w), ..] if *w == word);
        if found {
            self.rest = &self.rest[1..];
        }
        found
    }

    fn worked(&mut self, value: f64, by_zero: bool) -> f64 {
        self.worked = true;
        self.rough |= value.abs() > WHOLE;
        if let Err(fault) = finite(value, by_zero) {
            self.fault.get_or_insert(fault);
        }
        value
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        loop {
            let more = if self.takes("+") {
                self.product()?
            } else if self.takes("-") {
                -self.product()?
            } else {
                return Some(value);
            };
            value = self.worked(settled(value + more, value, more), false);
        }
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.signed()?;
        loop {
            if self.takes("*") {
                let next = value * self.signed()?;
                value = self.worked(next, false);
            } else if self.takes("/") {
                let by = self.signed()?;
                value = self.worked(value / by, by == 0.0);
            } else {
                return Some(value);
            }
        }
    }

    /// "eksi 5"; one sign, since "- -" is nothing said. In "eksi 9'un karekökü" it is the number's
    /// own, in "eksi 2 üzeri 2" that of the power.
    fn signed(&mut self) -> Option<f64> {
        let minus = self.takes("-");
        let own = minus
            && matches!(
                self.rest,
                [Num(_, Case::Of) | Item::Fraction(_, Case::Of), ..]
            );
        let value = self.power(own)?;
        Some(if minus && !own { -value } else { value })
    }

    fn power(&mut self, minus: bool) -> Option<f64> {
        let base = self.value(minus)?;
        if !self.takes("^") {
            return Some(base);
        }
        // "2 üzeri 3 üzeri 2" is 2 to the ninth; the sentence's length bounds the depth.
        let exponent = self.signed()?;
        Some(self.worked(base.powf(exponent), base == 0.0 && exponent < 0.0))
    }

    /// A number and what is taken of it: "250'nin yüzde 18'i", "144'ün karekökü".
    fn value(&mut self, minus: bool) -> Option<f64> {
        if self.takes("karekok") || self.root() {
            let minus = self.takes("-");
            let (value, _) = self.operand(minus)?;
            return Some(self.worked(value.sqrt(), false));
        }
        let (mut value, case) = self.operand(minus)?;
        loop {
            let (of, taken) = match self.rest {
                // "120'nin dörtte üçü"
                [Item::Fraction(part, _), ..] if case == Case::Of => (value * part, 1),
                [Word("karesi" | "karesinin"), ..] => (value * value, 1),
                [Word("kupu" | "kupunun"), ..] => (value * value * value, 1),
                [Word("yarisi" | "yarisinin"), ..] => (value / 2.0, 1),
                [Word("karekoku" | "karekokunun" | "karekok"), ..] => (value.sqrt(), 1),
                [Word("kare"), Word("koku" | "kokunun" | "kok"), ..] => (value.sqrt(), 2),
                [Word("yuzde"), Num(part, _), Word("fazlasi"), ..] if case == Case::Of => {
                    (value + value * part / 100.0, 3)
                }
                [Word("yuzde"), Num(part, _), Word("eksigi"), ..] if case == Case::Of => {
                    (value - value * part / 100.0, 3)
                }
                [Word("yuzde"), Num(part, _), ..] if case == Case::Of => (value * part / 100.0, 2),
                _ => return Some(value),
            };
            self.rest = &self.rest[taken..];
            value = self.worked(of, false);
        }
    }

    /// "kare kök 144"
    fn root(&mut self) -> bool {
        let found = matches!(self.rest, [Word("kare"), Word("kok"), ..]);
        if found {
            self.rest = &self.rest[2..];
        }
        found
    }

    /// A number, a fraction or what a pair of brackets holds.
    fn operand(&mut self, minus: bool) -> Option<(f64, Case)> {
        if self.takes("(") {
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return None;
            }
            let value = self.sum()?;
            if !self.takes(")") {
                return None;
            }
            self.depth -= 1;
            return Some((value, Case::None));
        }
        let (value, case, fraction) = match self.rest {
            [Num(value, case), ..] => (*value, *case, false),
            [Item::Fraction(value, case), ..] => (*value, *case, true),
            _ => return None,
        };
        self.rest = &self.rest[1..];
        let value = if minus { -value } else { value };
        if fraction {
            self.worked(value, false);
        }
        Some((value, case))
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::told;

    #[test]
    fn arithmetic_is_worked_out() {
        for (sentence, answer) in [
            ("12 çarpı 7 kaç eder", "84 eder."),
            ("Hey Nyx, 12 çarpı 7 kaç eder?", "84 eder."),
            ("12 x 7", "84 eder."),
            ("12x7 kaç", "84 eder."),
            ("12 × 7 = ?", "84 eder."),
            ("yüz yirmi beş artı on yedi", "142 eder."),
            ("yirmi beş çarpı on dört kaç eder", "350 eder."),
            ("250'nin yüzde 18'i", "45 eder."),
            ("250'nin %18'i kaç?", "45 eder."),
            ("iki yüz ellinin yüzde on sekizi ne kadar", "45 eder."),
            ("250'nin yüzde 18'i artı 5", "50 eder."),
            ("144'ün karekökü", "12 eder."),
            ("250'nin yüzde 20 fazlası", "300 eder."),
            ("250'nin yüzde 20 eksiği kaç", "200 eder."),
            ("250 liranın yüzde 18'i", "45 lira eder."),
            ("250 liranın yüzde 18'i kaç lira eder", "45 lira eder."),
            ("99,9 doların yüzde 10'u", "9,99 dolar eder."),
            ("100,1 eksi 100", "0,1 eder."),
            ("0,1 artı 0,2 eksi 0,3", "0 eder."),
            ("1 milyon çarpı 1 milyon artı 1", "Yaklaşık 1 trilyon eder."),
            ("9999999999999999 eksi 1", "Yaklaşık 10 katrilyon eder."),
            ("1 bölü 3000000000000000", "Sonuç sıfıra çok yakın."),
            ("yüz kırk dördün kare kökü kaç", "12 eder."),
            ("karekök 2", "Yaklaşık 1,41 eder."),
            ("9'un karesi", "81 eder."),
            ("eksi 3'ün karesi", "9 eder."),
            ("10 eksi 9'un karekökü", "7 eder."),
            ("5² kaç", "25 eder."),
            ("iki üzeri on", "1.024 eder."),
            ("2 üzeri 3 üzeri 2", "512 eder."),
            ("eksi 2 üzeri 2", "Eksi 4 eder."),
            ("3 artı 4 çarpı 2", "11 eder."),
            ("20 bölü 4 bölü 5 kaç", "1 eder."),
            ("10 eksi 3 eksi 2", "5 eder."),
            ("3 eksi 10", "Eksi 7 eder."),
            ("3 eksi eksi 4", "7 eder."),
            ("eksi 5 artı 3 kaç eder", "Eksi 2 eder."),
            ("6 çarpı eksi 2", "Eksi 12 eder."),
            ("10-3 kaç eder", "7 eder."),
            ("10 bölü 3 kaç", "Yaklaşık 3,33 eder."),
            ("12/4 kaç eder", "3 eder."),
            ("iki buçuk çarpı dört", "10 eder."),
            ("3,5 artı 1,25", "4,75 eder."),
            ("üç virgül beş artı bir buçuk", "5 eder."),
            ("0,1 artı 0,2", "0,3 eder."),
            ("1.250 artı 1.250", "2.500 eder."),
            ("12'yi 4'e böl", "3 eder."),
            ("4'e böl 12'yi", ""),
            ("yüzü üçe bölersek kaç eder", "Yaklaşık 33,33 eder."),
            ("5 ile 3'ü çarp", "15 eder."),
            ("10'dan 3 çıkar", "7 eder."),
            ("3'ü 10'dan çıkar", "7 eder."),
            ("3 ile 5'in toplamı kaç", "8 eder."),
            ("3 ile 5'in farkı", "2 eder."),
            ("5 ile 3'ün farkı kaç", "2 eder."),
            ("5'in 3'ten farkı", "2 eder."),
            ("5'i 3'ten çıkar", "Eksi 2 eder."),
            ("80'in yarısı", "40 eder."),
            ("30, 120'nin yüzde kaçı", "Yüzde 25 eder."),
            ("120'nin yüzde kaçı 40 eder", "Yaklaşık yüzde 33,33 eder."),
            ("bana 5 artı 3'ü söyler misin", "8 eder."),
        ] {
            let answer = (!answer.is_empty()).then(|| answer.to_owned());
            assert_eq!(told(sentence), answer, "{sentence}");
        }
    }

    #[test]
    fn brackets_and_fractions() {
        for (sentence, answer) in [
            ("(3+4)*2", "14 eder."),
            ("2 * (3 + 4) kaç", "14 eder."),
            ("((2+3)*(4-1))^2 kaç", "225 eder."),
            ("karekök (10+6)", "4 eder."),
            ("parantez içinde 3 artı 4, çarpı 2", "14 eder."),
            (
                "parantez aç 3 artı 4 parantez kapa çarpı 2 kaç eder",
                "14 eder.",
            ),
            (
                "2 çarpı parantez aç üç artı dört parantez kapat",
                "14 eder.",
            ),
            ("üçte iki kaç eder", "Yaklaşık 0,667 eder."),
            ("120'nin dörtte üçü", "90 eder."),
            ("yüz yirminin dörtte üçü kaç", "90 eder."),
            ("90'ın üçte biri", "30 eder."),
            ("120'nin 3'te 2'si", "80 eder."),
            ("200'ün onda üçü", "60 eder."),
            ("3/4 artı 1/2", "1,25 eder."),
            ("1/2 bölü 1/4 kaç", "2 eder."),
            ("120'nin 3/4'ü", "90 eder."),
        ] {
            assert_eq!(told(sentence).as_deref(), Some(answer), "{sentence}");
        }
        let deep = format!("{}1+1{}", "(".repeat(6), ")".repeat(6));
        for other in [
            "(3+4",
            "3+4)",
            "()",
            "(5)",
            "2(3+4)",
            deep.as_str(),
            "parantez içinde 3 artı 4 çarpı 2",
            "parantez aç 3 artı 4 çarpı 2",
            "parantez aç",
            "3/4",
            "29/10",
            "üçte iki",
            "dörtte beş kaç eder",
            "ikide bir ne oluyor",
            "saat beşte",
            "saat beşte iki toplantım var",
            "beşte iki toplantım var",
            "beşte ne var",
            "yirmi dörtte bir kaç",
            "yüzde üç kaç eder",
        ] {
            assert_eq!(told(other), None, "{other}");
        }
    }

    #[test]
    fn what_has_no_result_gets_a_plain_answer() {
        for (sentence, answer) in [
            ("5 bölü 0 kaç eder", "Sıfıra bölünmez."),
            ("beş bölü sıfır", "Sıfıra bölünmez."),
            ("5'i 0'a böl", "Sıfıra bölünmez."),
            ("0 üzeri eksi 1", "Sıfıra bölünmez."),
            ("5, 0'ın yüzde kaçı", "Sıfıra bölünmez."),
            ("0 bölü 0", "Sıfıra bölünmez."),
            ("eksi 9'un karekökü", "Eksi bir sayının gerçek kökü yok."),
            ("karekök eksi 4 kaç", "Eksi bir sayının gerçek kökü yok."),
            ("10 üzeri 500", super::HUGE),
            ("bir milyar çarpı bir milyar", super::HUGE),
            ("eksi 10 üzeri 17 çarpı 100", super::HUGE),
        ] {
            assert_eq!(told(sentence).as_deref(), Some(answer), "{sentence}");
        }
        for other in [
            "5 bölü 0 elma",
            "250 elmanın yüzde 18'i",
            "250 liranın yüzde 18'i kaç dolar",
            "250 lira yüzde 18",
            "10 üzeri 500 metre",
            "3 artı artı 4",
            "3 - - - 4",
        ] {
            assert_eq!(told(other), None, "{other}");
        }
    }
}
