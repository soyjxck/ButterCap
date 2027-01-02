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

#[path = "integrations_test.rs"]
mod integrations;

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
fn incompatible_directx_shows_the_reason_without_claiming_an_active_limit() {
    use buttercap_ipc::{RuntimeReporter, RuntimeStatus};
    let dir = folder();
    let image = std::env::current_exe().unwrap();
    let pid = std::process::id();
    let mut test = Harness::new(dir.path());
    test.resize(crate::MIN_SIZE);
    let reporter = RuntimeReporter::new().unwrap();
    reporter.set(RuntimeStatus::DxgiIncompatible);
    let deadline = Instant::now() + Duration::from_secs(5);
    while test.read(|app| app.model.runtime_status(pid, &image))
        != Some(RuntimeStatus::DxgiIncompatible)
    {
        assert!(Instant::now() < deadline, "missing DirectX status");
        test.change(|app| {
            app.model.tick(false, false);
        });
        std::thread::sleep(Duration::from_millis(15));
    }
    test.change(|app| app.model.select_runtime(pid, &image));
    assert!(test.read(|app| {
        app.model.active.session.is_none()
            && !app.model.applied
            && !app.model.receiving
            && app.model.frames.samples.is_empty()
    }));
    assert_eq!(test.control("Game setup").role, Role::Button);
    let message = "ButterCap couldn’t verify the DirectX presentation layer.";
    assert_eq!(test.control(message).role, Role::Label);
    test.click("Game setup");
    let dialog = test.dialog("Game setup");
    assert!(test.control(message).bounds.is_contained_within(&dialog));
    let hint = test.control("If the game permits it, close it and try Play options → DXGI proxy.");
    assert!(hint.bounds.is_contained_within(&dialog));
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn two_connected_copies_ask_for_a_choice_wherever_a_status_is_shown() {
    use buttercap_ipc::RuntimeReporter;
    let dir = folder();
    let image = std::env::current_exe().unwrap();
    let mut test = Harness::new(dir.path());
    test.change(|app| {
        app.model.add_game(&image);
        app.model.close_panel();
    });
    let _first = RuntimeReporter::new().unwrap();
    let mut second = crate::state::start_game(&image, "connected");
    let copies = [std::process::id(), second.id()];
    let deadline = Instant::now() + Duration::from_secs(10);
    while !test.read(|app| {
        copies
            .iter()
            .all(|pid| app.model.runtime_status(*pid, &image).is_some())
    }) {
        assert!(Instant::now() < deadline, "missing test copies");
        test.change(|app| {
            app.model.tick(false, false);
        });
        std::thread::sleep(Duration::from_millis(15));
    }
    let question = "Several copies of this game are running. Choose one in Running games.";
    test.read(|app| {
        let model = &app.model;
        assert!(model.running() && model.active_runtime().is_none());
        assert_eq!(super::target::status(model).0, "Several copies");
        assert_eq!(model.active_detail(), "Choose one in Running games");
        let period = super::limit::period_text(model, model.profile());
        assert_eq!(period, "Saved limit  ·  No frames");
    });
    assert_eq!(test.control(question).role, Role::Label);
    test.click("Game setup");
    let dialog = test.dialog("Game setup");
    assert!(test.control(question).bounds.is_contained_within(&dialog));
    test.key("escape");

    // View picks one of them, and the dashboard returns to its own status.
    test.change(|app| app.model.select_runtime(copies[1], &image));
    test.control("Connected. Starting the graphics integration…");
    test.read(|app| {
        assert_eq!(super::target::status(&app.model).0, "Starting");
        let detail = app.model.active_detail();
        assert!(detail.contains(&copies[1].to_string()));
    });
    assert!(second.wait().unwrap().success());
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn a_failed_game_shortcut_is_explained_in_the_window() {
    const CHILD: &str = "BUTTERCAP_TEST_RUNNING_GAME";
    if std::env::var_os(CHILD).is_some() {
        let _ = std::io::Read::read(&mut std::io::stdin(), &mut [0]);
        return;
    }
    let dir = folder();
    let mut book = Book::open(dir.path());
    let mut game = |name: &str, mode| {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        book.select_game(&path).unwrap();
        book.set_launch_mode(&path, mode).unwrap();
        let id = book.shortcut_id(&path).unwrap();
        (path, id)
    };
    let (running, running_id) = game("one/Running.exe", LaunchMode::Integrated);
    let (launch, launch_id) = game("one/Launch.exe", LaunchMode::GodotLimit);
    let (blocked, blocked_id) = game("two/Blocked.exe", LaunchMode::Vulkan);
    fs::create_dir(dir.path().join("two/EasyAntiCheat")).unwrap();
    // A whole number is required, so this launch fails before it starts.
    let fraction = Profile {
        enabled: true,
        milli_fps: 59_940,
    };
    book.set(&launch, fraction).unwrap();
    book.save().unwrap();
    let mut test = Harness::new(dir.path());
    test.resize(crate::MIN_SIZE);
    let play = |test: &mut Harness, id: &str| {
        test.change(|app| {
            let error = app.model.play_shortcut(id).unwrap_err();
            app.model.shortcut_failed(Some(id), error);
        });
    };

    let mut child = std::process::Command::new(&running)
        .args(["--ignored", "a_failed_game_shortcut_is_explained"])
        .env(CHILD, "1")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    play(&mut test, &running_id);
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    let message =
        test.control("This game is already running. Choose Attach to apply its saved limit.");
    let dialog = test.dialog("Running games");
    assert!(message.bounds.is_contained_within(&dialog));
    assert_eq!(test.read(|app| app.model.active.path.clone()), running);
    test.key("escape");
    assert!(test.read(|app| app.model.setup_error.is_none()));

    play(&mut test, &launch_id);
    test.dialog("Game setup");
    assert_eq!(test.read(|app| app.model.active.path.clone()), launch);
    let reason = test.read(|app| app.model.setup_error.clone()).unwrap();
    assert!(reason.starts_with("Couldn’t launch."), "{reason}");

    play(&mut test, &blocked_id);
    test.dialog("Connection blocked");
    test.control("Possible match for Easy Anti-Cheat");
    assert_eq!(test.read(|app| app.model.active.path.clone()), blocked);
    test.click("Close");

    // No saved game matches a shortcut made for another launch method.
    play(&mut test, &"0".repeat(64));
    assert!(test.read(|app| app.model.panel == Panel::Main));
    let notice = test.read(|app| app.model.issue()).unwrap();
    assert!(notice.contains("Create a new game shortcut"), "{notice}");
    assert!(!test.read(|app| app.model.running()));
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn the_last_rate_is_not_shown_as_live_once_the_frames_stop() {
    use buttercap_ipc::{Client, FrameSource, RuntimeReporter, RuntimeStatus};
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let readings = |test: &mut Harness| {
        test.controls()
            .into_iter()
            .find(|c| c.label.contains("Longest"))
            .expect("the readings beside the graph")
            .label
    };
    let client = Client::new(0, FrameSource::DxgiInjection).unwrap();
    let wait = |test: &mut Harness, frames: bool, ready: &dyn Fn(&Controller) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !test.read(|app| ready(&app.model)) {
            assert!(Instant::now() < deadline, "the readings did not change");
            if frames {
                client.report(0, 20_000, 0);
            }
            test.change(|app| {
                app.model.tick(false, false);
            });
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    // After a pause the first report restarts the connection's clock, but
    // its interval spans the gap. FPS needs a complete interval after it.
    let has_reading = |model: &Controller| model.receiving && !model.frames.samples.is_empty();
    wait(&mut test, true, &has_reading);
    let live = readings(&mut test);
    assert!(live.contains("50.0 FPS") && !live.contains("Waiting"));
    wait(&mut test, false, &|model| !model.receiving);
    assert!(readings(&mut test).contains("50.0 FPS  ·  Waiting"));

    // The game still draws, but only frames that are not allowed to wait.
    let runtime = RuntimeReporter::new().unwrap();
    runtime.set(RuntimeStatus::NonBlocking);
    wait(&mut test, false, &|model| model.active_runtime().is_some());
    let quiet = readings(&mut test);
    assert!(quiet.contains("— FPS") && !quiet.contains("Waiting"));
    test.control("The game requested nonblocking frames. Pacing is paused.");
    test.read(|app| {
        let model = &app.model;
        assert_eq!(super::target::status(model).0, "No frames");
        let period = super::limit::period_text(model, model.profile());
        assert_eq!(period, "Saved limit  ·  No frames");
    });
    wait(&mut test, true, &has_reading);
    assert!(readings(&mut test).contains("50.0 FPS"));
    assert_eq!(test.read(|app| super::target::status(&app.model).0), "Live");
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn a_long_notice_wraps_between_the_limit_and_the_graph() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    for size in [crate::WINDOW_SIZE, crate::MIN_SIZE, [794., 700.]] {
        test.resize(size);
        let layout = Layout::new(size[0], size[1]);
        // Below the frame budget and above the graph, as wide as the presets.
        let room = Bounds::from_corners(
            point(px(layout.x), px(layout.y + layout.h * 0.89)),
            point(px(layout.x + layout.w), px(layout.split)),
        );
        let mut height = |text: &str| {
            test.change(|app| app.model.inform(text));
            let notice = test.control(text).bounds;
            assert!(
                notice.is_contained_within(&room.dilate(px(1.))),
                "{text:?} at {notice:?} leaves {room:?}"
            );
            notice.size.height
        };
        let line = height("Attached.");
        // Everything a player needs to know fits, whatever the game is called.
        let refused = "Windows denied access. The game may be running as administrator.";
        assert!(height(refused) <= line * 2.);
        let name = "The Extremely Long Adventures of Somebody-Win64-Shipping.exe";
        let notice = format!("{refused}\n{name}");
        assert_eq!(height(&notice), line * 2.);
        assert_eq!(height(&format!("{notice} {notice} {notice}")), line * 2.);
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn an_incomplete_folder_explains_why_it_cannot_update() {
    let dir = folder();
    for name in buttercap_controller::WINDOWS_FILES {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"fixture").unwrap();
    }
    let missing = dir.path().join("graphics/x64/ButterCapDxgiHook.dll");
    fs::remove_file(&missing).unwrap();
    let mut test = Harness::new(dir.path());
    test.resize(crate::MIN_SIZE);
    let offer = |app: &mut Desktop| {
        app.model.updates.offer("99.0.0");
        app.model.updates.poll();
        app.model.panel = Panel::Guide;
    };
    test.change(offer);
    let guide = test.dialog("Using ButterCap");
    let status = test
        .controls()
        .into_iter()
        .find(|item| item.label.contains("graphics/x64/ButterCapDxgiHook.dll"))
        .expect("the name of the missing file");
    assert!(status.label.ends_with("Extract the full ZIP to update."));
    assert!(status.bounds.is_contained_within(&guide));
    let action = test.control("Get full ZIP");
    assert!(action.bounds.is_contained_within(&guide));
    assert!(status.bounds.right() <= action.bounds.left());
    assert!(status.bounds.size.height > px(20.), "the reason is cut off");

    test.click("Get full ZIP");
    assert!(test.read(|app| app.model.panel == Panel::Guide));
    let url = test.cx.cx.platform().opened_url().unwrap();
    assert!(url.ends_with("/buttercap/releases/latest"));

    fs::write(&missing, b"fixture").unwrap();
    test.change(offer);
    test.control("Version 99.0.0 is ready. A backup will be kept.");
    test.control("Install & restart");
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn blocked_attachment_explains_the_match_until_dismissed() {
    let dir = folder();
    let path = dir.path().join("Game.exe");
    fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
    fs::create_dir(dir.path().join("EasyAntiCheat")).unwrap();
    let game = crate::running::Process {
        pid: 0,
        path,
        window: "Test game".into(),
        package: None,
        readable: true,
        redirected: false,
        game_layout: true,
    };
    let mut test = Harness::new(dir.path());
    test.resize(crate::MIN_SIZE);
    for theme in [Theme::ButterYellow, Theme::Dark, Theme::Light] {
        test.change(|app| {
            app.model.theme = theme;
            app.model.panel = Panel::Running;
            app.model.attach_process(&game);
        });
        let dialog = test.dialog("Connection blocked");
        let reason = test.control("Possible match for Easy Anti-Cheat");
        assert!(reason.bounds.is_contained_within(&dialog));
        let detail = test
            .controls()
            .into_iter()
            .find(|item| item.label.contains("game folder"))
            .expect("the source of the protection warning");
        assert!(detail.bounds.is_contained_within(&dialog));
        let close = test.control("Close");
        assert!(close.bounds.is_contained_within(&dialog));
        assert!(detail.bounds.bottom() <= close.bounds.top());
        assert!(
            test.read(|app| !app.model.attaching(game.pid) && !app.model.has_profile(&game.path))
        );
        if theme == Theme::Dark {
            test.key("escape");
        } else {
            test.click("Close");
        }
        assert!(test.read(|app| app.model.panel == Panel::Main));
    }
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

#[path = "ui/access_test.rs"]
mod access_test;
