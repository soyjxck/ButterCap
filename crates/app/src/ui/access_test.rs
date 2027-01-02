//! Keyboard focus and the names that Windows passes to a screen reader.
use super::*;
use crate::{
    running::{Process, Row},
    ui::{Menu, every_tick},
};
use accesskit_consumer::{NodeRef, Tree, common_filter};
use gpui::{
    ClipboardItem, ClipboardKind, Context, Empty, IntoElement, KeyDownEvent, Keystroke,
    PlatformInput, Render, Window,
};
use std::{cell::Cell, path::PathBuf, rc::Rc};

fn process(pid: u32, path: &Path, window: &str) -> Process {
    Process {
        pid,
        path: path.to_owned(),
        window: window.into(),
        package: None,
        readable: true,
        redirected: false,
        game_layout: false,
    }
}

fn executable(folder: &Path, name: &str) -> PathBuf {
    let path = folder.join(name);
    fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
    path
}

/// The role and the name that UI Automation returns for an element.
type Element = (Role, String);

fn element(node: &NodeRef) -> Element {
    // The same rule as accesskit_windows: a label is named by its value.
    let name = if node.label_comes_from_value() {
        node.value()
    } else {
        node.label()
    };
    (node.role(), name.unwrap_or_default())
}

impl Harness {
    fn windows_tree<R>(&mut self, read: impl FnOnce(&Tree) -> R) -> R {
        self.cx.update(|window, cx| {
            window.draw(cx);
            let update = window.last_a11y_tree_update().unwrap().clone();
            read(&Tree::new(update, true))
        })
    }

    fn elements(&mut self) -> Vec<Element> {
        fn visit(node: NodeRef, found: &mut Vec<Element>) {
            for child in node.filtered_children(common_filter) {
                found.push(element(&child));
                visit(child, found);
            }
        }
        self.windows_tree(|tree| {
            let mut found = Vec::new();
            visit(tree.state().root(), &mut found);
            found
        })
    }

    fn focus(&mut self) -> Element {
        self.windows_tree(|tree| element(&tree.state().focus().expect("a focused element")))
    }

    #[track_caller]
    fn reads(&mut self, role: Role, text: &str) {
        let elements = self.elements();
        assert!(
            elements.contains(&(role, text.into())),
            "missing {role:?} {text:?} in {elements:?}"
        );
    }

    fn focus_id(&mut self) -> u64 {
        self.cx.update(|window, cx| {
            window.draw(cx);
            window.last_a11y_tree_update().unwrap().focus.0
        })
    }

    /// Like in the real app, leaving the number field then applies it.
    fn activate(&mut self) {
        self.cx.update(|window, _| window.activate_window());
        self.cx.run_until_parked_with_frame();
    }

    fn open(&mut self, panel: Panel) {
        self.change(|app| {
            app.model.close_panel();
            match panel {
                Panel::Setup => app.model.setup_game(),
                Panel::Options => app.model.open_options(),
                _ => app.model.panel = panel,
            }
        });
    }

    /// Press Tab until the last control with this name has focus.
    #[track_caller]
    fn tab_to(&mut self, name: &str) {
        for _ in 0..60 {
            self.key("tab");
            if self.control(name).focused {
                return;
            }
        }
        panic!("Tab never reached {name}");
    }

    fn presses(&mut self, key: Keystroke) -> bool {
        let event = KeyDownEvent {
            keystroke: key,
            is_held: false,
            prefer_character_input: false,
        };
        self.cx
            .update(|window, cx| window.dispatch_event(PlatformInput::KeyDown(event), cx))
            .propagate
    }
}

