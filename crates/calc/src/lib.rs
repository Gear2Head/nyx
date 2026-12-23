//! Calculations said in Turkish, worked out by rules: arithmetic, units, dates and currency.
//! Pure text and numbers: today and the exchange rates are handed in.
//!
//! A sentence is taken only when every word of it is known and stands where a calculation has
//! it; anything else is `None`, so it goes on to whoever understands it.

mod dates;
mod math;
mod money;
mod number;
mod units;
mod words;

pub use dates::{Date, Named};
pub use money::{Currency, Exchange, Rates};

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Worked out already: the line to say, also when there is no result ("Sıfıra bölünmez.").
    Answer(String),
    /// Needs the day's [`Rates`].
    Money(Exchange),
}

const MAX_SENTENCE: usize = 200;

/// What `sentence` asks to work out; `None` when it is no calculation.
pub fn ask(sentence: &str, today: Date) -> Option<Ask> {
    if sentence.len() > MAX_SENTENCE {
        return None;
    }
    let said = words::read(sentence)?;
    let items = said.items();
    math::answer(&items, said.unsure)
        .or_else(|| units::answer(&items))
        .or_else(|| dates::answer(&items, today))
        .map(Ask::Answer)
        .or_else(|| money::exchange(&items).map(Ask::Money))
}

/// The day of the calendar that `phrase` names and nothing else, for others who ask about a day.
pub fn day(phrase: &str) -> Option<Named> {
    if phrase.len() > MAX_SENTENCE {
        return None;
    }
    let said = words::read(phrase)?;
    // A word that was passed over is none of the day's.
    let whole = said.tokens.len() == phrase.split_whitespace().count();
    let named = || dates::named(&said.items());
    whole
        .then(named)
        .flatten()
        .or_else(|| dates::numbered(phrase))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const TODAY: Date = Date {
        year: 2026,
        month: 12,
        day: 23,
    };

    /// The answer to `sentence`; a currency question as "100 USD TRY".
    pub fn told(sentence: &str) -> Option<String> {
        ask(sentence, TODAY).map(|ask| match ask {
            Ask::Answer(line) => line,
            Ask::Money(m) => format!("{} {} {}", m.amount, m.from.code, m.to.code),
        })
    }

    #[test]
    fn other_sentences_are_left_alone() {
        for sentence in [
            "",
            "?",
            "sesi yüzde 50 yap",
            "ışığı 20 yap",
            "saat kaç",
            "10 dakika sonra kapat",
            "20 saniye sonra ışıkları kapat",
            "bugün hava kaç derece",
            "kaç derece",
            "ekranda 5 artı 3 yaz",
            "doların tarihi nedir",
            "dolar nedir",
            "yarın saat 10'da hatırlat",
            "10 dakika sonra saat kaç",
            "pil yüzde kaç",
            "yüzde kaç",
            "hesap makinesini aç",
            "5",
            "eksi 5",
            "beş kaç eder",
            "yüz",
            "5 mil",
            "5 kilo elma kaç lira",
            "100 dolar",
            "yeni kaç lira",
            "yenisi kaç lira",
            "Dolar hesabımda kaç lira var?",
            "gram altın kaç lira",
            "3 artı 1 daire kaç lira",
            "onun yarısı ne kadar",
            "ona 5 ekle",
            "listeye 5 ekle",
            "2 gün sonra ne var",
            "3 gün sonra ne yapıyoruz",
            "5 dakika sonra ne",
            "29 Ekim",
            "29 Ekim'de ne oldu",
            "yılbaşında ne yapalım",
            "tatile kaç gün var",
            "0532-123-4567",
            "10-12",
            "29/10",
            "10:30",
            "12 çarpı kaç 84 eder",
            "kaç artı 5 10 eder",
            "3 artı 4 7 mi eder",
            "5 6 artı 3",
            "3 artı",
            "3 artı 4 dün",
            "3 kere söyledim",
            "Skapova çal",
            "bir iki üç",
        ] {
            assert_eq!(told(sentence), None, "{sentence}");
        }
        assert_eq!(told(&format!("3 artı 4{}", " ".repeat(MAX_SENTENCE))), None);
    }
}
