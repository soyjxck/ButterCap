//! The desktop palette and the small set of controls shared by both panels.
use eframe::egui::{
    self, Align2, Color32 as Color, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2,
    Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, pos2, vec2,
};
use std::{fs, hash::Hash};

pub const BUTTER: Color = Color::from_rgb(255, 232, 133);
pub const GOLD: Color = Color::from_rgb(255, 213, 66);
pub const CARD: Color = Color::from_rgb(255, 249, 221);
pub const CREAM: Color = Color::from_rgb(255, 253, 239);
pub const LIGHT: Color = Color::from_rgb(255, 240, 162);
pub const EDGE: Color = Color::from_rgb(229, 193, 76);
pub const BORDER: Color = Color::from_rgb(180, 125, 20);
pub const INK: Color = Color::from_rgb(56, 38, 7);
pub const TEXT: Color = Color::from_rgb(107, 73, 13);
pub const MUTED: Color = Color::from_rgb(167, 142, 92);
pub const OLIVE: Color = Color::from_rgb(76, 90, 10);
pub const AMBER: Color = Color::from_rgb(153, 56, 4);
pub const PRESETS: [u32; 6] = [30, 60, 90, 117, 120, 144];
const HEAVY: &str = "Segoe Semibold";

pub fn configure(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let normal = FontFamily::Proportional;
    let heavy = FontFamily::Name(HEAVY.into());
    if let Some(dir) = crate::platform::fonts() {
        for (family, file) in [(&normal, "segoeui.ttf"), (&heavy, "seguisb.ttf")] {
            if let Ok(bytes) = fs::read(dir.join(file)) {
                fonts
                    .font_data
                    .insert(file.into(), FontData::from_owned(bytes).into());
                fonts
                    .families
                    .entry(family.clone())
                    .or_default()
                    .insert(0, file.into());
            }
        }
    }
    let fallback = fonts.families[&normal].clone();
    fonts.families.entry(heavy).or_default().extend(fallback);
    ctx.set_fonts(fonts);
    let mut visuals = egui::Visuals::light();
    visuals.override_text_color = Some(INK);
    visuals.window_fill = CARD;
    visuals.panel_fill = BUTTER;
    visuals.extreme_bg_color = CREAM;
    visuals.faint_bg_color = LIGHT;
    visuals.code_bg_color = LIGHT;
    visuals.hyperlink_color = AMBER;
    visuals.selection.bg_fill = GOLD;
    visuals.selection.stroke = Stroke::new(1.5_f32, INK);
    visuals.window_stroke = Stroke::new(1_f32, BORDER);
    visuals.text_cursor.stroke = Stroke::new(1.6_f32, INK);
    for option in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        option.fg_stroke.color = INK;
        option.bg_fill = LIGHT;
        option.weak_bg_fill = LIGHT;
        option.bg_stroke.color = BORDER;
    }
    visuals.widgets.hovered.bg_fill = GOLD;
    visuals.widgets.hovered.weak_bg_fill = GOLD;
    visuals.widgets.active.bg_fill = GOLD;
    visuals.widgets.active.weak_bg_fill = GOLD;
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.text_styles.insert(egui::TextStyle::Body, body(14.));
        style.text_styles.insert(egui::TextStyle::Button, bold(14.));
        style.explanation_tooltips = false;
        style.animation_time = 0.10;
    });
}

