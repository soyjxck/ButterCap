//! GPUI panels. Keep action rows outside scrollable content so a long
//! translation or a diagnostic never pushes the primary action off screen.
mod guide;
mod options;
mod running;
mod setup;

use crate::{
    i18n::tr,
    state::Panel,
    theme::{Glyph, Kind, button, glyph, hint, label},
    ui::Desktop,
};
use appearance::Colors;
use gpui::{Div, FontWeight, Role, div, prelude::*, px, rgb, rgba};

const ATTACH_WARNING: &str =
    "Use only trusted offline games that allow in-process hooks and have no anti-cheat.";

pub fn show(this: &mut Desktop, cx: &mut Context<Desktop>) -> Div {
    let theme = this.model.theme;
    let c = theme.colors();
    let (title, icon, content) = match this.model.panel {
        Panel::Main => return div(),
        Panel::Settings => ("Settings", Glyph::Settings, crate::settings::show(this, cx)),
        Panel::Options => (
            "Game options",
            Glyph::Settings,
            options::show(&this.model, cx),
        ),
        Panel::Guide => ("Using ButterCap", Glyph::Help, guide::show(this, cx)),
        Panel::Running => ("Running games", Glyph::Game, running::show(&this.model, cx)),
        Panel::Setup => ("Game setup", Glyph::Settings, setup::show(&this.model, cx)),
    };
    let header = row(12.)
        .flex_none()
        .h(px(56.))
        .rounded_t(px(8.))
        .pl(px(24.))
        .pr(px(14.))
        .border_b_1()
        .border_color(rgb(c.edge))
        .bg(rgb(c.bar))
        .child(glyph(icon, c.text, 22.))
        .child(
            label(tr(title), 22., FontWeight::BOLD, c.text)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(
            button(
                cx,
                theme,
                "dismiss-panel",
                "",
                Kind::Bare,
                true,
                |this, _, _| close(this),
            )
            .w(px(36.))
            .h(px(36.))
            .px(px(0.))
            .aria_label(tr("Close panel"))
            .child(glyph(Glyph::Close, c.text, 18.))
            .tooltip(hint(tr("Close panel"), theme)),
        );
    let panel = div()
        .id(title)
        .role(Role::Dialog)
        .aria_label(tr(title))
        .occlude()
        .flex()
        .flex_col()
        .w(px(622.))
        .h(px(548.))
        .overflow_hidden()
        .rounded(px(9.))
        .shadow_lg()
        .bg(rgb(c.surface))
        .border_1()
        .border_color(rgb(c.outline))
        .child(header)
        .child(content);
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000070))
        .occlude()
        .child(
            div()
                .id("panel-backdrop")
                .absolute()
                .inset_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.language_open {
                        this.language_open = false;
                    } else {
                        close(this);
                    }
                    cx.notify();
                })),
        )
        .child(panel)
}

fn close(this: &mut Desktop) {
    this.language_open = false;
    this.model.close_panel();
}

fn row(gap: f32) -> Div {
    div().flex().items_center().gap(px(gap))
}

fn column(gap: f32) -> Div {
    div().flex().flex_col().gap(px(gap))
}

fn heading(text: &str, c: Colors) -> Div {
    label(tr(text), 15., FontWeight::BOLD, c.text)
}

fn note(text: &str, c: Colors) -> Div {
    label(tr(text), 13., FontWeight::NORMAL, c.secondary)
}

fn warning(text: &str, c: Colors) -> Div {
    label(tr(text), 13., FontWeight::SEMIBOLD, c.warning)
}

fn rule(c: Colors) -> Div {
    div().flex_none().h(px(1.)).bg(rgb(c.edge))
}

fn body(id: &'static str, content: Div, footer: Div, c: Colors) -> Div {
    column(0.)
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id(id)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(24.))
                .child(content.py(px(16.))),
        )
        .child(
            footer
                .flex_none()
                .mx(px(24.))
                .py(px(13.))
                .border_t_1()
                .border_color(rgb(c.edge)),
        )
}
