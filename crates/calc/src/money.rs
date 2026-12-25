//! Currency questions, and the Central Bank's daily list that answers them.

use crate::{
    Date,
    number::{TOO_BIG, about},
    words::{
        Case,
        Item::{self, Num, Word},
    },
};

#[derive(Debug, PartialEq)]
pub struct Currency {
    pub code: &'static str,
    name: &'static str,
    /// Folded, parted by spaces; names of two words are written together.
    said: &'static str,
}

const fn currency(code: &'static str, name: &'static str, said: &'static str) -> Currency {
    Currency { code, name, said }
}

/// The list gives every rate in lira.
static LIRA: Currency = currency("TRY", "lira", "lira tl try turklira para");
static CURRENCIES: [Currency; 13] = [
    currency("USD", "dolar", "dolar usd amerikandolar abddolar"),
    currency("EUR", "euro", "euro avro eur"),
    currency("GBP", "sterlin", "sterlin pound gbp ingilizsterlin"),
    currency("CHF", "İsviçre frangı", "frank frang chf isvicrefrang"),
    currency("JPY", "yen", "yen jpy japonyen"),
    currency("RUB", "ruble", "ruble rub rusruble"),
    currency("CNY", "yuan", "yuan cny"),
    currency("SAR", "Suudi riyali", "riyal sar suudiriyal"),
    currency("AED", "dirhem", "dirhem aed"),
    currency("KWD", "Kuveyt dinarı", "kwd kuveytdinar"),
    currency("AZN", "manat", "manat azn"),
    currency("CAD", "Kanada doları", "cad kanadadolar"),
    currency("AUD", "Avustralya doları", "aud avustralyadolar"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Exchange {
    pub amount: f64,
    pub from: &'static Currency,
    pub to: &'static Currency,
}

/// The currency `items` begin with and the rest; `bent` allows a case, as in "100 doları".
fn find<'a, 'b>(items: &'a [Item<'b>], bent: bool) -> Option<(&'static Currency, &'a [Item<'b>])> {
    let one = |word: &str, bent: bool| {
        let is = |name: &str| {
            word.strip_prefix(name).is_some_and(|end| {
                end.is_empty()
                    || bent && ["i", "u", "yi", "yu", "ya", "a", "e", "si"].contains(&end)
            })
        };
        CURRENCIES
            .iter()
            .chain([&LIRA])
            .find(|c| c.said.split(' ').any(is))
    };
    match items {
        // "Kanada doları" always ends so.
        [Word(first), Word(second), rest @ ..]
            if let Some(found) = one(&format!("{first}{second}"), true) =>
        {
            Some((found, rest))
        }
        [Word(first), rest @ ..] => Some((one(first, bent)?, rest)),
        _ => None,
    }
}

/// What the currency `word` names is called, alone or as in "liranın".
pub fn name(word: &str) -> Option<&'static str> {
    ["", "nin", "in", "nun", "un"].iter().find_map(|case| {
        let (found, _) = find(&[Word(word.strip_suffix(case)?)], false)?;
        Some(found.name)
    })
}

/// Said about today's rate and changing nothing.
const FILLERS: [&str; 5] = ["bugun", "su", "an", "anda", "guncel"];
const ENDS: [&str; 8] = [
    "eder", "ediyor", "yapar", "yapiyor", "oldu", "olmus", "olur", "tutar",
];

pub fn exchange(items: &[Item]) -> Option<Exchange> {
    let kept = |item: &&Item| !matches!(item, Word(word) if FILLERS.contains(word));
    let mut items: Vec<Item> = items.iter().filter(kept).copied().collect();
    while matches!(items.last(), Some(Word(word)) if ENDS.contains(word)) {
        items.pop();
    }
    let (amount, rest) = match items.as_slice() {
        [Num(amount, Case::None), rest @ ..] => (Some(*amount), rest),
        items => (None, items),
    };
    // "Yeni kaç lira" is about no yen.
    let (from, rest) = find(rest, amount.is_some())?;
    let (rate, rest) = match rest {
        [Word("kuru"), rest @ ..] if amount.is_none() => (true, rest),
        _ => (false, rest),
    };
    let to = match rest {
        [Word("kac" | "kactir")] | [Word("ne"), Word("kadar")] => &LIRA,
        [Word("ne" | "nedir")] if rate => &LIRA,
        [Word("kac"), to @ ..] | [to @ .., Word("cevir" | "cevirir" | "cevirsene")] => {
            let (to, rest) = find(to, true)?;
            if !rest.is_empty() {
                return None;
            }
            to
        }
        _ => return None,
    };
    let amount = amount.unwrap_or(1.0);
    (from != to).then_some(Exchange { amount, from, to })
}

/// The day's rates.
#[derive(Clone, Debug, PartialEq)]
pub struct Rates {
    pub date: Date,
    /// A currency's code and what one of it costs in lira.
    lira: Vec<(&'static str, f64)>,
}

impl Rates {
    /// Reads the Central Bank's `today.xml`; `None` when anything in it is not as it should be. A
    /// currency without a rate that day is left out.
    pub fn read(xml: &[u8]) -> Option<Self> {
        let xml = std::str::from_utf8(xml).ok()?;
        let (_, list) = xml.split_once("<Tarih_Date ")?;
        let list = list.trim_end().strip_suffix("</Tarih_Date>")?;
        let (head, list) = list.split_once('>')?;
        let day: Vec<&str> = attribute(head, "Tarih")?.split('.').collect();
        let [day, month, year] = day[..] else {
            return None;
        };
        let date = Date::new(
            i32::try_from(whole(year, 4)?).ok()?,
            whole(month, 2)?,
            whole(day, 2)?,
        )?;
        let mut lira = Vec::new();
        for entry in list.split("<Currency ").skip(1) {
            let (entry, _) = entry.split_once("</Currency>")?;
            let (head, entry) = entry.split_once('>')?;
            let code = attribute(head, "CurrencyCode")?;
            let Some(known) = CURRENCIES.iter().find(|c| c.code == code) else {
                continue;
            };
            if lira.iter().any(|(code, _)| *code == known.code) {
                return None;
            }
            let unit = whole(element(entry, "Unit")?, 4).filter(|unit| *unit > 0)?;
            if entry.contains("<ForexSelling/>") {
                continue;
            }
            let rate = element(entry, "ForexSelling")?.trim();
            if rate.is_empty() {
                continue;
            }
            let rate = decimal(rate)? / f64::from(unit);
            lira.push((known.code, rate));
        }
        (!lira.is_empty()).then_some(Self { date, lira })
    }

    fn of(&self, currency: &Currency) -> Result<f64, String> {
        if *currency == LIRA {
            return Ok(1.0);
        }
        let found = self.lira.iter().find(|(code, _)| *code == currency.code);
        found
            .map(|(_, rate)| *rate)
            .ok_or_else(|| format!("Merkez Bankası'nın listesinde {} yok.", currency.name))
    }

    /// The answer to `asked`, with the day of the rates when that is not `today`.
    pub fn answer(&self, asked: &Exchange, today: Date) -> Result<String, String> {
        let result = asked.amount * self.of(asked.from)? / self.of(asked.to)?;
        if asked.amount >= TOO_BIG || result >= TOO_BIG {
            return Ok(crate::math::HUGE.into());
        }
        let bank = if self.date == today {
            "Merkez Bankası kuruyla".to_owned()
        } else {
            format!("Merkez Bankası'nın {} kuruyla", self.date.told(today))
        };
        // Everyone knows that a sum of money is rounded to the kuruş.
        let sum = |value: f64| {
            let cents = (value * 100.0).round() / 100.0;
            about(if value >= 1.0 { cents } else { value }, 2, false).replace("yaklaşık ", "")
        };
        let (amount, result) = (sum(asked.amount), sum(result));
        let (from, to) = (asked.from.name, asked.to.name);
        Ok(format!("{bank} {amount} {from} {result} {to} eder."))
    }
}

fn attribute<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let (_, value) = head.split_once(&format!("{name}=\""))?;
    Some(value.split_once('"')?.0)
}

fn element<'a>(entry: &'a str, name: &str) -> Option<&'a str> {
    let (_, value) = entry.split_once(&format!("<{name}>"))?;
    Some(value.split_once(&format!("</{name}>"))?.0)
}

