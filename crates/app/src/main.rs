#![windows_subsystem = "windows"]
#![allow(non_snake_case)]

mod chart;
mod dialogs;
mod i18n;
mod platform;
mod running;
mod settings;
mod shell;
mod shortcut;
mod smooth_motion;
mod state;
mod steam;
mod theme;
mod ui;
mod updates;
#[cfg(feature = "verification")]
mod verification;

use eframe::egui;
use std::sync::Arc;

const ICON: &[u8] = include_bytes!("../../../assets/ButterCap.ico");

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
    let icon = image::load_from_memory_with_format(ICON, image::ImageFormat::Ico)?.into_rgba8();
    let icon = Arc::new(egui::IconData {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.into_raw(),
    });
    let viewport = egui::ViewportBuilder::default()
        .with_active(std::env::args_os().nth(1).as_deref() != Some("--tray".as_ref()))
        .with_title("ButterCap")
        .with_icon(icon.clone())
        .with_inner_size([794., 700.])
        .with_min_inner_size([684., 598.])
        .with_decorations(false)
        .with_resizable(true)
        .with_drag_and_drop(true);
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    updates::recover(&dir)?;
    let mut controller = state::Controller::new(dir)?;
    if let Some(id) = play {
        controller.play_shortcut(&id)?;
    }
    eframe::run_native(
        "ButterCap",
        options,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            theme::configure(ctx);
            controller.theme.apply(ctx);
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            Ok(Box::new(ui::Desktop::new(
                controller,
                ctx.load_texture("ButterCap", image, egui::TextureOptions::LINEAR),
            )))
        }),
    )?;
    Ok(())
}
