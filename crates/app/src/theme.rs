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
        if trigger.hovered() || egui::Popup::is_id_open(ui.ctx(), id) {
            p.rect_filled(bounds, 8, c.hover);
        }
        let center = bounds.center();
        let disc = center - vec2(34., 0.);
        p.circle_stroke(disc, 7., Stroke::new(1.5_f32, c.text));
        p.with_clip_rect(Rect::from_min_size(disc - vec2(8., 8.), vec2(8., 16.)))
            .circle_filled(disc, 7., c.text);
        middle(p, center, "Theme", bold(13.5), c.text);
        icon(p, center + vec2(34., 0.), Glyph::Down, c.text);
        c.focus(p, &trigger, 9);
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
                        p.rect_filled(row, 7, if response.hovered() { c.hover } else { c.well });
                    }
                    let preview = theme.palette();
                    let at = row.left_center();
                    let swatch = Rect::from_center_size(at + vec2(25., 0.), vec2(28., 22.));
                    p.rect(
                        swatch,
                        5,
                        preview.canvas,
                        Stroke::new(1_f32, preview.outline),
                        StrokeKind::Inside,
                    );
                    p.rect_filled(swatch.shrink(4.), 2, preview.surface);
                    p.rect_filled(
                        swatch.shrink(4.).with_max_x(swatch.left() + 11.),
                        2,
                        preview.accent,
                    );
                    words(p, at + vec2(50., 0.), theme.name(), bold(14.), c.text);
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
        visuals.selection.bg_fill = c.hover;
        visuals.selection.stroke = Stroke::new(1.5_f32, c.text);
        visuals.window_stroke = Stroke::new(1_f32, c.edge);
        visuals.window_corner_radius = 14.into();
        visuals.menu_corner_radius = 10.into();
        visuals.text_cursor.stroke = Stroke::new(1.6_f32, c.text);
        let widgets = &mut visuals.widgets;
        for (widget, fill, border) in [
            (&mut widgets.noninteractive, c.surface, c.edge),
            (&mut widgets.inactive, c.well, c.edge),
            (&mut widgets.hovered, c.hover, c.outline),
            (&mut widgets.active, c.hover, c.trace),
            (&mut widgets.open, c.hover, c.trace),
        ] {
            widget.fg_stroke.color = c.text;
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke.color = border;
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
    canvas: rgb(0xffefaf),
    bar: rgb(0xffd64e),
    surface: rgb(0xfffcf0),
    input: rgb(0xfffefa),
    well: rgb(0xfff3c8),
    hover: rgb(0xffe58d),
    edge: rgb(0xe5ce83),
    outline: rgb(0xa67c20),
    text: rgb(0x302409),
    secondary: rgb(0x695424),
    disabled: rgb(0x807046),
    accent: rgb(0xffd044),
    on_accent: rgb(0x302409),
    selected: rgb(0x382a0f),
    on_selected: rgb(0xffdf6e),
    trace: rgb(0x9b5205),
    target: rgb(0x52516f),
    positive: rgb(0x11673e),
    warning: rgb(0xa13714),
    backdrop: Color::from_rgba_premultiplied(28, 21, 7, 139),
};

const LIGHT: Palette = Palette {
    canvas: rgb(0xeff2f7),
    bar: rgb(0xffffff),
    surface: rgb(0xffffff),
    input: rgb(0xfbfcff),
    well: rgb(0xf0f4fa),
    hover: rgb(0xdce8ff),
    edge: rgb(0xd1d9e6),
    outline: rgb(0x7e8faa),
    text: rgb(0x17233b),
    secondary: rgb(0x4c5c75),
    disabled: rgb(0x64728a),
    accent: rgb(0x204db8),
    on_accent: rgb(0xffffff),
    selected: rgb(0x223967),
    on_selected: rgb(0xffffff),
    trace: rgb(0x214fbf),
    target: rgb(0x85542e),
    positive: rgb(0x086745),
    warning: rgb(0xa3361a),
    backdrop: Color::from_rgba_premultiplied(8, 13, 24, 123),
};

