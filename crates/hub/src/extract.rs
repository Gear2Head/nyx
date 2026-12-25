//! The text of a PDF or a Word document, taken out by Windows' own text filters (`IFilter`).
//! They are native code in front of a file anyone may have made, and a crash or a hang of theirs
//! must not be one of Nyx, so they run in a short-lived child: this same program, started with
//! [`CHILD`] in a job of its own. It gets the kind and the bytes, never a path.

use std::{
    ffi::OsString,
    io::{self, Read, Write},
    process::{Command, Stdio, exit},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use nyx_paths::MAX_BYTES;
use windows::{
    Win32::{
        Storage::IndexServer::{
            CHUNK_EOC, CHUNK_EOP, CHUNK_NO_BREAK, CHUNK_TEXT, FILTER_E_EMBEDDING_UNAVAILABLE,
            FILTER_E_END_OF_CHUNKS, FILTER_E_LINK_UNAVAILABLE, FILTER_E_NO_MORE_TEXT,
            FILTER_E_NO_TEXT, FILTER_E_PASSWORD, FILTER_S_LAST_TEXT,
            IFILTER_INIT_APPLY_INDEX_ATTRIBUTES, IFILTER_INIT_CANON_HYPHENS,
            IFILTER_INIT_CANON_PARAGRAPHS, IFILTER_INIT_CANON_SPACES,
            IFILTER_INIT_DISABLE_EMBEDDED, IFILTER_INIT_HARD_LINE_BREAKS, IFilter, STAT_CHUNK,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                IPersistStream,
            },
            Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode},
            ErrorReporting::{WER_FAULT_REPORTING_FLAG_NOHEAP, WerSetFlags},
            Threading::CREATE_NO_WINDOW,
        },
        UI::Shell::SHCreateMemStream,
    },
    core::{GUID, HRESULT, Interface, PWSTR},
};

/// The argument that makes this program the child; the kind follows it.
const CHILD: &str = "--extract";
/// How long the child may take; a PDF of 800 pages needs about a second.
const LIMIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);
const RAM_LIMIT: usize = 1 << 30;

/// The mark a file of an old Office format begins with, and so does an encrypted new one.
const OLE: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";
/// The kinds with the filter that is a part of Windows or comes with Office. Named here, not
/// looked up, so no filter of another program is run.
const FILTERS: &[(&str, GUID)] = &[
    (
        "pdf",
        GUID::from_u128(0x6c337b26_3e38_4f98_813b_fba18bab64f5),
    ),
    (
        "docx",
        GUID::from_u128(0x5a98b233_3c59_4b31_944c_0e560d85e6c3),
    ),
    (
        "doc",
        GUID::from_u128(0xf07f3920_7b8c_11cf_9be8_00aa004b9986),
    ),
];

/// How the child ends when there is no text; a crash ends it with a code of its own.
const BROKEN: i32 = 3;
const LOCKED: i32 = 4;
const NO_FILTER: i32 = 5;

const SLOW: &str = "Bu dosyayı okumak çok uzun sürdü, bıraktım.";
const SCANNED: &str = "Bu PDF'te okunacak yazı yok; taranmış sayfalar olabilir.";

/// Why the child that ended with `code` gave no text of a file of this `kind`.
fn why(kind: &str, code: Option<i32>) -> String {
    match code {
        Some(LOCKED) => "Bu dosya şifreli, içini okuyamam.".into(),
        Some(NO_FILTER) => {
            format!("Bu bilgisayarda {kind} dosyalarını okuyan bir Windows bileşeni yok.")
        }
        _ => format!("Bu dosya bozuk ya da gerçek bir {kind} dosyası değil, okuyamadım."),
    }
}

/// The text of a document of this `kind` in UTF-8, or why there is none. Once `cancel` is set the
/// answer comes at once and means nothing.
pub(crate) fn text(kind: &str, bytes: Vec<u8>, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let fits = match kind {
        // It may follow something else, as after a mail's header.
        "pdf" => holds(&bytes[..bytes.len().min(1024)], b"%PDF-"),
        "docx" => bytes.starts_with(b"PK\x03\x04"),
        _ => bytes.starts_with(OLE),
    };
    if !fits {
        let code = if kind == "docx" && encrypted(&bytes) {
            LOCKED
        } else {
            BROKEN
        };
        return Err(why(kind, Some(code)));
    }
    let text = run(kind, bytes, LIMIT, cancel)?;
    if kind == "pdf" && text.trim_ascii().is_empty() {
        return Err(SCANNED.into());
    }
    Ok(text)
}

