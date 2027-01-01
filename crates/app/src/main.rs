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

use gpui::{prelude::*, *};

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
            platform::alert(&format!("ButterCap update failed.\n\n{error:#}"));
        }
        return;
    }
    if let Err(err) = run() {
        platform::alert(&format!("ButterCap couldn't start.\n\n{err}"));
    } else {
        updates::finish();
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let play = shortcut::requested(std::env::args_os().skip(1))?;
    let dir = std::env::current_exe()?
        .parent()
        .ok_or("No application folder")?
        .to_owned();
    if shell::restore_existing() {
        if let Some(id) = play {
            shortcut::launch(&dir, &id)?;
        }
        return Ok(());
    }
    updates::recover(&dir)?;
    let mut controller = state::Controller::new(dir)?;
    if let Some(id) = play {
        controller.play_shortcut(&id)?;
    }
    let tray = std::env::args_os().nth(1).as_deref() == Some("--tray".as_ref());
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
                focus: !tray,
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| ui::Desktop::new(controller, window, cx)),
        );
        cx.spawn(async move |cx| {
            if let Err(err) = opening.await {
                platform::alert(&format!("ButterCap couldn’t open its window.\n\n{err:#}"));
                cx.update(|cx| cx.quit());
            } else if !tray {
                cx.update(|cx| cx.activate(true));
            }
        })
        .detach();
    });
    Ok(())
}
