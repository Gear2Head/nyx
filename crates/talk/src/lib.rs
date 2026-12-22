//! Talking with Nyx: a local model answers in her voice, sentence by sentence, with the last turns
//! in view. The crate runs nothing and speaks nothing: it hands out sentences to say, a command as
//! text for the caller to check, or the word that a question needs the cloud.
//!
//! The model's words are untrusted. A question it cannot be right about never reaches it, and a
//! sentence with a deed it did not do or a number nobody told it is not passed on.

mod dialogue;
mod persona;
mod route;
mod sentence;
mod small;

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use nyx_voice::VoiceError;
use nyx_voice::llm::{End, Limits, Llm, Paths, Setup};

use dialogue::{Dialogue, tidy};
use route::Need;
use sentence::Sentences;

pub use dialogue::Facts;
pub use persona::{TAGS, Tag};
pub use small::{Ending, Reactions, closes, command_reply};

/// A model file under Nyx's `models` folder and how it is loaded. A context under 3072 tokens is too
/// small for the prompt with [`Config::history`] at its default.
#[derive(Debug, Clone, Copy)]
pub struct Brain {
    pub file: &'static str,
    pub setup: Setup,
}

/// The best Turkish of the models here, all on the GPU: 4.6 GB of VRAM (measured).
pub const QWEN_7B: Brain = Brain {
    file: "Qwen2.5-VL-7B-Instruct-Q4_K_M.gguf",
    setup: Setup {
        ctx: 3072,
        gpu_layers: 99,
        vram: 5_000 << 20,
        ram: 8 << 30,
        cpu: false,
    },
};
/// The same with 20 of its 28 layers on the GPU: 3.4 GB, and half as fast (measured).
pub const QWEN_7B_PART: Brain = Brain {
    file: QWEN_7B.file,
    setup: Setup {
        gpu_layers: 20,
        vram: 3_800 << 20,
        ..QWEN_7B.setup
    },
};

impl Brain {
    /// The model, not loaded yet. It is not downloaded either: [`Llm::stream`] fails with
    /// [`VoiceError::ModelMissing`] without its file.
    pub fn llm(&self, models: &Path) -> Llm {
        let mut paths = Paths::under(models);
        paths.model = models.join(self.file);
        Llm::with(paths, self.setup)
    }
}

/// Waits that suit a conversation: a cold model may take a few seconds, a warm one answers in under
/// one.
pub const LIMITS: Limits = Limits {
    load: Duration::from_secs(20),
    first: Duration::from_secs(8),
    total: Duration::from_secs(15),
};

#[derive(Debug, Clone)]
pub struct Config {
    /// How the user is addressed: "sen", "siz", or a title or name such as "efendim".
    pub address: String,
    /// The commands the model may hand back.
    pub tags: &'static [Tag],
    /// Whether the model may answer questions of fact. None measured so far is good enough, so
    /// such questions need the cloud.
    pub facts: bool,
    /// The most of the prompt the turns before may take, in tokens.
    pub history: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            address: "sen".into(),
            tags: TAGS,
            facts: false,
            history: 900,
        }
    }
}

/// What came of a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// She answered; every sentence was handed out already.
    Talk(String),
    /// The user wants a command: one of [`Config::tags`], to be checked like any model's answer.
    /// Nothing was handed out; `remark` is for after it worked.
    Command {
        command: String,
        remark: Option<String>,
    },
    /// Needs the cloud, and nothing was handed out. The answer belongs in [`Talk::remember`].
    Cloud,
    /// Cancelled after these words.
    Cancelled(String),
    /// The model still loads, rests or may not run; nothing was handed out.
    NotReady,
}

/// The longest user sentence shown to the model, in characters.
const MAX_TEXT: usize = 400;
/// The most of an answer that is handed out.
const MAX_SENTENCES: usize = 3;
const MAX_CHARS: usize = 420;
/// The longest mark a reply can begin with.
const MAX_MARK: usize = 40;

