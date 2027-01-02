use super::{body, column, heading, note, row, rule, setup::OUTDATED, warning};
use crate::{
    i18n::tr,
    state::Controller,
    theme::{Kind, button, hint, label, readable},
    ui::Desktop,
};
use buttercap_controller::{AddonStatus, format_rate};
use gpui::{Div, FontWeight, div, prelude::*, px};

pub(super) fn show(this: &Desktop, cx: &mut Context<Desktop>) -> Div {
    let model = &this.model;
    let content = frame_generation(model, cx);
    let content = with_launcher(content, this, cx);
    let content = with_addon(content, model, cx);
    body(
        "game-options",
        content,
        actions(model, cx),
        model.theme.colors(),
    )
}

fn frame_generation(model: &Controller, cx: &mut Context<Desktop>) -> Div {
    let theme = model.theme;
    let c = theme.colors();
    let automatic = model.auto_generation();
    let requested = model.profile().milli_fps;
    let multiplier = model.multiplier();
    let selected = if automatic {
        0
    } else {
        model.manual_multiplier()
    };
    let mut multiples = row(5.);
    for n in 0..=8 {
        let text = match n {
            0 => tr("Auto").to_owned(),
            1 => tr("Off").to_owned(),
            _ => format!("{n}×"),
        };
        let choice = button(
            cx,
            theme,
            format!("generation-{n}"),
            text,
            Kind::Choice(selected == n),
            true,
            move |this, _, _| this.model.choose_generation(n == 0, n.max(1)),
        )
        .aria_selected(selected == n)
        .px(px(5.))
        .text_size(px(13.))
        .when(n <= 1, |choice| {
            choice.min_w(px(64.)).max_w(px(117.)).truncate()
        })
        .when(n > 1, |choice| choice.flex_1());
        multiples = multiples.child(choice);
    }
    let base = buttercap_ipc::base_rate(requested, multiplier);
    let rates = format!(
        "{} FPS ÷ {}× → {} {}   ·   {}",
        format_rate(requested),
        multiplier,
        format_rate(base),
        tr("base FPS"),
        model.generation_label()
    );
    let mut content = column(8.)
        .child(
            row(12.)
                .justify_between()
                .child(heading("Frame generation", c).flex_none())
                .child(
                    label(model.active.title(), 13., FontWeight::NORMAL, c.secondary)
                        .id("game-name")
                        .min_w_0()
                        .truncate()
                        .tooltip(hint(model.active.path.display().to_string(), theme)),
                ),
        )
        .child(multiples)
        .child(readable(
            label(&rates, 13.5, FontWeight::SEMIBOLD, c.text).id("generation-rates"),
            rates,
        ));
    if let Some(status) = model.driver_status {
        let mut flags = Vec::new();
        if status.multiplier != 0 {
            flags.push(format!("NVAPI {}×", status.multiplier));
        }
        if status.dynamic {
            flags.push("Dynamic MFG".to_owned());
        }
        if status.low_latency {
            flags.push("Low Latency".to_owned());
        }
        if status.game_sleep {
            flags.push("NvAPI_D3D_Sleep".to_owned());
        }
        if !flags.is_empty() {
            content = content.child(note(
                &format!("Direct3D {}   ·   {}", status.api, flags.join("   ·   ")),
                c,
            ));
        }
    }
    let mode = model.mode();
    let advice = if mode.uses_dxgi_injection() || mode.uses_dxgi_proxy() || mode.uses_vulkan() {
        // These pace every generated frame. Only the AMD driver and other
        // programs add frames that never pass through them.
        "ButterCap already counts generated frames in this mode, so Auto uses 1×. Choose a multiplier only for AMD Fluid Motion Frames or Lossless Scaling."
    } else {
        if automatic {
            content = content.child(note(
                "Automatically use 2× when the NVIDIA profile enables Smooth Motion for this renderer.",
                c,
            ));
        }
        "Match the game's output multiplier. SDK reports take priority. Graph and CSV show base frames."
    };
    content = content.child(note(advice, c));
    if requested < multiplier * 10_000 {
        content = content.child(warning(
            "The minimum base rate is 10 FPS. This combination exceeds the requested output.",
            c,
        ));
    }
    content
}