const DARK: Palette = Palette {
    canvas: rgb(0x11151d),
    bar: rgb(0x1b212c),
    surface: rgb(0x1d2430),
    input: rgb(0x141a23),
    well: rgb(0x283243),
    hover: rgb(0x384d70),
    edge: rgb(0x3c485c),
    outline: rgb(0x72849f),
    text: rgb(0xf4f7fc),
    secondary: rgb(0xb7c4d9),
    disabled: rgb(0x8d9bb1),
    accent: rgb(0xaac6ff),
    on_accent: rgb(0x10203c),
    selected: rgb(0xaac6ff),
    on_selected: rgb(0x10203c),
    trace: rgb(0x94baff),
    target: rgb(0xffca80),
    positive: rgb(0x76e3b8),
    warning: rgb(0xffad8f),
    backdrop: Color::from_black_alpha(155),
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
        Glyph::Trace => path(
            &[
                (-10., 1.),
                (-5., 1.),
                (-2., -7.),
                (2., 7.),
                (5., -1.),
                (10., -1.),
            ],
            1.7,
        ),
        Glyph::Settings => {
            for (y, x) in [(-5., 3.), (0., -3.), (5., 1.)] {
                line(p, v(-8., y), v(8., y), 1.4, color);
                p.circle_filled(v(x, y), 2.1, color);
            }
        }
        Glyph::Check => path(&[(-6., 0.), (-2., 4.), (6., -5.)], 2.1),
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
        p.rect(
            bounds,
            14,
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
        let clear = Color::TRANSPARENT;
        let (mut bg, mut edge, mut fg) = match kind {
            Kind::Primary => (
                self.accent,
                self.accent.lerp_to_gamma(self.on_accent, 0.15),
                self.on_accent,
            ),
            Kind::Secondary => (self.surface, self.edge, self.text),
            Kind::Strong | Kind::Choice(true) => (self.selected, self.selected, self.on_selected),
            Kind::Bare if bounds.height() > 50. => (clear, clear, self.text),
            Kind::Bare => (clear, clear, self.secondary),
            Kind::Choice(false) => (self.well, self.edge, self.text),
        };
        if !enabled {
            fg = self.disabled;
            if !matches!(kind, Kind::Bare) {
                bg = self.well;
                edge = self.edge;
            }
        } else if response.hovered() || response.is_pointer_button_down_on() {
            match kind {
                Kind::Primary | Kind::Strong | Kind::Choice(true) => {
                    bg = bg.lerp_to_gamma(fg, 0.09);
                    edge = self.outline;
                }
                Kind::Bare => {
                    bg = self.hover;
                    fg = self.text;
                }
                _ => {
                    bg = self.hover;
                    edge = self.outline;
                }
            }
            if response.is_pointer_button_down_on() {
                bg = bg.lerp_to_gamma(fg, 0.10);
            }
        }
        let radius = if bounds.height() > 50. { 11 } else { 8 };
        p.rect(
            bounds,
            radius,
            bg,
            Stroke::new(1_f32, edge),
            StrokeKind::Inside,
        );
        let show_text = glyph.is_none() || bounds.width() > 54.;
        let center = bounds.center();
        if show_text {
            let size = match kind {
                Kind::Bare if bounds.height() <= 50. => 13.5,
                Kind::Choice(_) if bounds.height() < 40. => 13.,
                _ => 15.,
            };
            let mut title = p.layout_no_wrap(label.into(), bold(size), fg);
            let available = bounds.width() - if glyph.is_some() { 34. } else { 8. };
            if title.size().x > available {
                title = p.layout_no_wrap(
                    label.into(),
                    bold((size * available / title.size().x).max(9.5)),
                    fg,
                );
            }
            let offset = if glyph.is_some() { 12. } else { 0. };
            if let Some(g) = glyph {
                icon(p, center - vec2(title.size().x / 2. + 4., 0.), g, fg);
            }
            p.galley(center - title.size() / 2. + vec2(offset, 0.), title, fg);
        } else if let Some(g) = glyph {
            icon(p, center, g, fg);
        }
        self.focus(p, &response, radius + 1);
        if show_text {
            response
        } else {
            response.on_hover_text(label)
        }
    }
}
