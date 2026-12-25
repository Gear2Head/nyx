//! The request ledger: what the user asked for by name and Nyx could not do, how often, and a short
//! reason; off unless the user turns it on. Beside it stand the cases, a sentence and what was meant
//! by it, from the log's "Düzelt" and from the proposals of [`hunt`] the user agreed to. All of it
//! is one bounded file on this computer, `%LOCALAPPDATA%\GearTech\Nyx\requests.json`, and nothing
//! here is sent anywhere or handed to a model.

pub mod hunt;

use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use nyx_light::ui::{CaseRow, ProposalRow, RequestRow, Requests};
use slint::{ModelRc, Timer, TimerMode, VecModel};

use crate::{commands_log, guess, voice};
use hunt::{Mistake, Proposal};

/// The most requests, cases and dropped proposals kept, the newest ones.
const MAX_REQUESTS: usize = 200;
const MAX_CASES: usize = 100;
const MAX_DROPPED: usize = 200;
/// A request not made again, and a dropped proposal, is forgotten after this many seconds.
const KEEP: u64 = 90 * 86_400;
/// The most of a sentence kept, in characters.
const MAX_TEXT: usize = 300;
/// No file of ours comes near this many bytes.
const MAX_FILE: u64 = 4 << 20;
/// The most proposals shown at once.
const MAX_PROPOSALS: usize = 10;
/// Between two sentences read again, so the window and the light go on meanwhile.
const STEP: Duration = Duration::from_millis(1);

/// Why a request came to nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// It was for a moment or an event Nyx cannot wait for.
    When,
    /// Only a model or the cloud could have, and none was there.
    Helper,
    /// Nyx knows what it is and has no way to do it.
    Unable,
    /// It was begun and did not work.
    Failed,
    /// No rule and no model knew it. Also what a newer version may have written.
    #[default]
    #[serde(other)]
    Unclear,
}

impl Reason {
    fn label(self) -> &'static str {
        match self {
            Reason::Unclear => "Anlaşılmadı",
            Reason::When => "O zamana kurulamadı",
            Reason::Helper => "Model ya da bulut yoktu",
            Reason::Unable => "Bunu yapacak yolu yok",
            Reason::Failed => "Denedi, olmadı",
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Request {
    text: String,
    #[serde(default)]
    reason: Reason,
    /// The last time, in Unix seconds.
    time: u64,
    times: u32,
}

/// A sentence and what the user meant by it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Case {
    heard: String,
    meant: String,
    /// What the rules made of `meant` when it was kept; `None` when they did not know it, so it
    /// cannot be told whether they got worse.
    #[serde(default)]
    does: Option<String>,
    /// A proposal the user agreed to: taken for `heard` from then on. Any other is a correction of
    /// the command log, which has it used itself.
    #[serde(default)]
    accepted: bool,
}

/// A proposal the user does not want, both sentences as [`key`] gives them.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Dropped {
    heard: String,
    meant: String,
    time: u64,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Kept {
    /// The newest first, as all three.
    requests: Vec<Request>,
    cases: Vec<Case>,
    #[serde(deserialize_with = "readable")]
    dropped: Vec<Dropped>,
}

/// The entries of a list that can be read: of the least important one, none is worth the file.
fn readable<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Dropped>, D::Error> {
    let all = <Vec<serde_json::Value> as serde::Deserialize>::deserialize(from)?;
    Ok(all
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
}

/// How a case went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Passed,
    /// The rules no longer know what was meant.
    Unknown,
    /// They now make something else of it.
    Changed,
    /// What was heard is no longer taken for what was meant.
    Unused,
    /// The rules never knew what was meant.
    Untested,
}

impl Verdict {
    fn failed(self) -> bool {
        matches!(self, Self::Unknown | Self::Changed | Self::Unused)
    }

    fn line(self) -> &'static str {
        match self {
            Verdict::Passed => "Geçti",
            Verdict::Unknown => "Kaldı: doğrusunu artık anlamıyorum",
            Verdict::Changed => "Kaldı: doğrusu artık başka bir iş yapıyor",
            Verdict::Unused => "Kaldı: duyulan cümle artık buna dönmüyor",
            Verdict::Untested => "Denenemedi: doğrusu kuralların bildiği bir komut değil",
        }
    }
}

#[derive(Default)]
struct State {
    on: bool,
    kept: Kept,
    /// Why the file could not be read though it is there; it is not written over then.
    unread: Option<String>,
    /// Why the last change was not made, for the page.
    note: String,
    /// How each case went when they were last run, by what was heard.
    report: Option<Vec<(String, Verdict)>>,
    /// The run of the cases under way.
    run: Option<Run>,
    /// Counts the looks for mistakes, so a late one is dropped.
    look: u64,
    looking: bool,
    /// What the last look came to.
    line: String,
    proposals: Vec<Proposal>,
    /// What the look found and is still being checked.
    sift: Option<Sift>,
}

/// The cases left to run, by what was heard, and how the others went.
struct Run {
    left: std::vec::IntoIter<String>,
    report: Vec<(String, Verdict)>,
}

/// The mistakes left to check, how many of the others are still mistakes, and what is proposed.
struct Sift {
    left: std::vec::IntoIter<hunt::Found>,
    seen: usize,
    proposals: Vec<Proposal>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static STEPS: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

fn key(text: &str) -> String {
    nyx_intent::normalize(text)
}

/// Reads the ledger and the choice kept.
pub fn start(on: bool) {
    let (kept, unread, note) = match file().and_then(|path| load(&path)) {
        Ok(Some(kept)) => (kept, None, String::new()),
        Ok(None) => (
            Kept::default(),
            None,
            "İstek defteri bozuktu; requests.json.bad adıyla sakladım.".to_owned(),
        ),
        Err(e) => {
            let why = format!("İstek defteri okunamadı: {e}");
            (Kept::default(), Some(why.clone()), why)
        }
    };
    with(|s| {
        *s = State {
            on,
            kept,
            unread,
            note,
            ..State::default()
        }
    });
}

/// Turns the ledger on or off and keeps the choice; what it holds stays until it is deleted.
pub fn set_on(on: bool) {
    let saved = crate::island::write(|prefs| prefs.requests = on);
    with(|s| {
        s.on = on;
        s.note = saved.err().map_or_else(String::new, |e| {
            format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
        });
    });
    crate::shell::ledger_changed();
}

/// The file's content, bounded and without what must not be kept; `None` for a broken one, which is
/// set aside.
fn load(path: &Path) -> io::Result<Option<Kept>> {
    let size = match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Some(Kept::default())),
        meta => meta?.len(),
    };
    if size <= MAX_FILE
        && let Ok(mut kept) = serde_json::from_slice::<Kept>(&fs::read(path)?)
    {
        let read = kept.clone();
        bound(&mut kept, commands_log::now());
        // What is too old leaves the disk as well; if not now, then with the next change.
        if kept != read {
            let _ = write(path, &kept);
        }
        return Ok(Some(kept));
    }
    fs::rename(path, set_aside(path))?;
    Ok(None)
}

/// Where a broken file goes.
fn set_aside(path: &Path) -> PathBuf {
    let mut bad = path.to_owned().into_os_string();
    bad.push(".bad");
    bad.into()
}

fn write(path: &Path, kept: &Kept) -> io::Result<()> {
    lantern_core::store::write_atomic(path, &serde_json::to_vec_pretty(kept)?)
}

