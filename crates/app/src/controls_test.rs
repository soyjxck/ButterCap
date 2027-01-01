//! Drive the desktop through GPUI's simulated window and DirectWrite. Input stays
//! inside the test platform. Neither the Windows cursor nor a game is touched.
use crate::{
    i18n::{self, tr},
    state::{Controller, Panel},
    theme::PRESETS,
    ui::{Desktop, Layout},
};
use appearance::Theme;
use buttercap_controller::{Book, LaunchMode, Profile};
use gpui::{
    Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Role,
    TestAppContext, VisualTestContext, WindowHandle, point, px, size,
};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone)]
struct Control {
    label: String,
    value: String,
    role: Role,
    bounds: Bounds<Pixels>,
    focused: bool,
}

struct Harness {
    cx: VisualTestContext,
    window: WindowHandle<Desktop>,
}

fn folder() -> tempfile::TempDir {
    // Keep the fixture path long enough to exercise the abbreviated location.
    tempfile::Builder::new()
        .prefix("ButterCap-desktop-controller-test-")
        .tempdir_in(std::env::current_exe().unwrap().parent().unwrap())
        .unwrap()
}

impl Harness {
    fn new(folder: &Path) -> Self {
        let model = Controller::new(folder.to_owned()).unwrap();
        let mut app = TestAppContext::builder()
            .with_text_system(gpui_platform_windows::text_system().unwrap())
            .build();
        let window = app.open_window(size(px(794.), px(700.)), move |window, cx| {
            Desktop::new(model, window, cx)
        });
        let cx = VisualTestContext::from_window(window.into(), &app);
        cx.simulate_accessibility_activation();
        cx.run_until_parked_with_frame();
        Self { cx, window }
    }

    fn read<R>(&self, f: impl FnOnce(&Desktop) -> R) -> R {
        self.window
            .read_with(&self.cx.cx, |this, _| f(this))
            .unwrap()
    }

    fn change(&mut self, f: impl FnOnce(&mut Desktop)) {
        self.window
            .update(&mut self.cx.cx, |this, _, cx| {
                f(this);
                cx.notify();
            })
            .unwrap();
        self.cx.run_until_parked_with_frame();
    }

    fn rate(&self) -> u32 {
        self.read(|app| app.model.profile().request())
    }

    fn resize(&mut self, [w, h]: [f32; 2]) {
        self.cx.simulate_resize(size(px(w), px(h)));
        self.cx.run_until_parked_with_frame();
    }

    fn controls(&mut self) -> Vec<Control> {
        self.cx.update(|window, cx| {
            window.draw(cx);
            let scale = window.scale_factor();
            let tree = window
                .last_a11y_tree_update()
                .expect("GPUI accessibility tree");
            tree.nodes
                .iter()
                .filter_map(|(id, node)| {
                    let rect = node.bounds()?;
                    let map = |n: f64| px(n as f32 / scale);
                    Some(Control {
                        label: node.label()?.to_owned(),
                        value: node.value().unwrap_or_default().to_owned(),
                        role: node.role(),
                        focused: *id == tree.focus,
                        bounds: Bounds::from_corners(
                            point(map(rect.x0), map(rect.y0)),
                            point(map(rect.x1), map(rect.y1)),
                        ),
                    })
                })
                .collect()
        })
    }