fn with_launcher(mut content: Div, this: &Desktop, cx: &mut Context<Desktop>) -> Div {
    let model = &this.model;
    let theme = model.theme;
    let c = theme.colors();
    let path = model.launcher();
    let mut launcher = row(8.).child(
        button(
            cx,
            theme,
            "choose-launcher",
            tr("Choose launcher"),
            Kind::Secondary,
            true,
            |this, _, _| this.model.choose_launcher(),
        )
        .track_focus(&this.launcher_focus)
        .flex_1(),
    );
    if path.is_some() {
        launcher = launcher.child(button(
            cx,
            theme,
            "remove-launcher",
            tr("Remove"),
            Kind::Bare,
            true,
            |this, _, _| {
                this.model
                    .save_options(None, this.model.manual_multiplier())
            },
        ));
    }
    content = content
        .child(rule(c))
        .child(
            row(12.)
                .justify_between()
                .child(heading("Launcher", c))
                .child(
                    button(
                        cx,
                        theme,
                        "game-shortcut",
                        tr("Create game shortcut"),
                        Kind::Secondary,
                        true,
                        |this, _, _| this.model.game_shortcut(),
                    )
                    .track_focus(&this.shortcut_focus),
                ),
        )
        .child(note(
            "Start this saved profile from a shortcut with its selected launch mode.",
            c,
        ))
        .child(launcher);
    if let Some(path) = path {
        let path = path.display().to_string();
        content = content.child(
            readable(
                label(&path, 13., FontWeight::NORMAL, c.text).id("launcher-path"),
                &path,
            )
            .truncate()
            .tooltip(hint(path, theme)),
        );
    }
    content.child(note(
        "Link a launcher to the game's rendering EXE. When one process matches, select Attach to connect.", c))
}

fn with_addon(content: Div, model: &Controller, cx: &mut Context<Desktop>) -> Div {
    if let Some(error) = &model.addon_error {
        let c = model.theme.colors();
        return content.child(rule(c)).child(warning(error, c));
    }
    let Some(addon) = &model.addon else {
        return content;
    };
    let theme = model.theme;
    let c = theme.colors();
    let status = addon.status();
    let closed = !model.running();
    let outdated = status == AddonStatus::Outdated;
    // Each button keeps its place, as in the DXGI proxy row of Game setup.
    let remove = button(
        cx,
        theme,
        "remove-addon",
        tr("Remove add-on"),
        Kind::Secondary,
        closed && status.installed(),
        |this, _, _| this.model.change_addon(),
    );
    let install = button(
        cx,
        theme,
        "install-addon",
        tr(if outdated { "Update" } else { "Install add-on" }),
        Kind::Secondary,
        closed && matches!(status, AddonStatus::Ready | AddonStatus::Outdated),
        move |this, _, _| {
            if outdated {
                this.model.update_addon();
            } else {
                this.model.change_addon();
            }
        },
    );

    let description = match status {
        AddonStatus::Ready => {
            "Close the game first. Installs the ButterCap add-on beside this EXE. Requires ReShade with full add-on support."
        }
        AddonStatus::Installed => {
            "Installed. Use the game's normal shortcut or DX / OpenGL mode. Close the game before removal."
        }
        AddonStatus::Outdated => OUTDATED,
        AddonStatus::NeedsReShade => {
            "Optional. Requires ReShade with full add-on support and a local ReShade.ini."
        }
        AddonStatus::CustomFolder => {
            "Custom add-on directory detected. Automatic installation is unavailable."
        }
        AddonStatus::Conflict => {
            "A different add-on is already present. No files will be overwritten."
        }
        AddonStatus::MissingPackage => {
            "Extract the complete ButterCap package for ReShade integration."
        }
    };

    let description = model.setup_note.as_deref().unwrap_or(description);
    content
        .child(rule(c))
        .child(
            row(8.)
                .child(heading("ReShade", c).flex_1())
                .child(remove)
                .child(install),
        )
        .child(note(description, c))
}

fn actions(model: &Controller, cx: &mut Context<Desktop>) -> Div {
    let theme = model.theme;
    let c = theme.colors();
    let mut footer = row(12.).justify_end();
    if let Some(message) = &model.setup_error {
        footer = footer.child(
            div()
                .id("option-error")
                .min_w_0()
                .flex_1()
                .max_h(px(74.))
                .overflow_y_scroll()
                .child(warning(message, c)),
        );
    }
    footer.child(
        button(
            cx,
            theme,
            "back",
            tr("Back"),
            Kind::Primary,
            true,
            |this, _, _| this.model.setup_game(),
        )
        .min_w(px(100.)),
    )
}