const UNKNOWN: &str = "Onu bilmiyorum, bana söylenmedi.";
const NO_DEED: &str = "Sohbet ederken bir şeye dokunmuyorum, yaptım da demeyeyim.";
const LOST: &str = "Bunu toparlayamadım, bir daha söyler misin?";
const LOST_FORMAL: &str = "Bunu toparlayamadım, bir daha alabilir miyim?";

/// One conversation. It keeps what was said in memory only.
pub struct Talk {
    config: Config,
    dialogue: Dialogue,
}

impl Talk {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            dialogue: Dialogue::default(),
        }
    }

    /// Notes a turn that was answered elsewhere, such as by the cloud, so she can refer to it.
    pub fn remember(&mut self, user: &str, reply: &str, now: Instant) {
        self.dialogue.add(user, &tidy(reply, MAX_CHARS), now);
    }

    pub fn forget(&mut self) {
        self.dialogue.clear();
    }

    /// Answers `text`. `ask` posts the request it is given and passes each piece of the reply on
    /// until told `false`, as [`Llm::stream`] does; `say` gets every sentence as soon as it is
    /// whole and checked. After an error, the sentences handed out until then stand.
    pub fn turn(
        &mut self,
        text: &str,
        facts: &Facts,
        now: Instant,
        ask: impl FnOnce(&str, &mut dyn FnMut(&str) -> bool) -> Result<End, VoiceError>,
        say: &mut dyn FnMut(&str),
    ) -> Result<Outcome, VoiceError> {
        self.dialogue.expire(now);
        let text = &tidy(text, MAX_TEXT);
        if text.is_empty() {
            return Ok(Outcome::Talk(String::new()));
        }
        let need = route::need(text, !self.dialogue.is_empty(), self.config.facts);
        if need == Need::Cloud {
            return Ok(Outcome::Cloud);
        }
        let before = self.dialogue.shown(self.config.history);
        let facts = facts.block(text, need == Need::Private);
        // The clock is shown for any "bugün"; the rest is there because it was asked about.
        let told = facts.lines().any(|line| {
            ["çalan: ", "bilgisayar: ", "not: "]
                .iter()
                .any(|name| line.starts_with(name))
        });
        // A question about the user's life is no wish for a command, whatever the model makes of it.
        let tags = match need {
            Need::Private => &[],
            // Nor is one whose answer is on show: "ne çalıyor" came back as play.
            Need::Open if told => &[],
            _ => self.config.tags,
        };
        let body = persona::body(
            &self.config.address,
            self.config.tags,
            persona::Shape {
                tags,
                cloud: need == Need::Open && !told,
            },
            &before,
            &facts,
            text,
        );
        let sides = before.iter().flat_map(|(user, nyx)| [user, nyx]);
        let mut reply = Reply {
            tags,
            need,
            guarded: need == Need::Private || !self.config.facts,
            known: route::known(sides.map(String::as_str).chain([text.as_str(), &facts])),
            before: before
                .iter()
                .flat_map(|(_, nyx)| Sentences::default().push(&format!("{nyx}\n")))
                .map(|sentence| nyx_intent::fold(&sentence))
                .collect(),
            route: Route::Unknown(String::new()),
            sentences: Sentences::default(),
            said: Vec::new(),
            lied: false,
            over: false,
        };
        let end = ask(&body, &mut |piece| {
            reply.take(piece, say);
            !reply.over
        });
        let end = match end {
            Ok(End::NotReady) => return Ok(Outcome::NotReady),
            Ok(end) => end,
            Err(error) => {
                self.note(text, &reply.said, now);
                return Err(error);
            }
        };
        if end == End::Cancelled {
            if matches!(reply.route, Route::Command(_)) {
                reply.said.clear();
            }
            self.note(text, &reply.said, now);
            return Ok(Outcome::Cancelled(reply.said.join(" ")));
        }
        if !reply.over
            && let Some(rest) = reply
                .sentences
                .rest(end == End::Done, reply.said.is_empty())
        {
            reply.accept(rest, say);
        }
        match reply.route {
            Route::Cloud => Ok(Outcome::Cloud),
            // Not noted: with commands among the turns before, the model hands out more of them
            // where none is wanted (measured).
            Route::Command(command) => Ok(Outcome::Command {
                command,
                remark: reply.said.pop(),
            }),
            Route::Unknown(_) | Route::Talk => {
                if reply.said.is_empty() {
                    let line = if reply.lied {
                        NO_DEED
                    } else if need == Need::Private {
                        UNKNOWN
                    } else if need == Need::Open {
                        return Ok(Outcome::Cloud);
                    } else if nyx_intent::fold(&self.config.address) == "sen" {
                        LOST
                    } else {
                        LOST_FORMAL
                    };
                    say(line);
                    reply.said.push(line.to_owned());
                }
                self.note(text, &reply.said, now);
                Ok(Outcome::Talk(reply.said.join(" ")))
            }
        }
    }

    fn note(&mut self, text: &str, said: &[String], now: Instant) {
        if !said.is_empty() {
            self.dialogue.add(text, &said.join(" "), now);
        }
    }
}