#[test]
fn update_loop_outlives_a_busy_app_and_ends_with_its_view() {
    struct View;
    impl Render for View {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Empty
        }
    }
    let mut cx = TestAppContext::single();
    let ticks = Rc::new(Cell::new(0));
    let count = ticks.clone();
    let window = cx.add_window(move |window, cx| {
        every_tick(window, cx, move |_, _, _| count.set(count.get() + 1));
        View
    });
    let step = crate::ui::TICK;
    cx.run_until_parked();
    cx.advance_clock(step);
    assert_eq!(ticks.get(), 1);

    // A system dialog inside a click handler keeps the app borrowed while its
    // own message loop wakes every other task on this thread.
    let driver = cx.driver().clone();
    cx.update(|_| driver.advance_clock(3 * step));
    assert_eq!(ticks.get(), 1, "the app was not busy");
    cx.advance_clock(step);
    assert_eq!(ticks.get(), 2, "the loop ended while the app was busy");

    window
        .update(&mut cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.advance_clock(3 * step);
    assert_eq!(ticks.get(), 2);
    assert_eq!(Rc::strong_count(&ticks), 1, "the loop outlived its view");
    cx.quit();
    cx.run_until_parked();
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn games_are_noticed_while_the_number_field_waits_in_the_background() {
    use buttercap_ipc::{Client, FrameSource};
    let dir = folder();
    let mut test = Harness::new(dir.path());
    test.activate();
    let connected = |test: &mut Harness| {
        test.window
            .update(&mut test.cx.cx, |app, window, cx| app.tick(window, cx))
            .unwrap();
        test.cx.run_until_parked_with_frame();
        test.read(|app| app.model.targets.iter().any(|t| t.session.is_some()))
    };
    for menu in [None, Some(Menu::Themes)] {
        if menu.is_none() {
            test.type_rate("75");
        } else {
            test.change(|app| app.menu = menu);
        }
        let client = Client::new(0, FrameSource::Direct3D11Dll).unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(900) {
            assert!(!connected(&mut test), "the edit was interrupted");
            std::thread::sleep(Duration::from_millis(15));
        }
        test.cx.deactivate_window();
        test.cx.run_until_parked_with_frame();
        assert_eq!(test.rate(), 75_000);
        let start = Instant::now();
        while !connected(&mut test) {
            assert!(start.elapsed() < Duration::from_secs(5), "missed the game");
            std::thread::sleep(Duration::from_millis(15));
        }
        drop(client);
        while connected(&mut test) {
            assert!(start.elapsed() < Duration::from_secs(5), "missed the exit");
            std::thread::sleep(Duration::from_millis(15));
        }
        test.change(|app| app.model.select(0));
        test.activate();
        test.key("escape");
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn keyboard_keeps_working_when_the_focused_control_disappears() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let game = executable(dir.path(), "Racer.exe");
    test.change(|app| {
        app.model.add_game(&game);
        app.model.close_panel();
        app.model.running_games = vec![Row::Process(process(0, &game, "Racer"))];
    });
    // The same button that disappears once an attachment starts.
    test.tab_to("Attach");
    test.change(|app| app.model.running_games.clear());
    test.key("ctrl-r");
    assert_eq!(test.focus(), (Role::Dialog, "Running games".into()));
    test.key("escape");

    // A button in the list stays focused while it can't be used.
    for readable in [true, false] {
        test.change(|app| {
            let mut app_row = process(0, &game, "Racer");
            app_row.readable = readable;
            app.model.running_games = vec![Row::Process(app_row)];
            app.model.panel = Panel::Running;
        });
        if readable {
            test.key("tab tab");
        }
        assert_eq!(
            test.focus(),
            (
                Role::Button,
                "Attach, Racer, Racer.exe  ·  PID 0".to_owned()
            )
        );
    }
    test.key("escape");

    // Inside a panel, stay in that panel.
    test.open(Panel::Setup);
    test.change(|app| app.model.setup_error = Some("Test error".into()));
    test.tab_to("Check again");
    test.change(|app| app.model.setup_error = None);
    assert_eq!(test.focus(), (Role::Dialog, "Game setup".into()));
    test.key("tab");
    assert!(test.control("Close panel").focused);

    test.key("escape");
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn closing_a_panel_returns_to_the_control_that_opened_it() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let game = executable(dir.path(), "Racer.exe");
    test.change(|app| {
        app.model.add_game(&game);
        app.model.close_panel();
    });
    for (opener, key, role) in [
        ("Settings", "enter", Role::Dialog),
        ("Settings", "f1", Role::Dialog),
        ("Add game", "enter", Role::Dialog),
        ("Theme", "enter", Role::Menu),
    ] {
        test.tab_to(opener);
        test.key(key);
        assert_eq!(test.focus().0, role, "{opener} {key}");
        if opener != "Add game" {
            test.key("tab tab");
        }
        test.key("escape");
        assert!(test.control(opener).focused, "{opener} {key}");
    }

    // The same applies to what a panel opens itself.
    test.open(Panel::Settings);
    test.tab_to("Language · English");
    test.key("enter");
    assert_eq!(test.focus(), (Role::Menu, "Language".into()));
    test.key("tab enter");
    assert!(test.control("Language · English").focused);
    test.key("escape");
    test.open(Panel::Options);
    test.tab_to("Choose launcher");
    test.key("enter");
    assert!(test.read(|app| app.model.picker.is_some()));
    test.key("escape");
    assert!(test.control("Choose launcher").focused);
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn limit_switch_changes_what_it_showed_when_pressed() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    test.activate();
    let limit = |test: &Harness| test.read(|app| app.model.profile());
    test.click("Toggle limit");
    assert!(!limit(&test).enabled);
    let switch = test.control("Toggle limit").bounds.center();
    for (rate, tap, enabled) in [
        ("75", false, true),
        ("80", false, false),
        ("90", true, true),
        ("95", true, false),
        ("100", false, true),
    ] {
        test.type_rate(rate);
        if tap {
            // A touchpad can send both halves before the next frame.
            let press = MouseDownEvent {
                position: switch,
                click_count: 1,
                ..Default::default()
            };
            let release = MouseUpEvent {
                position: switch,
                click_count: 1,
                ..Default::default()
            };
            test.cx.update(|window, cx| {
                window.dispatch_event(PlatformInput::MouseDown(press), cx);
                window.dispatch_event(PlatformInput::MouseUp(release), cx);
            });
            test.cx.run_until_parked_with_frame();
        } else {
            test.click("Toggle limit");
        }
        assert_eq!(
            limit(&test),
            Profile {
                milli_fps: rate.parse::<u32>().unwrap() * 1000,
                enabled
            }
        );
    }

    // A press that is dragged off the switch is not a click. The next use
    // from the keyboard starts from what the switch shows then.
    let outside = point(px(20.), px(300.));
    let none = Modifiers::default();
    test.cx.simulate_mouse_move(switch, None, none);
    test.cx.simulate_mouse_down(switch, MouseButton::Left, none);
    test.cx
        .simulate_mouse_move(outside, Some(MouseButton::Left), none);
    test.cx.simulate_mouse_up(outside, MouseButton::Left, none);
    assert!(limit(&test).enabled);
    test.change(|app| app.apply_action(crate::shell::Action::ToggleLimit));
    assert!(!limit(&test).enabled);
    test.tab_to("Toggle limit");
    test.key("enter");
    assert!(limit(&test).enabled);
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn tab_wraps_both_ways_inside_every_panel_and_menu() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let game = executable(dir.path(), "Racer.exe");
    test.change(|app| {
        app.model.add_game(&game);
        app.model.close_panel();
        app.model.running_games = (1..9)
            .map(|pid| Row::Other(process(pid, &game, "App")))
            .collect();
    });
    let round = |name: &str, test: &mut Harness| {
        let start = test.focus_id();
        let mut stops = Vec::new();
        loop {
            test.key("tab");
            let id = test.focus_id();
            assert_ne!(id, start, "{name} lost its focus after {}", stops.len());
            if stops.first() == Some(&id) {
                break;
            }
            stops.push(id);
        }
        // Back from the first control, then from a panel that just opened.
        for expected in stops.iter().rev().chain(stops.last()) {
            test.key("shift-tab");
            assert_eq!(test.focus_id(), *expected, "{name} going back");
        }
        stops.len()
    };
    for panel in [
        Panel::Setup,
        Panel::Options,
        Panel::Settings,
        Panel::Guide,
        Panel::Running,
    ] {
        test.open(panel);
        let (_, name) = test.focus();
        assert!(round(&name, &mut test) > 1, "{name}");
        test.open(Panel::Main);
        test.open(panel);
        test.key("shift-tab");
        assert!(!test.control("Close panel").focused, "{name}");
        assert_ne!(test.focus().0, Role::Dialog, "{name}");
        test.key("escape");
    }
    test.open(Panel::Settings);
    test.change(|app| app.language_open = true);
    assert_eq!(round("Language", &mut test), i18n::LANGUAGES.len());
    test.key("escape escape");
    for menu in [Menu::Themes, Menu::Profiles, Menu::Targets, Menu::Renderer] {
        test.change(|app| app.menu = Some(menu));
        let (role, name) = test.focus();
        assert_eq!(role, Role::Menu, "{name}");
        assert!(round(&name, &mut test) > 1, "{name}");
        test.key("escape");
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn lists_scroll_to_the_focused_row() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    test.resize(crate::MIN_SIZE);
    let game = executable(dir.path(), "Racer.exe");
    // Between the title and the actions of the panel.
    test.change(|app| {
        app.model.running_games = (1..20)
            .map(|pid| Row::Other(process(pid, &game, &format!("App {pid}"))))
            .collect();
        app.model.panel = Panel::Running;
    });
    let title = test.control("Close panel").bounds.bottom();
    let actions = test.control("Add game").bounds.top();
    let check = |test: &mut Harness, top: Pixels, bottom: Pixels, prefix: &str| {
        let mut rows = std::collections::HashSet::new();
        for key in ["tab", "shift-tab"] {
            for _ in 0..40 {
                test.key(key);
                let row = test.controls().into_iter().find(|c| c.focused).unwrap();
                if row.label.starts_with(prefix) && row.role != Role::Dialog {
                    assert!(
                        row.bounds.top() >= top && row.bounds.bottom() <= bottom,
                        "{} is out of view at {:?}",
                        row.label,
                        row.bounds
                    );
                    rows.insert(row.label);
                }
            }
        }
        rows.len()
    };
    assert_eq!(check(&mut test, title, actions, "Attach, App"), 19);
    test.key("escape");

    let menu = |test: &mut Harness| {
        let mut controls = test.controls().into_iter();
        let menu = controls.find(|c| c.role == Role::Menu).expect("a menu");
        (menu.bounds.top(), menu.bounds.bottom())
    };
    test.change(|app| {
        let profile = |n| crate::state::Target {
            path: format!(r"F:\Profile {n}.exe").into(),
            session: None,
            demo: false,
        };
        app.model.targets.extend((1..20).map(profile));
        app.menu = Some(Menu::Profiles);
    });
    let (top, bottom) = menu(&mut test);
    assert_eq!(check(&mut test, top, bottom, "Profile "), 19);
    test.key("escape");
    test.open(Panel::Settings);
    test.change(|app| app.language_open = true);
    let (top, bottom) = menu(&mut test);
    assert_eq!(check(&mut test, top, bottom, ""), i18n::LANGUAGES.len());
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn copying_nothing_keeps_the_clipboard() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    for (keys, expected, field) in [
        ("end ctrl-c", "keep", "117"),
        ("end ctrl-x", "keep", "117"),
        ("ctrl-c", "117", "117"),
        ("ctrl-x", "117", ""),
    ] {
        test.cx.cx.update(|cx| {
            cx.write_clipboard(
                ClipboardKind::Standard,
                ClipboardItem::new_string("keep".into()),
            )
        });
        test.key("ctrl-l");
        test.key(keys);
        let copied = test
            .cx
            .cx
            .update(|cx| cx.read_clipboard(ClipboardKind::Standard))
            .and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some(expected), "after {keys}");
        assert_eq!(test.read(|app| app.model.edit.clone()), field);
        test.key("escape");
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn window_keys_reach_windows_from_every_text_field() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let alt = |key: &str, text: Option<&str>| Keystroke {
        modifiers: Modifiers::alt(),
        key: key.into(),
        key_char: text.map(Into::into),
    };
    for (name, key) in [("number field", "ctrl-l"), ("file picker", "ctrl-o")] {
        test.key(key);
        assert!(test.presses(alt("f4", None)), "Alt+F4 in the {name}");
        assert!(
            test.presses(alt("space", Some(" "))),
            "Alt+Space in the {name}"
        );
        assert!(!test.presses(Keystroke::parse("5").unwrap()), "{name}");
        test.key("escape");
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn windows_receives_every_status_and_warning() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let game = executable(dir.path(), "Racer.exe");
    test.change(|app| {
        app.model.add_game(&game);
        app.model.close_panel();
        app.model.rate(60_000);
    });
    let detail = test.read(|app| app.model.active_detail());
    test.reads(Role::Label, &format!("Idle, {detail}"));
    test.reads(Role::Label, "16.67 ms per frame");
    test.reads(Role::Label, "Target 16.67 ms");
    test.reads(
        Role::Label,
        "Launch from Play options to see live frame times.",
    );
    test.type_rate("5");
    test.key("enter");
    test.reads(
        Role::Label,
        "Unchanged. Enter 10–1000 FPS with up to three decimal places.",
    );

    for (panel, title) in [
        (Panel::Setup, "Game setup"),
        (Panel::Options, "Game options"),
        (Panel::Settings, "Settings"),
        (Panel::Guide, "Using ButterCap"),
        (Panel::Running, "Running games"),
    ] {
        test.open(panel);
        assert_eq!(test.focus(), (Role::Dialog, title.into()));
        for (role, name) in test.elements() {
            assert!(!name.trim().is_empty(), "{title} has an unnamed {role:?}");
        }
    }
    test.reads(
        Role::Label,
        "Use only trusted offline games that allow in-process hooks and have no anti-cheat.",
    );
    test.open(Panel::Guide);
    test.reads(Role::Label, "GitHub Releases");
    test.open(Panel::Settings);
    test.change(|app| app.model.settings_message = Some("Cannot change startup.".into()));
    test.reads(Role::Label, "Cannot change startup.");
    test.open(Panel::Setup);
    test.change(|app| app.model.setup_error = Some("Couldn’t launch.".into()));
    test.reads(Role::Label, "Couldn’t launch.");
    test.key("escape");

    // The file browser keeps the keyboard, so it points at the chosen file.
    test.change(|app| app.model.choose_game_in(Some(dir.path())));
    assert_eq!(test.focus(), (Role::Dialog, "Add game".into()));
    test.key("down");
    assert_eq!(test.focus(), (Role::Button, "Racer.exe".into()));
    test.cx.simulate_input("missing.exe");
    test.key("enter");
    test.reads(Role::Label, "Choose the game’s local 32-bit or 64-bit EXE.");
    test.key("escape");

    fs::create_dir(dir.path().join("EasyAntiCheat")).unwrap();
    test.change(|app| app.model.attach_process(&process(0, &game, "Racer")));
    assert_eq!(test.focus(), (Role::Dialog, "Connection blocked".into()));
    let summary = "Possible match for Easy Anti-Cheat";
    test.reads(Role::Label, summary);
    let about = test.windows_tree(|tree| tree.state().focus().unwrap().description());
    assert!(about.unwrap().starts_with(summary));
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn starting_demo_does_not_ask_to_start_the_demo() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    test.reads(Role::Label, "Idle, Direct3D 11");
    test.reads(Role::Label, "Start the demo to see live frame times.");
    // Any child of ours stands in for Orbit before its first report.
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    test.change(|app| app.model.demo = Some(child));
    test.reads(Role::Label, "Starting, Direct3D 11");
    test.reads(Role::Label, "Waiting for the next frame…");
    test.change(|app| app.model.stopping = true);
    test.reads(Role::Label, "Idle, Direct3D 11");
    let child = test
        .window
        .update(&mut test.cx.cx, |app, _, _| app.model.demo.take());
    child.unwrap().unwrap().wait().unwrap();
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn choices_tell_windows_which_one_is_selected() {
    use gpui::Toggled;
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let state = |test: &mut Harness, name: &str| {
        test.windows_tree(|tree| {
            fn find<'a>(node: NodeRef<'a>, name: &str) -> Option<NodeRef<'a>> {
                node.filtered_children(common_filter).find_map(|child| {
                    (child.label().as_deref() == Some(name))
                        .then_some(child)
                        .or_else(|| find(child, name))
                })
            }
            let node = find(tree.state().root(), name).expect("a named control");
            (node.role(), node.toggled(), node.is_disabled())
        })
    };
    assert_eq!(
        state(&mut test, "117"),
        (Role::RadioButton, Some(Toggled::True), false)
    );
    assert_eq!(
        state(&mut test, "60"),
        (Role::RadioButton, Some(Toggled::False), false)
    );
    test.click("60");
    assert_eq!(state(&mut test, "60").1, Some(Toggled::True));
    assert!(state(&mut test, "Export CSV").2, "there is nothing to save");
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn other_apps_are_listed_apart_and_ask_before_attaching() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let game = executable(dir.path(), "Racer.exe");
    let mail = executable(dir.path(), "Mail.exe");
    // This marker stops every attachment in the test before it reaches a process.
    fs::create_dir(dir.path().join("EasyAntiCheat")).unwrap();
    let rows = || {
        vec![
            Row::Other(process(2, &mail, "Inbox")),
            Row::Process(process(1, &game, "Racer Deluxe")),
        ]
    };
    test.change(|app| {
        app.model.running_games = rows();
        app.model.panel = Panel::Running;
    });
    let names: Vec<_> = test
        .elements()
        .into_iter()
        .filter(|(role, name)| {
            matches!(role, Role::ListItem | Role::Button) && name.contains("PID")
                || name == "Other apps"
        })
        .collect();
    assert_eq!(
        names,
        [
            (
                Role::ListItem,
                "Racer Deluxe, Racer.exe  ·  PID 1, Ready to attach".to_owned()
            ),
            (
                Role::Button,
                "Attach, Racer Deluxe, Racer.exe  ·  PID 1".to_owned()
            ),
            (Role::Label, "Other apps".to_owned()),
            (Role::ListItem, "Inbox, Mail.exe  ·  PID 2".to_owned()),
            (Role::Button, "Attach, Inbox, Mail.exe  ·  PID 2".to_owned()),
        ]
    );
    // The number on the title bar button counts the game only.
    let badge = test.windows_tree(|tree| {
        let root = tree.state().root();
        root.filtered_children(common_filter)
            .find(|node| node.label().as_deref() == Some("Attach"))
            .and_then(|node| node.description())
    });
    assert_eq!(badge.as_deref(), Some("Running games: 1"));

    let attach = "Attach, Inbox, Mail.exe  ·  PID 2";
    let unchanged =
        |test: &Harness| test.read(|app| !app.model.attaching(2) && !app.model.has_profile(&mail));
    for leave in ["Back", "escape", "outside"] {
        test.click(attach);
        assert_eq!(test.focus(), (Role::Dialog, "Attach to this app?".into()));
        test.reads(Role::Label, "Inbox");
        test.reads(Role::Label, "Mail.exe  ·  PID 2");
        match leave {
            "Back" => test.click("Back"),
            "escape" => test.key("escape"),
            _ => test.click_at(point(px(12.), px(350.))),
        }
        assert!(unchanged(&test), "attached after {leave}");
        assert_eq!(test.focus(), (Role::Button, attach.into()), "after {leave}");
    }
    // The app can close while the question is open.
    test.click(attach);
    test.change(|app| app.model.running_games.clear());
    test.key("escape");
    assert_eq!(test.focus(), (Role::Dialog, "Running games".into()));
    test.change(|app| app.model.running_games = rows());
    test.click(attach);
    test.click("Close panel");
    assert!(unchanged(&test) && test.read(|app| app.model.panel == Panel::Main));

    // Yes runs the normal checks. A game starts them without a question.
    for (button, confirm) in [
        (attach, Some("Attach, Inbox")),
        ("Attach, Racer Deluxe, Racer.exe  ·  PID 1", None),
    ] {
        test.change(|app| {
            app.model.running_games = rows();
            app.model.panel = Panel::Running;
        });
        test.click(button);
        if let Some(confirm) = confirm {
            assert!(unchanged(&test));
            test.click(confirm);
        }
        assert_eq!(test.focus(), (Role::Dialog, "Connection blocked".into()));
        test.key("escape");
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn long_hints_wrap_inside_the_graph() {
    let dir = folder();
    let mut test = Harness::new(dir.path());
    let game = executable(dir.path(), "Racer.exe");
    test.change(|app| {
        app.model.add_game(&game);
        app.model.close_panel();
    });
    for size in [crate::MIN_SIZE, crate::WINDOW_SIZE] {
        test.resize(size);
        for code in ["en", "de", "ru"] {
            i18n::set(code);
            test.change(|_| {});
            let hint = test.control("Launch from Play options to see live frame times.");
            assert!(
                hint.bounds.right() <= px(size[0] - 16.) && hint.bounds.bottom() < px(size[1]),
                "{code} at {size:?}: {:?}",
                hint.bounds
            );
        }
    }
}
