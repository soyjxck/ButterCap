#![windows_subsystem = "windows"]
#![allow(non_snake_case)]

mod chart;
mod dial;
mod dialogs;
mod i18n;
mod picker;
mod platform;
mod running;
mod settings;
mod shell;
mod shortcut;
mod smooth_motion;
mod state;
mod steam;
mod theme;
mod toolbar;
mod ui;
mod updates;
#[cfg(feature = "verification")]
mod verification;

use anyhow::Context as _;
use gpui::{prelude::*, *};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

const WINDOW_SIZE: [f32; 2] = [1080., 675.];
const MIN_SIZE: [f32; 2] = [684., 598.];

fn main() {
    let mut args = std::env::args_os();
    let _ = args.next();
    if args.next().as_deref() == Some("--buttercap-update-worker".as_ref()) {
        let result = args
            .next()
            .and_then(|pid| pid.to_str()?.parse().ok())
            .ok_or_else(|| anyhow::anyhow!("Invalid updater process ID."))
            .and_then(updates::run_worker);
        if let Err(error) = result {
            platform::alert(&format!(
                "ButterCap update failed.\n\n{}",
                updates::explain(&error)
            ));
        }
        return;
    }
    if let Err(err) = run() {
        platform::alert(&format!(
            "ButterCap couldn't start.\n\n{}",
            updates::explain(&err)
        ));
    } else {
        updates::finish();
    }
}

enum Start {
    Controller(Box<state::Controller>),
    /// Another copy from this folder is open and has been brought forward.
    Existing,
    /// The update helper will open ButterCap when it is done.
    Updating,
}

/// A copy that is starting takes the connection before its window can be
/// found, and one that is closing loses its window first. Wait briefly for
/// either to finish instead of reporting that ButterCap couldn't start.
fn open(dir: &Path, restore: impl Fn() -> bool) -> anyhow::Result<Start> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if restore() {
            return Ok(Start::Existing);
        }
        if !updates::recover(dir)? {
            return Ok(Start::Updating);
        }
        match state::Controller::new(dir.to_owned()) {
            Ok(controller) => return Ok(Start::Controller(Box::new(controller))),
            Err(error) if Instant::now() >= deadline => return Err(error.into()),
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn run() -> anyhow::Result<()> {
    let play = shortcut::requested(std::env::args_os().skip(1)).transpose();
    let dir = std::env::current_exe()?
        .parent()
        .context("No application folder")?
        .to_owned();
    // Messages can appear before the controller has loaded the settings.
    i18n::set(&settings::Settings::read(&dir).unwrap_or_default().language);
    let mut controller = match open(&dir, shell::restore_existing)? {
        Start::Controller(controller) => *controller,
        Start::Existing => {
            if let Some(Err(error)) = play.map(|id| id.and_then(|id| shortcut::launch(&dir, &id))) {
                platform::alert(&format!(
                    "{}\n\n{}",
                    i18n::tr("Couldn’t start the game."),
                    i18n::tr(&error.to_string())
                ));
            }
            return Ok(());
        }
        Start::Updating => return Ok(()),
    };
    // Keep ButterCap open if the game can't start, and say why in the window.
    match play {
        Some(Ok(id)) => {
            if let Err(error) = controller.play_shortcut(&id) {
                controller.shortcut_failed(Some(&id), error);
            }
        }
        Some(Err(error)) => controller.shortcut_failed(None, error),
        None => {}
    }
    let tray = std::env::args_os().nth(1).as_deref() == Some("--tray".as_ref());
    let focus = !tray;
    // The scripted capture drives the model directly. Leave keyboard focus
    // with the person using the desktop while the screenshots are taken.
    #[cfg(feature = "verification")]
    let focus = focus && !verification::Run::requested(&dir);
    let platform = gpui_platform_windows::WindowsPlatform::new(false)?;
    Application::with_platform(std::rc::Rc::new(platform)).run(move |cx| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(WINDOW_SIZE[0]), px(WINDOW_SIZE[1])), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(MIN_SIZE[0]), px(MIN_SIZE[1]))),
                titlebar: Some(TitlebarOptions {
                    title: Some("ButterCap".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                app_owns_titlebar_drag: true,
                focus,
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| ui::Desktop::new(controller, window, cx)),
        );
        cx.spawn(async move |cx| {
            if let Err(err) = opening.await {
                platform::alert(&format!("ButterCap couldn’t open its window.\n\n{err:#}"));
                cx.update(|cx| cx.quit());
            } else if focus {
                cx.update(|cx| cx.activate(true));
            }
        })
        .detach();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Start, open};
    use std::{
        thread,
        time::{Duration, Instant},
    };

    fn folder() -> tempfile::TempDir {
        tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap()
    }

    #[test]
    #[ignore = "Requires the local ButterCap endpoint to be free"]
    fn a_second_start_waits_for_the_first_window() {
        let dir = folder();
        let first = buttercap_ipc::Host::new().unwrap();
        let opening = Instant::now();
        let found = || opening.elapsed() > Duration::from_millis(500);
        assert!(matches!(open(dir.path(), found).unwrap(), Start::Existing));
        // A copy that is never found still ends the wait with the reason.
        let failure = open(dir.path(), || false).err().unwrap();
        assert!(failure.to_string().contains("Close any other copy"));
        drop(first);
    }

    #[test]
    #[ignore = "Requires the local ButterCap endpoint to be free"]
    fn a_start_during_another_copys_exit_becomes_the_controller() {
        let dir = folder();
        let closing = buttercap_ipc::Host::new().unwrap();
        let exit = thread::spawn(move || {
            thread::sleep(Duration::from_millis(500));
            drop(closing);
        });
        let start = open(dir.path(), || false).unwrap();
        assert!(matches!(start, Start::Controller(_)));
        exit.join().unwrap();
    }
}
