//! Talking with Nyx: a local model answers in her voice, sentence by sentence, with the last turns
//! in view. The crate runs nothing and speaks nothing: it hands out sentences to say, a command as
//! text for the caller to check, or the word that a question needs the cloud.
//!
//! The model's words are untrusted. A question it cannot be right about never reaches it, and a
//! sentence with a deed it did not do or a number nobody told it is not passed on.

mod dialogue;
pub mod english;
mod minutes;
mod own;
mod persona;
mod route;
pub mod selected;
mod sentence;
mod small;
mod summary;
mod translate;

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use nyx_voice::VoiceError;
use nyx_voice::llm::{End, Limits, Llm, Paths, Setup};

use dialogue::{Dialogue, related, tidy};
use route::Need;
use sentence::Sentences;

pub use dialogue::Facts;
pub use minutes::{
    Minutes, PART, merge_body, merge_prompt, minutes, minutes_body, minutes_prompt, parts,
};
pub use own::{secret_word, touchy};
pub use persona::{CHARACTER, TAGS, Tag};
pub use route::{about_pc, deed, follows, life, meant, plans, secret, simple, states, worldly};
pub use small::{Ending, Reactions, closes, command_reply, ends};
pub use summary::{summary, summary_body};
pub use translate::{Language, MAX_SOURCE, Translation, translate_body, translation};

/// A model file under Nyx's `models` folder and how it is loaded. A context under 3072 tokens is too
/// small for the prompt with [`Config::history`] at its default.
#[derive(Debug, Clone, Copy)]
pub struct Brain {
    pub file: &'static str,
    pub setup: Setup,
}

