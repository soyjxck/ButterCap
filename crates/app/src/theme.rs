//! Portable appearance preference, semantic colors and shared desktop controls.
use crate::i18n::tr;
use eframe::egui::{
    self, Align2, Color32 as Color, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2,
    Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, pos2, vec2,
};
use std::{
    fs::{self, File},
    hash::Hash,
    io::{self, Read, Write},
    path::Path,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    ButterYellow,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::ButterYellow, Self::Light, Self::Dark];
    const FILE: &str = "ButterCap.theme";

    pub fn name(self) -> &'static str {
        match self {
            Self::ButterYellow => "Butter Yellow",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    // A single, app-wide value beside the EXE. Loading or changing appearance
    // never rewrites the profile book, including books from older releases.
    pub fn load(folder: &Path) -> Self {
        let mut name = String::new();
        if let Ok(file) = File::open(folder.join(Self::FILE))
            && file.take(64).read_to_string(&mut name).is_ok()
            && name.len() < 64
            && let Some(theme) = Self::ALL.into_iter().find(|t| t.name() == name.trim())
        {
            return theme;
        }
        Self::default()
    }

    pub fn save(self, folder: &Path) -> io::Result<()> {
        let tmp = folder.join(format!("{}.{}.tmp", Self::FILE, std::process::id()));
        let mut file = File::create_new(&tmp)?;
        let result = writeln!(file, "{}", self.name());
        drop(file);
        let result = result.and_then(|()| fs::rename(&tmp, folder.join(Self::FILE)));
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    pub fn palette(self) -> &'static Palette {
        match self {
            Self::ButterYellow => &BUTTER,
            Self::Light => &LIGHT,
            Self::Dark => &DARK,
        }
    }

    pub fn menu(self, ui: &mut Ui, bounds: Rect) -> Option<Self> {
        let c = self.palette();
        let id = egui::Id::new("theme menu");
        let trigger = action(ui, "theme", bounds, true, || {
            WidgetInfo::labeled(
                WidgetType::ComboBox,
                true,
                format!("{}, {}", tr("Theme"), tr(self.name())),
            )
        });
        let p = ui.painter();
        let open = egui::Popup::is_id_open(ui.ctx(), id);
        if trigger.hovered() || open {
            p.rect_filled(bounds, 7, c.hover);
        }
        let center = bounds.center();
        let fg = if trigger.hovered() || open {
            c.text
        } else {
            c.secondary
        };
        let label = tr("Theme");
        let width = p.layout_no_wrap(label.into(), bold(13.5), fg).size().x;
        // Let longer translations use the space occupied by the icon.
        let disc = width + 52. <= bounds.width();
        if disc {
            let at = center - vec2(bounds.width() / 2. - 16., 0.);
            p.circle_stroke(at, 6.5, Stroke::new(1.35_f32, fg));
            p.with_clip_rect(Rect::from_min_size(at - vec2(8., 8.), vec2(8., 16.)))
                .circle_filled(at, 6.5, fg);
        }
        let offset = if disc { 0. } else { -9. };
        let title = button_label(
            p,
            label,
            bounds.width() - if disc { 52. } else { 34. },
            13.5,
            fg,
        );
        p.galley(center + vec2(offset, 0.) - title.size() / 2., title, fg);
        icon(p, bounds.right_center() - vec2(15., 0.), Glyph::Down, fg);
        c.focus(p, &trigger, 8);
        let trigger = trigger.on_hover_text(format!("{}  ·  {}", tr("Theme"), tr(self.name())));
        let mut choice = None;
        egui::Popup::menu(&trigger)
            .id(id)
            .gap(5.)
            .width(210.)
            .frame(egui::Frame::popup(ui.style()).inner_margin(6))
            .show(|ui| {
                for theme in Self::ALL {
                    let selected = theme == self;
                    let (row, response) = ui.allocate_exact_size(vec2(198., 40.), Sense::click());
                    response.widget_info(|| {
                        WidgetInfo::selected(
                            WidgetType::RadioButton,
                            true,
                            selected,
                            tr(theme.name()),
                        )
                    });
                    let p = ui.painter();
                    if response.hovered() || selected {
                        p.rect_filled(row, 6, if response.hovered() { c.hover } else { c.well });
                    }
                    let preview = theme.palette();
                    let at = row.left_center();
                    let swatch = Rect::from_center_size(at + vec2(25., 0.), vec2(28., 22.));
                    p.rect(
                        swatch,
                        5,
                        preview.surface,
                        Stroke::new(1_f32, c.edge.lerp_to_gamma(c.outline, 0.45)),
                        StrokeKind::Inside,
                    );
                    let inner = swatch.shrink(4.);
                    p.rect_filled(inner.with_max_x(swatch.left() + 11.), 2, preview.accent);
                    p.rect_filled(
                        inner
                            .with_min_x(swatch.left() + 13.)
                            .with_max_y(swatch.top() + 9.),
                        2,
                        preview.strong,
                    );
                    p.rect_filled(
                        inner
                            .with_min_x(swatch.left() + 13.)
                            .with_min_y(swatch.top() + 11.),
                        2,
                        preview.edge,
                    );
                    let label = button_label(p, tr(theme.name()), row.width() - 78., 14., c.text);
                    p.galley(at + vec2(49., -label.size().y / 2.), label, c.text);
                    if selected {
                        icon(p, row.right_center() - vec2(19., 0.), Glyph::Check, c.trace);
                    }
                    c.focus(p, &response, 8);
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        choice = Some(theme);
                        ui.close();
                    }
                }
            });
        choice
    }

    pub fn apply(self, ctx: &egui::Context) {
        let c = self.palette();
        let (mode, mut visuals) = match self {
            Self::Dark => (egui::Theme::Dark, egui::Visuals::dark()),
            _ => (egui::Theme::Light, egui::Visuals::light()),
        };
        visuals.override_text_color = Some(c.text);
        visuals.weak_text_color = Some(c.secondary);
        visuals.window_fill = c.surface;
        visuals.panel_fill = c.canvas;
        visuals.extreme_bg_color = c.input;
        visuals.text_edit_bg_color = Some(c.input);
        visuals.faint_bg_color = c.well;
        visuals.code_bg_color = c.well;
        visuals.warn_fg_color = c.warning;
        visuals.error_fg_color = c.warning;
        visuals.hyperlink_color = c.trace;
        // Native selectable labels (language, multiplier) need to stay
        // distinguishable from both the hover state and unselected options.
        visuals.selection.bg_fill = c.surface.lerp_to_gamma(c.selected, 0.36);
        visuals.selection.stroke = Stroke::new(1.5_f32, c.text);
        visuals.window_stroke = Stroke::new(1_f32, c.edge);
        visuals.window_corner_radius = 14.into();
        visuals.menu_corner_radius = 10.into();
        let dark = matches!(self, Self::Dark);
        visuals.window_shadow = egui::epaint::Shadow {
            offset: [0, 8],
            blur: 30,
            spread: 0,
            color: Color::from_black_alpha(if dark { 96 } else { 28 }),
        };
        visuals.popup_shadow = egui::epaint::Shadow {
            offset: [0, 4],
            blur: 16,
            spread: 0,
            color: Color::from_black_alpha(if dark { 80 } else { 24 }),
        };
        visuals.text_cursor.stroke = Stroke::new(1.6_f32, c.text);
        let widgets = &mut visuals.widgets;
        for (widget, fill, border) in [
            (&mut widgets.noninteractive, c.surface, c.edge),
            (&mut widgets.inactive, c.well, c.edge),
            (&mut widgets.hovered, c.hover, c.edge),
            (&mut widgets.active, c.hover, c.trace),
            (&mut widgets.open, c.hover, c.trace),
        ] {
            widget.fg_stroke.color = c.text;
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1_f32, border);
            widget.corner_radius = 6.into();
            widget.expansion = 0.;
        }
        ctx.set_visuals_of(mode, visuals);
        ctx.set_theme(mode);
        ctx.request_repaint();
    }
}

