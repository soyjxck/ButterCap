use super::{body, column, heading, note, row, rule};
use crate::{
    i18n::tr,
    theme::{Glyph, glyph, label},
    ui::Desktop,
};
use gpui::{Div, FontWeight, div, prelude::*, px, rgb};

pub(super) fn show(this: &mut Desktop, cx: &mut Context<Desktop>) -> Div {
    let theme = this.model.theme;
    let c = theme.colors();
    let mut content = column(15.);
    for (icon, title, description) in [
        (
            Glyph::Game,
            "Running games",
            "Choose Attach, then an offline game. ButterCap applies its saved limit. Detach affects only this session.",
        ),
        (
            Glyph::Settings,
            "Edit limit",
            "When Live, pick a preset or enter 10–1000 FPS with up to 3 decimals. Turn the limit off or close ButterCap to remove it.",
        ),
        (
            Glyph::Trace,
            "Frame times",
            "Use the demo arrow to pick Direct3D 11 or OpenGL. Space pauses Orbit. Esc exits. Freeze the graph and hover to see CPU and wait times.",
        ),
    ] {
        content = content.child(
            div()
                .flex()
                .gap(px(12.))
                .child(div().pt(px(1.)).child(glyph(icon, c.text, 19.)))
                .child(
                    column(3.)
                        .min_w_0()
                        .flex_1()
                        .child(heading(title, c))
                        .child(note(description, c)),
                ),
        );
    }
    let mut shortcuts = div().flex().gap(px(8.));
    for (key, action) in [
        ("Ctrl+R", "Attach"),
        ("Ctrl+O", "Add game"),
        ("Ctrl+L", "Edit limit"),
        ("Ctrl+S", "Export CSV"),
    ] {
        shortcuts = shortcuts.child(
            column(4.)
                .flex_1()
                .min_w_0()
                .items_center()
                .child(
                    label(key, 12., FontWeight::SEMIBOLD, c.text)
                        .px(px(9.))
                        .py(px(3.))
                        .bg(rgb(c.canvas))
                        .border_1()
                        .border_color(rgb(c.outline))
                        .rounded(px(4.)),
                )
                .child(note(action, c).text_center()),
        );
    }
    let about = row(10.)
        .justify_between()
        .child(label(
            concat!("ButterCap ", env!("CARGO_PKG_VERSION"), "   ·   MIT"),
            12.,
            FontWeight::NORMAL,
            c.secondary,
        ))
        .child(label(
            format!("{}  ·  {}", tr("Theme"), tr(theme.name())),
            12.,
            FontWeight::NORMAL,
            c.secondary,
        ));
    content = content.child(rule(c)).child(shortcuts).child(about);
    body("guide", content, crate::updates::controls(this, cx), c)
}
