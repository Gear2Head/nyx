use std::{fs::File, io::BufWriter, path::Path, rc::Rc, sync::Once};

use slint::{
    ComponentHandle, PhysicalSize, PlatformError,
    platform::{
        Platform, WindowAdapter,
        software_renderer::{
            MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType, TargetPixel,
        },
    },
};

use crate::{Manifest, MateState, Tier, strip, ui::MateWindow};

const DARK: [u8; 3] = [0x14, 0x18, 0x21];
const LIGHT: [u8; 3] = [0xD9, 0xDE, 0xE6];

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Copy, Default)]
struct Px {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl TargetPixel for Px {
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let keep = u16::from(255 - c.alpha);
        let mix = |old: u8, new: u8| (u16::from(old) * keep / 255) as u8 + new;
        self.r = mix(self.r, c.red);
        self.g = mix(self.g, c.green);
        self.b = mix(self.b, c.blue);
        self.a = mix(self.a, c.alpha);
    }
    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    fn background() -> Self {
        Self::default()
    }
}

struct Shot {
    w: u32,
    h: u32,
    px: Vec<Px>,
}

fn over(shot: &Shot, bg: [u8; 3]) -> Vec<u8> {
    shot.px
        .iter()
        .flat_map(|p| {
            let inv = 255 - u16::from(p.a);
            let o = |s: u8, b: u8| (u16::from(s) + u16::from(b) * inv / 255).min(255) as u8;
            [o(p.r, bg[0]), o(p.g, bg[1]), o(p.b, bg[2]), 255]
        })
        .collect()
}