pub fn body(px: f32) -> FontId {
    FontId::proportional(px)
}
pub fn bold(px: f32) -> FontId {
    FontId::new(px, FontFamily::Name(HEAVY.into()))
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub fn card(p: &Painter, bounds: Rect) {
    p.rect(
        bounds,
        16,
        CARD,
        Stroke::new(1_f32, EDGE),
        StrokeKind::Inside,
    );
}
pub fn words(p: &Painter, xy: Pos2, text: impl ToString, font: FontId, color: Color) -> Rect {
    p.text(xy, Align2::LEFT_CENTER, text, font, color)
}
pub fn middle(p: &Painter, xy: Pos2, text: impl ToString, font: FontId, color: Color) {
    p.text(xy, Align2::CENTER_CENTER, text, font, color);
}
pub fn clipped(p: &Painter, bounds: Rect, label: &str, font: FontId, color: Color) {
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, color);
    job.wrap.max_width = bounds.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let text = p.layout_job(job);
    p.galley(
        pos2(bounds.left(), bounds.center().y - text.size().y / 2.),
        text,
        color,
    );
}
pub fn line(p: &Painter, a: Pos2, b: Pos2, thickness: f32, color: Color) {
    p.line_segment([a, b], Stroke::new(thickness, color));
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
    Orbit,
    Game,
    Pause,
    Reset,
    Export,
    Check,
}

// Draw at the real display resolution, even if the optional Windows UI font
// is unavailable. Buttons have independent labels for screen readers.
pub fn icon(p: &Painter, at: Pos2, glyph: Glyph, color: Color) {
    let v = |x, y| at + vec2(x, y);
    let path = |points: &[(f32, f32)], w: f32| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| v(x, y)).collect(),
            Stroke::new(w, color),
        ));
    };
    let outline = |x, y, w, h, r| {
        p.rect_stroke(
            Rect::from_min_size(v(x, y), vec2(w, h)),
            r,
            Stroke::new(1.35_f32, color),
            StrokeKind::Inside,
        );
    };
    match glyph {
        Glyph::Plus | Glyph::Minus => {
            line(p, v(-6., 0.), v(6., 0.), 1.65, color);
            if matches!(glyph, Glyph::Plus) {
                line(p, v(0., -6.), v(0., 6.), 1.65, color);
            }
        }
        Glyph::Close => {
            line(p, v(-5., -5.), v(5., 5.), 1.35, color);
            line(p, v(5., -5.), v(-5., 5.), 1.35, color);
        }
        Glyph::Max => outline(-5., -5., 11., 11., 1),
        Glyph::Restore => {
            outline(-6., -3., 10., 10., 1);
            path(
                &[(-3., -4.), (-3., -6.), (6., -6.), (6., 3.), (5., 3.)],
                1.3,
            );
        }
        Glyph::Help => {
            p.circle_stroke(at, 7.2, Stroke::new(1.45_f32, color));
            middle(p, at - vec2(0., 0.65), "?", bold(12.), color);
        }
        Glyph::Play => {
            p.add(Shape::convex_polygon(
                vec![v(-5., -7.), v(7., 0.), v(-5., 7.)],
                color,
                Stroke::NONE,
            ));
        }
        Glyph::Stop => {
            p.rect_filled(Rect::from_center_size(at, vec2(11., 11.)), 2, color);
        }
        Glyph::Down => path(&[(-5., -2.), (0., 3.), (5., -2.)], 1.65),
        Glyph::Orbit => {
            p.circle_filled(at, 5.9, color);
            p.circle_filled(v(-7., -8.), 1.5, color);
            let points = (0..=40)
                .map(|i| {
                    let (s, c) = (std::f32::consts::TAU * i as f32 / 40.).sin_cos();
                    v(9.3 * c + 2.4 * s, -7.1 * c + 3.2 * s)
                })
                .collect();
            p.add(Shape::line(points, Stroke::new(1.4_f32, color)));
        }
        Glyph::Game => {
            path(
                &[
                    (-5., 4.),
                    (-8., 7.),
                    (-10., 7.),
                    (-11., 5.),
                    (-9., -4.),
                    (-7., -6.),
                    (7., -6.),
                    (9., -4.),
                    (11., 5.),
                    (10., 7.),
                    (8., 7.),
                    (5., 4.),
                    (-5., 4.),
                ],
                1.8,
            );
            line(p, v(-7., -1.), v(-3., -1.), 1.65, color);
            line(p, v(-5., -3.), v(-5., 1.), 1.65, color);
            p.circle_filled(v(4., 0.), 1.25, color);
            p.circle_filled(v(7., -2.), 1.25, color);
        }
        Glyph::Pause => {
            for x in [-3.5, 3.5] {
                line(p, v(x, -6.), v(x, 6.), 2.5, color);
            }
        }
        Glyph::Reset => {
            let points = (0..=32)
                .map(|i| {
                    let (s, c) = (-2.8 + 5.45 * i as f32 / 32.).sin_cos();
                    v(6.8 * c, 6.8 * s)
                })
                .collect();
            p.add(Shape::line(points, Stroke::new(1.65_f32, color)));
            path(&[(-7., -7.), (-7., -2.), (-2., -2.)], 1.65);
        }
        Glyph::Export => {
            line(p, v(0., -7.), v(0., 2.), 1.6, color);
            path(&[(-4., -1.), (0., 3.), (4., -1.)], 1.6);
            path(&[(-7., 2.), (-7., 6.), (7., 6.), (7., 2.)], 1.6);
        }
        Glyph::Check => path(&[(-6., 0.), (-2., 4.), (6., -5.)], 2.1),
    }
}

