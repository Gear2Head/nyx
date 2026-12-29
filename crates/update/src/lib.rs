//! What an update of Nyx may be: which release is newer, which file of it is the installer, where it
//! may come from, and whether what was loaded is that file. Nothing here reaches the network or
//! starts anything; the hub does, and only after a click.
//!
//! Ported in part; see NOTICE.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// The window; its code is in the hub.
#[cfg(windows)]
#[allow(clippy::all)]
pub mod ui {
    slint::include_modules!();
}

/// Where the releases are asked for, as host and path.
pub const RELEASES: (&str, &str) = (
    "api.github.com",
    "/repos/Gear2Head/nyx/releases?per_page=20",
);
/// The releases as a page for the browser.
pub const PAGE: &str = "https://github.com/Gear2Head/nyx/releases";
const FILES: &str = "/Gear2Head/nyx/releases/download/";
/// The largest list of releases read, in bytes.
pub const MAX_LIST: usize = 4 << 20;
/// The largest installer taken, in bytes.
pub const MAX_INSTALLER: u64 = 512 << 20;
/// How many redirects are followed: GitHub sends a file on to its storage once.
pub const MAX_REDIRECTS: usize = 3;
/// Seconds between two looks. GitHub allows 60 an hour without an account.
pub const EVERY: u64 = 6 * 60 * 60;

/// `major.minor.patch`; the order is that of the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    /// Exactly three numbers: a "-beta" or anything else after them is no release for everyone.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|part| {
            let number = !part.is_empty() && part.len() <= 9 && part.bytes().all(is_digit);
            number.then(|| part.parse().ok()).flatten()
        });
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

fn is_digit(b: u8) -> bool {
    b.is_ascii_digit()
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The installer of a release, with what GitHub says of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installer {
    pub url: Url,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// `None` when the release has no file by that name, or one without a size or SHA-256.
    pub installer: Option<Installer>,
}

impl Release {
    /// Its page for the browser; built here, so the answer cannot send the user elsewhere.
    pub fn page(&self) -> String {
        format!("{PAGE}/tag/v{}", self.version)
    }
}

/// The one name an installer of `version` has.
pub fn file_name(version: Version) -> String {
    format!("Nyx-Setup-{version}-x64.exe")
}

/// An address the update may be loaded from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub host: String,
    pub path: String,
}

impl Url {
    /// Only `https` on its usual port at GitHub or its file storage. A user name, a port or any
    /// character that programs read differently makes it none.
    pub fn allowed(text: &str) -> Option<Self> {
        let plain = |b: u8| b.is_ascii_graphic() && b != b'\\';
        if text.len() > 4096 || !text.bytes().all(plain) {
            return None;
        }
        let rest = text.strip_prefix("https://")?;
        let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        let host = host.to_ascii_lowercase();
        (path.starts_with('/') && !path.contains('#') && allowed_host(&host)).then(|| Self {
            host,
            path: path.to_owned(),
        })
    }
}

/// GitHub sends its files on to a name below `githubusercontent.com`.
fn allowed_host(host: &str) -> bool {
    let storage = |name: &str| {
        let label = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        !name.is_empty() && name.bytes().all(label)
    };
    host == "github.com"
        || host
            .strip_suffix("githubusercontent.com")
            .and_then(|rest| rest.strip_suffix('.'))
            .is_some_and(storage)
}

/// The newest release for everyone in GitHub's list; `Err` when it is no such list.
pub fn latest(json: &[u8]) -> Result<Option<Release>, &'static str> {
    let list: Value = serde_json::from_slice(json).map_err(|_| BAD_LIST)?;
    let list = list.as_array().ok_or(BAD_LIST)?;
    Ok(list
        .iter()
        .filter_map(release)
        .max_by_key(|release| release.version))
}

const BAD_LIST: &str = "GitHub'ın yanıtı okunamadı";

