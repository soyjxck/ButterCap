//! Shared GPUI controls. Both the controller and Orbit read the same palette.
use crate::ui::Desktop;
use appearance::{Colors, Theme};
use gpui::{prelude::*, *};

pub const PRESETS: [u32; 6] = [30, 60, 90, 117, 120, 144];

pub fn at(x: f32, y: f32, w: f32, h: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
}

pub(crate) fn measure(window: &Window, text: &str, size: f32, weight: FontWeight) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: Font {
            weight,
            ..font("Segoe UI")
        },
        ..Default::default()
    };
    window
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[run], None)
        .width
        .into()
}

pub fn label(text: impl Into<String>, size: f32, weight: FontWeight, color: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px(size * 1.3))
        .font_weight(weight)
        .text_color(rgb(color))
        .child(text.into())
}

/// Text that a screen reader can reach on its own. Windows takes the name of a
/// label from its value, so an accessible label alone would arrive empty.
pub fn readable(el: Stateful<Div>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    el.role(Role::Label)
        .aria_label(text.clone())
        .aria_value(text)
}

#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    Secondary,
    Strong,
    Bare,
    Choice(bool),
}

// The focus ring of a button and the color behind it. The usual ring would
// disappear on a filled button, so that one uses the color of its text.
fn ring(kind: Kind, c: Colors) -> (u32, u32) {
    match kind {
        Kind::Primary | Kind::Choice(true) => (c.on_accent, c.accent),
        Kind::Strong => (c.on_strong, c.strong),
        Kind::Secondary | Kind::Bare | Kind::Choice(false) => (c.trace, c.surface),
    }
}

// Leave some fill outside the ring, so it also shows against a dark panel.
fn inset_ring(ink: u32, fill: u32) -> Vec<BoxShadow> {
    [(4., ink), (2., fill)]
        .map(|(spread, color)| {
            BoxShadow::new(px(0.), px(0.), rgb(color).into())
                .spread_radius(px(spread))
                .inset()
        })
        .into()
}

pub fn button(
    cx: &mut Context<Desktop>,
    theme: Theme,
    id: impl Into<ElementId>,
    text: impl Into<String>,
    kind: Kind,
    enabled: bool,
    click: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
) -> Stateful<Div> {
    let c = theme.colors();
    let text = text.into();
    let filled = matches!(kind, Kind::Choice(true) | Kind::Primary | Kind::Strong);
    let (bg, fg) = match kind {
        Kind::Primary | Kind::Choice(true) => (rgb(c.accent), c.on_accent),
        Kind::Strong => (rgb(c.strong), c.on_strong),
        Kind::Secondary | Kind::Choice(false) => (rgb(c.surface), c.text),
        Kind::Bare => (rgba(0), c.text),
    };
    let border = if filled && theme == Theme::Light {
        c.trace
    } else {
        c.outline
    };
    let mut element = div()
        .id(id)
        .role(Role::Button)
        .aria_label(text.clone())
        .h(px(32.))
        .px(px(10.))
        .rounded(px(5.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .when(!matches!(kind, Kind::Bare), |el| {
            el.border_1().border_color(rgb(if !enabled {
                c.edge
            } else if filled && theme != Theme::Light {
                c.accent
            } else {
                border
            }))
        })
        .when(!text.is_empty(), |el| el.child(text));
    if let Kind::Choice(selected) = kind {
        // Windows reports no selection for a plain button.
        element = element
            .role(Role::RadioButton)
            .aria_toggled(selected.into());
    }
    if enabled {
        element = element
            .cursor_pointer()
            .tab_index(0)
            .bg(bg)
            .text_color(rgb(fg))
            .hover(move |el| {
                if filled {
                    el.opacity(0.86)
                } else {
                    el.bg(rgb(c.hover))
                }
            })
            .active(|el| el.opacity(0.74))
            .focus_visible(move |el| match ring(kind, c) {
                (ink, fill) if filled => el.shadow(inset_ring(ink, fill)),
                (ink, _) => el.border_2().border_color(rgb(ink)),
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                click(this, window, cx);
                cx.notify();
            }));
    } else {
        element = element
            .aria_disabled(true)
            .text_color(rgb(c.disabled))
            .when(!matches!(kind, Kind::Bare), |el| el.bg(rgb(c.well)));
    }
    element
}

pub fn switch(checked: bool, theme: Theme, w: f32) -> Div {
    let c = theme.colors();
    let h = w * 0.51;
    div()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .flex()
        .items_center()
        .rounded_full()
        .px(px(h * 0.13))
        .bg(rgb(if checked { c.accent } else { c.well }))
        .when(checked, |el| el.justify_end())
        .when(!checked, |el| el.border_1().border_color(rgb(c.outline)))
        .when(checked && theme == Theme::Light, |el| {
            el.border_1().border_color(rgb(c.trace))
        })
        .child(div().size(px(h * 0.72)).rounded_full().bg(rgb(if checked {
            c.on_accent
        } else {
            c.secondary
        })))
}

struct Hint {
    text: String,
    theme: Theme,
}
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Keep the user's pointer position from placing a tooltip over a desktop capture.
        #[cfg(feature = "verification")]
        if std::env::args_os().nth(1).as_deref() == Some("--verify".as_ref()) {
            return div();
        }
        let c = self.theme.colors();
        div()
            .font_family("Segoe UI")
            .max_w(px(405.))
            .bg(rgb(c.surface))
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(c.edge))
            .shadow_md()
            .px(px(11.))
            .py(px(7.))
            .child(label(self.text.clone(), 13., FontWeight::MEDIUM, c.text))
    }
}

