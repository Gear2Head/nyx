//! The owner's secret code, typed and never spoken. Only a salted, slow hash of it is kept.

use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// OWASP's figure for PBKDF2-HMAC-SHA256.
const ROUNDS: u32 = 600_000;
pub const MIN_LENGTH: usize = 4;
pub const MAX_LENGTH: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeHash {
    salt: [u8; 16],
    hash: [u8; 32],
}

fn derive(code: &str, salt: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    pbkdf2_hmac::<Sha256>(code.as_bytes(), salt, ROUNDS, &mut out);
    out
}

impl CodeHash {
    pub fn new(code: &str) -> Result<Self, &'static str> {
        let length = code.chars().count();
        if !(MIN_LENGTH..=MAX_LENGTH).contains(&length) {
            return Err("Kod 4 ile 64 karakter arasında olmalı.");
        }
        let mut salt = [0; 16];
        getrandom::fill(&mut salt).map_err(|_| "Rastgele sayı alınamadı.")?;
        Ok(Self {
            salt,
            hash: derive(code, &salt),
        })
    }

    pub fn matches(&self, code: &str) -> bool {
        // All bytes are compared, so the time taken tells nothing.
        let differ = derive(code, &self.salt)
            .iter()
            .zip(&self.hash)
            .fold(0, |differ, (a, b)| differ | (a ^ b));
        differ == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_salted_hash_is_kept_and_only_the_code_matches() {
        let first = CodeHash::new("mavi-kedi-42").unwrap();
        assert!(first.matches("mavi-kedi-42"));
        assert!(!first.matches("mavi-kedi-43") && !first.matches(""));
        let kept = serde_json::to_string(&first).unwrap();
        assert!(!kept.contains("mavi"));
        assert_ne!(first, CodeHash::new("mavi-kedi-42").unwrap(), "a new salt");
        assert!(CodeHash::new("abc").is_err());
        assert!(CodeHash::new(&"a".repeat(65)).is_err());
    }
}