fn save(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    let mut e = png::Encoder::new(BufWriter::new(File::create(path).unwrap()), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn sheet(path: &Path, shots: &[Shot], bg: [u8; 3]) {
    let w: u32 = shots.iter().map(|s| s.w).sum();
    let h = shots.iter().map(|s| s.h).max().unwrap();
    let mut out = vec![0u8; (w * h * 4) as usize];
    let mut left = 0;
    for s in shots {
        let rgba = over(s, bg);
        for y in 0..s.h {
            let src = (y * s.w * 4) as usize;
            let dst = ((y * w + left) * 4) as usize;
            out[dst..dst + (s.w * 4) as usize]
                .copy_from_slice(&rgba[src..src + (s.w * 4) as usize]);
        }
        left += s.w;
    }
    save(path, w, h, &out);
}

thread_local! {
    static SCREEN: Rc<MinimalSoftwareWindow> = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
}

static PLATFORM: Once = Once::new();

fn screen() -> Rc<MinimalSoftwareWindow> {
    let screen = SCREEN.with(Rc::clone);
    PLATFORM.call_once(|| {
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
    });
    screen
}

fn draw(screen: &MinimalSoftwareWindow, w: u32, h: u32) -> Shot {
    screen.request_redraw();
    let mut px = vec![Px::default(); (w * h) as usize];
    let mut drawn = false;
    screen.draw_if_needed(|r| {
        r.render(&mut px, w as usize);
        drawn = true;
    });
    assert!(drawn, "nothing was drawn");
    Shot { w, h, px }
}

fn bubbles_grow_up_to_the_ceiling(screen: &MinimalSoftwareWindow, win: &MateWindow) {
    const CEILING: usize = 104;
    let m = Manifest::bundled(Tier::S64).unwrap();
    let s = strip(Tier::S64, &m, MateState::Idle).unwrap();
    let (w, h) = (216, 394);
    screen.set_size(PhysicalSize::new(w, h));
    win.set_frame_w(64);
    win.set_frame_h(64);
    win.set_scale(2);
    win.set_head_room(-8.0);
    win.set_ceiling(CEILING as f32);
    win.set_sheet(slint::Image::from_rgba8(s.pixels));
    win.set_anchors(m.clip(MateState::Idle).anchors().into());
    let row = (w * 4) as usize;
    let look = |said: &str, lines: usize, thinking: bool| {
        win.set_user_text(said.into());
        win.set_reply_text(vec!["Işıklar açıldı."; lines].join("\n").into());
        win.set_thinking(thinking);
        let rgba = over(&draw(screen, w, h), DARK);
        let top = rgba
            .chunks(row)
            .position(|r| r.chunks(4).any(|p| p[..3] != DARK));
        (top.unwrap(), rgba[row * (h as usize - 110)..].to_vec())
    };
    let (bare, her) = look("", 0, false);
    let mut last = bare;
    for lines in [1, 2, 5, 12] {
        let (top, feet) = look("", lines, false);
        assert!(top < last, "{lines} lines are taller: {top}");
        assert!(feet == her, "she does not move");
        last = top;
    }
    let (dots, _) = look("", 1, true);
    assert!(dots < look("", 1, false).0, "the dots have a row");
    for lines in [30, 200] {
        let (top, feet) = look(&vec!["Işıkları aç"; lines].join("\n"), lines, false);
        assert!((CEILING..CEILING + 16).contains(&top), "{lines}: {top}");
        assert!(feet == her, "she does not move");
    }
    assert_eq!(look("", 0, false).0, bare, "empty bubbles are gone");
    win.set_head_room(12.0);
    win.set_ceiling(0.0);
}

#[test]
fn mate_renders_every_state_with_its_overlay() {
    let out = std::env::var_os("MATE_SHOTS").map(std::path::PathBuf::from);
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).unwrap();
    }
    let tiers: &[(Tier, i32)] = if out.is_some() {
        &[(Tier::S32, 2), (Tier::S64, 2), (Tier::S128, 1)]
    } else {
        &[(Tier::S64, 2)]
    };
    let screen = screen();
    let win = MateWindow::new().unwrap();
    win.show().unwrap();
    win.set_calm(true);
    bubbles_grow_up_to_the_ceiling(&screen, &win);
    for &(tier, scale) in tiers {
        let m = Manifest::bundled(tier).unwrap();
        let side = tier.size() * scale as u32;
        let (w, h) = ((side * 2).max(260), side * 2 + 110);
        screen.set_size(PhysicalSize::new(w, h));
        win.set_frame_w(m.frame_w() as i32);
        win.set_frame_h(m.frame_h() as i32);
        win.set_scale(scale);
        let mut shots = Vec::new();
        for state in MateState::ALL {
            let s = strip(tier, &m, state).unwrap();
            let mut frames = vec![0];
            if state == MateState::Playful {
                let hop = (0..s.dy.len()).min_by_key(|&i| s.dy[i]).unwrap();
                frames.push(hop);
            }
            let dy = s.dy.clone();
            win.set_sheet(slint::Image::from_rgba8(s.pixels));
            win.set_anchors(m.clip(state).anchors().into());
            win.set_level(0.7);
            let talking = state == MateState::Talking;
            let asked = talking || state == MateState::Sleeping;
            win.set_user_text(if asked {
                "Bugün hava nasıl?".into()
            } else {
                "".into()
            });
            win.set_reply_text(if talking {
                "Güneşli, 18 derece.".into()
            } else {
                "".into()
            });
            for f in frames {
                win.set_frame_index(f as i32);
                win.set_frame_dy(dy[f]);
                win.set_overlay(Default::default());
                let bare = draw(&screen, w, h);
                win.set_overlay(state.overlay().into());
                let shot = draw(&screen, w, h);
                assert!(
                    shot.px.iter().any(|p| p.a == 255),
                    "{tier:?} {state:?} is blank"
                );
                let changed = bare
                    .px
                    .iter()
                    .zip(&shot.px)
                    .any(|(a, b)| a.a != b.a || a.r != b.r);
                assert_eq!(
                    changed,
                    state != MateState::Walking,
                    "{tier:?} {state:?} overlay"
                );
                let name = format!("{}-{state:?}-f{f}", tier.size()).to_lowercase();
                if let Some(dir) = &out {
                    for (bg, tag) in [(DARK, "dark"), (LIGHT, "light")] {
                        save(
                            &dir.join(format!("{name}-{tag}.png")),
                            w,
                            h,
                            &over(&shot, bg),
                        );
                    }
                }
                shots.push(shot);
            }
        }
        if let Some(dir) = &out {
            for (bg, tag) in [(DARK, "dark"), (LIGHT, "light")] {
                sheet(
                    &dir.join(format!("sheet-{}-{tag}.png", tier.size())),
                    &shots,
                    bg,
                );
            }
        }
    }
}