pub fn hint(
    text: impl Into<String>,
    theme: Theme,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        cx.new(|_| Hint {
            text: text.clone(),
            theme,
        })
        .into()
    }
}

pub fn popup(theme: Theme) -> Div {
    let c = theme.colors();
    div()
        .flex()
        .flex_col()
        .p(px(6.))
        .rounded(px(7.))
        .gap(px(2.))
        .bg(rgb(c.surface))
        .border_1()
        .border_color(rgb(c.edge))
        .shadow_lg()
        .occlude()
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Plus,
    Minus,
    Close,
    Max,
    Restore,
    Help,
    Play,
    Stop,
    Down,
    Grid,
    Game,
    Pause,
    Reset,
    Export,
    Trace,
    Settings,
    Check,
    Shield,
    Theme,
    Folder,
    Up,
}

pub fn glyph(g: Glyph, color: u32, size: f32) -> impl IntoElement {
    let path = match g {
        Glyph::Plus => "M4 12h16M12 4v16",
        Glyph::Minus => "M4 12h16",
        Glyph::Close => "M5 5l14 14M19 5L5 19",
        Glyph::Max => "M5 5h14v14H5z",
        Glyph::Restore => "M8 7V4h12v12h-3M4 8h12v12H4z",
        Glyph::Help => {
            "M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M9 9a3 3 0 1 1 5 2.3L12 13v1M12 17v.2"
        }
        Glyph::Play => "M6 4L20 12 6 20z",
        Glyph::Stop => "M5 5h14v14H5z",
        Glyph::Down => "M5 9l7 7 7-7",
        Glyph::Grid => {
            "M2 2h5v5H2zM9.5 2h5v5h-5zM17 2h5v5h-5zM2 9.5h5v5H2zM9.5 9.5h5v5h-5zM17 9.5h5v5h-5zM2 17h5v5H2zM9.5 17h5v5h-5zM17 17h5v5h-5z"
        }
        Glyph::Game => {
            "M8 16l-3 3c-2 2-4 1-4-2l2-9q.5-3 4-3h10q3.5 0 4 3l2 9c0 3-2 4-4 2l-3-3zM5 10h5M7.5 7.5v5M16 11.5h.4M18 9h.4"
        }
        Glyph::Pause => "M5 4h5v16H5zM14 4h5v16h-5z",
        Glyph::Reset => "M3 3v6h6M3 9a9 9 0 1 1 0 6",
        Glyph::Export => "M12 2v13M7 10l5 5 5-5M3 17v4h18v-4",
        Glyph::Trace => "M1 12h6l3-9 5 18 3-9h5",
        Glyph::Settings => {
            "M9 4l1-2h4l1 2 2 1 2-.5 2 3-1 2 1 2 2 1-1 4h-2l-2 2v2l-4 1-1-2h-2l-2 2-4-2 1-2-2-2H2l-1-4 2-1 1-2-1-2 3-3 2 1zM16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0"
        }
        Glyph::Check => "M4 12l5 5L20 6",
        Glyph::Shield => "M12 2 4 5v6q0 7 8 11 8-4 8-11V5zM12 8v4m0 3v.2",
        Glyph::Theme => "M12 2a10 10 0 1 0 0 20 10 10 0 1 0 0-20M12 4v16a8 8 0 0 1 0-16",
        Glyph::Folder => "M2 5h8l2 2h10v13H2zM2 9h20",
        Glyph::Up => "M4 11l8-8 8 8M12 3v18",
    };
    let style = if matches!(
        g,
        Glyph::Theme | Glyph::Play | Glyph::Stop | Glyph::Grid | Glyph::Pause
    ) {
        r#"fill="black" fill-rule="evenodd""#
    } else {
        r#"fill="none" stroke="black" stroke-linecap="round" stroke-linejoin="round" stroke-width="2""#
    };
    svg().data(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path {style} d="{path}"/></svg>"#).as_bytes())
        .size(px(size)).flex_none().text_color(rgb(color))
}

#[cfg(test)]
mod tests {
    use super::{Kind, ring};
    use appearance::Theme;

    fn contrast(a: u32, b: u32) -> f32 {
        let light = |color: u32| {
            let linear = |shift: u32| {
                let c = (color >> shift & 255) as f32 / 255.;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0) + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn focus_ring_stands_out_on_every_button() {
        assert!((contrast(0, 0xffffff) - 21.).abs() < 0.01);
        for theme in Theme::ALL {
            let c = theme.colors();
            for kind in [
                Kind::Primary,
                Kind::Secondary,
                Kind::Strong,
                Kind::Bare,
                Kind::Choice(true),
                Kind::Choice(false),
            ] {
                let (ink, behind) = ring(kind, c);
                assert!(contrast(ink, behind) >= 3., "{theme:?} {ink:06x}");
            }
            for bar in [c.canvas, c.bar] {
                assert!(contrast(c.trace, bar) >= 3., "{theme:?}");
            }
        }
    }
}