enum Route {
    /// The reply so far, until it is clear whether it begins with a mark.
    Unknown(String),
    Talk,
    Command(String),
    Cloud,
}

/// A reply on its way in.
struct Reply {
    tags: &'static [Tag],
    need: Need,
    /// Whether numbers must come from `known`.
    guarded: bool,
    known: HashSet<String>,
    /// The sentences of her replies in view, folded; a small model likes to copy them.
    before: HashSet<String>,
    route: Route,
    sentences: Sentences,
    said: Vec<String>,
    /// A sentence was kept back because it claimed a deed.
    lied: bool,
    /// Nothing more is wanted.
    over: bool,
}

impl Reply {
    fn take(&mut self, piece: &str, say: &mut dyn FnMut(&str)) {
        if self.over {
            return;
        }
        let Route::Unknown(head) = &mut self.route else {
            return self.feed(piece, say);
        };
        head.push_str(piece);
        let start = head.trim_start();
        if start.is_empty() {
            self.over = head.len() > MAX_TEXT;
            return;
        }
        let (route, rest) = match start.strip_prefix('<') {
            None => (Route::Talk, start.to_owned()),
            Some(mark) => match mark.split_once('>') {
                Some(("cloud", _)) => (Route::Cloud, String::new()),
                Some((id, rest)) if self.tags.iter().any(|(tag, _)| *tag == id) => {
                    (Route::Command(id.to_owned()), rest.to_owned())
                }
                // No mark of hers: nothing after it can be trusted to be an answer.
                Some(_) => (Route::Talk, "<".to_owned()),
                None if mark.len() > MAX_MARK => (Route::Talk, "<".to_owned()),
                None => return,
            },
        };
        self.over = matches!(route, Route::Cloud);
        self.route = route;
        self.feed(&rest, say);
    }

    fn feed(&mut self, text: &str, say: &mut dyn FnMut(&str)) {
        // The grammar allows no mark inside the text, so the reply is broken from here on.
        let (text, broken) = match text.split_once('<') {
            Some((text, _)) => (text, true),
            None => (text, false),
        };
        for sentence in self.sentences.push(text) {
            if self.over {
                return;
            }
            self.accept(sentence, say);
        }
        self.over |= broken || self.sentences.stuck();
    }