/// Whether `text` is one line of a size kept here.
fn plain(text: &str) -> bool {
    !key(text).is_empty()
        && text.chars().count() <= MAX_TEXT
        && !text.chars().any(voice::routines::breaks)
}

/// Drops what is too old, too much or not to be kept.
fn bound(kept: &mut Kept, now: u64) {
    kept.requests.retain(|r| {
        r.times > 0 && now.saturating_sub(r.time) <= KEEP && plain(&r.text) && !private(&r.text)
    });
    kept.requests.truncate(MAX_REQUESTS);
    kept.cases.retain(|c| {
        [&c.heard, &c.meant]
            .iter()
            .all(|t| plain(t) && !sensitive(t))
    });
    while kept.cases.len() > MAX_CASES {
        // What the user agreed to is in use, and the log keeps the others itself.
        let last = kept.cases.iter().rposition(|case| !case.accepted);
        kept.cases.remove(last.unwrap_or(kept.cases.len() - 1));
    }
    kept.dropped.retain(|d| {
        now.saturating_sub(d.time) <= KEEP
            && [&d.heard, &d.meant].iter().all(|t| plain(t) && !private(t))
    });
    kept.dropped.truncate(MAX_DROPPED);
}

/// Applies `edit` once it is on the disk; one that is not saved changes nothing and says why. Waits
/// for the disk, so only for a request that came to nothing and for what the user clicks.
fn change(edit: impl FnOnce(&mut Kept)) -> Result<(), String> {
    let mut kept = with(|s| match &s.unread {
        Some(why) => Err(why.clone()),
        None => Ok(s.kept.clone()),
    })?;
    edit(&mut kept);
    bound(&mut kept, commands_log::now());
    file()
        .and_then(|path| write(&path, &kept))
        .map_err(|e| format!("İstek defteri kaydedilemedi: {e}"))?;
    with(|s| s.kept = kept);
    Ok(())
}

/// Shows how a change went.
fn told(result: Result<(), String>) {
    with(|s| s.note = result.err().unwrap_or_default());
    crate::shell::ledger_changed();
}

#[cfg(not(test))]
fn file() -> io::Result<PathBuf> {
    let base = nyx_voice::local_app_data().map_err(|e| io::Error::other(e.to_string()))?;
    Ok(base.join(r"GearTech\Nyx\requests.json"))
}

#[cfg(test)]
use tests::file;

/// Whether `text` must not be kept here: a password or a code, Kübra's, an address or a phone
/// number, or somebody's health, money or private life.
pub fn private(text: &str) -> bool {
    located(text) || sensitive(text)
}

/// [`private`], but for the addresses and the numbers.
fn sensitive(text: &str) -> bool {
    // "Kapı kodunu dört sekiz yap": a code said in words looks like none.
    let code = nyx_intent::normalize(text).split_whitespace().any(|word| {
        ["kod", "şifre", "parola", "sifre", "pini", "pını", "token"]
            .iter()
            .any(|code| word.starts_with(code))
            || ["pin", "pın"].contains(&word)
    });
    code || nyx_memory::looks_secret(text)
        || crate::kubra::named(text)
        || nyx_talk::touchy(text)
        || nyx_talk::secret(text)
        || (!crate::talk::ordered(text) && nyx_talk::life(text))
}

/// Whether `text` tells where somebody is or how to reach them: an address, an e-mail address or a
/// number as long as a phone's, in digits or in words. "Telefonu sessize al" and "sokak lambasını
/// aç" do not.
fn located(text: &str) -> bool {
    text.contains('@') || dials(text) || {
        // Folding would drop the ending behind an apostrophe, which tells whose it is.
        let folded = nyx_intent::fold(&text.replace(['\'', '’'], ""));
        let words: Vec<&str> = folded.split_whitespace().collect();
        places(&words) || reaches(&words)
    }
}

/// Whether `text` has a number of seven or more digits, however it is grouped or said. A date is
/// none.
fn dials(text: &str) -> bool {
    const SAID: &[&str] = &[
        "sifir", "bir", "iki", "uc", "dort", "bes", "alti", "yedi", "sekiz", "dokuz", "on",
        "yirmi", "otuz", "kirk", "elli", "altmis", "yetmis", "seksen", "doksan", "yuz",
    ];
    // How many number words `word` is made of, "besyuz" two; none if anything else is in it.
    let said = |mut word: &str| {
        let mut count = 0;
        while let Some(rest) = SAID.iter().find_map(|part| word.strip_prefix(part)) {
            word = rest;
            count += 1;
        }
        if word.is_empty() { count } else { 0 }
    };
    let mut run = 0;
    text.split_whitespace().any(|word| {
        // Behind the start of a number it is a part of it.
        if run < 3 && (dated(word) || timed(word)) {
            run = 0;
            return false;
        }
        let word = word.split(['\'', '’']).next().unwrap_or_default();
        let spoken = said(&nyx_intent::fold(word));
        if spoken > 0 {
            run += spoken;
            return run >= 7;
        }
        word.chars().any(|c| {
            if c.is_numeric() {
                run += 1;
            } else if c.is_alphabetic() {
                run = 0;
            }
            run >= 7
        })
    })
}

/// "25.12.2026", "25/12/26" or "2026-12-25", also with an ending.
fn dated(word: &str) -> bool {
    let word = word.split(['\'', '’']).next().unwrap_or_default();
    let word = word.trim_matches(|c: char| !c.is_ascii_digit());
    let parts: Vec<&str> = word.split(['.', '/', '-']).collect();
    let [first, month, last] = parts[..] else {
        return false;
    };
    let within = |part: &str, most: u32| {
        part.len() <= 2 && part.parse().is_ok_and(|n: u32| (1..=most).contains(&n))
    };
    let year = |part: &str| part.len() == 4 && part.parse().is_ok_and(|n: u32| n >= 1900);
    let short = last.len() == 2 && last.parse::<u32>().is_ok();
    within(month, 12)
        && (within(first, 31) && (year(last) || short) || year(first) && within(last, 31))
}

/// "08:00-17:30", also with an ending.
fn timed(word: &str) -> bool {
    let word = word.split(['\'', '’']).next().unwrap_or_default();
    let word = word.trim_matches(|c: char| !c.is_ascii_digit());
    let within =
        |part: &str, most: u32| part.len() <= 2 && part.parse().is_ok_and(|n: u32| n < most);
    word.split(['-', '–']).all(|time| {
        time.split_once(':')
            .is_some_and(|(hour, minute)| within(hour, 25) && within(minute, 60))
    })
}

/// Whether the folded `words` name a street, a quarter or a building: "gül sokağı", "5. cadde".
fn places(words: &[&str]) -> bool {
    let named = |word: &&str| {
        ["sokagi", "caddes", "mahalles", "apartmani", "bulvari"]
            .iter()
            .any(|start| word.starts_with(start))
            || ["mah", "cad", "apt", "sk"].contains(word)
    };
    let bare = |word: &&str| {
        ["sokak", "cadde", "mahalle", "apartman", "bulvar", "daire"]
            .iter()
            .any(|start| word.starts_with(start))
            || *word == "sok"
    };
    let numbered = |word: &&str| {
        word.contains(|c: char| c.is_ascii_digit()) || *word == "no" || word.starts_with("numara")
    };
    // "Saat 5'te sokak lambasını aç" goes nowhere.
    let lamp = words.iter().any(|word| word.starts_with("lamba"));
    words.iter().any(named) || (!lamp && words.iter().any(bare) && words.iter().any(numbered))
}