fn holds(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|at| at == part)
}

/// Whether `bytes`, which could not be read, look like a file with a password: a PDF says so by
/// this word, a new Word file by the name of a stream in the old format.
fn encrypted(bytes: &[u8]) -> bool {
    let stream: Vec<u8> = "EncryptedPackage"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    holds(bytes, b"/Encrypt") || (bytes.starts_with(OLE) && holds(bytes, &stream))
}

#[cfg(not(test))]
fn command(kind: &str) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args([CHILD, kind]);
    Ok(command)
}

#[cfg(test)]
use tests::command;

/// The texts of the QR codes in a greyscale picture of the screen. The decoder panics on some
/// pictures, which would end Nyx in a release build, so the child reads them.
pub(crate) fn qr(gray: &[u8], w: u32, h: u32) -> Result<Vec<String>, String> {
    let mut bytes = [w.to_le_bytes(), h.to_le_bytes()].concat();
    bytes.extend_from_slice(gray);
    let found = run("qr", bytes, LIMIT, &AtomicBool::new(false))
        .map_err(|_| "Ekrandaki QR kod okunamadı.".to_owned())?;
    Ok(String::from_utf8_lossy(&found)
        .split_terminator('\0')
        .map(str::to_owned)
        .collect())
}

/// The child's side of [`qr`]: each text ends with a NUL, which none of them holds.
fn decoded(bytes: &[u8]) -> Result<String, i32> {
    let (w, rest) = bytes.split_first_chunk().ok_or(BROKEN)?;
    let (h, gray) = rest.split_first_chunk().ok_or(BROKEN)?;
    let (w, h) = (u32::from_le_bytes(*w), u32::from_le_bytes(*h));
    let found = nyx_share::qr::decode_luma(gray, w as usize, h as usize);
    Ok(found.iter().map(|text| format!("{text}\0")).collect())
}

/// Has the child do its work on `bytes`, for at most `limit` or until `cancel`.
fn run(
    kind: &str,
    bytes: Vec<u8>,
    limit: Duration,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    let failed = |e: String| format!("Dosyayı okuyacak süreç başlamadı: {e}");
    let mut command = command(kind).map_err(|e| failed(e.to_string()))?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (mut child, job) =
        nyx_voice::job::spawn(&mut command, CREATE_NO_WINDOW, RAM_LIMIT).map_err(failed)?;
    let (input, output) = (child.stdin.take(), child.stdout.take());
    // Both on threads, as either pipe may stand still; they end with the child.
    thread::spawn(move || input.map(|mut input| input.write_all(&bytes)));
    let output = thread::spawn(move || {
        let mut text = Vec::new();
        // The child stops far earlier; what does not is no child that can be believed.
        output.map(|pipe| pipe.take(2 * MAX_BYTES as u64).read_to_end(&mut text));
        text
    });
    let started = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break Ok(()),
            Ok(Some(status)) => break Err(why(kind, status.code())),
            Ok(None) if started.elapsed() > limit || cancel.load(Ordering::Acquire) => {
                break Err(SLOW.into());
            }
            Ok(None) => thread::sleep(POLL),
            Err(e) => break Err(format!("Dosyayı okuyamadım: {e}")),
        }
    };
    // Kills it if it still runs.
    drop(job);
    let _ = child.wait();
    let text = output.join().unwrap_or_default();
    #[cfg(test)]
    let text = tests::said(text);
    ended.map(|()| text)
}

/// Does the child's work and ends the program, when `args` say that it was started as the child.
pub(crate) fn child(mut args: impl Iterator<Item = OsString>) {
    if args.next().is_some_and(|arg| arg == CHILD) {
        let kind = args.next().unwrap_or_default();
        exit(serve(&kind.to_string_lossy()));
    }
}

