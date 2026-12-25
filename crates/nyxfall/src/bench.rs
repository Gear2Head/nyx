//! `nyxfall.exe --bench`: the same request the agent sends, on two test screens drawn in memory
//! with known button positions, once without and once with the list of their controls. Measures click accuracy, answer time, load time and VRAM per
//! model, and prints a table. Nothing is clicked and no image is saved.

use std::time::{Duration, Instant};

use image::RgbImage;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush, DIB_RGB_COLORS,
    DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FillRect,
    GetStockObject, NULL_BRUSH, PS_SOLID, Rectangle, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::core::w;

use crate::action::{Answer, Frame, Step};
use crate::screen;
use crate::server::{self, MODELS, Server};

const W: i32 = 1920;
const H: i32 = 1080;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
enum Kind {
    Button,
    Field,
    Check,
    Link,
    Tab,
    Menu,
    Label,
}

struct Item {
    label: &'static str,
    rect: (i32, i32, i32, i32),
    kind: Kind,
}

const fn item(label: &'static str, x: i32, y: i32, w: i32, h: i32, kind: Kind) -> Item {
    Item {
        label,
        rect: (x, y, x + w, y + h),
        kind,
    }
}

/// A settings-style app window.
const SETTINGS: &[Item] = &[
    item("Belge Düzenleyici - rapor.txt", 0, 0, 1920, 40, Kind::Label),
    item("Dosya", 10, 44, 90, 36, Kind::Menu),
    item("Düzen", 100, 44, 90, 36, Kind::Menu),
    item("Görünüm", 190, 44, 110, 36, Kind::Menu),
    item("Yardım", 300, 44, 100, 36, Kind::Menu),
    item("Ayarlar", 1760, 44, 140, 40, Kind::Button),
    item("Sistem", 20, 130, 320, 48, Kind::Link),
    item("Bluetooth ve cihazlar", 20, 180, 320, 48, Kind::Link),
    item("Ağ ve internet", 20, 230, 320, 48, Kind::Link),
    item("Kişiselleştirme", 20, 280, 320, 48, Kind::Link),
    item("Uygulamalar", 20, 330, 320, 48, Kind::Link),
    item("Hesaplar", 20, 380, 320, 48, Kind::Link),
    item("Ara...", 420, 130, 700, 48, Kind::Field),
    item("Bildirimleri göster", 420, 240, 400, 36, Kind::Check),
    item("Otomatik güncelle", 420, 300, 400, 36, Kind::Check),
    item("Koyu tema", 420, 360, 400, 36, Kind::Check),
    item("Kaydet", 1540, 980, 160, 52, Kind::Button),
    item("İptal", 1720, 980, 160, 52, Kind::Button),
];

/// A shop page in a browser.
const SHOP: &[Item] = &[
    item("Ana sayfa", 10, 6, 220, 40, Kind::Tab),
    item("Haberler", 234, 6, 220, 40, Kind::Tab),
    item("Alışveriş", 458, 6, 220, 40, Kind::Tab),
    item(
        "https://ornek-magaza.com/urunler",
        120,
        56,
        1400,
        40,
        Kind::Field,
    ),
    item("Giriş yap", 1750, 120, 130, 36, Kind::Link),
    item("Örnek Mağaza", 60, 120, 400, 50, Kind::Label),
    item("Kulaklık - 899 TL", 100, 260, 500, 40, Kind::Label),
    item("Sepete ekle", 100, 520, 220, 52, Kind::Button),
    item("Klavye - 1.299 TL", 700, 260, 500, 40, Kind::Label),
    item("Sepete ekle ", 700, 520, 220, 52, Kind::Button),
    item("Fare - 499 TL", 1300, 260, 500, 40, Kind::Label),
    item("Sepete ekle  ", 1300, 520, 220, 52, Kind::Button),
    item("Gizlilik", 860, 1020, 200, 36, Kind::Link),
];

