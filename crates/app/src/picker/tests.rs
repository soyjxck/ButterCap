//! Drive the picker in GPUI's simulated window. Windows dialogs are replaced by
//! timed results, so no test opens one or waits for a person.
use super::*;
use gpui::{
    EntityInputHandler, KeyDownEvent, Keystroke, Modifiers, PlatformInput, TestAppContext,
    VisualTestContext, WindowHandle, px, size,
};
use std::{fs, time::Duration};

fn folder() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap()
}

fn csv(data: &[u8]) -> Action {
    Action::Export(data.into())
}

fn check_path(action: &Action, path: &Path, asked: bool) -> io::Result<Outcome> {
    let own = Path::new(r"C:\ButterCap\ButterCap.exe");
    check(action, own, path.to_owned(), asked, &Arc::default())
}

#[test]
fn an_extension_added_after_the_windows_question_asks_again() {
    let dir = folder();
    let file = dir.path().join("frames.csv");
    fs::write(&file, "first").unwrap();
    let action = csv(b"second");
    // In quotation marks, the dialog looks for "frames" and returns that name.
    let quoted = dir.path().join("frames");
    assert_eq!(
        check_path(&action, &quoted, true).unwrap(),
        Outcome::Replace(file.clone())
    );
    assert_eq!(
        check_path(&action, &file, false).unwrap(),
        Outcome::Replace(file.clone())
    );
    assert_eq!(fs::read(&file).unwrap(), b"first");
    // The person agreed to this exact name. Don't ask twice.
    assert_eq!(check_path(&action, &file, true).unwrap(), Outcome::Saved);
    assert_eq!(fs::read(&file).unwrap(), b"second");
    assert_eq!(
        check_path(&action, dir.path(), true).unwrap(),
        Outcome::Folder(dir.path().to_owned())
    );
    let new = dir.path().join("new");
    assert_eq!(check_path(&action, &new, true).unwrap(), Outcome::Saved);
    assert_eq!(fs::read(dir.path().join("new.csv")).unwrap(), b"second");
}

#[test]
fn a_shortcut_never_replaces_a_file_and_programs_must_be_games() {
    let dir = folder();
    let link = dir.path().join("Game.lnk");
    fs::write(&link, "mine").unwrap();
    let action = Action::Shortcut {
        game: dir.path().join("Game.exe"),
        id: "0".repeat(64),
    };
    assert!(check_path(&action, &link, true).is_err());
    assert!(check_path(&action, &dir.path().join("Game"), true).is_err());
    assert_eq!(fs::read(&link).unwrap(), b"mine");

    let text = dir.path().join("Text.exe");
    fs::write(&text, "no program").unwrap();
    assert!(check_path(&Action::Game, &text, false).is_err());
    let game = std::env::current_exe().unwrap();
    assert_eq!(
        check_path(&Action::Game, &game, false).unwrap(),
        Outcome::Program(game.clone())
    );
    assert!(check(&Action::Game, &game, game.clone(), false, &Arc::default()).is_err());
}

