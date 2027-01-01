//! Drive the real egui widgets with an isolated input stream. This never
//! moves the Windows cursor, types into other apps, or opens a game.
use crate::{
    i18n::{self, tr},
    state::{Controller, Panel},
    theme,
    ui::Desktop,
};
use buttercap_controller::{Book, LaunchMode, Profile};
use eframe::egui::{self, Color32, Context, Event, Key, Modifiers, PointerButton, RawInput, pos2};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

struct Harness {
    ctx: Context,
    app: Desktop,
    time: f64,
}
impl Harness {
    fn new(folder: PathBuf) -> Self {
        let ctx = Context::default();
        theme::configure(&ctx);
        let logo = ctx.load_texture(
            "test",
            egui::ColorImage::filled([2, 2], Color32::GOLD),
            Default::default(),
        );
        let app = Desktop::new(Controller::new(folder).unwrap(), logo);
        let mut test = Self { ctx, app, time: 0. };
        test.draw(vec![]);
        test.draw(vec![]);
        test
    }
    fn draw(&mut self, events: Vec<Event>) -> Vec<egui::epaint::ClippedShape> {
        self.time += 0.025;
        let raw = RawInput {
            screen_rect: Some(theme::rect(0., 0., 794., 700.)),
            time: Some(self.time),
            events,
            focused: true,
            ..Default::default()
        };
        let frame = self
            .ctx
            .run(raw, |ctx| self.app.draw(ctx, std::ptr::null_mut()));
        assert!(!frame.shapes.is_empty());
        frame.shapes
    }
    fn dialog(&mut self, title: &str) -> Dialog {
        // Allow egui to measure and centre the new modal before reading it.
        self.draw(vec![]);
        let mut shapes = self.draw(vec![]);
        let bounds = self
            .ctx
            .memory(|memory| memory.area_rect(egui::Id::new("ButterCap dialog")).unwrap());
        // A dashboard button behind the modal can share its translated title.
        let start = shapes.iter().rposition(|item| {
            matches!(&item.shape, egui::Shape::Text(text) if text.galley.text() == tr(title))
        }).unwrap_or_else(|| panic!("{} missing {title}", i18n::language()));
        let mut dialog = Dialog {
            bounds,
            shapes: shapes.split_off(start).into_iter(),
        };
        dialog.text(title);
        dialog
    }
    fn click(&mut self, x: f32, y: f32) {
        let pos = pos2(x, y);
        self.draw(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.draw(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.draw(vec![]);
    }
    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.draw(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
    }
    fn type_rate(&mut self, text: &str) {
        self.key(Key::L, Modifiers::CTRL);
        self.draw(vec![Event::Text(text.into())]);
    }
}

struct Dialog {
    bounds: egui::Rect,
    shapes: std::vec::IntoIter<egui::epaint::ClippedShape>,
}

impl Dialog {
    // Walk in paint order so repeated labels (e.g. Edit limit in the
    // guide and its shortcut row) refer to the right occurrence.
    fn text(&mut self, key: &str) -> egui::Rect {
        let code = i18n::language();
        let label = tr(key);
        for item in &mut self.shapes {
            let egui::Shape::Text(text) = item.shape else {
                continue;
            };
            // Arabic guide paragraphs contain explicit line breaks. Match the
            // complete translation, including when setup appends it as a note.
            if !text
                .galley
                .text()
                .strip_suffix(label)
                .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('\n'))
            {
                continue;
            }
            let ink = text.visual_bounding_rect();
            // Allow for glyph bearings and pixel rounding across system fonts.
            let visible = self.bounds.intersect(item.clip_rect).expand(2.);
            assert!(
                ink.is_positive() && visible.contains_rect(ink) && !text.galley.elided,
                "{code} clipped {key} at {ink:?} inside {visible:?}"
            );
            return ink;
        }
        panic!("{code} missing {key} in the dialog");
    }

    fn rows(&mut self, keys: &[&str]) -> f32 {
        let mut bottom = self.bounds.top();
        for key in keys {
            let row = self.text(key);
            assert!(
                row.top() >= bottom - 1.,
                "{} {key} at {row:?} overlaps the previous row ending at {bottom}",
                i18n::language()
            );
            bottom = row.bottom();
        }
        bottom
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn translated_dialogs_keep_help_and_controls_visible() {
    let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let mut test = Harness::new(dir.path().to_owned());
    let game = dir.path().join("Game.exe");
    fs::copy(std::env::current_exe().unwrap(), &game).unwrap();
    test.app.model.add_game(&game);
    assert!(i18n::LANGUAGES.len() >= 32);
    for &(code, _) in i18n::LANGUAGES.iter() {
        test.app.model.settings.language = code.into();
        i18n::set(code);
        theme::configure(&test.ctx);
        test.app.model.setup_game();
        // Both modes have a two-part help paragraph. Its full bounds must
        // clear the limit summary, even when either part wraps.
        for (mode, note, hint) in [
            (
                LaunchMode::DxgiInjection,
                "Use only trusted offline games that allow in-process hooks and have no anti-cheat.",
                "For a custom rate, edit the number on the dashboard.",
            ),
            (
                LaunchMode::GodotLimit,
                "Changes apply at launch only. No live control or frame data.",
                "Choose a limit for the next launch.",
            ),
        ] {
            test.app.model.choose_mode(mode);
            test.dialog("Game setup").rows(&[
                note,
                &format!("{}   ·   {}", tr("Frame limit"), tr("Off")),
                "Use only in permitted offline games without anti-cheat.",
                hint,
                "Advanced",
            ]);
        }

        test.app.model.panel = Panel::Guide;
        let mut guide = test.dialog("Using ButterCap");
        let bottom = guide.rows(&[
            "Running games",
            "Choose Attach, then an offline game. ButterCap applies its saved limit. Detach affects only this session.",
            "Edit limit",
            "When Live, pick a preset or enter 10–1000 FPS with up to 3 decimals. Turn the limit off or close ButterCap to remove it.",
            "Frame times",
            "Use the demo arrow to pick Direct3D 11 or OpenGL. Space pauses Orbit. Esc exits. Freeze the graph and hover to see CPU and wait times.",
        ]);
        let mut right = guide.bounds.left();
        for (key, action) in [
            ("Ctrl+R", "Attach"),
            ("Ctrl+O", "Add game"),
            ("Ctrl+L", "Edit limit"),
            ("Ctrl+S", "Export CSV"),
        ] {
            let cap = guide.text(key);
            let label = guide.text(action);
            assert!(
                cap.top() >= bottom - 1. && label.top() >= cap.bottom() - 1.,
                "{code} {key} overlaps guide text"
            );
            assert!(
                label.left() >= right - 1.,
                "{code} {key} overlaps the previous shortcut"
            );
            right = label.right();
        }

        test.app.model.open_options();
        let mut options = test.dialog("Game options");
        let auto = options.text("Auto");
        let double = options.text("2×");
        assert!(!auto.intersects(double), "{code} overlapping multipliers");
        test.click(auto.center().x, auto.center().y);
        assert!(test.app.model.auto_generation(), "{code} Auto");
        let mut options = test.dialog("Game options");
        let double = options.text("2×").center();
        options.rows(&[
            "Automatically use 2× when the NVIDIA profile enables Smooth Motion for this renderer.",
            "Match the game's output multiplier. SDK reports take priority. Graph and CSV show base frames.",
            "Create game shortcut",
            "Start this saved profile from a shortcut with its selected launch mode.",
        ]);
        test.click(double.x, double.y);
        assert!(!test.app.model.auto_generation(), "{code} manual mode");
        assert_eq!(test.app.model.manual_multiplier(), 2, "{code}");
        assert!(!test.app.model.running());
    }
    i18n::set("en");
}

#[test]
#[ignore = "Uses the local ButterCap endpoint. Run cargo xtask test with the desktop closed."]
fn dashboard_pointer_keyboard_and_persistence() {
    let folder = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join("cases")
        .join(format!(
            "dashboard-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&folder).unwrap();
    let mut test = Harness::new(folder.clone());
    assert_eq!(test.app.model.profile().request(), 117_000);
    test.click(92., 676.);
    assert!(test.app.model.panel == Panel::Main);
    test.click(92., 676.);
    assert!(test.app.model.panel == Panel::Running);
    test.key(Key::Escape, Modifiers::NONE);
    assert!(test.app.model.panel == Panel::Main);
    test.time += 0.5;
    test.click(724., 187.);
    assert_eq!(test.app.model.profile().request(), 0);
    test.click(411., 246.);
    assert_eq!(test.app.model.profile().request(), 60_000);
    test.click(258., 247.);
    assert_eq!(test.app.model.profile().request(), 61_000);
    test.click(70., 247.);
    assert_eq!(test.app.model.profile().request(), 60_000);
    test.type_rate("59,94");
    assert_eq!(test.app.model.edit, "59,94");
    test.key(Key::Enter, Modifiers::NONE);
    assert_eq!(test.app.model.profile().request(), 59_940);
    test.type_rate("144");
    test.key(Key::Escape, Modifiers::NONE);
    assert_eq!(test.app.model.profile().request(), 59_940);
    assert_eq!(test.app.model.edit, "59.94");
    test.type_rate("1000.001");
    test.key(Key::Enter, Modifiers::NONE);
    assert_eq!(test.app.model.profile().request(), 59_940);
    test.key(Key::F1, Modifiers::NONE);
    assert!(test.app.model.panel == Panel::Guide);
    test.key(Key::Escape, Modifiers::NONE);
    assert!(test.app.model.panel == Panel::Main);
    test.click(724., 187.);
    assert_eq!(test.app.model.profile().request(), 0);
    assert!(!test.app.model.orbit_gl());
    test.click(603., 107.);
    assert!(egui::Popup::is_any_open(&test.ctx));
    test.click(650., 201.);
    assert!(test.app.model.orbit_gl());
    assert!(test.app.model.demo.is_none());
    // Use our own test image only as PE input. Selecting it must never launch it.
    let fixture = folder.join("LocalGame.exe");
    fs::copy(std::env::current_exe().unwrap(), &fixture).unwrap();
    test.app.model.add_game(&fixture);
    let summary = test.app.model.active.location();
    assert!(summary.ends_with("LocalGame.exe") && summary.contains('…'));
    test.draw(vec![]);
    assert!(test.app.model.panel == Panel::Setup);
    test.draw(vec![]);
    assert!(!test.app.model.running());
    assert_eq!(test.app.model.mode(), LaunchMode::Vulkan);
    // Within the game dialog, switch methods without ever pressing Launch.
    // The isolated test folder deliberately omits the Vulkan package.
    test.click(500., 235.);
    assert_eq!(test.app.model.mode(), LaunchMode::Integrated);
    assert!(test.app.model.setup_error.is_none());
    assert!(!test.app.model.running());
    test.click(600., 235.);
    assert_eq!(test.app.model.mode(), LaunchMode::GodotLimit);
    assert!(test.app.model.setup_error.is_none());
    test.click(246., 421.);
    assert_eq!(test.app.model.profile().request(), 30_000);
    test.click(615., 421.);
    assert_eq!(test.app.model.profile().request(), 144_000);
    test.click(529., 281.);
    assert_eq!(test.app.model.mode(), LaunchMode::UnrealLimit);
    test.click(190., 235.);
    assert_eq!(test.app.model.mode(), LaunchMode::UnrealVulkan);
    test.click(326., 281.);
    assert_eq!(test.app.model.mode(), LaunchMode::UnityVulkan);
    assert!(test.app.model.setup_error.is_some());
    test.click(470., 421.);
    assert_eq!(test.app.model.profile().request(), 117_000);
    test.click(194., 421.);
    assert_eq!(test.app.model.profile().request(), 0);
    assert!(!test.app.model.running());
    test.key(Key::Escape, Modifiers::NONE);
    assert!(test.app.model.panel == Panel::Main);
    assert!(test.app.model.launch_game().is_none());
    assert_eq!(test.app.model.profile().request(), 0);
    assert_eq!(test.app.model.edit, "117");
    test.type_rate("117");
    test.key(Key::Enter, Modifiers::NONE);
    assert_eq!(test.app.model.profile().request(), 117_000);
    test.click(175., 107.);
    assert!(egui::Popup::is_any_open(&test.ctx));
    test.click(163., 170.);
    assert!(test.app.model.active.demo);
    assert_eq!(test.app.model.profile().request(), 0);
    drop(test);
    let saved = Book::open(&folder);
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
    let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let mut test = Harness::new(dir.path().to_owned());
    test.click(290., 28.);
    assert!(test.app.model.panel == Panel::Settings);
    test.key(Key::Escape, Modifiers::NONE);
    test.key(Key::Comma, Modifiers::CTRL);
    assert!(test.app.model.panel == Panel::Settings);
    test.key(Key::Escape, Modifiers::NONE);
    test.app.apply_action(Action::TogglePin);
    assert!(crate::settings::Settings::read(dir.path()).unwrap().topmost);
    test.app.apply_action(Action::ToggleLimit);
    assert_eq!(test.app.model.profile().request(), 0);
    test.app.apply_action(Action::Step(-1000));
    assert_eq!(test.app.model.profile().request(), 116_000);
    let game = dir.path().join("Game.exe");
    fs::copy(std::env::current_exe().unwrap(), &game).unwrap();
    test.app.model.add_game(&game);
    test.draw(vec![]);
    test.draw(vec![]);
    test.click(280., 576.);
    assert!(test.app.model.panel == Panel::Options);
    assert!(!test.app.model.auto_generation());
    let auto = test.dialog("Game options").text("Auto").center();
    test.click(auto.x, auto.y);
    assert!(test.app.model.auto_generation());
    let saved = Book::open(dir.path());
    assert!(saved.auto_frame_generation(&game));
    assert_eq!(saved.multiplier(&game), 1);
    let double = test.dialog("Game options").text("2×").center();
    test.click(double.x, double.y);
    assert!(!test.app.model.auto_generation());
    let saved = Book::open(dir.path());
    assert!(!saved.auto_frame_generation(&game));
    assert_eq!(saved.multiplier(&game), 2);
    assert!(!test.app.model.running());
    test.click(593., 576.);
    assert!(test.app.model.panel == Panel::Setup);
    test.key(Key::Escape, Modifiers::NONE);
    test.app.apply_action(Action::NextTarget(1));
    assert!(test.app.model.active.demo);
}