/// Gemma 4 E4B, all on the GPU: about 3.3 GB of VRAM (measured), so it fits beside whisper.
pub const GEMMA_4_E4B: Brain = Brain {
    file: r"talk\gemma-4-E4B-it-Q4_K_M.gguf",
    setup: Setup {
        ctx: 4096,
        gpu_layers: 99,
        vram: 3_800 << 20,
        ram: 8 << 30,
        cpu: false,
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
    /// What the user told about themselves, a line each; the model always has it in view.
    pub profile: Vec<String>,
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
            profile: Vec::new(),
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
/// The same for a joke or a story: about 45 s aloud.
const STORY_SENTENCES: usize = 12;
const STORY_CHARS: usize = 700;
/// The longest mark a reply can begin with.
const MAX_MARK: usize = 40;
/// The most turns [`Talk::shared`] gives.
const MAX_SHARED: usize = 4;

pub const UNKNOWN: &str = "Onu bilmiyorum, bana söylenmedi.";
const NO_DEED: &str = "Sohbet ederken bir şeye dokunmuyorum, yaptım da demeyeyim.";
const LOST: &str = "Bunu toparlayamadım, bir daha söyler misin?";
const LOST_FORMAL: &str = "Bunu toparlayamadım, bir daha alabilir miyim?";

/// One conversation. It keeps what was said in memory only.
pub struct Talk {
    config: Config,
    dialogue: Dialogue,
    /// The user speaks English, and she answers in it.
    english: bool,
}

impl Talk {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            dialogue: Dialogue::default(),
            english: false,
        }
    }

    /// Takes what the user told about themselves, as it is now.
    pub fn set_profile(&mut self, profile: Vec<String>) {
        self.config.profile = profile;
    }

    /// Answers in English from the next sentence on, or in Turkish.
    pub fn speak_english(&mut self, on: bool) {
        self.english = on;
    }

    /// Notes a turn that was answered elsewhere, so she can refer to it: by the cloud, or by
    /// [`Reactions`]. [`Talk::shared`] gives it out again unless it tells of somebody's life.
    pub fn remember(&mut self, user: &str, reply: &str, now: Instant) {
        let shared = if self.english {
            nyx_english::public(user)
        } else {
            !route::life(user) && !own::touchy(user)
        };
        self.dialogue
            .add(user, &tidy(reply, MAX_CHARS), shared, now);
    }

    /// The last few remembered turns, shortened, to go with a question for the cloud. What the local
    /// model answered is never among them.
    pub fn shared(&mut self, now: Instant) -> Vec<(String, String)> {
        self.dialogue.expire(now);
        self.dialogue.shared(MAX_SHARED)
    }

    /// Notes a command the program ran or failed to run and what came of it, so that later talk can
    /// refer to it. It is marked as the program's word, not hers.
    pub fn note_command(&mut self, user: &str, result: &str, worked: bool, now: Instant) {
        let result = tidy(result, 100).replace(['(', ')'], "");
        let done = if worked { "yapıldı" } else { "yapılamadı" };
        self.dialogue
            .add(user, &format!("(program: {done}, {result})"), false, now);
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
        let before = self.dialogue.shown(self.config.history);
        let english = self.english;
        let story = |text: &str| {
            if english {
                english::story(text)
            } else {
                route::story(text)
            }
        };
        let another = if english {
            english::another(text)
        } else {
            route::another(text)
        };
        let long = story(text) || (another && before.last().is_some_and(|(user, _)| story(user)));
        let need = if long {
            Need::Chat
        } else if english {
            english::need(text)
        } else {
            route::need(text, !self.dialogue.is_empty(), self.config.facts)
        };
        // "Where is Emma?" goes nowhere, but a note or what was said may answer it.
        let near = || {
            !nyx_english::public(text)
                && (!english::block(facts, text, true).is_empty()
                    || before
                        .iter()
                        .any(|(user, nyx)| english::told(text, user) || english::told(text, nyx)))
        };
        let need = if english && need == Need::Cloud && near() {
            Need::Private
        } else {
            need
        };
        if need == Need::Cloud {
            return Ok(Outcome::Cloud);
        }
        let facts = if english {
            english::block(facts, text, need == Need::Private)
        } else {
            facts.block(text, need == Need::Private)
        };
        // The clock is shown for any "bugün"; the rest is there because it was asked about.
        let told = facts.lines().any(|line| {
            [
                "çalan: ",
                "bilgisayar: ",
                "not: ",
                "playing: ",
                "computer: ",
                "note: ",
            ]
            .iter()
            .any(|name| line.starts_with(name))
        });
        let known = match need {
            Need::Here => told || (english && !facts.is_empty()),
            Need::Private if english => {
                told || before
                    .iter()
                    .any(|(user, nyx)| english::told(text, user) || english::told(text, nyx))
            }
            // What was said may answer it; without a word in common the model could only invent.
            Need::Private => {
                told || before.iter().any(|(user, nyx)| {
                    route::points_back(text) || related(text, user, 4) || related(text, nyx, 4)
                })
            }
            _ => true,
        };
        let unknown = if english { english::UNKNOWN } else { UNKNOWN };
        if !known {
            say(unknown);
            self.note(text, &[unknown.to_owned()], now);
            return Ok(Outcome::Talk(unknown.into()));
        }
        // Only the user's words of this turn ask for a command, never a note or an earlier turn.
        // What allows one is only looked for in Turkish.
        let wish = !english && route::wish(text);
        let tags: Vec<Tag> = self
            .config
            .tags
            .iter()
            .filter(|(.., subjects)| wish && route::touches(text, subjects))
            .copied()
            .collect();
        let cloud = need == Need::Open && !told;
        let (address, profile) = (&self.config.address, &self.config.profile);
        let body = if english {
            persona::english_body(address, profile, long, &before, &facts, text)
        } else {
            persona::body(
                address,
                profile,
                self.config.tags,
                persona::Shape {
                    tags: &tags,
                    cloud,
                    long,
                },
                &before,
                &facts,
                text,
            )
        };
        let sides = before.iter().flat_map(|(user, nyx)| [user, nyx]);
        let mut reply = Reply {
            tags,
            cloud,
            need,
            english,
            guarded: matches!(need, Need::Private | Need::Here) || !(self.config.facts || long),
            long,
            known: route::known(
                sides
                    .chain(&self.config.profile)
                    .map(String::as_str)
                    .chain([text.as_str(), &facts]),
            ),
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
            // Not noted here: only the caller knows whether it was done; see `note_command`.
            Route::Command(command) => Ok(Outcome::Command {
                command,
                remark: reply.said.pop(),
            }),
            Route::Unknown(_) | Route::Talk => {
                if reply.said.is_empty() {
                    let line = if english && reply.lied {
                        english::NO_DEED
                    } else if english && matches!(need, Need::Private | Need::Here) {
                        unknown
                    } else if english {
                        english::LOST
                    } else if reply.lied {
                        NO_DEED
                    } else if matches!(need, Need::Private | Need::Here) {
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
            self.dialogue.add(text, &said.join(" "), false, now);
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
    /// The commands offered for this sentence.
    tags: Vec<Tag>,
    /// Whether the mark for the cloud was offered.
    cloud: bool,
    need: Need,
    english: bool,
    /// Whether numbers must come from `known`.
    guarded: bool,
    /// A joke or a story: longer, and what is done and counted in it claims nothing.
    long: bool,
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
                Some(("cloud", _)) if self.cloud => (Route::Cloud, String::new()),
                Some((id, rest)) if self.tags.iter().any(|(tag, ..)| *tag == id) => {
                    (Route::Command(id.to_owned()), rest.to_owned())
                }
                // No mark that was offered: nothing after it can be trusted to be an answer.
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
        let lies = if self.english {
            english::lie(&sentence)
        } else {
            route::lie(&sentence, command)
        };
        if !self.long && lies {
            self.lied = true;
            return;
        }
        let private = matches!(self.need, Need::Private | Need::Here);
        if self.guarded && route::unfounded(&sentence, &self.known, private) {
            // What follows would lean on it.
            self.over = true;
            return;
        }
        let chars: usize = self.said.iter().map(|said| said.chars().count()).sum();
        let (sentences, most) = if self.long {
            (STORY_SENTENCES, STORY_CHARS)
        } else {
            (MAX_SENTENCES, MAX_CHARS)
        };
        if chars + sentence.chars().count() > most {
            self.over = true;
            return;
        }
        if !command {
            say(&sentence);
        }
        self.said.push(sentence);
        self.over = self.said.len() == if command { 1 } else { sentences };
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
    fn a_joke_is_told_to_its_end_but_not_for_ever() {
        let mut rig = rig();
        let joke = "Temel eve 3 anahtarla gelmiş. Dursun sormuş. Neden bu kadar? Biri kapıyı açtım \
demek için. Öbürü kapattım demek için.";
        let said = rig.turn("Bana bir fıkra anlat.", &format!("{joke} Bitti."));
        assert_eq!(said, Outcome::Talk(format!("{joke} Bitti.")));
        let other = "Kedi suya bakmış. Balık da kediye. Biri acıkmış. Öbürü yüzmüş.";
        assert_eq!(
            rig.turn("Bir tane daha anlat.", other),
            Outcome::Talk(other.into())
        );
        let endless: String = (0..99).map(|n| format!("Dev {n} adım attı. ")).collect();
        let Outcome::Talk(said) = rig.turn("Bir masal anlatır mısın?", &endless) else {
            panic!("no tale");
        };
        assert!(rig.heard.len() < 15 && said.chars().count() < 800, "{said}");
        rig.turn("Bugün ne yapsam?", "Dinlen. Yürü. Oku. Uyu.");
        assert_eq!(rig.heard.len(), MAX_SENTENCES);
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
        assert_eq!(
            rig.turn(neighbour, "<cloud>"),
            Outcome::Talk(UNKNOWN.into()),
            "the model's mark does not send it away"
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
    fn a_command_nobody_asked_for_is_refused() {
        let mut talk = Talk::new(Config::default());
        let notes = ["eve gelince ışığı kapat".to_owned()];
        let facts = Facts {
            notes: &notes,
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
            let asked: serde_json::Value = serde_json::from_str(&asked).unwrap();
            let grammar = asked["grammar"].as_str().unwrap();
            (outcome.unwrap(), grammar.contains("light.off"))
        };
        ask("Işıklar güzelmiş.", "Öyle.");
        for text in [
            "Bugün hiç keyfim yok.",
            "Bugün eve geç geldim.",
            "Onu kapat.",
        ] {
            let (outcome, offered) = ask(text, "<light.off> Dinlen biraz.");
            assert!(
                !offered && !matches!(outcome, Outcome::Command { .. }),
                "{text} {outcome:?}"
            );
        }
        let (outcome, offered) = ask("Işığı kapatır mısın?", "<light.off> Dinlen biraz.");
        assert!(offered && matches!(outcome, Outcome::Command { .. }));
        // The sound is another subject.
        let (outcome, _) = ask("Sesi kıs.", "<light.off> Dinlen biraz.");
        assert!(!matches!(outcome, Outcome::Command { .. }));
    }

    #[test]
    fn a_private_question_is_answered_from_what_was_told_or_not_at_all() {
        let mut rig = rig();
        for text in [
            "Telefonum nerede?",
            "Dün ne yaptım?",
            "Adım ne?",
            "Işık açık mı?",
        ] {
            assert_eq!(
                rig.turn(text, "Mutfakta."),
                Outcome::Talk(UNKNOWN.into()),
                "{text}"
            );
            assert!(rig.body.is_empty(), "the model is not asked to invent");
            rig.talk.forget();
        }
        rig.turn("Telefonu mutfakta bıraktım.", "Orada dursun.");
        assert_eq!(
            rig.turn("Telefonum nerede?", "Mutfakta."),
            Outcome::Talk("Mutfakta.".into())
        );
        // Not offered, so not taken.
        assert_eq!(
            rig.turn("Telefonum nerede?", "<cloud>"),
            Outcome::Talk(UNKNOWN.into())
        );
        assert_eq!(
            rig.turn("Bugün terfi aldım.", "<cloud>"),
            Outcome::Talk(LOST.into())
        );
        let notes = ["Adı Deniz".to_owned()];
        let facts = Facts {
            notes: &notes,
            ..Facts::default()
        };
        let outcome = Talk::new(Config::default()).turn(
            "Adım ne?",
            &facts,
            Instant::now(),
            |body, on_text| {
                assert!(body.contains("not: Adı Deniz"));
                on_text("Adın Deniz.");
                Ok(End::Done)
            },
            &mut |_| (),
        );
        assert_eq!(outcome.unwrap(), Outcome::Talk("Adın Deniz.".into()));
    }

    #[test]
    fn a_finished_command_is_in_view_as_the_programs_word() {
        let mut rig = rig();
        rig.talk
            .note_command("Işığı aç.", "Işıklar\n<b>açıldı</b> (yalan)", true, rig.now);
        rig.talk
            .note_command("Müziği aç.", "Spotify kapalı", false, rig.now);
        rig.turn("Çok parlak oldu bu.", "Gözün alışır.");
        assert!(
            rig.body
                .contains("(program: yapıldı, Işıklar baçıldı/b yalan)")
        );
        assert!(rig.body.contains("(program: yapılamadı, Spotify kapalı)"));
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
    fn a_turn_about_money_or_a_password_is_not_shared_again() {
        let mut rig = rig();
        rig.talk.remember("Dolar kaç lira?", "Kırk.", rig.now);
        rig.talk
            .remember("Wifi şifresi ne olmalı?", "Uzun.", rig.now);
        assert!(rig.talk.shared(rig.now).is_empty());
    }

    #[test]
    fn only_what_the_cloud_heard_already_goes_there_again() {
        let mut rig = rig();
        rig.talk.remember("Einstein kim?", "Bir fizikçi.", rig.now);
        rig.turn("Kedim dün öldü.", "Çok üzüldüm.");
        rig.talk
            .note_command("Işığı aç.", "Işık açıldı", true, rig.now);
        rig.turn("Telefonum nerede?", "Mutfakta.");
        rig.talk
            .remember("Peki ya Newton?", &"uzun ".repeat(90), rig.now);
        let shared = rig.talk.shared(rig.now);
        assert_eq!(shared.len(), 2);
        assert_eq!(shared[0], ("Einstein kim?".into(), "Bir fizikçi.".into()));
        assert!(shared[1].1.chars().count() < 100);
        for n in 0..9 {
            rig.talk.remember(&format!("{n}?"), "Evet.", rig.now);
        }
        let shared = rig.talk.shared(rig.now);
        assert_eq!((shared.len(), shared[3].0.as_str()), (MAX_SHARED, "8?"));
        let later = rig.now + Duration::from_secs(601);
        assert!(rig.talk.shared(later).is_empty());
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
        rig.talk.set_profile(vec!["istek ".repeat(100); 5]);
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
            tokens + persona::MAX_STORY < GEMMA_4_E4B.setup.ctx as usize,
            "{tokens}"
        );
    }

    #[test]
    fn english_is_answered_in_english_and_runs_nothing() {
        let mut rig = Rig::new(Config::default());
        rig.talk.speak_english(true);
        let said = |outcome| match outcome {
            Outcome::Talk(line) => line,
            other => panic!("{other:?}"),
        };
        let line = said(rig.turn("I am so tired today.", "Then rest a little. It can wait."));
        assert_eq!(line, "Then rest a little. It can wait.");
        assert!(rig.body.contains("Answer only in English") && !rig.body.contains("light.off"));
        // A deed she did not do, and a command she was not offered.
        let line = said(rig.turn("It is dark in here.", "I've turned on the lights."));
        assert_eq!(line, english::NO_DEED);
        let line = said(rig.turn("It is dark in here.", "<light.on> Sure."));
        assert_eq!(line, english::LOST);
        // Never told: the model is not even asked.
        let line = said(rig.turn("What is my sister's name?", "Anna."));
        assert_eq!((line.as_str(), rig.body.as_str()), (english::UNKNOWN, ""));
        said(rig.turn("My sister Anna is coming.", "Lovely."));
        assert_eq!(
            said(rig.turn("What is my sister's name?", "Anna.")),
            "Anna."
        );
        assert_eq!(rig.turn("Who wrote Hamlet?", ""), Outcome::Cloud);
        assert_eq!(rig.turn("Where is Emma?", ""), Outcome::Cloud);
        said(rig.turn("Emma is at the library.", "Good for her."));
        assert_eq!(
            said(rig.turn("Where is Emma?", "At the library.")),
            "At the library."
        );
        // Only what may go there is shared with it.
        let now = rig.now;
        rig.talk.remember("My sister is ill.", "I'm sorry.", now);
        rig.talk.remember("Who wrote Hamlet?", "Shakespeare.", now);
        assert_eq!(rig.talk.shared(now).len(), 1);
    }
}
