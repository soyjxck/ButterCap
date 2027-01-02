//! GPUI panels. Keep action rows outside scrollable content so a long
//! translation or a diagnostic never pushes the primary action off screen.
mod guide;
mod options;
mod running;
mod setup;

pub(crate) use running::Question;

use crate::{
    i18n::tr,
    state::Panel,
    theme::{Glyph, Kind, button, glyph, hint, label, readable},
    ui::Desktop,
};
use appearance::Colors;
use gpui::{Div, FontWeight, Role, Stateful, div, prelude::*, px, rgb, rgba};

const ATTACH_WARNING: &str =
    "Use only trusted offline games that allow in-process hooks and have no anti-cheat.";

pub fn show(this: &mut Desktop, cx: &mut Context<Desktop>) -> Div {
    let theme = this.model.theme;
    let c = theme.colors();
    // A screen reader adds this to the title when the panel opens.
    let mut about = None;
    let (title, icon, content) = match this.model.panel {
        Panel::Main => return div(),
        Panel::Settings => ("Settings", Glyph::Settings, crate::settings::show(this, cx)),
        Panel::Options => ("Game options", Glyph::Settings, options::show(this, cx)),
        Panel::Guide => ("Using ButterCap", Glyph::Help, guide::show(this, cx)),
        Panel::Running => match &this.question {
            Some(question) => {
                about = Some(question.name.clone());
                (
                    "Attach to this app?",
                    Glyph::Help,
                    running::confirm(question, theme, cx),
                )
            }
            None => ("Running games", Glyph::Game, running::show(this, cx)),
        },
        Panel::Blocked(reason) => {
            let summary = match reason.product_name() {
                Some(name) => tr("Possible match for {name}").replace("{name}", name),
                None => tr("Possible anti-cheat match, product unknown").to_owned(),
            };
            let detail = tr(reason.detail());
            about = Some(format!("{summary}. {detail}"));
            let content = column(8.)
                .child(readable(
                    label(&summary, 17., FontWeight::BOLD, c.warning).id("protection-summary"),
                    summary,
                ))
                .child(readable(
                    label(detail, 15., FontWeight::NORMAL, c.text).id("protection-detail"),
                    detail,
                ));
            let dismiss = button(
                cx,
                theme,
                "dismiss-warning",
                tr("Close"),
                Kind::Primary,
                true,
                |this, _, _| close(this),
            )
            .min_w(px(100.))
            .h(px(36.));
            (
                "Connection blocked",
                Glyph::Shield,
                body(
                    "blocked-message",
                    content,
                    row(0.).justify_end().child(dismiss),
                    c,
                ),
            )
        }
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
    let (width, height) = match this.model.panel {
        Panel::Blocked(_) => (494., 244.),
        Panel::Running if this.question.is_some() => (494., 272.),
        _ => (622., 548.),
    };
    let panel = div()
        .id(title)
        .role(Role::Dialog)
        .aria_label(tr(title))
        .when_some(about, |panel, about| panel.aria_description(about))
        .when(!this.language_open, |panel| {
            panel.track_focus(&this.overlay_focus)
        })
        .occlude()
        .flex()
        .flex_col()
        .w(px(width))
        .h(px(height))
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
                    } else if this.question.take().is_none() {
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

fn heading(text: &str, c: Colors) -> Stateful<Div> {
    paragraph("heading", text, 15., FontWeight::BOLD, c.text)
}

fn note(text: &str, c: Colors) -> Stateful<Div> {
    paragraph("note", text, 13., FontWeight::NORMAL, c.secondary)
}

fn warning(text: &str, c: Colors) -> Stateful<Div> {
    paragraph("warning", text, 13., FontWeight::SEMIBOLD, c.warning)
}

// The English text is the ID, with its kind because a note can repeat a heading.
fn paragraph(kind: &str, text: &str, size: f32, weight: FontWeight, color: u32) -> Stateful<Div> {
    readable(
        label(tr(text), size, weight, color).id(format!("{kind}: {text}")),
        tr(text).to_owned(),
    )
}

fn rule(c: Colors) -> Div {
    div().flex_none().h(px(1.)).bg(rgb(c.edge))
}

fn body(id: &'static str, content: Div, footer: Div, c: Colors) -> Div {
    frame(div().id(id).child(content.py(px(16.))), footer, c)
}

fn frame(area: Stateful<Div>, footer: Div, c: Colors) -> Div {
    column(0.)
        .flex_1()
        .min_h_0()
        .child(area.flex_1().min_h_0().overflow_y_scroll().px(px(24.)))
        .child(
            footer
                .flex_none()
                .mx(px(24.))
                .py(px(13.))
                .border_t_1()
                .border_color(rgb(c.edge)),
        )
}
