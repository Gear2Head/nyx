//! Draws every page without a screen. With `LANTERN_SHOTS=<folder>` the pictures are written there.

use std::{
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use lantern_core::{
    action::{LightAction, Scene},
    color::rgb,
    engine::{LinkState, OverlaySource},
    schedule::Schedule,
    strip::StripProfile,
};
use lantern_game::{
    Image, Profile, Region,
    valorant::{self, Look},
};
use slint::{
    ComponentHandle, Model, PhysicalSize, PlatformError, Rgb8Pixel, SharedPixelBuffer,
    platform::{
        Platform, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};

use crate::{
    app::{self, App, HUB_LIGHT_PAGE},
    fake::{LAMP, TempDir},
    ui::{AppWindow, Device, Hub, Shell, StripState, Theme},
    view,
};

/// The Işık entry of the hub navigation.
/// The hub navigation and its line, left of the light pages.
const NAV: f32 = 229.0;

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

struct Camera {
    window: Rc<MinimalSoftwareWindow>,
    folder: Option<PathBuf>,
}

impl Camera {
    /// `width` is that of the light pages; the hub navigation comes on top.
    fn size(&self, width: u32, height: u32) {
        self.window
            .set_size(PhysicalSize::new(width + NAV as u32, height));
    }

    fn draw(&self) -> SharedPixelBuffer<Rgb8Pixel> {
        let size = self.window.size();
        let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(size.width, size.height);
        // Conditional parts settle their layout over a few rounds.
        for _ in 0..4 {
            slint::platform::update_timers_and_animations();
            self.window.request_redraw();
            self.window.draw_if_needed(|renderer| {
                renderer.render(buffer.make_mut_slice(), size.width as usize);
            });
        }
        buffer
    }

    fn shoot(&self, name: &str) {
        app::with(App::refresh);
        self.save(name);
    }

    /// Draws what the window holds now, without filling it again.
    fn save(&self, name: &str) {
        let picture = self.draw();
        let first = picture.as_slice()[0];
        assert!(
            picture.as_slice().iter().any(|p| *p != first),
            "{name} is empty"
        );
        let Some(folder) = &self.folder else { return };
        let file = std::fs::File::create(folder.join(format!("{name}.png"))).unwrap();
        let mut encoder = png::Encoder::new(file, picture.width(), picture.height());
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(picture.as_bytes()).unwrap();
    }
}

fn wait_for(what: &str, ready: impl Fn(&App) -> bool) {
    // A deadline on the clock, not a count of naps: a loaded machine stretches each 5 ms sleep.
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if app::with(&ready).unwrap() {
            app::with(App::refresh);
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out: {what}");
}

/// A game picture with a health bar that is two thirds full.
fn game_picture() -> Image {
    let (width, height) = (960, 540);
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let bar = (480..500).contains(&y) && (60..360).contains(&x);
            let pixel = match (bar, x < 260) {
                (true, true) => [200, 40, 40, 255],
                (true, false) => [30, 30, 30, 255],
                _ => [60 + (x / 16) as u8, 90, 70 + (y / 8) as u8, 255],
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    Image {
        width,
        height,
        rgba,
    }
}

fn scene(name: &str, look: LightAction) -> Scene {
    Scene {
        id: name.into(),
        name: name.into(),
        actions: vec![look, LightAction::Brightness { percent: 80 }],
    }
}

#[test]
fn every_page_is_drawn() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let dir = TempDir::new("shots");
    let folder: Option<PathBuf> = std::env::var_os("LANTERN_SHOTS").map(Into::into);
    // With pictures asked for, the room shows the user's own photo if there is one.
    let photo = folder
        .as_ref()
        .and_then(|_| lantern_core::store::default_path().ok())
        .map(|p| p.with_file_name("room.png"))
        .filter(|p| p.is_file())
        .is_some_and(|p| std::fs::copy(p, dir.0.join("room.png")).is_ok());
    App::start(&dir.0.join("settings.json"), false, Vec::new()).unwrap();
    let camera = Camera { window, folder };
    let ready = |app: &App| {
        let devices = &app.light.snapshot().devices;
        devices.iter().any(|d| d.state == LinkState::Ready)
    };
    wait_for("the fake light", ready);

    let orange = LightAction::Color {
        color: rgb(255, 120, 20),
    };
    let sunset = LightAction::Gradient {
        colors: vec![rgb(255, 0, 128), rgb(255, 213, 0), rgb(0, 225, 255)],
        period_seconds: 16,
        style: lantern_core::action::GradientStyle::Loop,
    };
    let hub = AppWindow::new().unwrap();
    hub.global::<Hub>().set_page(HUB_LIGHT_PAGE);
    app::with(|app| {
        let saved = app.light.update_settings(|s| {
            s.scenes = vec![
                scene("Gece", orange.clone()),
                scene("Odak", LightAction::White { kelvin: 5200 }),
                scene("Film", sunset.clone()),
            ];
            let plan = |id: &str, hour, weekday_mask, actions, name: &str| Schedule {
                id: id.into(),
                name: name.into(),
                hour,
                minute: 30,
                weekday_mask,
                actions,
                enabled: id != "c",
                on_controller: id == "a",
            };
            s.schedules = vec![
                plan(
                    "a",
                    23,
                    0x7F,
                    vec![LightAction::Power { on: false }],
                    "Işığı kapat",
                ),
                plan("b", 7, 0x1F, s.scenes[1].actions.clone(), "Odak"),
                plan("c", 20, 0x60, s.scenes[0].actions.clone(), "Gece"),
            ];
        });
        saved.unwrap();
        app.apply(vec![
            LightAction::Power { on: true },
            orange.clone(),
            LightAction::Brightness { percent: 80 },
        ]);
        app.attach(&hub);
        app.show(true);
        hub.show().unwrap();
    });
    wait_for("the colour", |app| app.light.base_color().is_some());
    // The app reads it on a thread and hands it over through an event loop this test lacks.
    if photo {
        let read = crate::room::load(&dir.0.join("room.png"));
        assert!(read.is_ok());
        app::with(|app| app.with_ui(|ui| view::show_photo(ui, read)));
    }
    // Stands in for the screen in the monitor of the photo.
    app::with(|app| {
        let picture = game_picture();
        let frame =
            SharedPixelBuffer::clone_from_slice(&picture.rgba, picture.width, picture.height);
        app.with_ui(|ui| view::show_screen(ui, crate::room::Screen::Frame(frame)));
    });

    let names = ["isik", "muzik", "oyun", "zamanlama", "cihaz", "oda"];
    let page = |page: usize| {
        app::with(|app| {
            app.with_ui(|ui| ui.window.global::<Shell>().set_page(page as i32));
        });
    };
    for (theme, dark) in [("koyu", true), ("acik", false)] {
        app::with(|app| app.with_ui(|ui| ui.window.global::<Theme>().set_dark(dark)));
        for (size, width, height) in [("820", 820, 560), ("1280", 1280, 800), ("uzun", 820, 2600)] {
            camera.size(width, height);
            for (i, name) in names.iter().enumerate() {
                page(i);
                camera.shoot(&format!("{name}-{theme}-{size}"));
            }
        }
        camera.size(1280, 800);
        page(3);
        app::with(|app| app.edit_plan(None));
        camera.shoot(&format!("zamanlama-duzenle-{theme}"));
        app::with(|app| app.draft.borrow_mut().plan = None);

        // The room in a few colours and brightnesses, as the strip shows them.
        for (name, color, percent) in [
            ("sari", rgb(255, 180, 60), 80),
            ("mavi", rgb(30, 90, 255), 80),
            ("sari-24", rgb(255, 180, 60), 24),
        ] {
            app::with(|app| {
                app.apply(vec![
                    LightAction::Color { color },
                    LightAction::Brightness { percent },
                ]);
            });
            wait_for("the strip to show it", |app| {
                app.light.shown() == Some((color.into(), Some(percent)))
            });
            page(5);
            app::with(|app| app.with_ui(|ui| view::fill_strip(app, ui, &app.light.snapshot())));
            std::thread::sleep(Duration::from_millis(400));
            camera.shoot(&format!("oda-{name}-{theme}"));
        }
        app::with(|app| {
            app.apply(vec![
                orange.clone(),
                LightAction::Brightness { percent: 80 },
            ]);
        });

        page(2);
        // A profile shows the choice without the game.
        app::with(|app| {
            app.change_game(|p| {
                p.watch.profiles = vec![Profile {
                    exe: valorant::EXE.into(),
                    ..Profile::default()
                }];
                p.react.valorant.look = Look::Screen;
            });
        });
        for (name, width, look, choosing) in [
            ("ekran", 820, Look::Screen, false),
            ("savas", 820, Look::Combat, false),
            ("ajan", 1280, Look::Agent, false),
            ("ajan-sec", 820, Look::Agent, true),
        ] {
            camera.size(width, 800);
            app::with(|app| {
                app.change_game(|p| p.react.valorant.look = look);
                app.with_ui(|ui| {
                    let game = ui.window.global::<crate::ui::Game>();
                    assert!(game.get_valorant());
                    game.set_choosing_agent(choosing);
                    game.invoke_set_agent(12);
                    assert_eq!((game.get_agent(), game.get_agents().row_count()), (12, 30));
                });
            });
            camera.shoot(&format!("oyun-valorant-{name}-{theme}"));
        }
        app::with(|app| app.change_game(|p| *p = Default::default()));
        app::with(|app| {
            app.start_calibration();
            app.change_calibration(|c| {
                c.image = Some(game_picture());
                // A game that is open on this machine may have suggested a number.
                c.number = false;
                c.region = Some(Region {
                    x: 60.0 / 960.0,
                    y: 480.0 / 540.0,
                    w: 300.0 / 960.0,
                    h: 20.0 / 540.0,
                });
            });
            view::fill_frame(app);
            let draft = app.draft.borrow();
            let calibration = draft.calibration.as_ref().unwrap();
            assert!(calibration.result.is_some(), "{}", calibration.reading);
        });
        camera.size(1280, 1760);
        camera.shoot(&format!("oyun-isaretle-{theme}"));
        app::with(|app| app.draft.borrow_mut().calibration = None);

        tune_the_strip(&camera, theme);
        camera.size(820, 560);
        page(0);
        app::with(|app| app.apply(vec![LightAction::Power { on: false }]));
        wait_for("power off", |app| {
            app.light.snapshot().light.power == Some(false)
        });
        // The desk picture eases into a new colour.
        std::thread::sleep(Duration::from_millis(400));
        camera.shoot(&format!("durum-kapali-{theme}"));
        app::with(|app| app.light.disconnect(LAMP).unwrap());
        wait_for("the disconnect", |app| !ready(app));
        app::with(|app| app.say("Bağlı ışık yok, komut gönderilmedi. Önce ışığını bağla."));
        std::thread::sleep(Duration::from_millis(400));
        camera.shoot(&format!("durum-kopuk-{theme}"));
        // The fake light connects at once, so the wait is set by hand.
        let connecting = |app: &App| {
            app.with_ui(|ui| {
                let shell = ui.window.global::<Shell>();
                shell.set_strip(StripState::Connecting);
                shell.set_linking(true);
                shell.set_connect_text("Bağlanıyor".into());
                shell.set_status("ELK-BLEDOM: bağlanıyor".into());
                let known = ui.window.global::<Device>().get_known();
                let mut row = known.row_data(0).unwrap();
                row.connecting = true;
                row.wanted = true;
                row.state = "Bağlanıyor".into();
                known.set_row_data(0, row);
            });
        };
        app::with(connecting);
        camera.save(&format!("durum-baglaniyor-{theme}"));
        page(4);
        app::with(App::refresh);
        app::with(connecting);
        camera.save(&format!("cihaz-baglaniyor-{theme}"));
        page(0);
        app::with(|app| {
            app.say("");
            app.light.connect(LAMP).unwrap();
        });
        wait_for("the connection", ready);
        app::with(|app| {
            app.apply(vec![LightAction::Power { on: true }, orange.clone()]);
        });
        wait_for("power on", |app| {
            app.light.snapshot().light.power == Some(true)
        });
        // A remote effect does not say which of its colours shows now.
        let effect = lantern_core::protocol::effect_by_id("jump_7").unwrap();
        app::with(|app| app.apply(vec![LightAction::Effect { effect, speed: 50 }]));
        wait_for("the effect", |app| {
            matches!(
                app.light.snapshot().light.look,
                Some(LightAction::Effect { .. })
            )
        });
        std::thread::sleep(Duration::from_millis(400));
        camera.shoot(&format!("durum-efekt-{theme}"));
        app::with(|app| app.apply(vec![orange.clone()]));
        wait_for("the colour", |app| app.light.base_color().is_some());
    }

    for (theme, dark) in [("koyu", true), ("acik", false)] {
        hub.global::<Theme>().set_dark(dark);
        hub_pages(&hub, &camera, theme);
    }
    hub.global::<Hub>().set_page(HUB_LIGHT_PAGE);
    the_search_and_the_period_work(&hub, &camera);
    hub.global::<Hub>().set_page(HUB_LIGHT_PAGE);
    the_mouse_and_the_keyboard_work(&camera);
    the_desk_keys_work_after_a_click(&hub, &camera);
    app::with(App::detach);
    drop(hub);
    assert_eq!(app::with(App::page), Some(None));
    App::stop().unwrap();
}

/// The Hub, Asistan, Medya and Ayarlar pages, empty and then filled as Rust fills them.
fn hub_pages(hub: &AppWindow, camera: &Camera, theme: &str) {
    use slint::{ModelRc, SharedString, VecModel};

    use crate::ui::{
        LimitCard, LimitRow, LogRow, RoutineRow, TwinRow, Usage, UsageBar, UsageCard, UsageShare,
    };

    let h = hub.global::<Hub>();
    let fill = |full: bool| {
        h.set_light_ready(full);
        h.set_light_on(full);
        h.set_light_lit(full);
        h.set_light_mode(
            if full {
                "renk #FF7814"
            } else {
                "bağlı değil"
            }
            .into(),
        );
        h.set_light_color(slint::Color::from_rgb_u8(255, 120, 20));
        h.set_island(full);
        h.set_media(full);
        h.set_title("Midnight City".into());
        h.set_artist("M83".into());
        h.set_playing(full);
        h.set_can_previous(full);
        h.set_can_toggle(full);
        h.set_can_next(full);
        h.set_volume(if full { 42 } else { -1 });
        let apps: Vec<(bool, SharedString, i32)> = if full {
            vec![(false, "Spotify".into(), 80), (true, "Discord".into(), 35)]
        } else {
            Vec::new()
        };
        h.set_apps(ModelRc::new(VecModel::from(apps)));
        h.set_voice(full);
        h.set_voice_hotkey("Win+Alt+N".into());
        h.set_voice_status(if full { "Hazır." } else { "Kapalı." }.into());
        h.set_recognizer("Whisper, ekran kartında".into());
        h.set_local_model(full);
        h.set_duck(full);
        h.set_echo(full);
        h.set_echo_status(
            if full {
                "Çalışıyor: Windows yankı gidermenin açık olduğunu bildiriyor."
            } else {
                ""
            }
            .into(),
        );
        h.set_command_log(full);
        h.set_song(full);
        let rows: Vec<LogRow> = if full {
            [
                ("ışığı mavi yap", "az önce · Kural · Color"),
                ("youtube'da lofi aç", "4 dk önce · Yerel model · OpenUrl"),
                ("bugün hava nasıl", "2 sa önce · Anlaşılmadı"),
            ]
            .map(|(text, detail)| LogRow {
                time: "0".into(),
                text: text.into(),
                detail: detail.into(),
                fixed: if text == "bugün hava nasıl" {
                    "hava durumunu aç".into()
                } else {
                    "".into()
                },
            })
            .to_vec()
        } else {
            Vec::new()
        };
        h.set_log_rows(ModelRc::new(VecModel::from(rows)));
        let routines: Vec<RoutineRow> = if full {
            [
                ("çıkıyorum", "ışığı kapat, müziği durdur"),
                (
                    "ben artık yatıyorum iyi geceler",
                    "ışığı kırmızı yap, ışığı yüzde 10 yap, sesi yüzde 20 yap, yağmur sesi çal ve yarım saat sonra ışığı kapat, yarım saat sonra müziği durdur",
                ),
            ]
            .map(|(phrase, commands)| RoutineRow {
                phrase: phrase.into(),
                commands: commands.into(),
            })
            .to_vec()
        } else {
            Vec::new()
        };
        h.set_routines(ModelRc::new(VecModel::from(routines)));
        if full {
            h.set_habit_commands("ışığı kapat, müziği durdur, spotify'ı kapat".into());
            h.set_habit_note("Son 30 günde 7 kez birlikte söyledin.".into());
        }
        h.set_routines_note(
            if full {
                "«çıkıyorum» için bir rutin zaten var."
            } else {
                ""
            }
            .into(),
        );
        let folders: Vec<SharedString> = if full {
            vec![r"C:\Users\ben\Downloads".into(), r"C:\Projects".into()]
        } else {
            Vec::new()
        };
        h.set_folders(ModelRc::new(VecModel::from(folders)));
        let twins: Vec<TwinRow> = if full {
            [
                (
                    "2 kopya, her biri 1,4 GB",
                    r"Downloads\Tatil 2025\Kapadokya balon videosu, uzun ve kesilmemiş hali (yedek kopyanın kopyası).mp4",
                ),
                ("", r"Projects\video\balon.mp4"),
                ("3 kopya, her biri 12 MB", r"Downloads\fatura.pdf"),
                ("", r"Downloads\fatura (1).pdf"),
                ("", r"Downloads\fatura (2).pdf"),
            ]
            .map(|(head, path)| TwinRow {
                head: head.into(),
                path: path.into(),
            })
            .to_vec()
        } else {
            Vec::new()
        };
        h.set_twins(ModelRc::new(VecModel::from(twins)));
        h.set_twins_busy(!full);
        h.set_twins_note(
            if full {
                "2 grup kopya buldum, birer tane kalsa en çok 1,4 GB yer açılır; en büyük payı 2 kopyayla «balon.mp4» alıyor. 1 MB'tan küçüklere bakmadım."
            } else {
                "Kopya dosyaları arıyorum, bitince söylerim."
            }
            .into(),
        );
        h.set_spotify_connected(full);
        h.set_spotify_status(if full { "Bağlı." } else { "Bağlı değil." }.into());
        let lists: Vec<SharedString> = if full {
            vec!["Gece sürüşü".into(), "Odak".into()]
        } else {
            Vec::new()
        };
        h.set_playlists(ModelRc::new(VecModel::from(lists)));
        // The same hour twice, so the note about it is drawn.
        h.set_alerts(full);
        h.set_quiet(full);
        h.set_quiet_from(8);
        h.set_quiet_to(8);
        h.set_alerts_per_day(4);
        h.set_breaks(full);
        h.set_breaks_every(1);
        h.set_saves_after_game(full);
        h.set_ludusavi(
            if full {
                r"C:\Programlar\Ludusavi\ludusavi.exe"
            } else {
                ""
            }
            .into(),
        );
        h.set_saves_note(
            if full {
                "12 oyunun kaydı yedeklendi, toplam 1,2 GB."
            } else {
                "Ludusavi'yi bulamadım: kurmak için «Ludusavi'nin sayfasını aç» de, kuruluysa yolunu Ayarlar'a yaz."
            }
            .into(),
        );
    };
    let count = |full: bool| {
        let usage = hub.global::<Usage>();
        let cards = [
            ("Komut", "1.284"),
            ("Sohbet", "96"),
            ("Aktif süre", "41 sa 5 dk"),
        ]
        .into_iter()
        .chain([("Model çağrısı", "312")])
        .map(|(name, value)| UsageCard {
            name: name.into(),
            value: if full { value } else { "0" }.into(),
            sub: "210 yerel, 102 bulut".into(),
        });
        usage.set_cards(ModelRc::new(VecModel::from_iter(cards)));
        let bars = (0..30).map(|i| UsageBar {
            share: if full {
                (i * 7 % 11) as f32 / 10.0
            } else {
                0.0
            },
            mark: if i % 5 == 0 || i == 29 {
                (i + 1).to_string().into()
            } else {
                "".into()
            },
            told: format!("{} Aralık", i + 1).into(),
        });
        usage.set_bars(ModelRc::new(VecModel::from_iter(bars)));
        usage.set_used(full);
        let row = |name: &str, left: &str, share| LimitRow {
            name: name.into(),
            left: left.into(),
            detail: "2 sa 14 dk sonra yenilenir · 3 dk önce".into(),
            share,
        };
        let rows = [
            row("5 saat", "%77 kaldı", 0.77),
            row("7 gün, Opus", "<%1 kaldı", 0.004),
        ];
        let card = |name: &str, state: &str, rows| LimitCard {
            name: name.into(),
            state: state.into(),
            rows: ModelRc::new(VecModel::from(rows)),
        };
        usage.set_connect(!full);
        usage.set_limits(ModelRc::new(VecModel::from(vec![
            if full {
                card("Claude", "", rows.into())
            } else {
                card("Claude", "Claude Code Nyx'e bağlı değil. Bağlarsan kalan kota çalışırken kendiliğinden gelir.", vec![])
            },
            card("Agy", "Kota için bilgi vermiyor.", vec![]),
        ])));
        usage.set_counting(true);
        usage.set_span("Son 30 gün".into());
        usage.set_today("Bugün: 12 komut, 3 sohbet".into());
        usage.set_streak("Seri: 4 gün, en uzunu 11 gün".into());
        usage.set_heat(ModelRc::new(VecModel::from_iter(
            (0..371).map(|i| if full { i * 5 % 7 % 5 } else { 0 }),
        )));
        let shares = [
            ("Işık", 42),
            ("Medya", 31),
            ("Uygulama açma", 18),
            ("Hesap", 9),
        ];
        let shares = shares.into_iter().filter(|_| full);
        usage.set_shares(ModelRc::new(VecModel::from_iter(shares.map(
            |(name, percent)| UsageShare {
                name: name.into(),
                percent,
                told: "".into(),
            },
        ))));
    };
    camera.size(1080, 1400);
    for (state, full) in [("bos", false), ("dolu", true)] {
        fill(full);
        count(full);
        for (page, name) in [
            (0, "hub"),
            (2, "asistan"),
            (3, "medya"),
            (6, "ayarlar"),
            (7, "kullanim"),
        ] {
            h.set_page(page);
            camera.save(&format!("{name}-{state}-{theme}"));
        }
        // At the least width the page has, in a look with less room beside its menu.
        camera.size(600, 1700);
        camera.save(&format!("kullanim-dar-{state}-{theme}"));
        camera.size(1080, 1400);
        // The folders and what was found in them lie further down.
        h.set_page(2);
        camera.size(1080, 3200);
        camera.save(&format!("asistan-uzun-{state}-{theme}"));
        camera.size(1080, 1400);
    }
}

/// Answers the questions about the strip, and leaves the settings as they were.
fn tune_the_strip(camera: &Camera, theme: &str) {
    let strip = || app::with(|app| app.light.settings().devices[0].strip).unwrap();
    let measured = || app::with(|app| app.light.overlay_color(OverlaySource::Measure)).flatten();
    app::with(|app| {
        app.with_ui(|ui| ui.window.global::<Shell>().set_page(app::DEVICE_PAGE));
        app.start_tuning(LAMP);
    });
    camera.size(820, 900);
    for step in 0..6 {
        app::with(|app| {
            app.change_tuning(|t| {
                assert_eq!(t.at, step);
                t.set_level(14.0);
            });
        });
        assert!(measured().is_some());
        if [0, 1, 4, 5].contains(&step) {
            camera.shoot(&format!("serit-ayari-{step}-{theme}"));
        }
        app::with(|app| app.answer_tuning(step != 4));
    }
    assert_eq!(measured(), None);
    assert!(strip().scale_brightness && strip().floor == [14; 3]);
    camera.shoot(&format!("serit-ayari-bitti-{theme}"));
    app::with(|app| app.reset_strip(LAMP));
    assert_eq!(strip(), StripProfile::default());

    // Given up, or the light goes off: nothing is saved and the light is free again.
    app::with(|app| app.start_tuning(LAMP));
    app::with(App::end_tuning);
    assert_eq!(measured(), None);
    app::with(|app| {
        app.start_tuning(LAMP);
        app.apply(vec![LightAction::Power { on: false }]);
    });
    wait_for("the end of the questions", |app| {
        app.refresh();
        app.draft.borrow().tuning.is_none()
    });
    assert_eq!((measured(), strip()), (None, StripProfile::default()));
    app::with(|app| {
        assert!(!app.draft.borrow().notice.is_empty());
        app.say("");
        app.apply(vec![LightAction::Power { on: true }]);
    });
    wait_for("power on", |app| {
        app.light.snapshot().light.power == Some(true)
    });
}

/// The menu's search is walked with the arrows and opens a setting; the band's choice takes the
/// arrows too.
fn the_search_and_the_period_work(hub: &AppWindow, camera: &Camera) {
    use slint::{
        LogicalPosition, ModelRc, VecModel,
        platform::{Key, PointerEventButton, WindowEvent},
    };

    use crate::ui::{SeekRow, Usage};

    let send = |event| camera.window.dispatch_event(event);
    let click = |x: f32, y: f32| {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        send(WindowEvent::PointerMoved { position });
        send(WindowEvent::PointerPressed { position, button });
        send(WindowEvent::PointerReleased { position, button });
    };
    let press = |text: slint::SharedString| {
        send(WindowEvent::KeyPressed { text: text.clone() });
        send(WindowEvent::KeyReleased { text });
    };
    let h = hub.global::<Hub>();
    let weak = hub.as_weak();
    // Finds the same two, as long as the words are not "x".
    h.on_find_setting(move |query| {
        let row = |title: &str, spot| SeekRow {
            title: title.into(),
            place: "Ayarlar".into(),
            page: 6,
            spot,
        };
        let rows = [row("Uyarılar", 36), row("Oyun kayıtları", 38)];
        let rows = if query == "x" { vec![] } else { rows.to_vec() };
        let hub = weak.unwrap();
        hub.global::<Hub>()
            .set_seek_rows(ModelRc::new(VecModel::from(rows)));
    });
    h.set_page(0);
    camera.size(820, 560);
    camera.draw();
    click(80.0, 70.0);
    press("x".into());
    camera.save("ara-bos");
    press(Key::Escape.into());
    press("o".into());
    camera.save("ara");
    press(Key::DownArrow.into());
    press(Key::Return.into());
    assert_eq!((h.get_page(), h.get_spot()), (6, 38));
    let end = Instant::now() + Duration::from_secs(10);
    while h.get_spot() != 0 {
        assert!(Instant::now() < end, "the setting is not reached");
        camera.draw();
    }
    std::thread::sleep(Duration::from_millis(400));
    camera.save("ara-ayar");
    press(Key::Escape.into());
    camera.draw();
    // The second row of the menu, Kullanım.
    click(60.0, 165.0);
    assert_eq!(h.get_page(), 7);

    let usage = hub.global::<Usage>();
    let weak = hub.as_weak();
    usage.on_set_period(move |i| weak.unwrap().global::<Usage>().set_period(i));
    camera.draw();
    click(NAV + 70.0, 150.0);
    assert_eq!(usage.get_period(), 0);
    press(Key::RightArrow.into());
    press(Key::RightArrow.into());
    press(Key::RightArrow.into());
    assert_eq!(usage.get_period(), 2);
    camera.save("kullanim-tumu");
}

/// Runs on the window of the test above, because a process has one platform.
fn the_mouse_and_the_keyboard_work(camera: &Camera) {
    use slint::{
        LogicalPosition,
        platform::{Key, PointerEventButton, WindowEvent},
    };
    let send = |event| camera.window.dispatch_event(event);
    let page = || app::with(App::page).flatten();
    let click = |x: f32, y: f32| {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        send(WindowEvent::PointerMoved { position });
        send(WindowEvent::PointerPressed { position, button });
        send(WindowEvent::PointerReleased { position, button });
    };
    camera.size(820, 560);
    camera.draw();
    send(WindowEvent::WindowActiveChanged(true));

    // Green is a third of the way along the picker, full saturation at its top.
    click(NAV + 201.0 + 595.0 / 3.0, 165.0);
    wait_for("the picked colour", |app| {
        app.light
            .base_color()
            .is_some_and(|[r, g, b]| g == 255 && r < 10 && b < 10)
    });

    let before = camera.draw();
    send(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(NAV + 500.0, 450.0),
        delta_x: 0.0,
        delta_y: -120.0,
    });
    assert!(
        before.as_bytes() != camera.draw().as_bytes(),
        "the wheel does not scroll the page"
    );

    click(NAV + 60.0, 172.0);
    assert_eq!(page(), Some(1));
    let before = camera.draw();
    for _ in 0..60 {
        let text: slint::SharedString = char::from(Key::Tab).into();
        send(WindowEvent::KeyPressed { text: text.clone() });
        send(WindowEvent::KeyReleased { text });
        camera.draw();
    }
    assert!(
        before.as_bytes() != camera.draw().as_bytes(),
        "the keyboard focus is not visible"
    );
    camera.shoot("klavye-odak");
}

/// A click on a control of the desk gives it the keyboard; the desk's own keys still work, and a
/// field being typed into keeps them.
fn the_desk_keys_work_after_a_click(hub: &AppWindow, camera: &Camera) {
    use std::cell::Cell;

    use slint::{
        LogicalPosition,
        platform::{Key, PointerEventButton, WindowEvent},
    };
    let send = |event| camera.window.dispatch_event(event);
    let press = |text: slint::SharedString| {
        send(WindowEvent::KeyPressed { text: text.clone() });
        send(WindowEvent::KeyReleased { text });
    };
    let h = hub.global::<Hub>();
    let (voice, media, volume) = (
        Rc::new(Cell::new(0)),
        Rc::new(Cell::new(0)),
        Rc::new(Cell::new(0)),
    );
    let count = voice.clone();
    h.on_set_voice(move |_| count.set(count.get() + 1));
    let count = media.clone();
    h.on_media_toggle(move || count.set(count.get() + 1));
    let count = volume.clone();
    h.on_set_volume(move |_| count.set(count.get() + 1));
    h.set_look(4);
    h.set_page(0);
    h.set_volume(50);
    h.set_speak(true);
    camera.window.set_size(PhysicalSize::new(1440, 900));
    camera.draw();

    // The first switch, "Sesli komut".
    let position = LogicalPosition::new(1440.0 * 0.733 + 40.0, 382.0);
    let button = PointerEventButton::Left;
    send(WindowEvent::PointerMoved { position });
    send(WindowEvent::PointerPressed { position, button });
    send(WindowEvent::PointerReleased { position, button });
    assert_eq!(voice.get(), 1, "the switch was not hit");
    press("k".into());
    assert_eq!(media.get(), 1, "a desk key is dead after a click");

    // The voice's faders stop where the voice does.
    for (number, low, high) in [("8", 70.0, 150.0), ("9", 80.0, 125.0)] {
        let value = || match number {
            "8" => h.get_speak_speed(),
            _ => h.get_speak_pitch(),
        };
        press(number.into());
        for (key, end) in [(Key::DownArrow, low), (Key::UpArrow, high)] {
            for _ in 0..8 {
                press(char::from(key).into());
                camera.draw();
            }
            assert_eq!(value(), end, "fader {number}");
        }
    }

    // What is typed into the field is no command of the desk.
    press("4".into());
    let position = LogicalPosition::new(1440.0 * 0.546 + 60.0, 205.0);
    send(WindowEvent::PointerMoved { position });
    send(WindowEvent::PointerPressed { position, button });
    send(WindowEvent::PointerReleased { position, button });
    press("k".into());
    press(char::from(Key::UpArrow).into());
    press(char::from(Key::DownArrow).into());
    assert_eq!((media.get(), volume.get()), (1, 0));
}
