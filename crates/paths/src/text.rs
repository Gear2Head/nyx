//! What a text file, a PDF or a Word document holds, for reading it to the user. It is read
//! through the handle that was checked, never by its name again, and only its first [`MAX_BYTES`]
//! of text. No PDF or Word document is parsed here; the caller of [`read`] brings what does.

use std::{io::Read, os::windows::fs::MetadataExt, path::Path};

use nyx_kubra::root::confine;

use crate::{
    Hit,
    target::{held, listed},
    unmoved,
};

/// Files that are written for people; what holds settings or keys is not among them.
const READABLE: &[&str] = &["txt", "md", "csv", "log", "pdf", "docx", "doc"];
/// Those of them whose text has to be taken out of them first.
pub(crate) const DOCUMENTS: &[&str] = &["pdf", "docx", "doc"];
/// The most of a file's text that is read.
pub const MAX_BYTES: usize = 64 << 10;
/// The largest document; of one, no part can be read alone.
const MAX_DOCUMENT: usize = 32 << 20;
/// Offline, or fetched by its cloud drive once it is opened or read.
pub(crate) const AWAY: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
const NOT_TEXT: &str = "Yalnızca metin, PDF ve Word dosyalarını okuyabilirim: txt, md, csv, log, \
pdf, docx ve doc.";
const TOO_BIG: &str =
    "Bu dosya çok büyük; en çok 32 MB'lık bir PDF ya da Word dosyasını okuyabilirim.";
/// Windows-1254 from 0x80 to 0x9F; the five it leaves empty stay control characters.
const HIGH: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8d}\u{8e}\u{8f}\u{90}‘’“”•–—˜™š›œ\u{9d}\u{9e}Ÿ";

/// The text of a file, or its beginning.
#[derive(Debug, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    /// There was more than [`MAX_BYTES`].
    pub cut: bool,
}

/// Whether `word` is the extension of a file [`read`] takes.
pub fn reads(word: &str) -> bool {
    READABLE.contains(&word)
}

pub(crate) fn readable(path: &Path) -> bool {
    listed(path, READABLE)
}

/// The text of `hit`, or why it cannot be read. `extract` gets the kind and the bytes of a
/// document and answers its text in UTF-8, of which more than [`MAX_BYTES`] is not looked at.
pub fn read(
    hit: &Hit,
    extract: impl FnOnce(&'static str, Vec<u8>) -> Result<Vec<u8>, String>,
) -> Result<Text, String> {
    unmoved(&hit.root)?;
    // Links are resolved here, so the real file's extension counts, not the link's.
    let path = confine(&hit.root, &hit.rel)?;
    if !readable(&path) {
        return Err(NOT_TEXT.into());
    }
    let failed = |e: std::io::Error| format!("Okuyamadım: {e}");
    let file = held(&hit.root, &path, "Okuyamadım")?;
    let meta = file.metadata().map_err(failed)?;
    if !meta.is_file() {
        return Err(NOT_TEXT.into());
    }
    if meta.file_attributes() & AWAY != 0 {
        return Err("Bu dosya yalnızca bulutta duruyor; önce bilgisayara indir.".into());
    }
    let document = DOCUMENTS.iter().find(|kind| listed(&path, &[**kind]));
    let most = document.map_or(MAX_BYTES, |_| MAX_DOCUMENT);
    let mut bytes = Vec::new();
    file.take(most as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if let Some(kind) = document {
        if bytes.len() > MAX_DOCUMENT {
            return Err(TOO_BIG.into());
        }
        bytes = extract(kind, bytes)?;
    }
    let cut = bytes.len() > MAX_BYTES;
    bytes.truncate(MAX_BYTES);
    let text = decode(&bytes, cut).ok_or("Bu dosyanın içi düz metin değil, okuyamam.")?;
    if text.trim().is_empty() {
        return Err("Bu dosya boş.".into());
    }
    Ok(Text { text, cut })
}

/// `bytes` as text: UTF-16 by its mark, else UTF-8, else Windows-1254, as old Turkish files are.
/// `None` for what no text holds. `cut` bytes may end inside a character, which is dropped.
fn decode(bytes: &[u8], cut: bool) -> Option<String> {
    let text = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        wide(rest, cut, u16::from_le_bytes)?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        wide(rest, cut, u16::from_be_bytes)?
    } else {
        let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        match std::str::from_utf8(rest) {
            Ok(text) => text.to_owned(),
            Err(e) if cut && e.error_len().is_none() => {
                String::from_utf8_lossy(&rest[..e.valid_up_to()]).into_owned()
            }
            Err(_) => rest.iter().map(|b| turkish(*b)).collect(),
        }
    };
    // The escape colours the lines of some logs.
    let odd = |c: char| c.is_control() && !"\t\n\r\u{c}\u{1b}".contains(c);
    (!text.contains(odd)).then(|| text.replace('\u{1b}', ""))
}

fn wide(bytes: &[u8], cut: bool, unit: fn([u8; 2]) -> u16) -> Option<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    let mut units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
    if cut {
        units.pop_if(|u| (0xD800..0xDC00).contains(u));
    } else if !rest.is_empty() {
        return None;
    }
    String::from_utf16(&units).ok()
}