/// Reads a document of this `kind` from the standard input and writes its text to the standard
/// output; answers the code to end with.
fn serve(kind: &str) -> i32 {
    // No window and no report at a common crash. Windows may still report others, such as a
    // damaged heap; the heap, where the document is, is to stay out of those.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        let _ = WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
    }
    let mut bytes = Vec::new();
    if io::stdin().read_to_end(&mut bytes).is_err() {
        return BROKEN;
    }
    let found = if kind == "qr" {
        decoded(&bytes)
    } else {
        filtered(kind, &bytes)
    };
    match found {
        Ok(text) => {
            // One byte more tells that there was more.
            let text = &text.as_bytes()[..text.len().min(MAX_BYTES + 1)];
            let mut out = io::stdout();
            match out.write_all(text).and_then(|()| out.flush()) {
                Ok(()) => 0,
                Err(_) => BROKEN,
            }
        }
        Err(BROKEN) if encrypted(&bytes) => LOCKED,
        Err(code) => code,
    }
}

/// The beginning of the text in `bytes`, at least [`MAX_BYTES`] and one if there is so much.
fn filtered(kind: &str, bytes: &[u8]) -> Result<String, i32> {
    let failed = |code: HRESULT| match code {
        FILTER_E_PASSWORD => LOCKED,
        _ => BROKEN,
    };
    let (_, id) = FILTERS
        .iter()
        .find(|(name, _)| *name == kind)
        .ok_or(BROKEN)?;
    // The old Word filter gives nothing at all without the "index" one.
    let how = IFILTER_INIT_APPLY_INDEX_ATTRIBUTES.0
        | IFILTER_INIT_CANON_HYPHENS.0
        | IFILTER_INIT_CANON_PARAGRAPHS.0
        | IFILTER_INIT_CANON_SPACES.0
        | IFILTER_INIT_DISABLE_EMBEDDED.0
        | IFILTER_INIT_HARD_LINE_BREAKS.0;
    let mut text = String::new();
    // Not on the stack, which a crash report holds.
    let mut units = vec![0; 4096];
    // SAFETY: COM is started on this thread and used on it alone; every pointer is to a local
    // that outlives its call, and `len` is the room there is in `units`.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| BROKEN)?;
        let filter: IPersistStream =
            CoCreateInstance(id, None, CLSCTX_INPROC_SERVER).map_err(|_| NO_FILTER)?;
        let stream = SHCreateMemStream(Some(bytes)).ok_or(BROKEN)?;
        filter.Load(&stream).map_err(|e| failed(e.code()))?;
        let filter: IFilter = filter.cast().map_err(|_| NO_FILTER)?;
        let code = HRESULT(filter.Init(how as u32, &[], &mut 0));
        if code.is_err() {
            return Err(failed(code));
        }
        while text.len() <= MAX_BYTES {
            let mut chunk = STAT_CHUNK::default();
            match HRESULT(filter.GetChunk(&raw mut chunk)) {
                FILTER_E_END_OF_CHUNKS => break,
                FILTER_E_EMBEDDING_UNAVAILABLE | FILTER_E_LINK_UNAVAILABLE => continue,
                code if code.is_err() => return Err(failed(code)),
                _ => {}
            }
            // The others hold the title, the author and the like.
            if chunk.flags.0 & CHUNK_TEXT.0 == 0 {
                continue;
            }
            text.push_str(match chunk.breakType {
                CHUNK_NO_BREAK => "",
                CHUNK_EOP | CHUNK_EOC => "\n",
                _ => " ",
            });
            let mut said = Vec::new();
            while said.len() <= MAX_BYTES {
                let mut len = units.len() as u32;
                let code = HRESULT(filter.GetText(&raw mut len, PWSTR(units.as_mut_ptr())));
                if [FILTER_E_NO_MORE_TEXT, FILTER_E_NO_TEXT].contains(&code) {
                    break;
                }
                if code.is_err() {
                    return Err(failed(code));
                }
                said.extend_from_slice(&units[..units.len().min(len as usize)]);
                if code == FILTER_S_LAST_TEXT {
                    break;
                }
            }
            text.push_str(&plain(&String::from_utf16_lossy(&said)));
        }
    }
    Ok(text)
}

