//! The spoken security code. Only a salted PBKDF2-HMAC-SHA256 hash of it is kept, made and
//! checked by Windows' own CNG; the check compares in constant time, and three wrong codes lock
//! Kübra for five minutes. The code itself is never stored, logged or shown.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Security::Cryptography::{
    BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptDeriveKeyPBKDF2,
    BCryptGenRandom,
};

/// OWASP's count for PBKDF2-HMAC-SHA256; about half a second, so it runs off the UI thread.
pub const ROUNDS: u32 = 600_000;
/// Counts outside this are not from Nyx: a file edited to make the check slow or weak.
const ROUNDS_OK: std::ops::RangeInclusive<u32> = 1_000..=10_000_000;
const SALT: usize = 16;
const KEY: usize = 32;
/// The shortest and longest code, after [`normalize`].
pub const MIN_LEN: usize = 4;
pub const MAX_LEN: usize = 64;
pub const TRIES: u8 = 3;
/// How long Kübra stays locked after [`TRIES`] wrong codes, in seconds.
pub const LOCKOUT: u64 = 5 * 60;

const DIGITS: &[(&str, char)] = &[
    ("sifir", '0'),
    ("bir", '1'),
    ("iki", '2'),
    ("uc", '3'),
    ("dort", '4'),
    ("bes", '5'),
    ("alti", '6'),
    ("yedi", '7'),
    ("sekiz", '8'),
    ("dokuz", '9'),
];

/// The salted hash kept in the settings, in hex.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hashed {
    pub salt: String,
    pub hash: String,
    pub rounds: u32,
}

/// The code as typed or as speech recognition wrote it: Turkish digit words become digits, the
/// rest is folded to plain lower-case letters and digits, spaces and punctuation dropped. So
/// "dört yedi, iki bir", "4 7 2 1" and "4721" are one code.
pub fn normalize(text: &str) -> String {
    nyx_intent::fold(text)
        .split_whitespace()
        .map(|word| {
            DIGITS.iter().find(|(name, _)| *name == word).map_or_else(
                || word.chars().filter(char::is_ascii_alphanumeric).collect(),
                |(_, digit)| digit.to_string(),
            )
        })
        .collect()
}

/// Hashes a new code with a fresh salt; refuses one that is too short or too long.
pub fn hash(code: &str, rounds: u32) -> Result<Hashed, String> {
    let code = normalize(code);
    if !(MIN_LEN..=MAX_LEN).contains(&code.len()) {
        return Err(format!(
            "Kod en az {MIN_LEN}, en çok {MAX_LEN} harf ya da rakam olmalı."
        ));
    }
    let mut salt = [0u8; SALT];
    // SAFETY: a plain call on a local buffer.
    unsafe { BCryptGenRandom(None, &mut salt, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|e| format!("Rastgele tuz üretilemedi: {e}"))?;
    let key = derive(code.as_bytes(), &salt, rounds)?;
    Ok(Hashed {
        salt: hex(&salt),
        hash: hex(&key),
        rounds,
    })
}

/// Whether `said` is the code behind `hashed`. A broken record never matches.
pub fn verify(said: &str, hashed: &Hashed) -> bool {
    let code = normalize(said);
    let (Some(salt), Some(want)) = (unhex(&hashed.salt), unhex(&hashed.hash)) else {
        return false;
    };
    if !ROUNDS_OK.contains(&hashed.rounds) || want.len() != KEY || code.is_empty() {
        return false;
    }
    derive(code.as_bytes(), &salt, hashed.rounds).is_ok_and(|key| equal(&key, &want))
}

fn derive(code: &[u8], salt: &[u8], rounds: u32) -> Result<[u8; KEY], String> {
    let mut key = [0u8; KEY];
    // SAFETY: plain buffers; the HMAC-SHA256 pseudo-handle needs no opening.
    unsafe {
        BCryptDeriveKeyPBKDF2(
            BCRYPT_HMAC_SHA256_ALG_HANDLE,
            Some(code),
            Some(salt),
            u64::from(rounds),
            &mut key,
            0,
        )
    }
    .ok()
    .map_err(|e| format!("Kod özeti hesaplanamadı: {e}"))?;
    Ok(key)
}

/// Compares in time that depends only on the length, which is fixed.
fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && std::hint::black_box(a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y))) == 0
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || text.len() > 128 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Wrong codes in a row and the lock they bring, kept with the settings so a restart does not
/// lift it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Guard {
    pub fails: u8,
    /// Unix seconds, so the lock outlives a restart.
    pub locked_until: u64,
    /// The same end on the monotonic clock, so a clock moved forward does not lift the lock.
    #[serde(skip)]
    pub until: Option<Instant>,
}

impl Guard {
    /// Takes over a lock read from the file. From here on the monotonic clock ends it, so a wall
    /// clock that was ahead when it began does not lock for days.
    pub fn resume(&mut self, now: u64, at: Instant) {
        self.until = self
            .locked(now, at)
            .map(|left| at + Duration::from_secs(left));
    }