pub fn action(ui: &mut Ui, id: impl Hash, bounds: Rect, label: &str, enabled: bool) -> Response {
    let response = ui.interact(
        bounds,
        ui.id().with(id),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}
pub fn focus(p: &Painter, response: &Response, radius: u8) {
    if response.has_focus() {
        p.rect_stroke(
            response.rect.expand(2.),
            radius,
            Stroke::new(1.6_f32, INK),
            StrokeKind::Outside,
        );
    }
}
#[derive(Clone, Copy)]
pub enum Kind {
    Gold,
    Pale,
    Dark,
    Bare,
    Preset,
}

pub fn button(
    ui: &mut Ui,
    bounds: Rect,
    label: &str,
    glyph: Option<Glyph>,
    kind: Kind,
    enabled: bool,
) -> Response {
    let response = action(ui, label, bounds, label, enabled);
    let p = ui.painter();
    let (mut bg, mut edge, mut fg) = match kind {
        Kind::Gold => (GOLD, BORDER, INK),
        Kind::Pale => (LIGHT, EDGE, INK),
        Kind::Dark => (INK, INK, GOLD),
        Kind::Bare => (Color::TRANSPARENT, Color::TRANSPARENT, TEXT),
        Kind::Preset => (LIGHT, EDGE, INK),
    };
    let visible_label = glyph.is_none() || bounds.width() > 54.;
    if !enabled {
        fg = MUTED;
        if !matches!(kind, Kind::Bare) {
            bg = CARD;
            edge = EDGE;
        }
    } else if response.is_pointer_button_down_on() {
        bg = INK;
        fg = GOLD;
        edge = INK;
    } else if response.hovered() {
        (bg, edge) = match kind {
            Kind::Bare => (LIGHT, Color::TRANSPARENT),
            Kind::Gold => (Color::from_rgb(255, 195, 27), BORDER),
            Kind::Pale | Kind::Preset => (GOLD, BORDER),
            Kind::Dark => (TEXT, TEXT),
        };
    }
    p.rect(bounds, 10, bg, Stroke::new(1_f32, edge), StrokeKind::Inside);
    let font = bold(if matches!(kind, Kind::Bare) { 13. } else { 15. });
    let title = p.layout_no_wrap(
        if visible_label {
            label.into()
        } else {
            String::new()
        },
        font,
        fg,
    );
    let spacing: f32 = if matches!(kind, Kind::Bare) { 20. } else { 24. };
    let offset = if glyph.is_some() && visible_label {
        spacing / 2.
    } else {
        0.
    };
    if let Some(g) = glyph {
        icon(
            p,
            bounds.center() - vec2(title.size().x / 2. + (offset - 4.).max(0.), 0.),
            g,
            fg,
        );
    }
    if visible_label {
        p.galley(
            bounds.center() - title.size() / 2. + vec2(offset, 0.),
            title,
            fg,
        );
    }
    focus(p, &response, 11);
    if visible_label {
        response
    } else {
        response.on_hover_text(label)
    }
}