fn release(value: &Value) -> Option<Release> {
    // Both must be there and say no.
    if value["draft"].as_bool()? || value["prerelease"].as_bool()? {
        return None;
    }
    let version = Version::parse(value["tag_name"].as_str()?.strip_prefix('v')?)?;
    let name = file_name(version);
    let installer = value["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asset| asset["name"].as_str() == Some(&name))
        .and_then(|asset| installer(asset, version));
    Some(Release { version, installer })
}

fn installer(asset: &Value, version: Version) -> Option<Installer> {
    let url = Url::allowed(asset["browser_download_url"].as_str()?)?;
    // A file of this very release and of no other repository.
    if url.host != "github.com" || url.path != format!("{FILES}v{version}/{}", file_name(version)) {
        return None;
    }
    let size = asset["size"].as_u64()?;
    let sha256 = digest(asset["digest"].as_str()?)?;
    (1..=MAX_INSTALLER)
        .contains(&size)
        .then_some(Installer { url, size, sha256 })
}

/// `sha256:` and 64 hex digits.
fn digest(text: &str) -> Option<[u8; 32]> {
    let hex = text.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut digest = [0; 32];
    for (byte, at) in digest.iter_mut().zip((0..64).step_by(2)) {
        *byte = u8::from_str_radix(&hex[at..at + 2], 16).ok()?;
    }
    Some(digest)
}

/// Whether it is time for another look. A clock that was set back counts as due, so a wrong date
/// never ends the looks for good.
pub fn due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|last| now < last || now - last >= EVERY)
}

const WRONG_SIZE: &str = "indirilen dosyanın boyutu tutmuyor";
const WRONG_SUM: &str = "indirilen dosyanın SHA-256 özeti tutmuyor";

/// Writes an installer as it arrives and never takes more than was told.
pub struct Load<'a, W: Write> {
    to: W,
    want: &'a Installer,
    taken: u64,
    sum: Sha256,
}

impl<'a, W: Write> Load<'a, W> {
    pub fn new(to: W, want: &'a Installer) -> Self {
        Self {
            to,
            want,
            taken: 0,
            sum: Sha256::new(),
        }
    }

    /// Takes one more piece; how much there is by now, of 1.
    pub fn push(&mut self, piece: &[u8]) -> Result<f32, String> {
        self.taken += piece.len() as u64;
        if self.taken > self.want.size {
            return Err(WRONG_SIZE.into());
        }
        self.sum.update(piece);
        self.to.write_all(piece).map_err(|e| e.to_string())?;
        Ok(self.taken as f32 / self.want.size as f32)
    }

    /// Gives back what was written to when all of it is there and is what was told.
    pub fn finish(self) -> Result<W, String> {
        if self.taken != self.want.size {
            return Err(WRONG_SIZE.into());
        }
        if self.sum.finalize()[..] != self.want.sha256 {
            return Err(WRONG_SUM.into());
        }
        Ok(self.to)
    }
}

/// Reads `file` whole and compares it with `want` once more.
pub fn verify(file: &mut (impl Read + Seek), want: &Installer) -> Result<(), String> {
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut load = Load::new(io::sink(), want);
    let mut piece = vec![0; 1 << 16];
    loop {
        let size = file.read(&mut piece).map_err(|e| e.to_string())?;
        if size == 0 {
            return load.finish().map(drop);
        }
        load.push(&piece[..size])?;
    }
}