/// The controls of a screen as the agent lists them, and which item each line is.
fn controls(items: &'static [Item], frame: &Frame) -> (Vec<String>, Vec<&'static Item>) {
    let role = |kind| match kind {
        Kind::Button => Some("button"),
        Kind::Field => Some("field"),
        Kind::Check => Some("checkbox"),
        Kind::Link => Some("link"),
        Kind::Tab => Some("tab"),
        Kind::Menu => Some("menuitem"),
        Kind::Label => None,
    };
    let listed = items.iter().filter_map(|i| Some((role(i.kind)?, i)));
    (1..)
        .zip(listed)
        .map(|(n, (role, item))| {
            let (l, t, r, b) = item.rect;
            let at = ((l + r) / 2, (t + b) / 2);
            (screen::line(n, role, item.label.trim(), at, frame), item)
        })
        .unzip()
}

/// (screen, goal, label of the element a right answer clicks)
const TASKS: [(usize, &str, &str); 10] = [
    (0, "Ayarlar düğmesine tıkla", "Ayarlar"),
    (0, "Kaydet düğmesine tıkla", "Kaydet"),
    (0, "İptal düğmesine tıkla", "İptal"),
    (
        0,
        "Bluetooth ve cihazlar bölümünü aç",
        "Bluetooth ve cihazlar",
    ),
    (0, "Arama kutusuna tıkla", "Ara..."),
    (
        0,
        "Bildirimleri göster kutucuğunu işaretle",
        "Bildirimleri göster",
    ),
    (0, "Düzen menüsünü aç", "Düzen"),
    (1, "Giriş yap bağlantısına tıkla", "Giriş yap"),
    (1, "Klavyeyi sepete ekle", "Sepete ekle "),
    (1, "Haberler sekmesine geç", "Haberler"),
];

pub struct Row {
    pub model: &'static str,
    /// The controls were listed.
    pub listed: bool,
    pub hits: usize,
    pub mean: Duration,
    pub max: Duration,
    pub load: Duration,
    pub vram_mb: Option<u64>,
    pub partial: bool,
}

