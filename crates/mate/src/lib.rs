mod controller;
mod idle;
mod look;
mod roam;
mod sheet;
#[cfg(test)]
mod shots;
mod state;

pub use controller::{Animator, Frame, LEVEL_LEN, MIN_LEVEL_STEP};
pub use idle::{Around, Idler, Scene};
pub use look::{Look, dress};
pub use roam::{Area, Body, Ledge, Trail, ledges};
pub use sheet::{Strip, Tier, strip};
pub use state::{Anchors, Clip, MAX_MS, Manifest, ManifestError, MateState, Overlay};

pub mod ui {
    slint::include_modules!();
}

impl From<Overlay> for ui::MateOverlay {
    fn from(o: Overlay) -> Self {
        ui::MateOverlay {
            zs: o.zs,
            badge: o.badge,
            arcs: o.arcs,
            sparkles: o.sparkles,
            orbit_dots: o.orbit_dots as i32,
            alert: o.alert,
        }
    }
}

impl From<Anchors> for ui::MateAnchors {
    fn from(a: Anchors) -> Self {
        let [
            [head_x, head_y],
            [ear_l_x, ear_l_y],
            [ear_r_x, ear_r_y],
            [mouth_x, mouth_y],
            [hand_x, hand_y],
        ] = a.all().map(|p| p.map(|v| v as i32));
        ui::MateAnchors {
            head_x,
            head_y,
            ear_l_x,
            ear_l_y,
            ear_r_x,
            ear_r_y,
            mouth_x,
            mouth_y,
            hand_x,
            hand_y,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn rust_values_reach_the_slint_structs() {
        let a = Manifest::bundled(Tier::S64)
            .unwrap()
            .clip(MateState::Idle)
            .anchors();
        let ui_a = ui::MateAnchors::from(a);
        assert_eq!(
            (ui_a.head_x, ui_a.hand_y),
            (a.head_top[0] as i32, a.hand[1] as i32)
        );
        assert_eq!(
            ui::MateOverlay::from(MateState::Thinking.overlay()).orbit_dots,
            3
        );
    }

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
        assert_eq!(files.len(), 14);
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