    /// Hands `sentence` out if it may be said, and ends the reply when it is long enough or goes
    /// wrong.
    fn accept(&mut self, sentence: String, say: &mut dyn FnMut(&str)) {
        let command = matches!(self.route, Route::Command(_));
        let folded = nyx_intent::fold(&sentence);
        if self
            .said
            .iter()
            .any(|said| nyx_intent::fold(said) == folded)
        {
            self.over = true;
            return;
        }
        // A short "Evet." may come twice; a whole sentence may not.
        if self.before.contains(&folded) && folded.split(' ').count() > 2 {
            return;
        }
        if route::lie(&sentence, command) {
            self.lied = true;
            return;
        }
        let private = self.need == Need::Private;
        if self.guarded && route::unfounded(&sentence, &self.known, private) {
            // What follows would lean on it.
            self.over = true;
            return;
        }
        let chars: usize = self.said.iter().map(|said| said.chars().count()).sum();
        if chars + sentence.chars().count() > MAX_CHARS {
            self.over = true;
            return;
        }
        if !command {
            say(&sentence);
        }
        self.said.push(sentence);
        self.over = self.said.len() == if command { 1 } else { MAX_SENTENCES };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        talk: Talk,
        now: Instant,
        heard: Vec<String>,
        body: String,
    }

    impl Rig {
        fn new(config: Config) -> Self {
            Self {
                talk: Talk::new(config),
                now: Instant::now(),
                heard: Vec::new(),
                body: String::new(),
            }
        }

        /// One turn in which the model writes `reply`, three letters at a time.
        fn turn(&mut self, text: &str, reply: &str) -> Outcome {
            self.ends(text, reply, Ok(End::Done)).unwrap()
        }

        fn ends(
            &mut self,
            text: &str,
            reply: &str,
            end: Result<End, VoiceError>,
        ) -> Result<Outcome, VoiceError> {
            self.heard.clear();
            self.body.clear();
            let chars: Vec<char> = reply.chars().collect();
            let (body, heard) = (&mut self.body, &mut self.heard);
            self.talk.turn(
                text,
                &Facts::default(),
                self.now,
                |asked, on_text| {
                    asked.clone_into(body);
                    for piece in chars.chunks(3) {
                        if !on_text(&piece.iter().collect::<String>()) {
                            return Ok(End::Stopped);
                        }
                    }
                    end
                },
                &mut |sentence| heard.push(sentence.to_owned()),
            )
        }
    }

    fn rig() -> Rig {
        Rig::new(Config::default())
    }

    #[test]
    fn talk_is_handed_out_sentence_by_sentence_and_kept() {
        let mut rig = rig();
        let said = rig.turn(
            "Projeyi bitirdim!",
            "Oh, sonunda! Bugün dinlen. Yarın bakarız. Fazlası gelmez.",
        );
        assert_eq!(
            rig.heard,
            ["Oh, sonunda!", "Bugün dinlen.", "Yarın bakarız."]
        );
        assert_eq!(
            said,
            Outcome::Talk("Oh, sonunda! Bugün dinlen. Yarın bakarız.".into())
        );
        rig.turn("Olur mu öyle?", "Olur");
        assert!(rig.body.contains("Projeyi bitirdim!") && rig.body.contains("Yarın bakarız."));
        assert_eq!(rig.heard, ["Olur"]);
        rig.now += Duration::from_secs(601);
        rig.turn("Naber dostum?", "İyiyim.");
        assert!(
            !rig.body.contains("Projeyi bitirdim!"),
            "a new conversation"
        );
        rig.talk
            .remember("Einstein kim?", "Bir <b>fizikçi</b>.", rig.now);
        rig.turn("Vay be.", "Öyle.");
        assert!(rig.body.contains("Bir bfizikçi/b."));
        rig.talk.forget();
        rig.turn("Vay be.", "Öyle.");
        assert!(!rig.body.contains("fizikçi"));
        assert_eq!(rig.turn(" \n", "Efendim?"), Outcome::Talk(String::new()));
        assert!(rig.body.is_empty() && rig.heard.is_empty());
    }