/// Whether the folded `words` tell, send or ask for somebody's address or phone.
fn reaches(words: &[&str]) -> bool {
    const PASSES: &[&str] = &["gonder", "yolla", "ilet", "paylas", "soyle"];
    const PASSES_WHOLE: &[&str] = &["ver", "verir", "yaz", "at", "sor", "oku", "nedir", "neresi"];
    const NO_OWNER: &[&str] = &[
        "icin", "yakin", "bugun", "dun", "yarin", "butun", "uzun", "sayfanin", "sitenin",
    ];
    let meant = |word: &str| word.starts_with("adres") || word.starts_with("telefon");
    let passed = words.iter().any(|word| {
        PASSES_WHOLE.contains(word) || PASSES.iter().any(|start| word.starts_with(start))
    });
    // "Evimin adresi", "Ayşe'nin telefonu".
    let owned = words.windows(2).any(|pair| {
        meant(pair[1])
            && !meant(pair[0])
            && !NO_OWNER.contains(&pair[0])
            && (pair[0].ends_with("in") || pair[0].ends_with("un"))
    });
    let mine = words.iter().any(|word| word.starts_with("adresim")) && !words.contains(&"ip");
    // "Telefonun şarjını söyle" is about the thing.
    let asked = |word: &&str| meant(word) && *word != "telefonun";
    owned || mine || (passed && words.iter().any(asked))
}

/// Keeps that `text` came to nothing, while the ledger is on. Only [`voice`] calls it, and only for
/// what was typed or said by name by nobody unknown.
pub fn unmet(text: &str, reason: Reason) {
    // All of it is looked at before the cut.
    if !with(|s| s.on) || private(text) {
        return;
    }
    let text: String = text.trim().chars().take(MAX_TEXT).collect();
    if !plain(&text) {
        return;
    }
    let now = commands_log::now();
    told(change(|kept| {
        let same = kept
            .requests
            .iter()
            .position(|r| key(&r.text) == key(&text));
        let times = same.map_or(0, |at| kept.requests.remove(at).times);
        let request = Request {
            text,
            reason,
            time: now,
            times: times.saturating_add(1),
        };
        kept.requests.insert(0, request);
    }));
}

/// Forgets the request `text`, what is proposed for it and that a proposal for it was dropped.
fn forget(text: &str) {
    told(change(|kept| {
        kept.requests.retain(|r| r.text != text);
        kept.dropped.retain(|d| d.heard != key(text));
    }));
    // A look under way may still bring it.
    if with(|s| s.looking) {
        drop_look();
    } else {
        with(|s| s.proposals.retain(|p| key(&p.heard) != key(text)));
    }
    crate::shell::ledger_changed();
}

/// Forgets every request, also those of a broken file set aside, and what was found from them.
fn forget_all() {
    let done = change(|kept| {
        kept.requests.clear();
        kept.dropped.clear();
    })
    .and_then(|()| {
        let gone = file().and_then(|path| match fs::remove_file(set_aside(&path)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            done => done,
        });
        gone.map_err(|e| format!("Bozuk eski defter silinemedi: {e}"))
    });
    if done.is_ok() {
        drop_look();
    }
    told(done);
}

/// Ends the look under way and drops what was found.
fn drop_look() {
    with(|s| {
        s.look += 1;
        s.looking = false;
        s.line.clear();
        s.proposals.clear();
        s.sift = None;
    });
}

/// The requests as text, one a line.
fn listed(requests: &[Request], now: u64) -> String {
    let lines: Vec<String> = requests
        .iter()
        .map(|r| format!("{} ({})", r.text, detail(r, now)))
        .collect();
    lines.join("\r\n")
}

fn detail(request: &Request, now: u64) -> String {
    format!(
        "{} · {} kez · {}",
        request.reason.label(),
        request.times,
        commands_log::age(now, request.time)
    )
}

/// The user wrote `fixed` for `heard` in the command log: a case from now on, or none when it was
/// taken back. A private one is not kept. The log, which has a switch of its own, holds the pair as
/// well, so the ledger's does not matter here; the page says so.
pub fn corrected(heard: &str, fixed: &str) {
    let same = |case: &Case| !case.accepted && key(&case.heard) == key(heard);
    if commands_log::correction(heard, fixed).is_none() || private(heard) || private(fixed) {
        if with(|s| s.kept.cases.iter().any(same)) {
            told(change(|kept| kept.cases.retain(|case| !same(case))));
        }
        return;
    }
    told(change(|kept| keep_case(kept, heard, fixed, false)));
}

fn keep_case(kept: &mut Kept, heard: &str, meant: &str, accepted: bool) {
    // What the user says last about a sentence counts.
    kept.cases.retain(|case| key(&case.heard) != key(heard));
    let case = Case {
        heard: heard.trim().to_owned(),
        meant: meant.trim().to_owned(),
        does: voice::understood(meant),
        accepted,
    };
    kept.cases.insert(0, case);
    // It is no longer something she cannot do.
    kept.requests.retain(|r| key(&r.text) != key(heard));
    // How it went with what was meant before says nothing now.
    with(|s| {
        let runs = s.run.iter_mut().map(|run| &mut run.report);
        for report in runs.chain(&mut s.report) {
            report.retain(|(text, _)| key(text) != key(heard));
        }
    });
}

/// The command log was deleted, and with it the corrections its cases and what was dropped of its
/// mistakes came from.
pub fn log_deleted() {
    drop_look();
    let any = |s: &mut State| {
        !s.kept.dropped.is_empty() || s.kept.cases.iter().any(|case| !case.accepted)
    };
    if with(any) {
        told(change(|kept| {
            kept.cases.retain(|case| case.accepted);
            kept.dropped.clear();
        }));
    }
}

/// What the user agreed `key`, the normalised words heard, stands for. Looked at again each time,
/// as the rules, the scenes and the routines may have changed since.
pub fn learned(heard: &str) -> Option<String> {
    let case = with(|s| {
        let mut cases = s.kept.cases.iter();
        cases
            .find(|case| case.accepted && key(&case.heard) == heard)
            .cloned()
    })?;
    may_stand(&case.heard, &case.meant)
        .is_ok()
        .then_some(case.meant)
}

/// How `case` goes with the rules as they are. Nothing of it runs.
fn verdict(case: &Case) -> Verdict {
    let meant = voice::understood(&case.meant);
    match (&case.does, &meant) {
        (Some(_), None) => return Verdict::Unknown,
        (Some(before), Some(now)) if before != now => return Verdict::Changed,
        (None, None) => return Verdict::Untested,
        _ => {}
    }
    // A routine goes before a correction.
    let taken = if voice::routines::has(&case.heard) {
        None
    } else {
        commands_log::taken_for(&case.heard)
    };
    if voice::understood(taken.as_deref().unwrap_or(&case.heard)) == meant {
        Verdict::Passed
    } else {
        Verdict::Unused
    }
}

/// Runs every case, one a [`step`].
fn check() {
    with(|s| {
        s.note.clear();
        s.report = None;
        let left: Vec<String> = s.kept.cases.iter().map(|case| case.heard.clone()).collect();
        s.run = Some(Run {
            left: left.into_iter(),
            report: Vec::new(),
        });
    });
    steps();
    crate::shell::ledger_changed();
}