pub struct Palette {
    pub canvas: Color,
    pub bar: Color,
    pub surface: Color,
    pub input: Color,
    pub well: Color,
    pub hover: Color,
    pub edge: Color,
    pub outline: Color,
    pub text: Color,
    pub secondary: Color,
    pub disabled: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub selected: Color,
    pub on_selected: Color,
    pub strong: Color,
    pub on_strong: Color,
    pub trace: Color,
    pub target: Color,
    pub positive: Color,
    pub warning: Color,
    pub backdrop: Color,
}

const fn rgb(hex: u32) -> Color {
    Color::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const BUTTER: Palette = Palette {
    canvas: rgb(0xf7f7f4),
    bar: Color::WHITE,
    surface: Color::WHITE,
    input: rgb(0xfcfcfb),
    well: rgb(0xf2f3f4),
    hover: rgb(0xfff2ce),
    edge: rgb(0xe3e4e4),
    outline: rgb(0xabb0b7),
    text: rgb(0x1b1d22),
    secondary: rgb(0x5e646e),
    disabled: rgb(0x777d87),
    accent: rgb(0xffca38),
    on_accent: rgb(0x241b09),
    selected: rgb(0xffcf4c),
    on_selected: rgb(0x241b09),
    strong: rgb(0x22252b),
    on_strong: Color::WHITE,
    trace: rgb(0x935404),
    target: rgb(0x625b9b),
    positive: rgb(0x05795c),
    warning: rgb(0xb53d20),
    backdrop: Color::from_rgba_premultiplied(8, 9, 12, 94),
};

const LIGHT: Palette = Palette {
    canvas: rgb(0xf4f6fa),
    bar: Color::WHITE,
    surface: Color::WHITE,
    input: rgb(0xfbfcfe),
    well: rgb(0xeff3f9),
    hover: rgb(0xe0edff),
    edge: rgb(0xdde3eb),
    outline: rgb(0x99a7b8),
    text: rgb(0x162339),
    secondary: rgb(0x546278),
    disabled: rgb(0x707c90),
    accent: rgb(0x2458ca),
    on_accent: Color::WHITE,
    selected: rgb(0x2458ca),
    on_selected: Color::WHITE,
    strong: rgb(0x203350),
    on_strong: Color::WHITE,
    trace: rgb(0x2255bb),
    target: rgb(0x905116),
    positive: rgb(0x047566),
    warning: rgb(0xb53d20),
    backdrop: Color::from_rgba_premultiplied(6, 10, 18, 94),
};

const DARK: Palette = Palette {
    canvas: rgb(0x121418),
    bar: rgb(0x1b1e24),
    surface: rgb(0x1b1e24),
    input: rgb(0x15181e),
    well: rgb(0x272b33),
    hover: rgb(0x333f53),
    edge: rgb(0x343942),
    outline: rgb(0x606c80),
    text: rgb(0xf3f6fa),
    secondary: rgb(0xb2bccb),
    disabled: rgb(0x8993a5),
    accent: rgb(0x96bcff),
    on_accent: rgb(0x0d203c),
    selected: rgb(0x96bcff),
    on_selected: rgb(0x0d203c),
    strong: rgb(0xe7ecf4),
    on_strong: rgb(0x171b23),
    trace: rgb(0xa8c9ff),
    target: rgb(0xffcc8a),
    positive: rgb(0x67ddb0),
    warning: rgb(0xffab93),
    backdrop: Color::from_black_alpha(148),
};

pub const PRESETS: [u32; 6] = [30, 60, 90, 117, 120, 144];
const HEAVY: &str = "Segoe Semibold";

pub fn configure(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let normal = FontFamily::Proportional;
    let heavy = FontFamily::Name(HEAVY.into());
    if let Some(dir) = crate::platform::fonts() {
        let fallback = match crate::i18n::language() {
            "ja" => "meiryo.ttc",
            "ko" => "malgun.ttf",
            "th" => "LeelawUI.ttf",
            "zh-TW" => "msjh.ttc",
            "zh-CN" => "msyh.ttc",
            _ => "",
        };
        if !fallback.is_empty()
            && let Ok(bytes) = fs::read(dir.join(fallback))
        {
            fonts
                .font_data
                .insert(fallback.into(), FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(normal.clone())
                .or_default()
                .push(fallback.into());
        }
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
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(egui::TextStyle::Body, body(14.));
        style.text_styles.insert(egui::TextStyle::Button, bold(14.));
        style.text_styles.insert(egui::TextStyle::Small, body(12.));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, bold(18.));
        style.spacing.button_padding = vec2(8., 4.);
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
pub fn words(p: &Painter, xy: Pos2, text: impl ToString, font: FontId, color: Color) -> Rect {
    p.text(xy, Align2::LEFT_CENTER, tr(&text.to_string()), font, color)
}
pub fn middle(p: &Painter, xy: Pos2, text: impl ToString, font: FontId, color: Color) {
    p.text(
        xy,
        Align2::CENTER_CENTER,
        tr(&text.to_string()),
        font,
        color,
    );
}
pub fn clipped(p: &Painter, bounds: Rect, label: &str, font: FontId, color: Color) -> bool {
    let mut job = egui::text::LayoutJob::simple_singleline(tr(label).to_owned(), font, color);
    job.wrap.max_width = bounds.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let text = p.layout_job(job);
    let elided = text.elided;
    p.galley(
        pos2(bounds.left(), bounds.center().y - text.size().y / 2.),
        text,
        color,
    );
    elided
}
pub fn line(p: &Painter, a: Pos2, b: Pos2, thickness: f32, color: Color) {
    p.line_segment([a, b], Stroke::new(thickness, color));
}

// Keep button copy at a readable size. If a translation still exceeds the
// available space, show the full label on hover and through accessibility.
fn button_label(
    p: &Painter,
    text: &str,
    available: f32,
    size: f32,
    color: Color,
) -> std::sync::Arc<egui::Galley> {
    let title = p.layout_no_wrap(text.into(), bold(size), color);
    if title.size().x <= available {
        return title;
    }
    let size = (size * available / title.size().x).max(10.5);
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), bold(size), color);
    job.wrap.max_width = available.max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    p.layout_job(job)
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
    Trace,
    Settings,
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
            line(p, v(-5.75, 0.), v(5.75, 0.), 1.5, color);
            if matches!(glyph, Glyph::Plus) {
                line(p, v(0., -5.75), v(0., 5.75), 1.5, color);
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
            p.circle_stroke(at, 7.1, Stroke::new(1.35_f32, color));
            path(
                &[
                    (-2., -2.),
                    (-1.4, -3.2),
                    (0., -3.7),
                    (1.4, -3.2),
                    (2., -2.),
                    (1.5, -0.8),
                    (0., 0.3),
                    (0., 1.3),
                ],
                1.3,
            );
            p.circle_filled(v(0., 3.6), 0.85, color);
        }
        Glyph::Play => {
            p.add(Shape::convex_polygon(
                vec![v(-4., -6.), v(6., 0.), v(-4., 6.)],
                color,
                Stroke::NONE,
            ));
        }
        Glyph::Stop => {
            p.rect_filled(Rect::from_center_size(at, vec2(10., 10.)), 2, color);
        }
        Glyph::Down => path(&[(-4.5, -2.), (0., 2.5), (4.5, -2.)], 1.5),
        Glyph::Orbit => {
            p.circle_stroke(at, 6.25, Stroke::new(1.45_f32, color));
            p.circle_filled(v(-6.5, -7.5), 1.25, color);
            let points = (0..=40)
                .map(|i| {
                    let (s, c) = (std::f32::consts::TAU * i as f32 / 40.).sin_cos();
                    v(9.3 * c + 1.8 * s, -6.4 * c + 2.75 * s)
                })
                .collect();
            p.add(Shape::line(points, Stroke::new(1.35_f32, color)));
        }
        Glyph::Game => {
            path(
                &[
                    (-4.5, 3.5),
                    (-7.5, 6.25),
                    (-9.5, 6.25),
                    (-10.5, 4.5),
                    (-9., -3.5),
                    (-7.75, -5.25),
                    (-6., -6.),
                    (6., -6.),
                    (7.75, -5.25),
                    (9., -3.5),
                    (10.5, 4.5),
                    (9.5, 6.25),
                    (7.5, 6.25),
                    (4.5, 3.5),
                    (-4.5, 3.5),
                ],
                1.5,
            );
            line(p, v(-6.5, -1.), v(-2.5, -1.), 1.4, color);
            line(p, v(-4.5, -3.), v(-4.5, 1.), 1.4, color);
            p.circle_filled(v(3., 0.), 1.1, color);
            p.circle_filled(v(6., -2.), 1.1, color);
        }
        Glyph::Pause => {
            for x in [-3., 3.] {
                p.rect_filled(Rect::from_center_size(v(x, 0.), vec2(2.3, 12.)), 1, color);
            }
        }
        Glyph::Reset => {
            let points = (0..=32)
                .map(|i| {
                    let (s, c) = (-2.8 + 5.45 * i as f32 / 32.).sin_cos();
                    v(6.8 * c, 6.8 * s)
                })
                .collect();
            p.add(Shape::line(points, Stroke::new(1.5_f32, color)));
            path(&[(-7., -7.), (-7., -2.), (-2., -2.)], 1.5);
        }
        Glyph::Export => {
            line(p, v(0., -7.), v(0., 2.5), 1.5, color);
            path(&[(-4., -1.), (0., 3.), (4., -1.)], 1.5);
            path(
                &[
                    (-7., 2.),
                    (-7., 5.),
                    (-6., 6.),
                    (6., 6.),
                    (7., 5.),
                    (7., 2.),
                ],
                1.5,
            );
        }
        Glyph::Trace => path(
            &[
                (-10., 1.),
                (-5., 1.),
                (-2., -7.),
                (2., 7.),
                (5., -1.),
                (10., -1.),
            ],
            1.5,
        ),
        Glyph::Settings => {
            for (y, x) in [(-5.5, 3.), (0., -3.), (5.5, 2.)] {
                line(p, v(-8., y), v(x - 1.9, y), 1.35, color);
                line(p, v(x + 1.9, y), v(8., y), 1.35, color);
                p.circle_stroke(v(x, y), 1.9, Stroke::new(1.3_f32, color));
            }
        }
        Glyph::Check => path(&[(-5.75, 0.), (-2., 3.75), (5.75, -4.25)], 1.8),
    }
}

