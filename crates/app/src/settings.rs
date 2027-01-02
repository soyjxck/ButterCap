//! Portable controller preferences. The Windows startup setting is queried
//! independently, so opening a copied folder never registers an executable.
use crate::{
    i18n::{self, tr},
    shell,
    state::Controller,
    theme::*,
    ui::Desktop,
};
use gpui::{Div, FontWeight, Role, Toggled, div, prelude::*, px, rgb};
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

#[derive(Clone, Copy)]
enum Preference {
    Topmost,
    Tray,
    Startup,
    Follow,
    Hotkeys,
    Gamepad,
}

impl Preference {
    fn current(self, model: &Controller) -> (&'static str, bool) {
        let settings = &model.settings;
        match self {
            Self::Topmost => ("Always on top", settings.topmost),
            Self::Tray => ("Minimize to tray", settings.tray),
            Self::Startup => ("Start with Windows", model.startup),
            Self::Follow => ("Follow foreground games", settings.follow),
            Self::Hotkeys => ("Global hotkeys", settings.hotkeys),
            Self::Gamepad => ("Gamepad controls", settings.gamepad),
        }
    }

    fn toggle(self, model: &mut Controller) {
        let enabled = !self.current(model).1;
        let settings = &mut model.settings;
        match self {
            Self::Topmost => settings.topmost = enabled,
            Self::Tray => settings.tray = enabled,
            Self::Follow => settings.follow = enabled,
            Self::Hotkeys => settings.hotkeys = enabled,
            Self::Gamepad => settings.gamepad = enabled,
            Self::Startup => {
                if let Err(err) = shell::set_startup(enabled) {
                    model.settings_message = Some(format!("Cannot change startup. {err}"));
                    return;
                }
                model.startup = enabled;
                if !enabled || settings.tray {
                    model.settings_message = None;
                    return;
                }
                settings.tray = true;
            }
        }
        if matches!(self, Self::Tray | Self::Hotkeys | Self::Startup) {
            model.settings_message = None;
        }
        model.persist_settings();
    }
}

fn row(model: &Controller, pref: Preference, cx: &mut Context<Desktop>) -> gpui::Stateful<Div> {
    let (key, checked) = pref.current(model);
    let theme = model.theme;
    let c = theme.colors();
    button(
        cx,
        theme,
        key,
        tr(key),
        Kind::Bare,
        true,
        move |this, _, _| {
            pref.toggle(&mut this.model);
        },
    )
    .role(Role::Switch)
    .aria_toggled(if checked {
        Toggled::True
    } else {
        Toggled::False
    })
    .w_full()
    .flex_none()
    .h(px(40.))
    .px(px(5.))
    .justify_between()
    .child(switch(checked, theme, 42.))
    .tooltip(hint(
        format!("{} · {}", tr(key), tr(if checked { "On" } else { "Off" })),
        theme,
    ))
    .text_color(rgb(c.text))
}

fn language_list(this: &Desktop, cx: &mut Context<Desktop>) -> Div {
    let model = &this.model;
    let theme = model.theme;
    let c = theme.colors();
    let mut list = div()
        .id("language-list")
        .track_scroll(this.list.scroll())
        .w_full()
        .max_h(px(320.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(2.));
    for (&(code, _), [focus, _]) in i18n::LANGUAGES.iter().zip(this.list.rows()) {
        let selected = code == model.settings.language;
        let item = button(
            cx,
            theme,
            format!("language-{code}"),
            i18n::name(code),
            Kind::Bare,
            true,
            move |this, _, _| {
                this.language_open = false;
                if this.model.settings.language != code {
                    this.model.settings.language = code.into();
                    i18n::set(code);
                    this.model.persist_settings();
                }
            },
        )
        .role(Role::MenuItemRadio)
        .aria_toggled(selected.into())
        .track_focus(focus)
        .w_full()
        .flex_none()
        .justify_between()
        .when(selected, |item| {
            item.bg(rgb(c.well))
                .child(glyph(Glyph::Check, c.trace, 16.))
        });
        list = list.child(item);
    }
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .id("dismiss-languages")
                .absolute()
                .inset_0()
                .occlude()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.language_open = false;
                    cx.notify();
                })),
        )
        .child(
            popup(theme)
                .id("language-menu")
                .role(Role::Menu)
                .aria_label(tr("Language"))
                .track_focus(&this.overlay_focus)
                .absolute()
                .right(px(24.))
                .top(px(54.))
                .w(px(226.))
                .child(list),
        )
}

pub fn show(this: &mut Desktop, cx: &mut Context<Desktop>) -> Div {
    use Preference::*;
    if this.language_open {
        let codes = i18n::LANGUAGES.iter().map(|(code, _)| code.to_string());
        this.list.track(codes, cx);
    }
    let this = &*this;
    let model = &this.model;
    let theme = model.theme;
    let c = theme.colors();
    let language = button(
        cx,
        theme,
        "languages",
        i18n::name(&model.settings.language),
        Kind::Secondary,
        true,
        |this, _, _| this.language_open = !this.language_open,
    )
    .aria_expanded(this.language_open)
    .aria_label(format!(
        "{} · {}",
        tr("Language"),
        i18n::name(&model.settings.language)
    ))
    .w(px(226.))
    .h(px(34.))
    .justify_between()
    .child(glyph(Glyph::Down, c.text, 15.));

    // The chooser is pinned above the scrolling preferences so its menu
    // always opens in the same position, including with long translations.
    let chooser = div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(64.))
        .flex_none()
        .mx(px(24.))
        .border_b_1()
        .border_color(rgb(c.edge))
        .child(label(tr("Language"), 15., FontWeight::BOLD, c.text).ml(px(5.)))
        .child(language);
    let mut controls = div()
        .id("preferences")
        .min_h_0()
        .flex_1()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .px(px(24.))
        .py(px(7.));
    for pref in [Topmost, Tray, Startup, Follow] {
        controls = controls.child(row(model, pref, cx));
    }
    controls = controls.child(div().h(px(1.)).flex_none().my(px(6.)).bg(rgb(c.edge)));
    for (pref, description) in [
        (
            Hotkeys,
            "Alt+Shift+L toggles the selected limit. Alt+Shift+Up/Down adjusts it by 1 FPS. Alt+Shift+B shows or hides ButterCap.",
        ),
        (
            Gamepad,
            "View + Menu shows or hides ButterCap. On the dashboard use A to toggle, B to minimize, up/down for FPS and the shoulder buttons to switch games.",
        ),
    ] {
        let switch = row(model, pref, cx).aria_description(tr(description).to_owned());
        controls = controls.child(switch).child(
            label(tr(description), 13., FontWeight::NORMAL, c.secondary)
                .flex_none()
                .mx(px(5.))
                .mb(px(9.)),
        );
    }
    if model.settings_read_only {
        let message = tr("Unrecognized settings saved on disk. Changes last for this session.");
        let warning = label(message, 13., FontWeight::SEMIBOLD, c.warning).id("read-only");
        controls = controls.child(readable(warning, message).flex_none().mx(px(5.)));
    }
    if let Some(message) = &model.settings_message {
        let warning = label(message, 13., FontWeight::SEMIBOLD, c.warning).id("message");
        controls = controls.child(readable(warning, message).flex_none().mx(px(5.)));
    }
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(chooser)
        .child(controls)
        .when(this.language_open, |panel| {
            panel.child(language_list(this, cx))
        })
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