/// Has what is under way go on bit by bit: the rules, the scenes and the routines live on this
/// thread, and reading a hundred sentences at once would hold up the window.
fn steps() {
    STEPS.with(|t| {
        t.start(TimerMode::Repeated, STEP, || {
            if !step() {
                STEPS.with(Timer::stop);
            }
        });
    });
}

/// Runs one case and checks one mistake; `false` once nothing is left.
fn step() -> bool {
    if let Some(mut run) = with(|s| s.run.take()) {
        let Some(heard) = run.left.next() else {
            with(|s| s.report = Some(run.report));
            crate::shell::ledger_changed();
            return true;
        };
        // One deleted meanwhile is passed over.
        let case = with(|s| s.kept.cases.iter().find(|c| c.heard == heard).cloned());
        run.report.extend(case.map(|case| (heard, verdict(&case))));
        with(|s| s.run = Some(run));
    }
    if let Some(mut sift) = with(|s| s.sift.take()) {
        match sift.left.next() {
            Some(found) if sift.proposals.len() < MAX_PROPOSALS => {
                sift.look_at(found);
                with(|s| s.sift = Some(sift));
            }
            _ => sifted(sift),
        }
    }
    with(|s| s.run.is_some() || s.sift.is_some())
}

fn summary(report: &[(String, Verdict)]) -> String {
    let count = |of: fn(Verdict) -> bool| report.iter().filter(|(_, v)| of(*v)).count();
    let failed = count(Verdict::failed);
    let passed = count(|v| v == Verdict::Passed);
    let untested = report.len() - failed - passed;
    let mut line = format!("{passed} geçti, {failed} kaldı");
    if untested > 0 {
        line.push_str(&format!(", {untested} denenemedi"));
    }
    line + ". Hiçbir komut çalıştırılmadı."
}

/// Whether `text` asks for a look for mistakes: only whole sentences.
pub fn asked(text: &str) -> bool {
    let words: Vec<String> = text
        .split_whitespace()
        .take(8)
        .map(|w| nyx_intent::fold(w.trim_matches(|c: char| !c.is_alphanumeric())))
        .collect();
    [
        "ses hatalarini bul",
        "ses hatalarimi bul",
        "ses hatalarini ara",
        "ses hatalarini goster",
        "ses hatalarini bulur musun",
        "yanlis duyduklarini bul",
        "yanlis anladiklarini bul",
    ]
    .contains(&words.join(" ").as_str())
}

/// Begins the look `text` asks for; `None` when it asks for something else.
pub fn heard(text: &str) -> Option<Result<String, String>> {
    if !asked(text) {
        return None;
    }
    begin();
    // Unit tests have no window to open.
    #[cfg(not(test))]
    crate::shell::open(Some(crate::shell::LEDGER_PAGE));
    Some(if with(|s| s.looking) {
        Ok("Ses hatalarına bakıyorum; önerilerim İstek defteri sayfasında.".into())
    } else {
        Err(with(|s| s.line.clone()))
    })
}

/// The requests, and the cases whose correction is gone. One still in use is no mistake, and would
/// only take the place of one.
fn mistakes() -> Vec<Mistake> {
    let (mut all, cases) = with(|s| {
        let asked = s.kept.requests.iter().map(|r| Mistake {
            text: r.text.clone(),
            times: r.times,
        });
        let cases = s.kept.cases.iter().filter(|case| !case.accepted);
        let cases: Vec<String> = cases.map(|case| case.heard.clone()).collect();
        (asked.collect::<Vec<_>>(), cases)
    });
    let gone = |heard: &String| commands_log::taken_for(heard).is_none();
    all.extend(
        cases
            .into_iter()
            .filter(gone)
            .map(|text| Mistake { text, times: 1 }),
    );
    all
}

/// Starts a look through the ledger, the cases and, while it is on, the command log. It ends in
/// [`found`].
fn begin() {
    drop_look();
    let mistakes = mistakes();
    let (look, meant) = with(|s| {
        s.looking = true;
        let cases = s.kept.cases.iter();
        let meant = cases.map(|case| (case.heard.clone(), case.meant.clone()));
        (s.look, meant.collect())
    });
    if !commands_log::look_for_mistakes(look, mistakes, meant) {
        with(|s| {
            s.looking = false;
            s.line = "Ses hatalarına bakamadım: kayıt klasörü açılamadı.".into();
        });
    }
    crate::shell::ledger_changed();
}

/// What the look with this number found, for each mistake the few it may have been.
pub fn found(look: u64, result: Result<Vec<hunt::Found>, String>) {
    if with(|s| s.look != look || !s.looking) {
        return;
    }
    match result {
        Err(why) => looked(format!("Ses hatalarına bakamadım: {why}"), Vec::new()),
        Ok(all) => {
            with(|s| {
                s.sift = Some(Sift {
                    left: all.into_iter(),
                    seen: 0,
                    proposals: Vec::new(),
                });
            });
            steps();
        }
    }
}

impl Sift {
    /// Proposes the first thing `found` may have been that is safe and not dropped before.
    fn look_at(&mut self, found: hunt::Found) {
        // Corrected since: no mistake any more.
        if commands_log::taken_for(&found.heard).is_some() {
            return;
        }
        self.seen += 1;
        let heard = key(&found.heard);
        let fit = |meant: &String| {
            let meant_key = key(meant);
            let dropped = |d: &Dropped| d.heard == heard && d.meant == meant_key;
            !with(|s| s.kept.dropped.iter().any(dropped)) && may_mean(&found.heard, meant).is_ok()
        };
        if let Some(meant) = found.options.into_iter().find(fit) {
            self.proposals.push(Proposal {
                heard: found.heard,
                meant,
                times: found.times,
            });
        }
    }
}

/// Every mistake was checked.
fn sifted(sift: Sift) {
    let line = match (sift.seen, sift.proposals.len()) {
        (0, _) => "Kayıtlarda yanlış anlaşılan bir cümle yok.".into(),
        (_, 0) => {
            "Yanlış anlaşılan cümleler var ama güvenle önerebileceğim bir düzeltme yok.".into()
        }
        (_, count) => format!("{count} düzeltme önerim var."),
    };
    looked(line, sift.proposals);
}

/// Ends the look with what it came to.
fn looked(line: String, proposals: Vec<Proposal>) {
    with(|s| {
        s.looking = false;
        s.line = line;
        s.proposals = proposals;
    });
    crate::shell::ledger_changed();
}

/// Why `heard` must not become a correction to `meant`: as [`may_stand`], or it has one.
fn may_mean(heard: &str, meant: &str) -> Result<(), &'static str> {
    if private(heard) || private(meant) {
        return Err(RISKY);
    }
    if commands_log::taken_for(heard).is_some() {
        return Err(NAMED);
    }
    may_stand(heard, meant)
}

const RISKY: &str = "Bunu öğrenmedim: öneri artık güvenli bir komut değil.";
const NAMED: &str = "Bunu öğrenmedim: duyulan cümle bir komut ya da günlük bir söz.";