/// A byte of Windows-1254.
fn turkish(byte: u8) -> char {
    match byte {
        0x80..=0x9F => HIGH.chars().nth(usize::from(byte - 0x80)).unwrap_or('\0'),
        0xD0 => 'Ğ',
        0xDD => 'İ',
        0xDE => 'Ş',
        0xF0 => 'ğ',
        0xFD => 'ı',
        0xFE => 'ş',
        _ => char::from(byte),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{Finder, Found, Temp, Want, junction};

    fn read(hit: &Hit) -> Result<Text, String> {
        super::read(hit, |kind, _| panic!("{kind} is no text"))
    }

    fn hit(root: &Path, rel: &str) -> Hit {
        Hit {
            root: root.to_owned(),
            rel: rel.to_owned(),
        }
    }

    #[test]
    fn a_text_file_is_read_in_the_ways_it_may_be_written() {
        let temp = Temp::new("read");
        let root = temp.root("kök", &[]);
        let said = "Yağmur çok, şemsiye İSTER ığ.\r\nSon";
        let wide = |mark: [u8; 2], bytes: fn(u16) -> [u8; 2]| {
            let mut out = mark.to_vec();
            out.extend(said.encode_utf16().flat_map(bytes));
            out
        };
        let old: Vec<u8> = said
            .chars()
            .map(|c| (0..=255).find(|b| turkish(*b) == c).unwrap())
            .collect();
        assert!(std::str::from_utf8(&old).is_err());
        for (name, bytes) in [
            ("düz.txt", said.as_bytes().to_vec()),
            ("imli.md", [b"\xEF\xBB\xBF", said.as_bytes()].concat()),
            ("le.csv", wide([0xFF, 0xFE], u16::to_le_bytes)),
            ("be.LOG", wide([0xFE, 0xFF], u16::to_be_bytes)),
            ("eski.txt", old),
        ] {
            fs::write(root.join(name), bytes).unwrap();
            let text = said.to_owned();
            assert_eq!(
                read(&hit(&root, name)),
                Ok(Text { text, cut: false }),
                "{name}"
            );
        }
        assert_eq!(
            decode(b"\x1b[31mhata\x1b[0m", false).unwrap(),
            "[31mhata[0m"
        );
        assert_eq!(turkish(0x80), '€');
        assert_eq!(turkish(0x9F), 'Ÿ');
    }

    #[test]
    fn only_the_first_part_of_a_long_file_is_read() {
        let temp = Temp::new("read-long");
        let root = temp.root("kök", &[]);
        // Two bytes a letter from the second byte on: the cut falls into one.
        fs::write(root.join("uzun.txt"), format!("a{}", "ş".repeat(MAX_BYTES))).unwrap();
        let long = read(&hit(&root, "uzun.txt")).unwrap();
        assert!(long.cut);
        assert_eq!(long.text.len(), MAX_BYTES - 1);
        assert!(long.text.ends_with('ş'));
        fs::write(root.join("tam.txt"), "a".repeat(MAX_BYTES)).unwrap();
        assert!(!read(&hit(&root, "tam.txt")).unwrap().cut);
        // Half of a character outside the first plane.
        let half = [0xFF, 0xFE, b'a', 0, 0x3D, 0xD8];
        assert_eq!(decode(&half, true).as_deref(), Some("a"));
        assert_eq!(decode(&half, false), None);
    }

    #[test]
    fn a_document_is_handed_over_whole_and_its_text_cut_as_a_files_is() {
        let temp = Temp::new("read-document");
        let root = temp.root("kök", &["a.PDF", "b.docx", "c.doc"]);
        for (name, kind) in [("a.PDF", "pdf"), ("b.docx", "docx"), ("c.doc", "doc")] {
            fs::write(root.join(name), [7; MAX_BYTES + 9]).unwrap();
            let read = |text: String| {
                super::read(&hit(&root, name), |got, bytes| {
                    assert_eq!((got, bytes.len()), (kind, MAX_BYTES + 9));
                    Ok(text.into_bytes())
                })
            };
            let text = "Yağmur çok.\nSon".to_owned();
            assert_eq!(read(text.clone()), Ok(Text { text, cut: false }));
            let long = read(format!("a{}", "ş".repeat(MAX_BYTES))).unwrap();
            assert!(long.cut && long.text.len() == MAX_BYTES - 1);
            assert_eq!(read(" \n".into()), Err("Bu dosya boş.".into()));
        }
        let why = super::read(&hit(&root, "a.PDF"), |_, _| Err("bozuk".into()));
        assert_eq!(why, Err("bozuk".into()));
        // One byte too many.
        let big = fs::File::create(root.join("a.PDF")).unwrap();
        big.set_len(MAX_DOCUMENT as u64 + 1).unwrap();
        assert_eq!(read(&hit(&root, "a.PDF")), Err(TOO_BIG.into()));
    }

    #[test]
    fn what_is_no_text_empty_or_only_in_the_cloud_is_refused_with_a_reason() {
        let temp = Temp::new("read-refused");
        let root = temp.root(
            "kök",
            &[
                "ayar.json",
                ".env",
                "a.xml",
                "a.ini",
                "a.yaml",
                "anahtar.pem",
                "a.xlsx",
                "a.docm",
                "kod.rs",
                "klasör.txt/",
                "klasör.pdf/",
            ],
        );
        for name in [
            "ayar.json",
            ".env",
            "a.xml",
            "a.ini",
            "a.yaml",
            "anahtar.pem",
            "a.xlsx",
            "a.docm",
            "kod.rs",
        ] {
            assert_eq!(read(&hit(&root, name)), Err(NOT_TEXT.into()), "{name}");
        }
        assert!(read(&hit(&root, "klasör.txt")).is_err());
        assert!(read(&hit(&root, "klasör.pdf")).is_err());
        assert!(read(&hit(&root, "yok.txt")).is_err());
        for (name, bytes) in [
            ("sifirli.md", &b"a\0b"[..]),
            ("png.txt", b"\x89PNG\r\n\x1a\n\0\0"),
            ("tek.txt", b"\xFF\xFEa\0b"),
            ("genis.txt", b"\xFF\xFE\0\0a\0\0\0"),
        ] {
            fs::write(root.join(name), bytes).unwrap();
            let why = read(&hit(&root, name)).unwrap_err();
            assert!(why.contains("düz metin değil"), "{name}: {why}");
        }
        for (name, bytes) in [
            ("bos.txt", &b""[..]),
            ("satir.txt", b" \r\n\n"),
            ("im.txt", b"\xEF\xBB\xBF"),
        ] {
            fs::write(root.join(name), bytes).unwrap();
            assert_eq!(
                read(&hit(&root, name)),
                Err("Bu dosya boş.".into()),
                "{name}"
            );
        }
        fs::write(root.join("uzak.txt"), "x").unwrap();
        let set = std::process::Command::new("attrib")
            .arg("+O")
            .arg(root.join("uzak.txt"))
            .output()
            .unwrap();
        assert!(set.status.success(), "{set:?}");
        let why = read(&hit(&root, "uzak.txt")).unwrap_err();
        assert!(why.contains("bulutta"), "{why}");
    }

    #[test]
    fn nothing_outside_the_root_is_read_also_when_swapped_in_late() {
        let temp = Temp::new("read-escape");
        let outside = temp.root("dış", &["sır.txt"]);
        let root = temp.root("kök", &["alt/sır.txt", "a.txt"]);
        junction(&root.join("bağ"), &outside);
        for rel in [
            r"..\dış\sır.txt",
            r"bağ\sır.txt",
            r"alt\..\..\dış\sır.txt",
            "a.txt:gizli.txt",
            r"\\?\C:\Windows\win.txt",
        ] {
            assert!(read(&hit(&root, rel)).is_err(), "{rel}");
        }
        // Found, then its folder was swapped for a link.
        let found = hit(&root, r"alt\sır.txt");
        assert!(read(&found).is_ok());
        fs::remove_dir_all(root.join("alt")).unwrap();
        junction(&root.join("alt"), &outside);
        assert!(read(&found).is_err());
        // While it is read, neither it nor its folder can be swapped.
        let real = root.canonicalize().unwrap().join("a.txt");
        let file = held(&root, &real, "x").unwrap();
        assert!(fs::rename(root.join("a.txt"), root.join("b.txt")).is_err());
        assert!(fs::remove_file(root.join("a.txt")).is_err());
        assert!(fs::rename(&root, root.with_file_name("başka")).is_err());
        drop(file);
        // The chosen folder itself.
        fs::remove_dir(root.join("bağ")).unwrap();
        fs::remove_dir(root.join("alt")).unwrap();
        fs::remove_dir_all(&root).unwrap();
        junction(&root, &outside);
        assert!(read(&hit(&root, "sır.txt")).is_err());
    }

    #[test]
    fn a_document_is_found_by_its_name_and_its_kind() {
        let temp = Temp::new("find-document");
        let root = temp.root(
            "kök",
            &["notlar.txt", "notlar.pdf", "rapor.txt", "rapor.docx"],
        );
        let finder = Finder::new(std::slice::from_ref(&root));
        let find = |said: &str| finder.find_text(said, true);
        let one = |rel: &str| Found::One(hit(&root, rel));
        assert!(matches!(find("notlar dosyasını"), Found::Unsure(hits) if hits.len() == 2));
        assert_eq!(find("notlar pdf'ini"), one("notlar.pdf"));
        assert_eq!(find("notlar pdf dosyasını"), one("notlar.pdf"));
        assert_eq!(find("rapor.docx dosyasını"), one("rapor.docx"));
    }

    #[test]
    fn a_text_file_is_found_before_others_of_its_name() {
        let temp = Temp::new("find-text");
        let root = temp.root(
            "kök",
            &[
                "notlar.xlsx",
                "notlar.png",
                "notlar.txt",
                "toplantı-notları.md",
                "bütçe.xlsx",
                "a/rapor.md",
                "b/rapor.txt",
                "günlük kayıtları.log",
            ],
        );
        let finder = Finder::new(std::slice::from_ref(&root));
        let one = |rel: &str| Found::One(hit(&root, rel));
        for sure in [true, false] {
            let find = |said: &str| finder.find_text(said, sure);
            assert_eq!(find("notlar dosyasını"), one("notlar.txt"));
            assert_eq!(find("toplantı notlarında"), one("toplantı-notları.md"));
            assert_eq!(find("rapor.md dosyasını"), one(r"a\rapor.md"));
            assert!(matches!(find("rapor"), Found::Unsure(hits) if hits.len() == 2));
            assert_eq!(find("yokböyle"), Found::Nothing);
        }
        // The one meant is there but no text, which reading it says.
        assert_eq!(finder.find_text("bütçe dosyasını", true), one("bütçe.xlsx"));
        assert_eq!(finder.find_text("bütçede", false), Found::Nothing);
        // A loose fit is asked about, or left to others when no file was named.
        assert_eq!(
            finder.find("gnlk kaytlar", Want::Text),
            one("günlük kayıtları.log")
        );
        assert_eq!(
            finder.find_text("gnlk kaytlar", true),
            Found::Unsure(vec![hit(&root, "günlük kayıtları.log")])
        );
        assert_eq!(finder.find_text("gnlk kaytlar", false), Found::Nothing);
    }
}