/// Benchmarks `names` (all present models when empty).
pub fn bench(names: &[String]) -> Result<Vec<Row>, String> {
    let models = server::models_dir()?;
    let scenes = [render(SETTINGS)?, render(SHOP)?];
    let mut rows = Vec::new();
    for model in MODELS {
        if !names.is_empty() && !names.iter().any(|n| n == model.name) {
            continue;
        }
        let (file, mmproj) = model.paths(&models);
        if !file.is_file() || !mmproj.is_file() {
            println!("{}: dosyalar yok, atlandı", model.name);
            continue;
        }
        let before = used_vram_mb();
        let started = Instant::now();
        // Short of VRAM (other programs hold it), the model is still scored, partly on the CPU;
        // its times then do not count.
        let (mut server, partial) = match Server::start(model, &models, false) {
            Ok(server) => (server, false),
            Err(why) if why.starts_with("VRAM") => {
                println!("{}: {why}; kısmen CPU'da ölçülüyor", model.name);
                (Server::start(model, &models, true)?, true)
            }
            Err(why) => return Err(why),
        };
        server.wait_ready(&|| false)?;
        let load = started.elapsed();
        let mut runs = Vec::new();
        for listed in [false, true] {
            let mut times = Vec::new();
            let mut hits = 0;
            // The first answer also warms the image encoder; it is measured like the rest.
            for (n, (scene, goal, label)) in TASKS.iter().enumerate() {
                let (jpeg, frame) = screen::prepare(&scenes[*scene], model.coords)?;
                let items = if *scene == 0 { SETTINGS } else { SHOP };
                let (mut lines, known) = controls(items, &frame);
                if !listed {
                    lines.clear();
                }
                screen::fit(goal, &[], &mut lines);
                let body = screen::request(&model, goal, &[], &lines, &jpeg, &frame);
                let asked = Instant::now();
                let reply = server.endpoint().and_then(|endpoint| {
                    let stream = endpoint.connect()?;
                    endpoint.chat(&stream, &body, ANSWER_TIMEOUT)
                });
                times.push(asked.elapsed());
                let target = items
                    .iter()
                    .find(|i| i.label == *label)
                    .ok_or("görev hedefi yok")?;
                let (l, t, r, b) = target.rect;
                let answer =
                    reply.and_then(|r| crate::action::parse_listed(&r, &frame, lines.len()));
                let (hit, what) = match answer {
                    Ok(Answer::Step(Step::Click { x, y })) => (
                        (l..r).contains(&x) && (t..b).contains(&y),
                        format!("({x}, {y})"),
                    ),
                    Ok(Answer::Pick(i)) => (
                        std::ptr::eq(known[i], target),
                        format!("#{} {}", i + 1, known[i].label.trim()),
                    ),
                    Ok(Answer::Step(other)) => (false, format!("tıklama değil: {other:?}")),
                    Err(why) => (false, format!("hata: {why}")),
                };
                hits += usize::from(hit);
                println!(
                    "{}{} #{:>2} {:<40} {} {what} {} ms",
                    model.name,
                    if listed { " + liste" } else { "" },
                    n + 1,
                    goal,
                    if hit { "OK" } else { "ıska" },
                    times[n].as_millis()
                );
            }
            runs.push((listed, hits, times));
        }
        let after = used_vram_mb();
        drop(server);
        rows.extend(runs.into_iter().map(|(listed, hits, times)| Row {
            model: model.name,
            listed,
            hits,
            mean: times.iter().sum::<Duration>() / times.len().max(1) as u32,
            max: times.iter().max().copied().unwrap_or_default(),
            load,
            vram_mb: before.zip(after).map(|(b, a)| a.saturating_sub(b)),
            partial,
        }));
        // VRAM goes back once the process is gone.
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(rows)
}

/// VRAM in use on the GPU as the driver reports it; the DXGI budget of this process says
/// little about a child's use. `None` without `nvidia-smi`.
fn used_vram_mb() -> Option<u64> {
    let output = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

pub fn table(rows: &[Row]) -> String {
    let mut out = format!(
        "| model | liste | doğru (/{}) | ort. yanıt ms | en uzun ms | yükleme s | VRAM MB | GPU |\n|---|---|---|---|---|---|---|---|\n",
        TASKS.len()
    );
    for r in rows {
        out += &format!(
            "| {} | {} | {} | {} | {} | {:.1} | {} | {} |\n",
            r.model,
            if r.listed { "var" } else { "yok" },
            r.hits,
            r.mean.as_millis(),
            r.max.as_millis(),
            r.load.as_secs_f32(),
            r.vram_mb.map_or("?".into(), |v| v.to_string()),
            if r.partial { "kısmi" } else { "tam" }
        );
    }
    out
}

/// Draws `items` into a 1920x1080 image with GDI, in memory.
fn render(items: &[Item]) -> Result<RgbImage, String> {
    let failed = || "test ekranı çizilemedi".to_owned();
    // SAFETY: every GDI object made here is deleted; `bits` points into the DIB while it lives.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err(failed());
        }
        let info = screen::bitmap_info(W, H);
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return Err(failed());
        };
        let old_bitmap = SelectObject(dc, bitmap.into());
        let font = CreateFontW(
            24,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            0,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        let fill = |rect: RECT, color: u32| {
            let brush = CreateSolidBrush(COLORREF(color));
            FillRect(dc, &rect, brush);
            let _ = DeleteObject(brush.into());
        };
        let frame = |rect: RECT, color: u32| {
            let pen = CreatePen(PS_SOLID, 2, COLORREF(color));
            let old_pen = SelectObject(dc, pen.into());
            let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
            let _ = Rectangle(dc, rect.left, rect.top, rect.right, rect.bottom);
            SelectObject(dc, old_brush);
            SelectObject(dc, old_pen);
            let _ = DeleteObject(pen.into());
        };
        let text = |rect: RECT, label: &str, color: u32, center: bool| {
            SetTextColor(dc, COLORREF(color));
            let mut wide: Vec<u16> = label.trim().encode_utf16().collect();
            let mut rect = rect;
            let align = if center { DT_CENTER } else { DT_LEFT };
            DrawTextW(dc, &mut wide, &mut rect, align | DT_VCENTER | DT_SINGLELINE);
        };
        fill(
            RECT {
                left: 0,
                top: 0,
                right: W,
                bottom: H,
            },
            0x00F3_F3F3,
        );
        for item in items {
            let (left, top, right, bottom) = item.rect;
            let rect = RECT {
                left,
                top,
                right,
                bottom,
            };
            let inset = RECT {
                left: left + 12,
                ..rect
            };
            match item.kind {
                Kind::Button => {
                    fill(rect, 0x00FF_FFFF);
                    frame(rect, 0x0090_9090);
                    text(rect, item.label, 0x0020_2020, true);
                }
                Kind::Field => {
                    fill(rect, 0x00FF_FFFF);
                    frame(rect, 0x00B0_B0B0);
                    text(inset, item.label, 0x0080_8080, false);
                }
                Kind::Check => {
                    let mid = (top + bottom) / 2;
                    let boxed = RECT {
                        left,
                        top: mid - 11,
                        right: left + 22,
                        bottom: mid + 11,
                    };
                    fill(boxed, 0x00FF_FFFF);
                    frame(boxed, 0x0050_5050);
                    text(
                        RECT {
                            left: left + 34,
                            ..rect
                        },
                        item.label,
                        0x0020_2020,
                        false,
                    );
                }
                Kind::Link => text(inset, item.label, 0x00C0_5010, false),
                Kind::Tab => {
                    fill(rect, 0x00E0_E0E0);
                    text(rect, item.label, 0x0020_2020, true);
                }
                Kind::Menu => text(rect, item.label, 0x0020_2020, true),
                Kind::Label => text(inset, item.label, 0x0010_1010, false),
            }
        }
        let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), (W * H * 4) as usize);
        let image = screen::from_bgra(pixels, W as u32, H as u32);
        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_task_has_one_target_on_its_screen() {
        for (scene, _, label) in TASKS {
            let items = if scene == 0 { SETTINGS } else { SHOP };
            assert_eq!(
                items.iter().filter(|i| i.label == label).count(),
                1,
                "{label}"
            );
        }
    }

    #[test]
    fn the_list_of_a_screen_holds_its_targets_and_no_plain_text() {
        let frame = Frame {
            image: (1288, 728),
            screen: (W as u32, H as u32),
            coords: crate::action::Coords::Thousandths,
        };
        for (scene, _, label) in TASKS {
            let (lines, known) = controls([SETTINGS, SHOP][scene], &frame);
            assert_eq!(lines.len(), known.len());
            let i = known.iter().position(|i| i.label == label).unwrap();
            let start = format!("#{} ", i + 1);
            assert!(lines[i].starts_with(&start) && lines[i].contains(label.trim()));
            assert!(!known.iter().any(|i| matches!(i.kind, Kind::Label)));
        }
    }

    #[test]
    fn screens_are_drawn_with_their_text() {
        let image = render(SETTINGS).unwrap();
        assert_eq!(image.dimensions(), (1920, 1080));
        // Dark text pixels inside the Kaydet button.
        let dark = (1540..1700)
            .flat_map(|x| (980..1032).map(move |y| (x, y)))
            .filter(|(x, y)| image.get_pixel(*x, *y)[0] < 100)
            .count();
        assert!(dark > 50, "{dark}");
    }
}