/// Why `heard` must not be taken for `meant`, asked at every use, as the file may have been changed
/// and a scene or a routine made since. A sentence that means something already keeps it, one that says
/// no or tells something is no order, and only what is on the short list of [`voice::tame`] may come
/// of it.
fn may_stand(heard: &str, meant: &str) -> Result<(), &'static str> {
    let Some(action) = voice::tame(meant) else {
        return Err(RISKY);
    };
    if commands_log::correction(heard, meant).is_none()
        || guess::TABLE.forbids(heard)
        || guess::forbidden(heard, &action)
        || crate::when::refuses(heard, &action).is_some()
        || nyx_talk::states(heard)
    {
        return Err(RISKY);
    }
    if voice::understood(heard).is_some() || !voice::routines::nameable(heard) {
        return Err(NAMED);
    }
    Ok(())
}

/// The user says yes to the proposal that `heard` meant `meant`: checked again, then used from the
/// next time on, and a case.
fn accept(heard: &str, meant: &str) {
    let shown = |p: &Proposal| p.heard == heard && p.meant == meant;
    if !with(|s| s.proposals.iter().any(shown)) {
        return;
    }
    let done = may_mean(heard, meant)
        .map_err(str::to_owned)
        .and_then(|()| {
            change(|kept| {
                keep_case(kept, heard, meant, true);
            })
        });
    if done.is_ok() {
        with(|s| s.proposals.retain(|p| !shown(p)));
    }
    told(done);
}

/// The user does not want this proposal; it is not made again.
fn decline(heard: &str, meant: &str) {
    let shown = |p: &Proposal| p.heard == heard && p.meant == meant;
    if !with(|s| s.proposals.iter().any(shown)) {
        return;
    }
    let dropped = Dropped {
        heard: key(heard),
        meant: key(meant),
        time: commands_log::now(),
    };
    let done = change(|kept| kept.dropped.insert(0, dropped));
    if done.is_ok() {
        with(|s| s.proposals.retain(|p| !shown(p)));
    }
    told(done);
}

/// The page's buttons and what it shows.
pub fn bind(page: &Requests<'_>) {
    page.on_set_on(set_on);
    page.on_forget(|text| forget(&text));
    page.on_forget_all(forget_all);
    page.on_copy(|| {
        let text = with(|s| listed(&s.kept.requests, commands_log::now()));
        told(nyx_clip::copy(&text));
    });
    page.on_forget_case(|heard| {
        told(change(|kept| {
            kept.cases.retain(|case| case.heard != heard.as_str())
        }));
    });
    page.on_check(check);
    page.on_look(begin);
    page.on_accept(|heard, meant| accept(&heard, &meant));
    page.on_decline(|heard, meant| decline(&heard, &meant));
    fill(page);
}