/// `text` without the signs only a document has: joined letters come apart, as the voice knows
/// none, and marks of cells, pages and lines become spaces and lines.
fn plain(text: &str) -> String {
    const JOINED: [&str; 7] = ["ff", "fi", "fl", "ffi", "ffl", "st", "st"];
    let mut out = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\u{FB00}'..='\u{FB06}' => out.push_str(JOINED[c as usize - 0xFB00]),
            '\r' | '\u{b}' | '\u{c}' => out.push('\n'),
            c if c.is_control() && !"\t\n".contains(c) => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const PDF: &[u8] = include_bytes!("../testdata/yazi.pdf");
    const DOCX: &[u8] = include_bytes!("../testdata/yazi.docx");
    const DOC: &[u8] = include_bytes!("../testdata/yazi.doc");
    /// A page with a drawing and no text, as a scanned one.
    const DRAWN: &[u8] = include_bytes!("../testdata/yazisiz.pdf");
    /// Before it is what the test program itself writes.
    const MARK: u8 = 2;

    /// The child is this test program, started again to run only [`child_of_a_test`].
    pub(super) fn command(kind: &str) -> io::Result<Command> {
        let mut command = Command::new(std::env::current_exe()?);
        command.args(["--exact", "extract::tests::child_of_a_test", "--nocapture"]);
        command.arg(format!("kind={kind}"));
        Ok(command)
    }

    pub(super) fn said(text: Vec<u8>) -> Vec<u8> {
        let from = text.iter().position(|b| *b == MARK).map_or(0, |at| at + 1);
        text[from..].to_vec()
    }

    /// The child, when started as one; nothing in a test run.
    #[test]
    fn child_of_a_test() {
        let kind = std::env::args().find_map(|a| a.strip_prefix("kind=").map(str::to_owned));
        let Some(kind) = kind else { return };
        let mut out = io::stdout();
        out.write_all(&[MARK]).unwrap();
        match kind.as_str() {
            // Never reads what it is given, so the pipe to it is full.
            "hangs" => thread::sleep(Duration::from_secs(60)),
            // As an access violation in a filter does.
            "dies" => unsafe {
                SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
                std::ptr::without_provenance_mut::<u8>(8).write_volatile(1);
            },
            "floods" => while out.write_all(&[b'a'; 4096]).is_ok() {},
            kind => exit(serve(kind)),
        }
        exit(0);
    }

    fn take(kind: &str, bytes: &[u8]) -> Result<String, String> {
        text(kind, bytes.to_vec(), &AtomicBool::new(false))
            .map(|text| String::from_utf8(text).unwrap())
    }

    /// Whether this PC has the filter for `kind`; says so when a test has to do without it.
    fn there(kind: &str, bytes: &[u8]) -> bool {
        let there = take(kind, bytes) != Err(why(kind, Some(NO_FILTER)));
        if !there {
            eprintln!("skipped: no filter for {kind} on this PC");
        }
        there
    }

    #[test]
    fn a_pdf_and_word_documents_give_their_turkish_text() {
        assert_eq!(
            take("pdf", PDF).unwrap().trim(),
            "Çağrı Şemsiyesi İçin Ölçüler Yağmur çok; ığdır, İSTANBUL, ğüşöç. Son fikir."
        );
        let word = "Çağrı Şemsiyesi İçin Ölçüler\nYağmur çok; ığdır, İSTANBUL, ğüşöç.\nSon cümle.";
        for (kind, bytes) in [("docx", DOCX), ("doc", DOC)] {
            if there(kind, bytes) {
                assert_eq!(take(kind, bytes).unwrap().trim(), word, "{kind}");
            }
        }
    }

    #[test]
    fn the_child_reads_the_screens_qr_codes() {
        assert_eq!(qr(&[255; 16], 4, 4), Ok(Vec::new()));
        let short = run("qr", vec![1], LIMIT, &AtomicBool::new(false));
        assert!(short.is_err());
    }

    #[test]
    fn a_page_without_text_is_said_to_be_one() {
        assert_eq!(take("pdf", DRAWN), Err(SCANNED.into()));
    }

    #[test]
    fn a_broken_wrong_or_encrypted_file_is_refused_with_the_reason() {
        let broken = |kind: &str| Err(why(kind, Some(BROKEN)));
        for (kind, bytes) in [
            ("pdf", &b""[..]),
            ("pdf", b"notlar"),
            ("pdf", DOCX),
            ("pdf", &PDF[..PDF.len() / 2]),
            ("docx", b""),
            ("docx", PDF),
            ("docx", DOC),
            ("doc", b"{\\rtf1 metin}"),
            ("doc", DOCX),
        ] {
            assert_eq!(take(kind, bytes), broken(kind), "{kind} {}", bytes.len());
        }
        if there("docx", DOCX) {
            assert_eq!(take("docx", &DOCX[..DOCX.len() / 2]), broken("docx"));
        }
        if there("doc", DOC) {
            assert_eq!(take("doc", &DOC[..1024]), broken("doc"));
            // The bit for "encrypted" in the header of its text.
            let mut locked = DOC.to_vec();
            locked[1536 + 0xB] |= 1;
            assert_eq!(take("doc", &locked), Err(why("doc", Some(LOCKED))));
        }
        let mut locked = OLE.to_vec();
        locked.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(take("docx", &locked), Err(why("docx", Some(LOCKED))));
        let cut = [&PDF[..PDF.len() / 2], b"/Encrypt 9 0 R"].concat();
        assert_eq!(take("pdf", &cut), Err(why("pdf", Some(LOCKED))));
        assert_eq!(why("doc", Some(NO_FILTER)).matches("doc ").count(), 1);
    }

    #[test]
    fn a_child_that_hangs_dies_or_never_stops_is_survived() {
        let on = AtomicBool::new(false);
        // More than a pipe holds.
        let much = || vec![b'x'; 4 << 20];
        let started = Instant::now();
        let short = Duration::from_millis(500);
        assert_eq!(run("hangs", much(), short, &on), Err(SLOW.into()));
        // The child sleeps 60 s; on a busy PC only starting and killing it takes seconds.
        let long = Duration::from_secs(60);
        assert!(run("hangs", much(), long, &AtomicBool::new(true)).is_err());
        assert!(started.elapsed() < long / 2, "killed, not waited for");
        assert_eq!(run("dies", much(), long, &on), Err(why("dies", None)));
        assert_eq!(
            run("floods", much(), long, &on).map(|t| t.len() < 2 * MAX_BYTES),
            Ok(true)
        );
        assert!(run("nosuch", much(), long, &on).is_err());
    }

    #[test]
    fn a_long_document_is_cut_after_the_most_that_is_read() {
        // The same page many times: only the list of pages grows.
        let kids = "3 0 R ".repeat(1200);
        let old = String::from_utf8_lossy(PDF).into_owned();
        assert_eq!(old.as_bytes(), PDF, "plain signs only");
        let head = old.split("xref").next().unwrap();
        let mut long = head
            .replace("/Kids[3 0 R]/Count 1", &format!("/Kids[{kids}]/Count 1200"))
            .into_bytes();
        let at = |n: usize| {
            let object = format!("\n{n} 0 obj");
            long.windows(object.len())
                .position(|part| part == object.as_bytes())
                .unwrap()
                + 1
        };
        let rows: String = (1..=5)
            .map(|n| format!("{:010} 00000 n \n", at(n)))
            .collect();
        let xref = long.len();
        long.extend(
            format!(
                "xref\n0 6\n0000000000 65535 f \n{rows}trailer\n<</Size 6/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n"
            )
            .bytes(),
        );
        // The filter goes through every page, which on a busy PC takes longer than [`LIMIT`].
        let patient = Duration::from_secs(120);
        let text = run("pdf", long, patient, &AtomicBool::new(false)).unwrap();
        assert_eq!(text.len(), MAX_BYTES + 1);
    }

    #[test]
    fn signs_of_a_document_become_plain_ones() {
        assert_eq!(
            plain("sınıﬂar ﬁ\r\nbir\riki\u{7}üç\u{c}\tson"),
            "sınıflar fi\nbir\niki üç\n\tson"
        );
        child(["--tray", CHILD].map(OsString::from).into_iter());
    }
}