    /// Seconds left of the lock at `now` (Unix seconds) and `at`. The wall clock counts only until
    /// [`Guard::resume`], and never more than [`LOCKOUT`].
    pub fn locked(&self, now: u64, at: Instant) -> Option<u64> {
        let Some(until) = self.until else {
            return (now < self.locked_until).then(|| (self.locked_until - now).min(LOCKOUT));
        };
        (at < until).then(|| (until - at).as_secs_f32().ceil() as u64)
    }

    /// A wrong code at `now` and `at`; answers whether it locked Kübra.
    pub fn failed(&mut self, now: u64, at: Instant) -> bool {
        self.fails = self.fails.saturating_add(1);
        if self.fails >= TRIES {
            self.fails = 0;
            self.locked_until = now + LOCKOUT;
            self.until = Some(at + Duration::from_secs(LOCKOUT));
            return true;
        }
        false
    }

    /// A right code at `now` and `at`. A lock that ended is dropped, so that a restart does not take
    /// it up again when the wall clock was ahead as it began; one that runs stays.
    pub fn passed(&mut self, now: u64, at: Instant) {
        self.fails = 0;
        if self.locked(now, at).is_none() {
            self.locked_until = 0;
            self.until = None;
        }
    }
}

/// Overwrites a transcript of the code before its memory is freed.
pub fn wipe(text: String) {
    let mut bytes = text.into_bytes();
    for byte in &mut bytes {
        // SAFETY: a valid, aligned byte of a live buffer; volatile, so the write stays.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::hint::black_box(&bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_and_typed_codes_meet() {
        assert_eq!(normalize("4721"), "4721");
        assert_eq!(normalize("4 7 2 1"), "4721");
        assert_eq!(normalize("Dört yedi, iki bir."), "4721");
        assert_eq!(normalize("Mavi Kedi 9"), "mavikedi9");
        assert_eq!(normalize("ŞİMŞEK"), "simsek");
    }

    #[test]
    fn pbkdf2_matches_the_rfc_vector() {
        // RFC 7914 §11, PBKDF2-HMAC-SHA256 "passwd" / "salt", 1 round, first 32 bytes.
        let key = derive(b"passwd", b"salt", 1).unwrap();
        assert_eq!(
            hex(&key),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc"
        );
    }

    #[test]
    fn a_hash_checks_its_code_only() {
        let hashed = hash("dört yedi iki bir", 1_000).unwrap();
        assert!(verify("4721", &hashed));
        assert!(verify("4 7 2 1", &hashed));
        assert!(!verify("4722", &hashed));
        assert!(!verify("", &hashed));
        let again = hash("4721", 1_000).unwrap();
        assert_ne!(again.salt, hashed.salt, "a fresh salt each time");
        assert!(hash("12", 1_000).is_err(), "too short");
        let weak = Hashed {
            rounds: 1,
            ..hashed.clone()
        };
        assert!(!verify("4721", &weak), "a weakened record never matches");
        let broken = Hashed {
            hash: "zz".into(),
            ..hashed
        };
        assert!(!verify("4721", &broken));
    }

    #[test]
    fn three_wrong_codes_lock_for_five_minutes() {
        let t0 = Instant::now();
        let mut guard = Guard::default();
        assert!(!guard.failed(100, t0));
        guard.passed(100, t0);
        assert!(!guard.failed(100, t0));
        assert!(!guard.failed(101, t0));
        assert!(guard.failed(102, t0));
        assert_eq!(guard.locked(102, t0), Some(LOCKOUT));
        let later = |secs| t0 + Duration::from_secs(secs);
        assert_eq!(guard.locked(102 + LOCKOUT - 1, later(LOCKOUT - 1)), Some(1));
        assert_eq!(guard.locked(102 + LOCKOUT, later(LOCKOUT)), None);
        assert_eq!(guard.fails, 0, "a new round of tries after the lock");
        // A clock moved forward does not lift it while Nyx runs.
        assert_eq!(guard.locked(102 + 3600, later(10)), Some(LOCKOUT - 10));
        let mut back = Guard {
            locked_until: 1_000_000,
            ..Guard::default()
        };
        assert_eq!(back.locked(10, t0), Some(LOCKOUT), "a clock set back");
        back.resume(10, t0);
        assert_eq!(back.locked(20, later(10)), Some(LOCKOUT - 10));
        assert_eq!(back.locked(10 + LOCKOUT, later(LOCKOUT)), None, "it ends");
    }

    #[test]
    fn a_right_code_drops_a_lock_that_ended_and_no_other() {
        let t0 = Instant::now();
        let later = |secs| t0 + Duration::from_secs(secs);
        // The wall clock is an hour ahead as the lock begins, and is set right after it.
        let mut guard = Guard::default();
        for _ in 0..TRIES {
            guard.failed(4600, t0);
        }
        guard.passed(1010, later(10));
        assert_eq!(guard.locked(1010, later(10)), Some(LOCKOUT - 10));
        guard.passed(1000 + LOCKOUT, later(LOCKOUT));
        assert_eq!(guard, Guard::default(), "nothing is left for a restart");
    }

    #[test]
    fn equal_compares_whole_slices() {
        assert!(equal(b"abcd", b"abcd"));
        assert!(!equal(b"abcd", b"abce"));
        assert!(!equal(b"abc", b"abcd"));
    }
}