pub fn fill(page: &Requests<'_>) {
    let now = commands_log::now();
    with(|s| {
        page.set_on(s.on);
        let unread = s.unread.as_deref().unwrap_or_default();
        page.set_note(if s.note.is_empty() { unread } else { &s.note }.into());
        page.set_unread(s.unread.is_some());
        // Those that got too old while the page was away are not shown either.
        let requests: Vec<RequestRow> = s
            .kept
            .requests
            .iter()
            .filter(|r| now.saturating_sub(r.time) <= KEEP)
            .map(|r| RequestRow {
                text: r.text.as_str().into(),
                detail: detail(r, now).into(),
            })
            .collect();
        page.set_rows(ModelRc::new(VecModel::from(requests)));
        let verdict = |heard: &str| {
            let mut report = s.report.iter().flatten();
            report.find(|(text, _)| text == heard).map(|(_, v)| *v)
        };
        let cases: Vec<CaseRow> = s
            .kept
            .cases
            .iter()
            .map(|case| {
                let verdict = verdict(&case.heard);
                CaseRow {
                    heard: case.heard.as_str().into(),
                    meant: case.meant.as_str().into(),
                    line: verdict.map_or("Henüz denenmedi", Verdict::line).into(),
                    failed: verdict.is_some_and(Verdict::failed),
                }
            })
            .collect();
        page.set_cases(ModelRc::new(VecModel::from(cases)));
        page.set_report(s.report.as_deref().map(summary).unwrap_or_default().into());
        page.set_checking(s.run.is_some());
        page.set_looking(s.looking);
        page.set_line(s.line.as_str().into());
        let proposals: Vec<ProposalRow> = s
            .proposals
            .iter()
            .map(|p| ProposalRow {
                heard: p.heard.as_str().into(),
                meant: p.meant.as_str().into(),
                times: format!("{} kez", p.times).into(),
            })
            .collect();
        page.set_proposals(ModelRc::new(VecModel::from(proposals)));
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        /// The file of the running test; no test ever meets the user's own.
        static FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    pub(super) fn file() -> io::Result<PathBuf> {
        FILE.with_borrow(Clone::clone)
            .ok_or_else(|| io::Error::other("no file in this test"))
    }

    /// A folder of its own for the running test; the ledger is read from it and is on.
    pub(crate) fn fresh(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-ledger-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        FILE.set(Some(dir.join("requests.json")));
        start(true);
        dir
    }

    /// A name and what brings it about, which gives the folder it is kept in.
    #[cfg(feature = "fake-light")]
    type Shown = (&'static str, fn() -> PathBuf);

    /// What the page can look like, each with what brings it about.
    #[cfg(feature = "fake-light")]
    pub(crate) const STATES: [Shown; 3] = [
        ("bos", || fresh("bos")),
        ("dolu", || {
            let dir = fresh("dolu");
            unmet("perdeleri aç", Reason::Unclear);
            unmet("perdeleri aç", Reason::Unclear);
            unmet(
                "salondaki kahve makinesini çalıştır ve fincanı altına koyup bitince bana haber ver",
                Reason::Unable,
            );
            corrected("ledleri kap", "ışığı kapat");
            check();
            settle();
            propose(&[
                ("ışıkları ka", "ışıkları kapat"),
                ("sesi aza", "sesi azalt"),
            ]);
            assert_eq!(proposed().len(), 2);
            dir
        }),
        ("hata", || {
            let dir = fresh("hata");
            fs::create_dir(dir.join("requests.json")).unwrap();
            start(true);
            dir
        }),
    ];

    /// The requests kept, the newest first.
    pub(crate) fn kept() -> Vec<(String, Reason, u32)> {
        with(|s| {
            let all = s.kept.requests.iter();
            all.map(|r| (r.text.clone(), r.reason, r.times)).collect()
        })
    }

    fn heard_of_cases() -> Vec<String> {
        with(|s| s.kept.cases.iter().map(|c| c.heard.clone()).collect())
    }

    /// What a look that has just begun found, shown as proposals.
    fn propose(pairs: &[(&str, &str)]) {
        let look = with(|s| {
            s.looking = true;
            s.look
        });
        let all = pairs.iter().map(|(heard, meant)| hunt::Found {
            heard: (*heard).to_owned(),
            times: 2,
            options: vec![(*meant).to_owned()],
        });
        found(look, Ok(all.collect()));
        settle();
    }

    /// Does at once what the timer does bit by bit.
    fn settle() {
        while step() {}
    }

    fn proposed() -> Vec<(String, String)> {
        with(|s| {
            let all = s.proposals.iter();
            all.map(|p| (p.heard.clone(), p.meant.clone())).collect()
        })
    }

    #[test]
    fn repeats_are_one_request_and_a_new_start_reads_them() {
        let dir = fresh("repeats");
        unmet("Perdeleri aç.", Reason::Unclear);
        unmet("kahve makinesini çalıştır", Reason::Unclear);
        unmet("perdeleri aç", Reason::Helper);
        let want = [
            ("perdeleri aç".to_owned(), Reason::Helper, 2),
            ("kahve makinesini çalıştır".to_owned(), Reason::Unclear, 1),
        ];
        assert_eq!(kept(), want);
        start(true);
        assert_eq!(kept(), want);

        forget("perdeleri aç");
        assert_eq!(kept(), want[1..]);
        forget_all();
        assert_eq!(kept(), []);
        start(true);
        assert_eq!(kept(), []);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_private_is_kept_and_nothing_at_all_while_it_is_off() {
        let dir = fresh("private");
        for text in [
            "şifrem kedi1234 bunu yaz",
            "wifi parolası 12345678",
            "doğrulama kodu 482913",
            "kapı kodunu dört sekiz iki bir yap",
            "pin 48 21",
            "PIN 48 21",
            "500 liraya bilet al",
            "tansiyonumu ölçer misin",
            "sk-abcdefghijklmnopqrstuvwx1234567890 anahtarını kaydet",
            "kübra bilgisayarı kapat",
            "doktora randevu al",
            "ilacımı sipariş et",
            "ameliyat gününü takvime işle",
            "bankaya 500 lira gönder",
            "faturayı öde",
            "maaşım ne zaman yatacak",
            "evimin adresini komşuya gönder",
            "çiçekli mahallesine taksi çağır",
            "gül sokağına git",
            "0555 000-00.00 ara",
            "şunu ara 5 550 000",
            "sıfır beş yüz elli beş yüz yirmi üç kırk beş altmış yedi ara",
            "sıfır beş beş beş bir iki üç dört beş altı yedi",
            "deniz@example.com adlı kişiye yaz",
            "gul sokagina git",
            "5. cadde nerede",
            "komşunun telefonunu bul",
            "telefon numaramı yaz",
            "adresim merkezde",
            "Ayşe'nin telefonunu bul",
            "ayşe’nin adresini aç",
            "ev adresimi kaydet",
            "gül bulvarına git",
            "sok. 5'e git",
            "daire 12'ye git",
            "sıfır beşyüz ellibeş yüzyirmiüç kırkbeş ara",
            "param bitti",
            "annem dün çok üzgündü",
            "perdeleri\naç",
            "perdeleri \u{202e}aç",
            "…",
            "",
        ] {
            unmet(text, Reason::Unclear);
            assert_eq!(kept(), [], "{text}");
        }
        assert!(!dir.join("requests.json").exists());
        with(|s| s.on = false);
        unmet("perdeleri aç", Reason::Unclear);
        assert_eq!(kept(), []);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_word_about_a_phone_or_a_street_is_no_address() {
        let dir = fresh("places");
        let all = [
            "telefonu sessize al",
            "telefonumu bul",
            "bugün telefonumu bul",
            "sokak lambasını aç",
            "adresi kopyala",
            "25.12.2026 için plan aç",
            "25.12.2026'da perdeleri aç",
            "2026-12-25 akşamı perdeleri aç",
            "perdeleri yüzde yirmi beş aç",
            "sayfanın adresini kopyala",
            "saat 5'te sokak lambasını aç",
            "08:00-17:30 arası perdeleri aç",
        ];
        for (n, text) in all.iter().enumerate() {
            unmet(text, Reason::Unclear);
            assert_eq!(kept().len(), n + 1, "{text}");
        }
        start(true);
        assert_eq!(kept().len(), all.len());
        for text in ["ip adresim ne", "telefonun şarjını söyle"] {
            assert!(!located(text), "{text}");
        }
        // A date behind the start of a number is a part of it.
        assert!(located("0555 12-12-1998"));
        // A correction made before is not lost for a word in it.
        told(change(|kept| {
            keep_case(kept, "gül sokağına bak", "müziği çal", false);
        }));
        start(true);
        assert_eq!(heard_of_cases(), ["gül sokağına bak"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_dropped_proposal_that_cannot_be_read_costs_nothing_else() {
        let dir = fresh("shape");
        let now = commands_log::now();
        let text = format!(
            r#"{{"requests":[{{"text":"perdeleri aç","time":{now},"times":3}}],
            "dropped":[["a","b"],{{"heard":"c","meant":"d"}},
            {{"heard":"e","meant":"f","time":{now}}}]}}"#
        );
        fs::write(dir.join("requests.json"), text).unwrap();
        start(true);
        assert_eq!(kept().len(), 1);
        assert_eq!(with(|s| s.kept.dropped.len()), 1);
        assert!(!dir.join("requests.json.bad").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_deleted_request_takes_its_proposal_along() {
        let dir = fresh("along");
        unmet("Sesi aza", Reason::Unclear);
        propose(&[("sesi aza", "sesi azalt"), ("ışıkları ka", "ışığı kapat")]);
        forget("Sesi aza");
        assert_eq!(proposed(), [("ışıkları ka".into(), "ışığı kapat".into())]);
        decline("sesi aza", "sesi azalt");
        assert_eq!(with(|s| s.kept.dropped.len()), 0);
        // One the look under way may still bring.
        unmet("Sesi aza", Reason::Unclear);
        begin();
        forget("Sesi aza");
        assert!(!with(|s| s.looking));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn solved_cases_take_no_place_in_a_look() {
        let dir = fresh("solved");
        commands_log::teach(&[("ledleri kap", "ışığı kapat")]);
        unmet("perdeleri aç", Reason::Unclear);
        corrected("ledleri kap", "ışığı kapat");
        corrected("sesi aza", "sesi azalt");
        told(change(|kept| {
            keep_case(kept, "ışıkları ka", "ışığı kapat", true);
        }));
        let texts: Vec<String> = mistakes().into_iter().map(|m| m.text).collect();
        assert_eq!(texts, ["perdeleri aç", "sesi aza"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_case_corrected_again_has_not_been_run() {
        let dir = fresh("again");
        corrected("ışıkları ka", "ışığı kapat");
        corrected("sesi aza", "sesi azalt");
        check();
        settle();
        corrected("Işıkları ka", "ışığı aç");
        let left = with(|s| s.report.clone()).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].0, "sesi aza");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_secret_past_the_cut_is_seen() {
        let dir = fresh("cut");
        let long = format!("{} şifrem kedi1234", "perdeleri aç ".repeat(40));
        unmet(&long, Reason::Unclear);
        assert_eq!(kept(), []);
        unmet(&"perdeleri aç ".repeat(40), Reason::Unclear);
        assert!(kept()[0].0.chars().count() <= MAX_TEXT);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_list_is_bounded_in_size_and_age() {
        let now = 100 * 86_400;
        let request = |text: String, time| Request {
            text,
            reason: Reason::Unclear,
            time,
            times: 1,
        };
        let mut kept = Kept {
            requests: (0..MAX_REQUESTS + 5)
                .map(|n| request(format!("perde {n} aç"), now))
                .collect(),
            ..Kept::default()
        };
        kept.requests
            .insert(1, request("eski".into(), now - KEEP - 1));
        kept.requests
            .insert(1, request("sınırda".into(), now - KEEP));
        // Written into the file by hand.
        kept.requests
            .insert(1, request("şifrem kedi1234".into(), now));
        kept.requests
            .insert(1, request("a".repeat(MAX_TEXT + 1), now));
        let dropped = |time| Dropped {
            heard: "a".into(),
            meant: "b".into(),
            time,
        };
        kept.dropped = vec![dropped(now); MAX_DROPPED + 1];
        kept.cases = (0..MAX_CASES + 1)
            .map(|n| Case {
                heard: format!("ışı {n}"),
                meant: "ışığı kapat".into(),
                does: None,
                accepted: false,
            })
            .collect();
        bound(&mut kept, now);
        assert_eq!(kept.requests.len(), MAX_REQUESTS);
        assert_eq!(kept.requests[0].text, "perde 0 aç");
        assert_eq!(kept.requests[1].text, "sınırda");
        assert_eq!(kept.requests[2].text, "perde 1 aç");
        assert_eq!(kept.dropped.len(), MAX_DROPPED);
        assert_eq!(kept.cases.len(), MAX_CASES);
        kept.dropped = vec![dropped(now - KEEP), dropped(now - KEEP - 1)];
        bound(&mut kept, now);
        assert_eq!(kept.dropped, [dropped(now - KEEP)]);
        // An accepted one outlives newer corrections.
        kept.cases[MAX_CASES - 1].accepted = true;
        let agreed = kept.cases[MAX_CASES - 1].clone();
        let newer = Case {
            heard: "yeni".into(),
            accepted: false,
            ..agreed.clone()
        };
        kept.cases.insert(0, newer);
        bound(&mut kept, now);
        assert_eq!(kept.cases.len(), MAX_CASES);
        assert_eq!(kept.cases.last(), Some(&agreed));
    }

    #[test]
    fn a_broken_file_is_set_aside_and_an_unreadable_one_left_alone() {
        let dir = fresh("broken");
        let path = dir.join("requests.json");
        fs::write(&path, "{ not json").unwrap();
        start(true);
        assert!(with(|s| s.note.contains("requests.json.bad")));
        assert_eq!(
            fs::read_to_string(dir.join("requests.json.bad")).unwrap(),
            "{ not json"
        );
        unmet("perdeleri aç", Reason::Unclear);
        assert_eq!(kept().len(), 1);

        // A folder in its place is there and cannot be read.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        start(true);
        assert!(with(|s| s.unread.is_some() && !s.note.is_empty()));
        unmet("perdeleri aç", Reason::Unclear);
        assert_eq!(kept(), []);
        assert!(with(|s| s.note.contains("okunamadı")));
        assert!(path.is_dir());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_deleted_or_too_old_leaves_the_disk() {
        let dir = fresh("disk");
        let path = dir.join("requests.json");
        let old = r#"{"requests":[{"text":"çok eski istek","time":1,"times":3}]}"#;
        fs::write(&path, old).unwrap();
        start(true);
        assert_eq!(kept(), []);
        assert!(!fs::read_to_string(&path).unwrap().contains("eski"));
        fs::write(&path, "{ perdeleri aç").unwrap();
        start(true);
        let bad = dir.join("requests.json.bad");
        assert!(bad.exists());
        forget_all();
        assert!(!bad.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_changed_file_cannot_take_a_meaning_away() {
        let dir = fresh("tampered");
        for heard in ["dur", "hayır", "ışığı kapatma", "saat kaç", "tekrar et"] {
            told(change(|kept| keep_case(kept, heard, "müziği çal", true)));
            assert_eq!(commands_log::taken_for(heard), None, "{heard}");
        }
        // A routine of that name made since.
        told(change(|kept| {
            keep_case(kept, "film zamanı", "ışığı kapat", true);
        }));
        assert!(commands_log::taken_for("film zamanı").is_some());
        voice::routines::tests::fresh(&[("film zamanı", "sesi kıs")]);
        assert_eq!(commands_log::taken_for("film zamanı"), None);
        voice::routines::set(Vec::new());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_change_that_is_not_saved_is_not_made() {
        let dir = fresh("unsaved");
        unmet("perdeleri aç", Reason::Unclear);
        FILE.set(None);
        forget_all();
        assert_eq!(kept().len(), 1);
        assert!(with(|s| s.note.contains("kaydedilemedi")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_reason_of_a_newer_version_costs_nothing() {
        let kept: Kept = serde_json::from_str(
            r#"{"requests":[{"text":"perdeleri aç","reason":"rain","time":1,"times":3}]}"#,
        )
        .unwrap();
        assert_eq!(kept.requests[0].reason, Reason::Unclear);
    }

    #[test]
    fn the_copied_text_has_a_line_for_each() {
        let request = |text: &str, times| Request {
            text: text.into(),
            reason: Reason::Unclear,
            time: 0,
            times,
        };
        let all = [request("perdeleri aç", 3), request("kapıyı kilitle", 1)];
        assert_eq!(
            listed(&all, 7200),
            "perdeleri aç (Anlaşılmadı · 3 kez · 2 sa önce)\r\n\
             kapıyı kilitle (Anlaşılmadı · 1 kez · 2 sa önce)"
        );
    }

    #[test]
    fn a_correction_becomes_a_case_and_goes_with_it() {
        let dir = fresh("corrected");
        corrected("ışıkları ka", "ışığı kapat");
        corrected("Işıkları ka.", "ışığı aç");
        assert_eq!(heard_of_cases(), ["Işıkları ka."]);
        for (heard, fixed) in [
            ("şifrem kedi1234", "ışığı kapat"),
            ("bankayı ara", "ışığı kapat"),
            ("bir şey", "şifrem kedi1234"),
            ("kübra kapat", "ışığı kapat"),
            ("(gizli)", "ışığı kapat"),
        ] {
            corrected(heard, fixed);
            assert_eq!(heard_of_cases().len(), 1, "{heard}");
        }
        corrected("ışıkları ka", "");
        assert_eq!(heard_of_cases(), [""; 0]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_corrected_request_is_no_longer_one_she_cannot_do() {
        let dir = fresh("mended");
        unmet("ışıkları ka", Reason::Unclear);
        unmet("perdeleri aç", Reason::Unclear);
        // The log's own switch decides about its corrections.
        with(|s| s.on = false);
        corrected("Işıkları ka.", "ışığı kapat");
        assert_eq!(kept(), [("perdeleri aç".into(), Reason::Unclear, 1)]);
        assert_eq!(heard_of_cases(), ["Işıkları ka."]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_deleted_sentence_does_not_stay_as_a_dropped_proposal() {
        let dir = fresh("dropped");
        let path = dir.join("requests.json");
        let drops = || {
            unmet("Sesi aza", Reason::Unclear);
            propose(&[("sesi aza", "sesi azalt"), ("ışıkları ka", "ışığı kapat")]);
            decline("sesi aza", "sesi azalt");
            decline("ışıkları ka", "ışığı kapat");
        };
        let text = || fs::read_to_string(&path).unwrap();
        drops();
        forget("Sesi aza");
        assert!(!text().contains("sesi aza") && text().contains("ışıkları ka"));
        for delete in [forget_all as fn(), log_deleted] {
            drops();
            assert_eq!(with(|s| s.kept.dropped.len()), 2);
            delete();
            assert!(!text().contains("ışıkları ka"));
            assert_eq!(with(|s| s.kept.dropped.len()), 0);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleting_the_log_leaves_only_what_was_agreed_to() {
        let dir = fresh("log");
        corrected("ışıkları ka", "ışığı kapat");
        told(change(|kept| keep_case(kept, "sesi aza", "sesi kıs", true)));
        commands_log::clear();
        assert_eq!(heard_of_cases(), ["sesi aza"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_cases_tell_what_now_fails() {
        let dir = fresh("cases");
        let case = |heard: &str, meant: &str, does: Option<&str>| Case {
            heard: heard.into(),
            meant: meant.into(),
            does: does.map(str::to_owned),
            accepted: false,
        };
        commands_log::teach(&[
            ("ışıkları ka", "ışığı kapat"),
            ("şunu yap", "bir şeyler olsun"),
        ]);
        let off = voice::understood("ışığı kapat").unwrap();
        for (case, want) in [
            (
                case("ışıkları ka", "ışığı kapat", Some(&off)),
                Verdict::Passed,
            ),
            // Its correction is gone, and no rule knows what was heard.
            (
                case("ledleri kap", "ışığı kapat", Some(&off)),
                Verdict::Unused,
            ),
            (
                case("ışıkları ka", "ışığı kapat", Some("Power(true)")),
                Verdict::Changed,
            ),
            (
                case("ışıkları ka", "bambaşka bir laf", Some(&off)),
                Verdict::Unknown,
            ),
            (
                case("şunu yap", "bir şeyler olsun", None),
                Verdict::Untested,
            ),
        ] {
            assert_eq!(verdict(&case), want, "{case:?}");
        }
        voice::tests::shown();
        corrected("ışıkları ka", "ışığı kapat");
        corrected("bilgisayarı uyut", "ekranı kapat");
        check();
        assert_eq!(with(|s| s.report.clone()), None, "not at once");
        settle();
        let report = with(|s| s.report.clone()).unwrap();
        assert_eq!(report.len(), 2);
        assert!(report.contains(&("ışıkları ka".to_owned(), Verdict::Passed)));
        assert_eq!(voice::tests::shown(), [""; 0], "nothing ran");
        assert_eq!(
            summary(&[
                (String::new(), Verdict::Passed),
                (String::new(), Verdict::Unused),
                (String::new(), Verdict::Untested),
            ]),
            "1 geçti, 1 kaldı, 1 denenemedi. Hiçbir komut çalıştırılmadı."
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_proposal_is_learned_only_with_a_yes_and_can_be_forgotten() {
        let dir = fresh("yes");
        unmet("ışıkları ka", Reason::Unclear);
        propose(&[("ışıkları ka", "ışığı kapat"), ("sesi aza", "sesi azalt")]);
        assert_eq!(proposed().len(), 2);
        assert_eq!(commands_log::taken_for("ışıkları ka"), None);
        assert_eq!(heard_of_cases(), [""; 0]);

        // One that was never shown is not learned.
        accept("ışıkları ka", "ışığı aç");
        assert_eq!(commands_log::taken_for("ışıkları ka"), None);

        accept("ışıkları ka", "ışığı kapat");
        assert_eq!(
            commands_log::taken_for("Işıkları ka."),
            Some("ışığı kapat".to_owned())
        );
        assert_eq!(kept(), [], "it is something she can do now");
        assert_eq!(verdict(&with(|s| s.kept.cases[0].clone())), Verdict::Passed);
        start(true);
        assert!(commands_log::taken_for("ışıkları ka").is_some());

        propose(&[("sesi aza", "sesi azalt")]);
        decline("sesi aza", "sesi azalt");
        assert_eq!(proposed(), []);
        propose(&[("sesi aza", "sesi azalt")]);
        assert_eq!(proposed(), [], "a dropped one is not made again");
        assert_eq!(commands_log::taken_for("sesi aza"), None);

        told(change(|kept| kept.cases.clear()));
        assert_eq!(commands_log::taken_for("ışıkları ka"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_risky_command_is_ever_proposed_or_learned() {
        let dir = fresh("risky");
        for meant in [
            "bilgisayarı kapat",
            "bilgisayarı yeniden başlat",
            "kübra bilgisayarı kapat",
            "wifi'yi kapat",
            "wifi'yi aç",
            "bluetooth'u kapat",
            "discord'u kapat",
            "indirilenler klasöründeki notları sil",
            "masaüstünde deneme klasörü oluştur",
            "hafızanı sil",
            "geri al",
            "zamanlayıcıyı iptal et",
            "10 dakika sonra ışığı kapat",
            "terminali aç",
            "ayarları aç",
            "github'a gir",
            "ekranda gönder düğmesine bas",
            "yarın 10'da toplantıyı hatırlat",
            "ses hatalarını bul",
            "sınav modu",
            "bundan sonra sinema deyince ışığı kıs",
            "dur",
        ] {
            assert_eq!(voice::tame(meant), None, "{meant}");
            propose(&[("şunun gibi bişi", meant)]);
            assert_eq!(proposed(), [], "{meant}");
            // Nor when a file says it was agreed to.
            told(change(|kept| {
                keep_case(kept, "şunun gibi bişi", meant, true);
            }));
            assert_eq!(commands_log::taken_for("şunun gibi bişi"), None, "{meant}");
        }
        for meant in ["ışığı kapat", "sesi kıs", "müziği durdur", "discord'u aç"] {
            assert!(voice::tame(meant).is_some(), "{meant}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_sentence_with_a_meaning_of_its_own_is_not_taken_for_another() {
        let dir = fresh("meaning");
        for heard in [
            "ışığı aç",
            "saat kaç",
            "ışığı kapatma",
            "ışığı kapattım",
            "evet",
            "hayır",
            "dur",
            "teşekkürler",
            "tamam",
            "tekrar et",
            "bankayı aç",
            "şifrem kedi1234",
            "yarın 10'da toplantıyı hatırlat",
            "10 dakika sonra ışığı kapa",
        ] {
            assert!(may_mean(heard, "ışığı kapat").is_err(), "{heard}");
        }
        assert_eq!(may_mean("ışıkları ka", "ışığı kapat"), Ok(()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_late_look_and_a_failed_one_leave_no_proposal() {
        let dir = fresh("late");
        begin();
        let old = with(|s| s.look);
        begin();
        found(old, Ok(Vec::new()));
        assert!(with(|s| s.looking), "the newer look still runs");
        let look = with(|s| s.look);
        found(look, Err("komut kaydı okunamadı (disk).".into()));
        assert!(with(|s| !s.looking && s.line.contains("okunamadı")));
        begin();
        found(with(|s| s.look), Ok(Vec::new()));
        settle();
        assert!(with(|s| s.line.contains("yanlış anlaşılan bir cümle yok")));
        // What was corrected since is no mistake any more.
        told(change(|kept| {
            keep_case(kept, "ışıkları ka", "ışığı kapat", true);
        }));
        begin();
        propose(&[("ışıkları ka", "ışığı kapat")]);
        assert!(with(|s| s.line.contains("yanlış anlaşılan bir cümle yok")));
        // A look begun anew drops what the last one was still checking.
        begin();
        let slow = hunt::Found {
            heard: "sesi aza".into(),
            times: 1,
            options: vec!["sesi azalt".into()],
        };
        found(with(|s| s.look), Ok(vec![slow]));
        assert!(with(|s| s.looking), "not at once");
        begin();
        settle();
        assert!(with(|s| s.looking && s.proposals.is_empty()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_whole_sentence_asks_for_a_look() {
        for text in [
            "ses hatalarını bul",
            "Ses hatalarını bul.",
            "SES HATALARINI BUL",
        ] {
            assert!(asked(text), "{text}");
        }
        for text in [
            "ses hataları nedir",
            "ses hatalarını bul ve sil",
            "hataları bul",
            "",
        ] {
            assert!(!asked(text), "{text}");
        }
    }
}
