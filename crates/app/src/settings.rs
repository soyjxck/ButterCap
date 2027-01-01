//! Portable controller preferences. The Windows startup setting is queried
//! independently, so opening a copied folder never registers an executable.
use crate::{
    i18n::{self, tr},
    shell,
    state::Controller,
    theme::{Palette, body, bold, line, rect},
};
use eframe::egui::{self, Rect, RichText, Stroke, StrokeKind, Ui, pos2, vec2};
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
        egui::UiBuilder::new().id_salt("preferences").max_rect(
            bounds
                .shrink2(vec2(27., 18.))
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

fn divider(ui: &mut Ui, c: &Palette) {
    let (_, area) = ui.allocate_space(vec2(ui.available_width(), 9.));
    line(
        ui.painter(),
        area.left_center(),
        area.right_center(),
        1.,
        c.edge,
    );
}

// Use the whole row as a single checkbox, including the visible label. The
// switch stays aligned across languages, even when the label wraps.
fn toggle(ui: &mut Ui, c: &Palette, key: &str, value: &mut bool) -> bool {
    let width = ui.available_width();
    let title = ui
        .painter()
        .layout(tr(key).into(), body(14.5), c.text, width - 65.);
    let (_, row) = ui.allocate_space(vec2(width, (title.size().y + 16.).max(41.)));
    let mut response = ui
        .interact(row, ui.id().with(key), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *value, tr(key))
    });
    let p = ui.painter();
    let center = row.center().y;
    let track = rect(row.right() - 41., center - 10., 38., 20.);
    let knob = ui.ctx().animate_bool_with_time(response.id, *value, 0.12);
    let fill = c.well.lerp_to_gamma(c.accent, knob);
    let edge = if response.hovered() {
        c.trace
    } else if *value {
        c.accent
    } else {
        c.outline
    };
    p.galley(
        pos2(row.left(), center - title.size().y / 2.),
        title,
        c.text,
    );
    p.rect(
        track,
        10,
        fill,
        Stroke::new(1_f32, edge),
        StrokeKind::Inside,
    );
    p.circle_filled(
        pos2(track.left() + 10. + 18. * knob, center),
        7.,
        c.secondary.lerp_to_gamma(c.on_accent, knob),
    );
    if response.has_focus() {
        p.rect_stroke(
            track.expand(2.),
            12,
            Stroke::new(1.5_f32, c.trace),
            StrokeKind::Inside,
        );
    }
    response.changed()
}

fn description(ui: &mut Ui, c: &Palette, key: &str) {
    ui.add(egui::Label::new(RichText::new(tr(key)).font(body(13.)).color(c.secondary)).wrap());
    ui.add_space(8.);
}

fn controls(ui: &mut Ui, model: &mut Controller) {
    let c = model.theme.palette();
    let opts = &mut model.settings;
    ui.spacing_mut().item_spacing.y = 0.;
    ui.horizontal(|ui| {
        ui.set_min_height(44.);
        ui.label(RichText::new(tr("Language")).font(bold(14.5)));
        let width = ui.available_width().min(212.);
        ui.add_space((ui.available_width() - width - ui.spacing().item_spacing.x).max(0.));
        ui.spacing_mut().interact_size.y = 32.;
        egui::ComboBox::from_id_salt("language")
            .selected_text(i18n::name(&opts.language))
            .width(width)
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
    divider(ui, c);
    toggle(ui, c, "Always on top", &mut opts.topmost);
    toggle(ui, c, "Minimize to tray", &mut opts.tray);
    let mut startup = model.startup;
    if toggle(ui, c, "Start with Windows", &mut startup) {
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
    toggle(ui, c, "Follow foreground games", &mut opts.follow);
    divider(ui, c);
    toggle(ui, c, "Global hotkeys", &mut opts.hotkeys);
    description(
        ui,
        c,
        "Alt+Shift+L toggles the selected limit. Alt+Shift+Up/Down adjusts it by 1 FPS. Alt+Shift+B shows or hides ButterCap.",
    );
    toggle(ui, c, "Gamepad controls", &mut opts.gamepad);
    description(
        ui,
        c,
        "View + Menu shows or hides ButterCap. On the dashboard use A to toggle, B to minimize, up/down for FPS and the shoulder buttons to switch games.",
    );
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