struct Harness {
    cx: VisualTestContext,
    window: WindowHandle<Desktop>,
    dir: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
        let dir = folder();
        let model = Controller::new(dir.path().to_owned()).unwrap();
        let mut app = TestAppContext::builder()
            .with_text_system(gpui_platform_windows::text_system().unwrap())
            .build();
        let window = app.open_window(size(px(794.), px(700.)), move |window, cx| {
            Desktop::new(model, window, cx)
        });
        let cx = VisualTestContext::from_window(window.into(), &app);
        cx.run_until_parked_with_frame();
        Self { cx, window, dir }
    }

    fn export(&mut self, data: &[u8]) {
        let folder = self.dir.path().to_owned();
        let data = data.to_vec();
        self.change(|this, _, _| this.model.picker = Some(Picker::export(folder, data)));
        self.cx.run_until_parked_with_frame();
    }

    // Changes the app without running the tasks this starts.
    fn change<R>(
        &mut self,
        f: impl FnOnce(&mut Desktop, &mut gpui::Window, &mut Context<Desktop>) -> R,
    ) -> R {
        self.window
            .update(&mut self.cx.cx, |this, window, cx| {
                cx.notify();
                f(this, window, cx)
            })
            .unwrap()
    }

    fn picker<R>(&self, f: impl FnOnce(&Picker) -> R) -> Option<R> {
        self.window
            .read_with(&self.cx.cx, |this, _| this.model.picker.as_ref().map(f))
            .unwrap()
    }

    fn text(&self) -> String {
        self.picker(|picker| picker.input.text.clone()).unwrap()
    }

    fn key(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked_with_frame();
    }

    /// Sends only the key press. Returns whether Windows would handle it too.
    fn press(&mut self, key: &str, text: Option<&str>, modifiers: Modifiers, extra: Extra) -> bool {
        let event = KeyDownEvent {
            keystroke: Keystroke {
                modifiers,
                key: key.into(),
                key_char: text.map(Into::into),
            },
            is_held: extra == Extra::Held,
            prefer_character_input: extra == Extra::Character,
        };
        let result = self
            .cx
            .update(|window, cx| window.dispatch_event(PlatformInput::KeyDown(event), cx));
        self.cx.run_until_parked_with_frame();
        result.propagate
    }

    /// Chooses a path in a stand-in Windows dialog that closes after a second.
    fn dialog(&mut self, path: Option<PathBuf>) -> Arc<AtomicBool> {
        let cancel = Cancel::default();
        let closed = cancel.0.clone();
        self.change(|this, _, cx| {
            let executor = cx.background_executor().clone();
            let timer = executor.timer(Duration::from_secs(1));
            let choice = executor.spawn(async move {
                timer.await;
                Ok(path)
            });
            let picker = this.model.picker.as_mut().unwrap();
            picker.wait_for(choice, cancel, cx);
        });
        self.cx.run_until_parked_with_frame();
        closed
    }

    fn close_dialog(&mut self) {
        self.cx.advance_clock(Duration::from_secs(2));
        self.cx.run_until_parked_with_frame();
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.cx.quit();
        self.cx.run_until_parked();
    }
}

#[derive(PartialEq)]
enum Extra {
    None,
    Held,
    Character,
}