pub fn action(
    ui: &mut Ui,
    id: impl Hash,
    bounds: Rect,
    enabled: bool,
    info: impl Fn() -> WidgetInfo,
) -> Response {
    let response = ui.interact(
        bounds,
        ui.id().with(id),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(info);
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}
#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    Secondary,
    Strong,
    Bare,
    Choice(bool),
}

impl Palette {
    pub fn card(&self, p: &Painter, bounds: Rect) {
        let shadow = egui::epaint::Shadow {
            offset: [0, 2],
            blur: 5,
            spread: 0,
            color: Color::from_black_alpha(7),
        };
        p.add(Shape::Rect(shadow.as_shape(bounds, 12)));
        p.rect(
            bounds,
            12,
            self.surface,
            Stroke::new(1_f32, self.edge),
            StrokeKind::Inside,
        );
    }

    pub fn focus(&self, p: &Painter, response: &Response, radius: u8) {
        if response.has_focus() {
            p.rect_stroke(
                response.rect.expand(1.5),
                radius,
                Stroke::new(1.6_f32, self.trace),
                StrokeKind::Outside,
            );
        }
    }

    pub fn button(
        &self,
        ui: &mut Ui,
        bounds: Rect,
        label: &str,
        glyph: Option<Glyph>,
        kind: Kind,
        enabled: bool,
    ) -> Response {
        let id = label;
        let label = tr(label);
        let response = action(ui, id, bounds, enabled, || match kind {
            Kind::Choice(selected) => {
                WidgetInfo::selected(WidgetType::SelectableLabel, enabled, selected, label)
            }
            _ => WidgetInfo::labeled(WidgetType::Button, enabled, label),
        });
        let p = ui.painter();
        let (mut bg, mut fg) = match kind {
            Kind::Primary => (self.accent, self.on_accent),
            Kind::Secondary => (self.surface, self.text),
            Kind::Strong => (self.strong, self.on_strong),
            Kind::Choice(true) => (self.selected, self.on_selected),
            Kind::Choice(false) => (self.well, self.text),
            Kind::Bare if bounds.height() > 50. => (Color::TRANSPARENT, self.text),
            Kind::Bare => (Color::TRANSPARENT, self.secondary),
        };
        let down = response.is_pointer_button_down_on();
        let hover = ui.ctx().animate_bool_with_time(
            response.id.with("hover"),
            enabled && (response.hovered() || down),
            0.09,
        );
        if !enabled {
            fg = self.disabled;
            if !matches!(kind, Kind::Bare) {
                bg = self.well;
            }
        } else {
            match kind {
                Kind::Primary | Kind::Strong | Kind::Choice(true) => {
                    bg = bg.lerp_to_gamma(fg, 0.075 * hover);
                }
                Kind::Bare => {
                    bg = self.hover.gamma_multiply(hover);
                    fg = fg.lerp_to_gamma(self.text, hover);
                }
                Kind::Choice(false) | Kind::Secondary => {
                    bg = bg.lerp_to_gamma(self.hover, hover);
                }
            }
            if down {
                bg = bg.lerp_to_gamma(fg, 0.08);
            }
        }
        let border = if matches!(kind, Kind::Secondary) && enabled {
            Stroke::new(
                1_f32,
                self.edge.lerp_to_gamma(self.outline, 0.12 + hover * 0.4),
            )
        } else {
            Stroke::NONE
        };
        let radius = if bounds.height() > 50. {
            10
        } else if bounds.height() < 40. {
            7
        } else {
            8
        };
        p.rect(bounds, radius, bg, border, StrokeKind::Inside);
        let show_text = glyph.is_none() || bounds.width() > 54.;
        let center = bounds.center();
        let mut elided = false;
        if show_text {
            let size = match kind {
                Kind::Bare | Kind::Secondary if bounds.height() <= 50. => 13.5,
                Kind::Choice(_) if bounds.height() < 40. => 13.,
                Kind::Choice(_) => 15.,
                _ => 14.,
            };
            let available = bounds.width() - if glyph.is_some() { 34. } else { 8. };
            let title = button_label(p, label, available, size, fg);
            elided = title.elided;
            let offset = if glyph.is_some() { 12. } else { 0. };
            if let Some(g) = glyph {
                icon(p, center - vec2(title.size().x / 2. + 4., 0.), g, fg);
            }
            p.galley(center - title.size() / 2. + vec2(offset, 0.), title, fg);
        } else if let Some(g) = glyph {
            icon(p, center, g, fg);
        }
        self.focus(p, &response, radius + 1);
        if show_text && !elided {
            response
        } else {
            response.on_hover_text(label)
        }
    }
}