fn whole(text: &str, longest: usize) -> Option<u32> {
    (text.len() <= longest && crate::number::digits(text)).then(|| text.parse().ok())?
}

/// A rate: digits with one dot, in the range money has.
fn decimal(text: &str) -> Option<f64> {
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let plain = text.len() <= 16 && crate::number::digits(whole) && crate::number::digits(part);
    let value: f64 = plain.then(|| text.parse().ok())??;
    (1e-6..1e6).contains(&value).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Ask, ask,
        tests::{TODAY, told},
    };

    const LIST: &[u8] = include_bytes!("../testdata/tcmb_today.xml");

    #[test]
    fn currency_questions_are_understood() {
        for (sentence, asked) in [
            ("100 dolar kaç lira", "100 USD TRY"),
            ("Yüz dolar kaç TL eder?", "100 USD TRY"),
            ("50 euro kaç dolar", "50 EUR USD"),
            ("$100 kaç lira", "100 USD TRY"),
            ("100$ kaç ₺", "100 USD TRY"),
            ("100 dolar ne kadar", "100 USD TRY"),
            ("100 dolar kaç para", "100 USD TRY"),
            ("dolar kaç lira", "1 USD TRY"),
            ("Dolar şu an kaç lira?", "1 USD TRY"),
            ("bugün euro ne kadar", "1 EUR TRY"),
            ("dolar kuru ne kadar oldu", "1 USD TRY"),
            ("1.500,50 lira kaç euro", "1500.5 TRY EUR"),
            ("bin yen kaç lira", "1000 JPY TRY"),
            ("20 kanada doları kaç lira", "20 CAD TRY"),
            ("10 pound kaç lira", "10 GBP TRY"),
            ("100 doları liraya çevir", "100 USD TRY"),
            ("100 frangı liraya çevir", "100 CHF TRY"),
            ("100 lira kaç frank", "100 TRY CHF"),
            ("iki buçuk milyon lira kaç dolar", "2500000 TRY USD"),
        ] {
            assert_eq!(told(sentence).as_deref(), Some(asked), "{sentence}");
        }
        for other in [
            "100 lira kaç lira",
            "100 lira kaç",
            "eksi 5 dolar kaç lira",
            "kaç lira",
        ] {
            assert_eq!(told(other), None, "{other}");
        }
    }

    fn line(sentence: &str, rates: &Rates, today: Date) -> Result<String, String> {
        match ask(sentence, today) {
            Some(Ask::Money(asked)) => rates.answer(&asked, today),
            other => panic!("{sentence}: {other:?}"),
        }
    }

    #[test]
    fn the_sample_answers_with_its_date() {
        let rates = Rates::read(LIST).unwrap();
        let day = Date::new(2026, 12, 22).unwrap();
        assert_eq!((rates.date, rates.lira.len()), (day, CURRENCIES.len()));
        for (sentence, answer) in [
            ("100 dolar kaç lira", "100 dolar 5.146,7 lira eder."),
            ("50 euro kaç dolar", "50 euro 53,49 dolar eder."),
            ("dolar kaç lira", "1 dolar 51,47 lira eder."),
            ("1000 lira kaç dolar", "1.000 lira 19,43 dolar eder."),
            ("0 dolar kaç lira", "0 dolar 0 lira eder."),
        ] {
            let today = format!("Merkez Bankası kuruyla {answer}");
            assert_eq!(line(sentence, &rates, day), Ok(today), "{sentence}");
        }
        assert_eq!(
            line("dolar kaç lira", &rates, TODAY).unwrap(),
            "Merkez Bankası'nın 22 Aralık kuruyla 1 dolar 51,47 lira eder."
        );
        let huge = line("99999999999999999999 dolar kaç lira", &rates, day);
        assert_eq!(huge.as_deref(), Ok(crate::math::HUGE));
        let next_year = Date::new(2027, 1, 2).unwrap();
        let old = line("dolar kaç lira", &rates, next_year).unwrap();
        assert!(old.contains("22 Aralık 2026 kuruyla"), "{old}");
    }

    #[test]
    fn a_unit_of_a_hundred_is_told_by_the_one() {
        let text = std::str::from_utf8(LIST).unwrap();
        let entry = text
            .split("<Currency ")
            .find(|e| e.contains("\"JPY\""))
            .unwrap();
        assert!(entry.contains("<Unit>100</Unit>"));
        let rates = Rates::read(LIST).unwrap();
        let hundred = decimal(element(entry, "ForexSelling").unwrap()).unwrap();
        let yen = CURRENCIES.iter().find(|c| c.code == "JPY").unwrap();
        assert_eq!(rates.of(yen), Ok(hundred / 100.0));
    }

    #[test]
    fn a_broken_list_is_refused_and_a_missing_currency_told() {
        let changed = |from: &str, to: &str| {
            let text = std::str::from_utf8(LIST).unwrap();
            assert!(text.contains(from), "{from}");
            Rates::read(text.replacen(from, to, 1).as_bytes())
        };
        for (from, to) in [
            ("22.12.2026", "32.12.2026"),
            ("22.12.2026", "12/22/2026"),
            ("<Unit>1</Unit>", "<Unit>0</Unit>"),
            ("51.4670", "0"),
            ("51.4670", "-51.4670"),
            ("51.4670", "51,4670"),
            ("51.4670", "1e5"),
            ("51.4670", "99999999"),
            ("CurrencyCode=\"EUR\"", "CurrencyCode=\"USD\""),
            ("</Tarih_Date>", ""),
        ] {
            assert_eq!(changed(from, to), None, "{from} {to}");
        }
        for body in [&b""[..], b"<html></html>", &LIST[..4000], b"\xff\xfe"] {
            assert_eq!(Rates::read(body), None);
        }
        for (from, to) in [
            ("<ForexSelling>51.4670</ForexSelling>", "<ForexSelling/>"),
            ("51.4670", ""),
            ("51.4670", " \n"),
        ] {
            let rates = changed(from, to).unwrap();
            assert_eq!(rates.lira.len(), CURRENCIES.len() - 1);
            assert!(line("dolar kaç lira", &rates, TODAY).is_err());
            assert!(line("euro kaç lira", &rates, TODAY).is_ok());
        }
        let rates = changed("CurrencyCode=\"EUR\"", "CurrencyCode=\"XXX\"").unwrap();
        assert_eq!(
            line("50 euro kaç lira", &rates, TODAY),
            Err("Merkez Bankası'nın listesinde euro yok.".into())
        );
    }
}