    #[test]
    fn a_command_comes_back_as_text_and_is_not_spoken() {
        let mut rig = rig();
        let text = "Çok karanlık burası, ışığı açsana.";
        assert_eq!(
            rig.turn(text, "<light.on> Göz de bir organ sonuçta. Fazlası."),
            Outcome::Command {
                command: "light.on".into(),
                remark: Some("Göz de bir organ sonuçta.".into()),
            }
        );
        assert!(rig.heard.is_empty());
        for reply in ["<light.on> Hemen ışığı açtım.", "<light.on>", "<light.on> "] {
            assert_eq!(
                rig.turn(text, reply),
                Outcome::Command {
                    command: "light.on".into(),
                    remark: None,
                }
            );
        }
        // Only what was offered is a command.
        for reply in [
            "<file.delete> Tamam.",
            "<light.on",
            &"<".repeat(500),
            "<light.on;x> Tamam.",
        ] {
            assert_eq!(
                rig.turn("Işığı aç hadi.", reply),
                Outcome::Talk(LOST.into()),
                "{reply}"
            );
        }
    }

    #[test]
    fn what_she_cannot_know_goes_to_the_cloud_or_is_admitted() {
        let mut rig = rig();
        assert_eq!(rig.turn("Dolar kaç lira?", "Yedi lira."), Outcome::Cloud);
        assert!(rig.body.is_empty(), "the model is not even asked");
        assert_eq!(rig.turn("Bu film güzel mi?", "<cloud>"), Outcome::Cloud);
        assert_eq!(
            rig.turn("Bu film güzel mi?", "2014'te çıktı, güzel."),
            Outcome::Cloud
        );
        assert!(rig.heard.is_empty());
        // Later sentences that lean on an invented number are dropped.
        assert_eq!(
            rig.turn("Bu film güzel mi?", "Bence güzel. Puanı 8,7. Çok sevildi."),
            Outcome::Talk("Bence güzel.".into())
        );
        let neighbour = "Komşum Selim'in doğum günü ne zaman?";
        assert_eq!(
            rig.turn(neighbour, "Selim'in doğum günü 12 Mart."),
            Outcome::Talk(UNKNOWN.into())
        );
        assert!(!rig.body.contains(r#"\"<cloud>\" | "#));
        assert_eq!(
            rig.turn(neighbour, "<light.on> Hemen."),
            Outcome::Talk(UNKNOWN.into())
        );
        rig.turn("Akşam arkadaşım Mert geliyor.", "Güzel, sofrayı kur.");
        assert_eq!(
            rig.turn("O kişinin adı neydi?", "Adı Mert."),
            Outcome::Talk("Adı Mert.".into())
        );
        let mut trusted = Rig::new(Config {
            facts: true,
            ..Config::default()
        });
        assert_eq!(
            trusted.turn("Atatürk hangi yılda doğdu?", "1881'de, Selanik'te."),
            Outcome::Talk("1881'de, Selanik'te.".into())
        );
    }

    #[test]
    fn a_question_about_shown_data_is_answered_from_it() {
        let mut talk = Talk::new(Config::default());
        let facts = Facts {
            playing: "Barış Manço, Gülpembe",
            ..Facts::default()
        };
        let mut ask = |text: &str, reply: &str| {
            let mut asked = String::new();
            let answer = |body: &str, on_text: &mut dyn FnMut(&str) -> bool| {
                body.clone_into(&mut asked);
                on_text(reply);
                Ok(End::Done)
            };
            let outcome = talk.turn(text, &facts, Instant::now(), answer, &mut |_| ());
            (outcome.unwrap(), asked.contains("Gülpembe"))
        };
        assert!(!ask("Terfi aldım!", "Harika.").1, "not asked about");
        let (outcome, shown) = ask("Şu an ne çalıyor?", "Barış Manço, Gülpembe.");
        assert_eq!(outcome, Outcome::Talk("Barış Manço, Gülpembe.".into()));
        assert!(shown);
        let (outcome, _) = ask("Şu an ne çalıyor?", "<media.play> Çalıyor.");
        assert!(!matches!(outcome, Outcome::Command { .. }));
        let (outcome, _) = ask("Şarkıyı durdurur musun?", "<media.pause> Olur.");
        assert!(matches!(outcome, Outcome::Command { .. }));
    }

    #[test]
    fn she_lies_about_no_deed_and_repeats_nothing() {
        let mut rig = rig();
        assert_eq!(
            rig.turn("Dosyayı sildin mi?", "Evet, sildim."),
            Outcome::Talk(NO_DEED.into())
        );
        assert_eq!(
            rig.turn(
                "Canım sıkkın.",
                "Anlıyorum seni. Anlıyorum seni. Anlıyorum seni."
            ),
            Outcome::Talk("Anlıyorum seni.".into())
        );
        rig.turn("Yine sıkkın.", "Biraz yürü, iyi gelir. Hava al.");
        assert_eq!(
            rig.turn("Hâlâ öyle.", "Biraz yürü, iyi gelir. Olmadı müzik aç."),
            Outcome::Talk("Olmadı müzik aç.".into())
        );
        let circles = "Dur, ".to_owned() + &"bir şey diyeceğim ki ".repeat(100);
        assert_eq!(rig.turn("Anlat.", &circles), Outcome::Talk(LOST.into()));
        assert_eq!(rig.turn("Anlat.", ""), Outcome::Talk(LOST.into()));
        assert_eq!(
            rig.turn("Anlat.", &" ".repeat(9000)),
            Outcome::Talk(LOST.into())
        );
        let mut formal = Rig::new(Config {
            address: "Siz".into(),
            ..Config::default()
        });
        assert_eq!(formal.turn("Anlat.", ""), Outcome::Talk(LOST_FORMAL.into()));
    }

    #[test]
    fn an_early_end_keeps_what_was_said_and_hides_no_failure() {
        let mut rig = rig();
        let cut = rig
            .ends("Anlat.", "Bir varmış. Bir yokm", Ok(End::Cut))
            .unwrap();
        assert_eq!(cut, Outcome::Talk("Bir varmış.".into()));
        let cancelled = rig
            .ends("Devam et.", "Deve tellalmış. Pire", Ok(End::Cancelled))
            .unwrap();
        assert_eq!(cancelled, Outcome::Cancelled("Deve tellalmış.".into()));
        let cancelled = rig
            .ends("Işığı aç.", "<light.on> Olur", Ok(End::Cancelled))
            .unwrap();
        assert_eq!(cancelled, Outcome::Cancelled(String::new()));
        assert_eq!(
            rig.ends("Sonra?", "", Ok(End::NotReady)).unwrap(),
            Outcome::NotReady
        );
        assert!(
            rig.ends(
                "Sonra?",
                "Sonra bitti. Ve",
                Err(VoiceError::Llm("koptu".into()))
            )
            .is_err()
        );
        assert_eq!(rig.heard, ["Sonra bitti."]);
        rig.turn("Hadi.", "Peki.");
        assert!(rig.body.contains("Deve tellalmış.") && rig.body.contains("Sonra bitti."));
    }

    #[test]
    fn the_longest_prompt_fits_the_context() {
        let mut rig = rig();
        for _ in 0..30 {
            rig.talk
                .remember(&"söz ".repeat(200), &"yanıt ".repeat(200), rig.now);
        }
        let notes = vec!["not ".repeat(100); 20];
        let long = "z".repeat(500);
        let facts = Facts {
            now: &long,
            playing: &long,
            system: &long,
            notes: &notes,
        };
        let mut body = String::new();
        let text = "Bak şimdi ".repeat(500);
        rig.talk
            .turn(
                &text,
                &facts,
                rig.now,
                |asked, _| {
                    asked.clone_into(&mut body);
                    Ok(End::Done)
                },
                &mut |_| (),
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        let messages = value["messages"].as_array().unwrap();
        // Measured: Turkish takes 2.7 characters a token, and a message 5 tokens around it.
        let tokens: usize = messages
            .iter()
            .map(|m| m["content"].as_str().unwrap().chars().count() * 10 / 25 + 5)
            .sum();
        assert!(
            tokens + persona::MAX_ANSWER < QWEN_7B.setup.ctx as usize,
            "{tokens}"
        );
    }
}
