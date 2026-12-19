mod controller;
mod state;

pub use controller::{Animator, Frame, LEVEL_LEN, MIN_LEVEL_STEP};
pub use state::{Clip, MANIFEST_JSON, MAX_MS, Manifest, ManifestError, MateState, SHEET_PNG};

pub mod ui {
    slint::include_modules!();
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn has_comment(text: &str) -> bool {
        let b = text.as_bytes();
        b.windows(2).enumerate().any(|(i, w)| {
            w[0] == b'/' && (w[1] == b'/' || w[1] == b'*') && (i == 0 || b[i - 1] != b':')
        })
    }

    #[test]
    fn crate_sources_carry_no_comments() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![root.join("build.rs")];
        for dir in ["src", "ui", "assets/sprites"] {
            for entry in std::fs::read_dir(root.join(dir)).unwrap() {
                let path = entry.unwrap().path();
                let ext = path.extension().and_then(|e| e.to_str());
                if matches!(ext, Some("rs" | "slint" | "json")) {
                    files.push(path);
                }
            }
        }
        assert!(files.len() >= 7);
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!has_comment(&text), "{}", path.display());
        }
        let (slash, star) = ('/', '*');
        assert!(has_comment(&format!("a {slash}{star} b")));
        assert!(has_comment(&format!("a {slash}{slash} b")));
        assert!(!has_comment(&format!("http:{slash}{slash}x")));
    }
}