    // Modal controls come after the dashboard and may share its preset labels.
    #[track_caller]
    fn find<'a>(controls: &'a [Control], key: &str) -> &'a Control {
        let name = tr(key);
        let control = controls
            .iter()
            .rfind(|c| c.label == name)
            .unwrap_or_else(|| {
                panic!(
                    "{} missing {name:?} in {:?}",
                    i18n::language(),
                    controls.iter().map(|n| &n.label).collect::<Vec<_>>()
                )
            });
        assert!(
            control.bounds.size.width > px(0.) && control.bounds.size.height > px(0.),
            "empty control {name}: {:?}",
            control.bounds
        );
        control
    }

    #[track_caller]
    fn control(&mut self, key: &str) -> Control {
        Self::find(&self.controls(), key).clone()
    }

    fn key(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked_with_frame();
    }

    fn type_rate(&mut self, text: &str) {
        self.key("ctrl-l");
        assert!(
            self.window
                .update(&mut self.cx.cx, |this, window, _| this
                    .edit_focus
                    .is_focused(window))
                .unwrap()
        );
        self.cx.simulate_input(text);
        self.cx.run_until_parked_with_frame();
    }

    #[track_caller]
    fn click(&mut self, name: &str) {
        let control = self.control(name);
        self.click_at(control.bounds.center());
    }

    fn click_at(&mut self, position: Point<Pixels>) {
        self.cx
            .simulate_mouse_move(position, None, Modifiers::default());
        self.cx.simulate_click(position, Modifiers::default());
        self.cx.run_until_parked_with_frame();
    }

    fn dialog(&mut self, title: &str) -> Bounds<Pixels> {
        let controls = self.controls();
        let dialog = Self::find(&controls, title);
        assert_eq!(dialog.role, Role::Dialog);
        let close = Self::find(&controls, "Close panel");
        assert!(close.bounds.is_contained_within(&dialog.bounds));
        dialog.bounds
    }

    fn row(&mut self, bounds: Bounds<Pixels>, labels: &[&str]) {
        let controls = self.controls();
        let mut right = bounds.left();
        for &label in labels {
            let cell = Self::find(&controls, label).bounds;
            assert!(
                cell.is_contained_within(&bounds.dilate(px(1.))) && cell.left() >= right - px(1.),
                "{} {label:?} at {cell:?} overlaps a previous control or exceeds {bounds:?}",
                i18n::language()
            );
            right = cell.right();
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.cx.quit();
        self.cx.run_until_parked();
        i18n::set("en");
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn frozen_frames_are_reachable_from_the_keyboard() {
    use buttercap_ipc::{Client, FrameSource};

    let dir = folder();
    let mut test = Harness::new(dir.path());
    test.change(|app| app.model.settings.follow = true);
    let client = Client::new(60_000, FrameSource::Direct3D11Dll).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while test.read(|app| app.model.frames.samples.len()) < 4 {
        assert!(Instant::now() < deadline, "missing test frames");
        if let Some(rate) = client.request() {
            client.report(rate, 16_667, 5_000);
        }
        test.change(|app| {
            app.model.tick(false, false);
        });
        std::thread::sleep(Duration::from_millis(15));
    }

    for _ in 0..40 {
        test.key("tab");
        if test.control("Freeze graph").focused {
            break;
        }
    }
    assert!(test.control("Freeze graph").focused);
    test.key("enter");
    assert!(test.read(|app| app.model.frozen()));
    assert!(test.control("Resume graph").focused, "Resume lost focus");

    let count = test.read(|app| app.model.frames.samples.len());
    test.key("tab tab tab");
    assert!(
        test.controls()
            .iter()
            .any(|c| c.focused && c.label.contains(tr("Longest"))),
        "Tab should reveal the longest frame"
    );
    test.key("tab");
    let slider = test.control("Frame times");
    assert_eq!(slider.role, Role::Slider);
    assert!(slider.focused);
    for (key, index) in [
        ("left", count - 1),
        ("home", 1),
        ("right", 2),
        ("end", count),
    ] {
        test.key(key);
        let slider = test.control("Frame times");
        let expected = format!("{index} / {count} ");
        assert!(
            slider.value.starts_with(&expected),
            "missing {expected} after {key}: {}",
            slider.value
        );
    }
    let mut expected = Vec::new();
    test.read(|app| app.model.write_csv(&mut expected)).unwrap();
    test.click("Export CSV");
    assert_eq!(test.control("Export CSV").role, Role::Dialog);
    test.key("escape");
    assert!(test.read(|app| app.model.picker.is_none()));
    test.key("ctrl-s");
    assert_eq!(test.control("Export CSV").role, Role::Dialog);
    test.cx.simulate_input("frozen.csv");
    test.key("enter");
    assert!(test.read(|app| app.model.picker.is_none()));
    assert_eq!(fs::read(dir.path().join("frozen.csv")).unwrap(), expected);

    test.click("Resume graph");
    assert!(!test.read(|app| app.model.frozen()));
    test.click("Clear history");
    assert!(test.read(|app| app.model.frames.samples.is_empty()));
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn translated_dialogs_keep_controls_visible() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let game = dir.path().join("Game.exe");
    fs::copy(std::env::current_exe().unwrap(), &game).unwrap();
    test.change(|app| app.model.add_game(&game));
    test.resize(crate::MIN_SIZE);
    assert!(i18n::LANGUAGES.len() >= 32);
    for &(code, _) in i18n::LANGUAGES.iter() {
        test.change(|app| {
            app.model.settings.language = code.into();
            i18n::set(code);
            app.model.setup_game();
        });
        for mode in [LaunchMode::DxgiInjection, LaunchMode::GodotLimit] {
            test.change(|app| app.model.choose_mode(mode));
            let rect = test.dialog("Game setup");
            test.row(
                rect,
                &[
                    "Live Vulkan",
                    "Runtime hook",
                    "DXGI proxy",
                    "DX / OpenGL",
                    "Game option",
                ],
            );
            assert!(test.control("Advanced").bounds.is_contained_within(&rect));
        }
        test.change(|app| app.model.panel = Panel::Guide);
        let guide = test.dialog("Using ButterCap");
        test.row(
            guide,
            &["Check on startup", "Release notes", "Check for updates"],
        );
        test.change(|app| app.model.open_options());
        let rect = test.dialog("Game options");
        test.row(
            rect,
            &["Auto", "Off", "2×", "3×", "4×", "5×", "6×", "7×", "8×"],
        );
        test.click("Auto");
        assert!(test.read(|app| app.model.auto_generation()), "{code} Auto");
        test.click("2×");
        assert!(
            !test.read(|app| app.model.auto_generation()),
            "{code} manual mode"
        );
        assert_eq!(test.read(|app| app.model.manual_multiplier()), 2, "{code}");
        assert!(!test.read(|app| app.model.running()));
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint. Run cargo xtask test with the desktop closed."]
fn dashboard_pointer_keyboard_and_persistence() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    assert_eq!(test.rate(), 117_000);

    // A single click on the time axis leaves the dashboard alone. Send both
    // halves of a second click with the platform's double-click count.
    let position = point(px(502.), px(676.));
    test.click_at(position);
    assert!(test.read(|app| app.model.panel == Panel::Main));
    test.cx.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    test.cx.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    assert!(test.read(|app| app.model.panel == Panel::Running));
    test.key("escape");
    assert!(test.read(|app| app.model.panel == Panel::Main));

    test.click("Toggle limit");
    assert_eq!(test.rate(), 0);
    test.click("60");
    assert_eq!(test.rate(), 60_000);
    test.click("Increase FPS");
    assert_eq!(test.rate(), 61_000);
    test.click("Decrease FPS");
    assert_eq!(test.rate(), 60_000);
    test.type_rate("59,94");
    assert_eq!(test.read(|app| app.model.edit.clone()), "59.94");
    test.key("enter");
    assert_eq!(test.rate(), 59_940);
    test.type_rate("144");
    test.key("escape");
    assert_eq!(test.rate(), 59_940);
    assert_eq!(test.read(|app| app.model.edit.clone()), "59.94");
    test.type_rate("1000.001");
    test.key("enter");
    assert_eq!(test.rate(), 59_940);
    test.key("f1");
    test.dialog("Using ButterCap");
    test.key("escape");
    assert!(test.read(|app| app.model.panel == Panel::Main));
    test.click("Toggle limit");
    assert_eq!(test.rate(), 0);
    assert!(!test.read(|app| app.model.orbit_gl()));
    test.click("Demo renderer");
    assert!(test.read(|app| app.menu.is_some()));
    test.click("OpenGL");
    assert!(test.read(|app| app.model.orbit_gl() && app.model.demo.is_none()));

    // Use our test image as a local PE fixture. Never press Launch.
    let fixture = dir.path().join("LocalGame.exe");
    fs::copy(std::env::current_exe().unwrap(), &fixture).unwrap();
    test.key("ctrl-o");
    assert_eq!(test.control("Add game").role, Role::Dialog);
    test.cx.simulate_input(fixture.to_str().unwrap());
    test.key("enter");
    assert!(test.read(|app| app.model.picker.is_none()));
    let summary = test.read(|app| app.model.active.location());
    assert!(summary.ends_with("LocalGame.exe") && summary.contains('…'));
    test.dialog("Game setup");
    assert!(!test.read(|app| app.model.running()));
    assert_eq!(test.read(|app| app.model.mode()), LaunchMode::Vulkan);
    test.click("DX / OpenGL");
    assert_eq!(test.read(|app| app.model.mode()), LaunchMode::Integrated);
    assert!(test.read(|app| app.model.setup_error.is_none()));
    test.click("Game option");
    assert_eq!(test.read(|app| app.model.mode()), LaunchMode::GodotLimit);
    assert!(test.read(|app| app.model.setup_error.is_none()));
    test.click("30");
    assert_eq!(test.rate(), 30_000);
    test.click("144");
    assert_eq!(test.rate(), 144_000);
    test.click("Unreal Engine");
    assert_eq!(test.read(|app| app.model.mode()), LaunchMode::UnrealLimit);
    test.click("Live Vulkan");
    assert_eq!(test.read(|app| app.model.mode()), LaunchMode::UnrealVulkan);
    test.click("Unity");
    assert_eq!(test.read(|app| app.model.mode()), LaunchMode::UnityVulkan);
    // The fixture directory deliberately has no Vulkan package.
    assert!(test.read(|app| app.model.setup_error.is_some()));
    test.click("117");
    assert_eq!(test.rate(), 117_000);
    test.click("Off");
    assert_eq!(test.rate(), 0);
    assert!(!test.read(|app| app.model.running()));
    test.key("escape");
    assert!(test.read(|app| app.model.panel == Panel::Main));
    assert_eq!(test.read(|app| app.model.edit.clone()), "117");
    test.type_rate("117");
    test.key("enter");
    assert_eq!(test.rate(), 117_000);
    test.click("Game profiles");
    assert!(test.read(|app| app.menu.is_some()));
    test.click("Orbit demo");
    assert!(test.read(|app| app.model.active.demo));
    assert_eq!(test.rate(), 0);

    drop(test);
    let saved = Book::open(dir.path());
    assert!(saved.orbit_gl());
    assert_eq!(saved.launch_mode(&fixture), LaunchMode::UnityVulkan);
    assert_eq!(saved.get(&fixture).request(), 117_000);
    assert!(saved.selected_game().is_none());
    assert_eq!(
        saved.get(saved.demo()),
        Profile {
            milli_fps: 59_940,
            enabled: false
        }
    );
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn settings_and_game_options_work_through_the_dashboard() {
    use crate::shell::Action;
    let dir = folder();
    let mut test = Harness::new(dir.path());
    test.click("Settings");
    test.dialog("Settings");
    test.click("Always on top");
    assert!(crate::settings::Settings::read(dir.path()).unwrap().topmost);
    test.click("Always on top");
    test.key("escape");
    test.key("ctrl-,");
    test.dialog("Settings");
    test.click("Language · English");
    assert!(test.read(|app| app.language_open));
    test.click(i18n::name("de"));
    assert_eq!(i18n::language(), "de");
    assert_eq!(
        crate::settings::Settings::read(dir.path())
            .unwrap()
            .language,
        "de"
    );
    test.click(&format!("{} · {}", tr("Language"), i18n::name("de")));
    test.click("English");
    assert_eq!(i18n::language(), "en");
    test.key("escape");

    test.change(|app| app.apply_action(Action::TogglePin));
    assert!(crate::settings::Settings::read(dir.path()).unwrap().topmost);
    test.change(|app| app.apply_action(Action::ToggleLimit));
    assert_eq!(test.rate(), 0);
    test.change(|app| app.apply_action(Action::Step(-1000)));
    assert_eq!(test.rate(), 116_000);
    let game = dir.path().join("Game.exe");
    fs::copy(std::env::current_exe().unwrap(), &game).unwrap();
    test.change(|app| app.model.add_game(&game));
    test.click("Advanced");
    test.dialog("Game options");
    assert!(!test.read(|app| app.model.auto_generation()));
    test.click("Auto");
    assert!(test.read(|app| app.model.auto_generation()));
    let saved = Book::open(dir.path());
    assert!(saved.auto_frame_generation(&game));
    assert_eq!(saved.multiplier(&game), 1);
    test.click("2×");
    assert!(!test.read(|app| app.model.auto_generation()));
    let saved = Book::open(dir.path());
    assert!(!saved.auto_frame_generation(&game));
    assert_eq!(saved.multiplier(&game), 2);
    assert!(!test.read(|app| app.model.running()));
    test.click("Back");
    assert!(test.read(|app| app.model.panel == Panel::Setup));
    test.key("escape");
    test.change(|app| app.apply_action(Action::NextTarget(1)));
    assert!(test.read(|app| app.model.active.demo));
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn profile_chevron_attach_badge_and_saved_theme_are_clickable() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    test.resize(crate::WINDOW_SIZE);
    test.click("Game profiles, Orbit demo");
    assert!(test.read(|app| app.menu.is_some()));
    test.key("escape");
    test.click("Game profiles");
    assert!(test.read(|app| app.menu.is_some()));
    test.key("escape");
    assert!(test.read(|app| app.menu.is_none()));

    for (size, theme) in [
        (crate::WINDOW_SIZE, Theme::Dark),
        (crate::MIN_SIZE, Theme::Light),
        (crate::MIN_SIZE, Theme::ButterYellow),
    ] {
        test.resize(size);
        test.click("Theme");
        assert!(test.read(|app| app.menu.is_some()));
        test.click(theme.name());
        assert_eq!(test.read(|app| app.model.theme), theme);
        assert_eq!(Theme::load(dir.path()), theme);
        assert_eq!(test.control("ButterCap").role, Role::Image);
    }
    test.change(|app| app.model.running_games = vec![crate::running::Row::Target(0)]);
    test.click("Attach");
    assert!(test.read(|app| app.model.panel == Panel::Running));
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn dashboard_scales_without_overlapping_input_or_presets() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    for size in [
        crate::MIN_SIZE,
        [794., 700.],
        crate::WINDOW_SIZE,
        [1585., 992.],
    ] {
        test.resize(size);
        let layout = Layout::new(size[0], size[1]);
        assert!(layout.dial_x + layout.dial_size + 16. <= layout.x);
        let controls = Bounds::new(
            point(px(layout.x), px(layout.y)),
            gpui::size(px(layout.w), px(layout.h)),
        );
        for rate in [10_000, 59_940, 117_000, 999_999, 1_000_000] {
            test.change(|app| app.model.rate(rate));
            assert_eq!(
                test.read(|app| app.model.edit.clone()),
                buttercap_controller::format_rate(rate)
            );
            test.row(controls, &["Frame rate", "Decrease FPS", "Increase FPS"]);
            test.row(controls, &["30", "60", "90", "117", "120", "144"]);
        }
        for rate in PRESETS {
            test.click(&rate.to_string());
            assert_eq!(test.rate(), rate * 1000);
        }
    }
}
