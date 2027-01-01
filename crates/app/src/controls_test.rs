//! Drive the real egui widgets with an isolated input stream. This never
//! moves the Windows cursor, types into other apps, or opens a game.
use crate::{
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
    fn draw(&mut self, events: Vec<Event>) {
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
    test.app.model.save_options(None, 2);
    test.draw(vec![]);
    assert_eq!(Book::open(dir.path()).multiplier(&game), 2);
    test.click(593., 576.);
    assert!(test.app.model.panel == Panel::Setup);
    test.key(Key::Escape, Modifiers::NONE);
    test.app.apply_action(Action::NextTarget(1));
    assert!(test.app.model.active.demo);
}