/// Opens `path` so that nobody can change, rename or delete it while the file is held, and compares
/// it with `want`: what is started afterwards is what was compared.
pub fn hold(path: &Path, want: &Installer) -> Result<File, String> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        const FILE_SHARE_READ: u32 = 1;
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
    }
    let mut file = options.open(path).map_err(|e| e.to_string())?;
    verify(&mut file, want)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const HEX: &str = "e8234a092e8fe1bf6eed0395e6db13052be8fe47413949c2b7fa368467342337";

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn asset(version: &str) -> Value {
        let name = format!("Nyx-Setup-{version}-x64.exe");
        json!({
            "name": name,
            "browser_download_url":
                format!("https://github.com/Gear2Head/nyx/releases/download/v{version}/{name}"),
            "size": 5,
            "digest": format!("sha256:{HEX}"),
        })
    }

    fn entry(tag: &str, assets: &[Value]) -> Value {
        json!({"tag_name": tag, "draft": false, "prerelease": false, "assets": assets})
    }

    fn newest(list: &Value) -> Option<Release> {
        latest(list.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn versions_are_three_numbers_and_compared_as_such() {
        assert!(v("0.10.0") > v("0.9.3") && v("1.0.0") > v("0.99.99") && v("0.2.1") > v("0.2.0"));
        assert_eq!(v("0.2.0").to_string(), "0.2.0");
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.3-beta",
            "1..3",
            "+1.2.3",
            "1.2.9999999999",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_newest_release_for_everyone_is_taken_in_any_order() {
        let mut draft = entry("v9.0.0", &[]);
        draft["draft"] = json!(true);
        let mut early = entry("v8.0.0", &[]);
        early["prerelease"] = json!(true);
        let mut unknown = entry("v7.0.0", &[]);
        unknown.as_object_mut().unwrap().remove("draft");
        let list = json!([
            draft,
            early,
            unknown,
            entry("v0.3.0", &[asset("0.3.0")]),
            entry("v0.10.0", &[json!({"name": "notlar.txt"}), asset("0.10.0")]),
            entry("nightly", &[]),
            entry("0.11.0", &[]),
        ]);
        let release = newest(&list).unwrap();
        assert_eq!(release.version, v("0.10.0"));
        let page = "https://github.com/Gear2Head/nyx/releases/tag/v0.10.0";
        assert_eq!(release.page(), page);
        let installer = release.installer.unwrap();
        assert_eq!((installer.size, installer.sha256[0]), (5, 0xe8));
        assert_eq!(newest(&json!([])), None);
        assert!(latest(b"{\"message\": \"rate limit\"}").is_err() && latest(b"<html>").is_err());
    }

    #[test]
    fn the_installer_is_made_under_the_name_that_is_looked_for() {
        let script = include_str!("../../../installer/nyx.iss");
        let version = Version(1, 22, 333);
        let made = script
            .lines()
            .find_map(|line| line.strip_prefix("OutputBaseFilename="))
            .map(|name| name.replace("{#AppVersion}", &version.to_string()) + ".exe");
        assert_eq!(made, Some(file_name(version)));
        // It waits for the very mutex that Nyx holds.
        let mutex = script
            .lines()
            .find_map(|line| line.strip_prefix("AppMutex="))
            .unwrap();
        let hub = include_str!("../../hub/src/win.rs").replace(r"\\", r"\");
        assert!(hub.contains(&format!("w!(\"{mutex}\")")), "{mutex}");
        assert!(script.contains(&format!("NyxMutex = '{mutex}'")));
    }

    #[test]
    fn an_installer_without_the_right_name_place_size_or_sum_is_none() {
        let with = |key: &str, value: Value| {
            let mut asset = asset("0.3.0");
            asset[key] = value;
            newest(&json!([entry("v0.3.0", &[asset])])).unwrap()
        };
        assert!(with("size", json!(5)).installer.is_some());
        let files = "https://github.com/Gear2Head/nyx/releases/download";
        for (key, value) in [
            ("name", json!("Nyx-Setup-0.3.0-x64.exe.bat")),
            ("name", json!("Nyx-Setup-0.2.0-x64.exe")),
            ("size", json!(0)),
            ("size", json!(MAX_INSTALLER + 1)),
            ("size", Value::Null),
            ("digest", Value::Null),
            ("digest", json!(HEX)),
            ("digest", json!(format!("sha512:{HEX}"))),
            ("digest", json!(format!("sha256:{}", &HEX[1..]))),
            ("digest", json!(format!("sha256:{}g", &HEX[1..]))),
            (
                "browser_download_url",
                json!(
                    "https://github.com/other/nyx/releases/download/v0.3.0/Nyx-Setup-0.3.0-x64.exe"
                ),
            ),
            (
                "browser_download_url",
                json!(format!("{files}/v0.2.0/Nyx-Setup-0.3.0-x64.exe")),
            ),
            (
                "browser_download_url",
                json!(format!("{files}/v0.3.0/../v0.2.0/Nyx-Setup-0.3.0-x64.exe")),
            ),
        ] {
            assert_eq!(with(key, value.clone()).installer, None, "{key} {value}");
        }
    }

    #[test]
    fn only_https_at_github_and_its_storage_is_allowed() {
        let url =
            Url::allowed("https://Release-Assets.githubusercontent.com/a/b?sig=x%2F").unwrap();
        assert_eq!(url.host, "release-assets.githubusercontent.com");
        assert_eq!(url.path, "/a/b?sig=x%2F");
        assert!(Url::allowed("https://github.com/a").is_some());
        for bad in [
            "http://github.com/a",
            "https://github.com",
            "https://github.com?a",
            "https://github.com:8443/a",
            "https://github.com@evil.example/a",
            "https://evil.example\\@github.com/a",
            "https://evilgithubusercontent.com/a",
            "https://githubusercontent.com/a",
            "https://a.b.githubusercontent.com/a",
            "https://github.com.evil.example/a",
            "https://gist.github.com/a",
            "https://github.com./a",
            "https://github.com/a b",
            "https://github.com/a\r\nX: y",
            "https://github.com/ş",
            "//github.com/a",
            "/a",
            "",
        ] {
            assert_eq!(Url::allowed(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_look_is_due_after_six_hours_or_when_the_clock_went_back() {
        assert!(due(None, 5));
        assert!(!due(Some(1_000), 1_000) && !due(Some(1_000), 999 + EVERY));
        assert!(due(Some(1_000), 1_000 + EVERY));
        assert!(due(Some(1_000), 999));
    }

    fn wanted(bytes: &[u8]) -> Installer {
        Installer {
            url: Url::allowed("https://github.com/x").unwrap(),
            size: bytes.len() as u64,
            sha256: Sha256::digest(bytes).into(),
        }
    }

    #[test]
    fn a_file_is_taken_only_whole_and_unchanged() {
        let want = wanted(b"kurulum");
        let load = |pieces: &[&[u8]]| {
            let mut load = Load::new(Vec::new(), &want);
            for piece in pieces {
                load.push(piece)?;
            }
            load.finish()
        };
        assert_eq!(load(&[b"kuru", b"", b"lum"]), Ok(b"kurulum".to_vec()));
        assert_eq!(load(&[b"kuru"]), Err(WRONG_SIZE.into()));
        assert_eq!(load(&[b"kurulum", b"!"]), Err(WRONG_SIZE.into()));
        assert_eq!(load(&[b"kurulun"]), Err(WRONG_SUM.into()));
        let mut half = Load::new(io::sink(), &want);
        assert!((half.push(b"kur").unwrap() - 3.0 / 7.0).abs() < 1e-6);
    }

    #[test]
    fn what_is_held_is_compared_again_and_cannot_be_changed() {
        let dir = std::env::temp_dir().join(format!("nyx-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.exe");
        let want = wanted(b"kurulum");
        assert!(hold(&path, &want).is_err(), "there is none");
        std::fs::write(&path, b"kurulun").unwrap();
        assert_eq!(hold(&path, &want).err().as_deref(), Some(WRONG_SUM));
        std::fs::write(&path, b"kurulum").unwrap();
        let held = hold(&path, &want).unwrap();
        if cfg!(windows) {
            assert!(std::fs::write(&path, b"kurulun").is_err());
            assert!(std::fs::rename(&path, dir.join("b.exe")).is_err());
            assert!(std::fs::remove_file(&path).is_err());
        }
        assert!(std::fs::read(&path).is_ok());
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