const ALT: Modifiers = Modifiers {
    control: false,
    alt: true,
    shift: false,
    platform: false,
    function: false,
};

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn windows_dialog_results_only_reach_the_picker_that_asked() {
    let mut test = Harness::new();
    let file = test.dir.path().join("frames.csv");

    // The app keeps running while the dialog is open.
    test.export(b"first");
    test.dialog(Some(file.clone()));
    assert!(test.picker(|p| p.job.is_some()).unwrap());
    // A second click or Enter can't start anything else meanwhile.
    test.change(|this, _, cx| {
        windows(this, cx);
        submit(this, cx);
    });
    test.change(|this, _, _| this.model.tick(true, false));
    test.close_dialog();
    assert!(test.picker(|_| ()).is_none());
    assert_eq!(fs::read(&file).unwrap(), b"first");

    // Dismissing it leaves the picker as it was.
    test.export(b"second");
    let name = test.text();
    test.dialog(None);
    test.close_dialog();
    assert!(
        test.picker(|p| p.job.is_none() && p.error.is_none())
            .unwrap()
    );
    assert_eq!(test.text(), name);

    // A closed or replaced picker closes its dialog and gets no result.
    let closed = test.dialog(Some(file.clone()));
    test.change(|this, _, _| cancel(&mut this.model));
    assert!(closed.load(Ordering::Acquire));
    test.close_dialog();
    test.export(b"third");
    let closed = test.dialog(Some(file.clone()));
    test.export(b"fourth");
    assert!(closed.load(Ordering::Acquire));
    test.close_dialog();
    assert!(test.picker(|p| p.job.is_none()).unwrap());
    assert_eq!(fs::read(&file).unwrap(), b"first");

    // So does ButterCap itself.
    let closed = test.dialog(Some(file.clone()));
    drop(test);
    assert!(closed.load(Ordering::Acquire));
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn a_folder_scan_can_finish_while_the_windows_dialog_is_open() {
    let mut test = Harness::new();
    fs::write(test.dir.path().join("old.csv"), "old").unwrap();
    let folder = test.dir.path().to_owned();
    // Start both before any task runs, as if the folder were still loading.
    test.change(|this, _, cx| {
        let mut picker = Picker::export(folder.clone(), b"new".to_vec());
        picker.load(cx);
        let timer = cx.background_executor().timer(Duration::from_secs(1));
        let choice = cx.background_executor().spawn(async move {
            timer.await;
            Ok(Some(folder.join("new.csv")))
        });
        picker.wait_for(choice, Cancel::default(), cx);
        this.model.picker = Some(picker);
    });
    test.cx.run_until_parked_with_frame();
    let rows = test.picker(|p| p.rows.as_ref().map(Vec::len)).unwrap();
    assert_eq!(rows, Some(1));
    assert!(test.picker(|p| p.job.is_some()).unwrap());
    test.close_dialog();
    assert!(test.picker(|_| ()).is_none());
    assert_eq!(fs::read(test.dir.path().join("new.csv")).unwrap(), b"new");
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn a_cancelled_check_neither_saves_nor_closes_the_picker() {
    let mut test = Harness::new();
    test.export(b"data");
    let count = |test: &Harness| {
        fs::read_dir(test.dir.path())
            .unwrap()
            .filter(|f| {
                let path = f.as_ref().unwrap().path();
                path.extension().is_some_and(|e| e == "csv")
            })
            .count()
    };
    let start = |test: &mut Harness| {
        test.change(|this, _, cx| {
            submit(this, cx);
            assert!(this.model.picker.as_ref().unwrap().job.is_some());
        });
    };
    // Each of these happens while the drive is still answering.
    start(&mut test);
    test.key("escape");
    assert!(test.picker(|p| p.job.is_none()).unwrap());
    start(&mut test);
    test.cx.simulate_input("x");
    start(&mut test);
    test.change(|this, _, _| {
        let picker = this.model.picker.as_mut().unwrap();
        picker.navigate(picker.folder.clone());
    });
    test.cx.run_until_parked_with_frame();
    assert!(test.picker(|p| p.job.is_none()).unwrap());
    assert_eq!(count(&test), 0);
    test.key("enter");
    assert!(test.picker(|_| ()).is_none());
    assert_eq!(count(&test), 1);
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn pressing_enter_twice_keeps_an_existing_csv() {
    let mut test = Harness::new();
    let file = test.dir.path().join("frames.csv");
    fs::write(&file, "first").unwrap();
    test.export(b"second");
    test.cx.simulate_input("frames");
    test.key("enter");
    assert_eq!(
        test.picker(|p| p.replace.clone()).unwrap(),
        Some(file.clone())
    );
    test.key("enter");
    assert!(test.picker(|p| p.replace.is_none()).unwrap());
    assert_eq!(fs::read(&file).unwrap(), b"first");
    test.key("enter");
    test.key("tab enter");
    assert!(test.picker(|_| ()).is_none());
    assert_eq!(fs::read(&file).unwrap(), b"second");
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn holding_backspace_clears_the_name_but_stays_in_the_folder() {
    let mut test = Harness::new();
    test.export(b"data");
    let folder = test.dir.path().to_owned();
    let none = Modifiers::default();
    test.press("backspace", None, none, Extra::None);
    for _ in 0..30 {
        test.press("backspace", None, none, Extra::Held);
    }
    assert_eq!(test.text(), "");
    assert_eq!(
        test.picker(|p| p.folder.clone()).unwrap().as_deref(),
        Some(folder.as_path())
    );
    test.press("backspace", None, none, Extra::None);
    assert_eq!(
        test.picker(|p| p.folder.clone()).unwrap().as_deref(),
        folder.parent()
    );
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn windows_gets_its_own_keys_and_desktop_has_a_shortcut() {
    let mut test = Harness::new();
    test.export(b"data");
    let name = test.text();
    assert!(test.press("f4", None, ALT, Extra::None));
    assert!(test.press("space", Some(" "), ALT, Extra::None));
    assert_eq!(test.text(), name);
    assert!(!test.press("up", None, ALT, Extra::None));
    assert_eq!(
        test.picker(|p| p.folder.clone()).unwrap().as_deref(),
        test.dir.path().parent()
    );
    // Ctrl+O asks for the Windows dialog. Cancel before its thread can start.
    let open = Keystroke::parse("ctrl-o").unwrap();
    test.change(|this, window, cx| {
        let event = |is_held| KeyDownEvent {
            keystroke: open.clone(),
            is_held,
            prefer_character_input: false,
        };
        // The key that opened the picker can still be held down.
        keyboard(this, &event(true), window, cx);
        assert!(this.model.picker.as_ref().unwrap().job.is_none());
        keyboard(this, &event(false), window, cx);
        let job = this.model.picker.as_mut().unwrap().job.take().unwrap();
        assert_eq!(job.status, "");
    });
    test.key("ctrl-d");
    assert_eq!(test.picker(|p| p.folder.clone()).unwrap(), files::desktop());
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn composed_text_reaches_the_name_once() {
    let mut test = Harness::new();
    test.export(b"data");
    let none = Modifiers::default();
    // Typing replaces the selected name. Each character arrives one time.
    test.cx.simulate_input("l");
    assert_eq!(test.text(), "l");
    // Windows keeps a dead key and sends the finished character afterwards.
    assert!(test.press("´", Some("´"), none, Extra::Character));
    assert!(test.press("i", Some("i"), none, Extra::None));
    assert_eq!(test.text(), "l");
    let mut insert = |text: &str| {
        test.change(|this, window, cx| this.replace_text_in_range(None, text, window, cx));
    };
    insert("í");
    insert("\u{8}");
    assert_eq!(test.text(), "lí");
    // AltGr is reported as Ctrl+Alt with a character of its own.
    let altgr = Modifiers {
        control: true,
        ..ALT
    };
    assert!(test.press("q", Some("@"), altgr, Extra::Character));
    assert!(!test.press("a", None, altgr, Extra::None));
    test.key("end");

    // An input method replaces its own text until the result is final.
    for text in ["しn", "しん", "しんさ"] {
        test.change(|this, window, cx| {
            this.replace_and_mark_text_in_range(None, text, Some(1..1), window, cx);
        });
        test.cx.run_until_parked_with_frame();
        assert_eq!(test.text(), format!("lí{text}"));
    }
    let (marked, caret, field) = test.change(|this, window, cx| {
        let caret = this.selected_text_range(false, window, cx).unwrap();
        let field = this
            .bounds_for_range(
                caret.range.clone(),
                gpui::Bounds::new(Default::default(), size(px(794.), px(36.))),
                window,
                cx,
            )
            .unwrap();
        (this.marked_text_range(window, cx), caret.range, field)
    });
    assert_eq!((marked, caret), (Some(2..5), 3..3));
    assert!(field.left() > px(0.));
    test.change(|this, window, cx| this.replace_text_in_range(None, "新作", window, cx));
    assert_eq!(test.text(), "lí新作");
    // The closing message of a cancelled composition is empty.
    test.key("ctrl-a");
    test.change(|this, window, cx| this.replace_text_in_range(None, "", window, cx));
    assert_eq!(test.text(), "lí新作");
}
