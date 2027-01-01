//! Portable controller preferences. The Windows startup setting is queried
//! independently, so opening a copied folder never registers an executable.
use crate::{
    i18n::{self, tr},
    shell,
    state::Controller,
};
use eframe::egui::{self, Rect, Ui};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

const FILE: &str = "ButterCap.settings.json";

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub hotkeys: bool,
    pub tray: bool,
    pub topmost: bool,
    pub gamepad: bool,
    pub follow: bool,
    pub language: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkeys: true,
            tray: true,
            topmost: false,
            gamepad: false,
            follow: true,
            language: "en".into(),
        }
    }
}

impl Settings {
    pub fn read(dir: &Path) -> io::Result<Self> {
        match File::open(dir.join(FILE)) {
            Ok(file) => {
                let settings: Self = serde_json::from_reader(file.take(8192))?;
                if !i18n::LANGUAGES
                    .iter()
                    .any(|(code, _)| *code == settings.language)
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Ok(settings)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(FILE))?;
        Ok(())
    }
}

pub fn show(ui: &mut Ui, bounds: Rect, model: &mut Controller) {
    let old = model.settings.clone();
    let mut content = ui.new_child(
        egui::UiBuilder::new().max_rect(
            bounds
                .shrink2(egui::vec2(26., 16.))
                .with_min_y(bounds.top() + 65.),
        ),
    );
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(&mut content, |ui| controls(ui, model));
    if old.hotkeys != model.settings.hotkeys || old.tray != model.settings.tray {
        model.settings_message = None;
    }

    if old != model.settings {
        if old.language != model.settings.language {
            i18n::set(&model.settings.language);
            crate::theme::configure(ui.ctx());
        }
        model.persist_settings();
    }
}

fn controls(ui: &mut Ui, model: &mut Controller) {
    let opts = &mut model.settings;
    ui.spacing_mut().item_spacing.y = 9.;
    ui.horizontal(|ui| {
        ui.strong(tr("Language"));
        egui::ComboBox::from_id_salt("language")
            .selected_text(i18n::name(&opts.language))
            .width(200.)
            .show_ui(ui, |ui| {
                for &(code, _) in i18n::LANGUAGES.iter() {
                    if ui
                        .selectable_label(opts.language == code, i18n::name(code))
                        .clicked()
                    {
                        opts.language = code.into();
                    }
                }
            });
    });
    ui.separator();
    ui.checkbox(&mut opts.topmost, tr("Always on top"));
    ui.checkbox(&mut opts.tray, tr("Minimize to tray"));
    let mut startup = model.startup;
    if ui
        .checkbox(&mut startup, tr("Start with Windows"))
        .changed()
    {
        match shell::set_startup(startup) {
            Ok(()) => {
                model.startup = startup;
                if startup {
                    opts.tray = true;
                }
                model.settings_message = None;
            }
            Err(e) => model.settings_message = Some(format!("Cannot change startup. {e}")),
        }
    }
    ui.checkbox(&mut opts.follow, tr("Follow foreground games"));
    ui.separator();
    ui.checkbox(&mut opts.hotkeys, tr("Global hotkeys"));
    ui.small(tr("Alt+Shift+L toggles the selected limit. Alt+Shift+Up/Down adjusts it by 1 FPS. Alt+Shift+B shows or hides ButterCap."));
    ui.checkbox(&mut opts.gamepad, tr("Gamepad controls"));
    ui.small(tr("View + Menu shows or hides ButterCap. On the dashboard use A to toggle, B to minimize, up/down for FPS and the shoulder buttons to switch games."));
    if model.settings_read_only {
        ui.colored_label(
            model.theme.palette().warning,
            tr("Unrecognized settings saved on disk. Changes last for this session."),
        );
    }
    if let Some(message) = &model.settings_message {
        ui.colored_label(model.theme.palette().warning, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_preferences_round_trip_and_reject_unknown_settings() {
        let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let mut p = Settings::read(dir.path()).unwrap();
        assert!(p.hotkeys && !p.gamepad && !p.topmost);
        p.language = "ms".into();
        p.topmost = true;
        p.save(dir.path()).unwrap();
        assert_eq!(Settings::read(dir.path()).unwrap(), p);
        std::fs::write(dir.path().join(FILE), r#"{"future":true}"#).unwrap();
        assert!(Settings::read(dir.path()).is_err());
    }
}
