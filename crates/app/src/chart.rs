//! The axes, cursor and statistics share a single immutable frame snapshot.
use std::{cell::Cell, rc::Rc};

use appearance::{Colors, Theme};
use buttercap_controller::period_ms;
use buttercap_ipc::{FrameSnapshot, Interval};
use gpui::{prelude::*, *};

use crate::{i18n::tr, state::Controller, theme::*, ui::Desktop};

#[derive(Default)]
pub struct Graph {
    metrics: Option<FocusHandle>,
    trace: Option<FocusHandle>,
    // Mouse events use window coordinates. The canvas records its actual
    // origin during prepaint, including any offset in the parent layout.
    origin: Rc<Cell<Pixels>>,
    pointer: Option<f32>,
    moved: bool,
    selected: Option<usize>,
}

impl Graph {
    fn reset(&mut self) {
        self.pointer = None;
        self.selected = None;
        self.moved = false;
    }

    fn navigate(&mut self, count: usize, key: &str) -> bool {
        let Some(last) = count.checked_sub(1) else {
            return false;
        };
        let at = self.selected.unwrap_or(last).min(last);
        self.selected = Some(match key {
            "left" => at.saturating_sub(1),
            "right" => (at + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return false,
        });
        // A parked pointer must not undo a keyboard or accessibility action.
        self.pointer = None;
        self.moved = false;
        true
    }

    fn cursor(&mut self, curve: &[Point<f32>], focused: bool) -> Option<usize> {
        let last = curve.len().checked_sub(1)?;
        let hovered = self.pointer.and_then(|x| nearest_sample(curve, x));
        if std::mem::take(&mut self.moved) && focused && hovered.is_some() {
            self.selected = hovered;
        }
        if focused {
            Some(self.selected.unwrap_or(last).min(last))
        } else {
            hovered
        }
    }
}

fn scale(high: f64) -> f64 {
    // Keep 6% headroom for peaks and the cursor without jumping from a
    // 16 ms range to 20 ms for frames just under 15 ms.
    let rough = (if high <= 0. { 10. } else { high }) * 1.06 / 4.;
    let decade = 10f64.powf(rough.log10().floor());
    let unit = [1., 1.25, 1.5, 2., 2.5, 3., 4., 5., 6., 8., 10.]
        .into_iter()
        .find(|&u| u * decade >= rough)
        .unwrap_or(10.);
    unit * decade
}

fn tick(v: f64) -> String {
    let s = format!("{v:.3}");
    format!("{} ms", s.trim_end_matches('0').trim_end_matches('.'))
}

// The curve runs right to left, but keyboard navigation and the exported
// sample numbers both run from the oldest frame to the newest.
fn nearest_sample(curve: &[Point<f32>], x: f32) -> Option<usize> {
    if x < curve.last()?.x - 3. {
        return None;
    }
    let n = curve.partition_point(|pt| pt.x > x).min(curve.len() - 1);
    let i = if n > 0 && (curve[n - 1].x - x).abs() < (curve[n].x - x).abs() {
        n - 1
    } else {
        n
    };
    Some(curve.len() - 1 - i)
}

fn reading(samples: &[Interval], index: usize, numbered: bool) -> String {
    let sample = samples[index];
    let value = format!(
        "{:.3} ms   ·   {:.3} ms {}",
        f64::from(sample.duration_us) * 0.001,
        f64::from(sample.wait_us) * 0.001,
        tr("wait")
    );
    if numbered {
        format!("{} / {}   ·   {value}", index + 1, samples.len())
    } else {
        value
    }
}

fn empty_hint(model: &Controller) -> String {
    let label;
    let hint = if let Some(message) = crate::ui::connection_hint(model) {
        message
    } else if model.detected().is_some() {
        "Click Attach to connect"
    } else if model.detached() {
        "Choose Attach to resume live control."
    } else if model.steam_waiting() {
        "Steam is running the game. Live control needs a ButterCap connection."
    } else if model.active.session.is_some() || crate::ui::demo_starting(model) {
        "Waiting for the next frame…"
    } else if model.active.demo {
        "Start the demo to see live frame times."
    } else if let Some(request) = model.startup_request() {
        label = format!(
            "Requested {} FPS at launch. No live readings.",
            buttercap_controller::format_rate(request)
        );
        &label
    } else if !model.mode().live() {
        "Game launch options don’t report frame times."
    } else if let Some(age) = model.launch_age() {
        if model.mode().uses_dxgi_injection() {
            if age.as_secs() >= 15 {
                "No runtime-hook frames yet. The game may use another renderer or have blocked the hook."
            } else {
                "Game started. Waiting for the runtime Direct3D/OpenGL hook to report frames..."
            }
        } else if model.mode().uses_dxgi_proxy() {
            if age.as_secs() >= 15 {
                "No DXGI frames yet. Check the rendering EXE and installed proxy."
            } else {
                "Game started. Waiting for DXGI Present frames..."
            }
        } else {
            match (model.mode().uses_vulkan(), age.as_secs() >= 15) {
                (true, true) => "No frames yet. Check the game EXE and Vulkan mode.",
                (true, false) => "Game started. Waiting for Vulkan frames…",
                (false, true) => "No frames. This game needs a ButterCap integration.",
                (false, false) => "Waiting for the game’s ButterCap plug-in…",
            }
        }
    } else {
        "Launch from Play options to see live frame times."
    };

    tr(hint).to_owned()
}

// Butter Yellow uses a dark instrument panel, including its hover and focus states.
fn palette(theme: Theme) -> (Theme, Colors) {
    let (controls, surface, text) = match theme {
        Theme::ButterYellow => (Theme::Dark, 0x151411, 0xfff8e0),
        _ => (theme, theme.colors().bar, theme.colors().text),
    };
    let mix = |amount| u32::from(rgb(surface).blend(rgb(text).alpha(amount))) >> 8;
    (
        controls,
        Colors {
            surface,
            text,
            target: theme.colors().target,
            secondary: mix(0.9),
            disabled: mix(0.55),
            edge: mix(0.27),
            outline: mix(0.68),
            ..controls.colors()
        },
    )
}

fn rule(x: f32, y: f32, w: f32, h: f32, color: u32) -> Div {
    at(x, y, w, h).bg(rgb(color))
}

fn toolbar(
    model: &Controller,
    window: &Window,
    cx: &mut Context<Desktop>,
    w: f32,
    theme: Theme,
    c: Colors,
) -> (Div, f64) {
    let mut row = at(0., 0., w, 43.)
        .child(rule(0., 0., w, 1., model.theme.colors().edge))
        .child(rule(18., 42., w - 36., 1., c.outline));
    let title = tr("Frame times");
    let title_w = measure(window, title, 20., FontWeight::BOLD).ceil() + 2.;
    row = row.child(at(18., 0., title_w, 42.).flex().items_center().child(label(
        title,
        20.,
        FontWeight::BOLD,
        c.text,
    )));
    let csv = tr("Export CSV");
    let csv_w = measure(window, csv, 14., FontWeight::SEMIBOLD).ceil() + 46.;
    let show_csv = w - 36. - title_w >= csv_w + 340.;
    let export_w = if show_csv { csv_w } else { 36. };
    let export_x = w - 13. - export_w;
    let pause_x = export_x - 115.;
    let ready = !model.frames.samples.is_empty();
    let ink = if ready { c.text } else { c.disabled };
    let (action, symbol) = if model.frozen() {
        (tr("Resume graph"), Glyph::Play)
    } else {
        (tr("Freeze graph"), Glyph::Pause)
    };
    let pause = button(
        cx,
        theme,
        "chart-freeze",
        "",
        Kind::Bare,
        ready,
        |this, _, _| {
            this.model.freeze();
            this.graph.reset();
        },
    )
    .aria_label(action)
    .tooltip(hint(action, theme))
    .px_0()
    .w(px(36.))
    .h(px(34.))
    .child(glyph(symbol, ink, 19.));
    let clear = button(
        cx,
        theme,
        "chart-clear",
        "",
        Kind::Bare,
        ready,
        |this, _, _| {
            this.model.clear();
            this.graph.reset();
        },
    )
    .aria_label(tr("Clear history"))
    .tooltip(hint(tr("Clear history"), theme))
    .px_0()
    .w(px(36.))
    .h(px(34.))
    .child(glyph(Glyph::Reset, ink, 19.));
    let export = button(
        cx,
        theme,
        "chart-export",
        "",
        Kind::Bare,
        ready,
        |this, _, _| {
            this.model.export();
        },
    )
    .aria_label(csv)
    .tooltip(hint(format!("{csv}  ·  Ctrl+S"), theme))
    .px_0()
    .w(px(export_w))
    .h(px(34.))
    .gap(px(7.))
    .child(glyph(Glyph::Export, ink, 19.))
    .when(show_csv, |el| {
        el.child(label(csv, 14., FontWeight::SEMIBOLD, ink))
    });
    row = row
        .child(at(pause_x, 4., 36., 34.).child(pause))
        .child(at(pause_x + 46., 4., 36., 34.).child(clear))
        .child(rule(export_x - 15., 10., 1., 22., c.outline))
        .child(at(export_x, 4., export_w, 34.).child(export));
    let mut right = pause_x - 12.;
    if model.frozen() {
        let frozen = tr("Frozen");
        let width = measure(window, frozen, 13.5, FontWeight::SEMIBOLD).ceil() + 2.;
        row = row.child(
            at(right - width, 0., width, 42.)
                .flex()
                .items_center()
                .child(label(frozen, 13.5, FontWeight::SEMIBOLD, c.trace)),
        );
        right -= width + 14.;
    }
    let (request, ceiling) = model.graph_limits();
    let capped = ceiling > 0 && (request == 0 || request > ceiling);
    let budget = period_ms(if capped { ceiling } else { request });
    if budget > 0. {
        let x = 18. + title_w + if w > 836. { 30. } else { 16. };
        let key = tr(if capped { "Ceiling" } else { "Target" });
        let caption = format!("{key} {budget:.2} ms");
        let width = (right - x).max(0.);
        let short = measure(window, &caption, 14.5, FontWeight::NORMAL) + 41. > width;
        let shown = if short {
            format!("{budget:.2} ms")
        } else {
            caption.clone()
        };
        let legend = at(x, 0., width, 42.).id("chart-legend");
        let mut legend =
            readable(legend, caption.clone()).when(short, |el| el.tooltip(hint(caption, theme)));
        for i in 0..3 {
            legend = legend.child(rule(i as f32 * 10., 20., 6., 2.5, c.target));
        }
        row = row.child(
            legend.child(
                at(41., 0., (width - 41.).max(0.), 42.)
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(
                        label(
                            shown,
                            if short { 13.5 } else { 14.5 },
                            FontWeight::NORMAL,
                            c.text,
                        )
                        .truncate(),
                    ),
            ),
        );
    }
    (row, budget)
}

fn metrics(
    model: &Controller,
    focus: &FocusHandle,
    window: &Window,
    w: f32,
    h: f32,
    theme: Theme,
    c: Colors,
) -> (Stateful<Div>, Option<Div>) {
    let f = &model.frames;
    let empty = f.samples.is_empty();
    // The last rate stays visible while a game is paused. Don't show it as live.
    let paused = !empty && !model.receiving && !model.frozen();
    let ink = if paused { c.disabled } else { c.text };
    let rate = if empty {
        "—".to_owned()
    } else {
        format!("{:.1}", f.fps)
    };
    let duration = |ms: f64| {
        if empty {
            "— ms".to_owned()
        } else {
            format!("{ms:.2} ms")
        }
    };
    let top = (h * 0.36).min(80.);
    let mut size = (top * 0.85).min(60.);
    let natural = measure(window, &rate, size, FontWeight::BOLD)
        + measure(window, "FPS", size * 0.47, FontWeight::BOLD);
    size *= ((w - 8.) / natural).min(1.);
    let mut rows = at(18., 48., w, h)
        .child(
            at(0., 0., w, top)
                .flex()
                .items_center()
                .gap(px(6.))
                .child(label(rate.clone(), size, FontWeight::BOLD, ink))
                .child(label("FPS", size * 0.47, FontWeight::BOLD, ink).mt(px(size * 0.32))),
        )
        .child(rule(0., top, w, 1., c.outline));
    let mut summary = format!("{}  {rate} FPS", tr("Frame rate"));
    if paused {
        summary.push_str(&format!("  ·  {}", tr("Waiting")));
    }
    let row_h = (h - top) / 3.;
    let body = if w < 180. { 13. } else { 14. };
    for (i, (key, ms)) in [
        ("Average", f.mean_ms),
        ("99th percentile", f.p99_ms),
        ("Jitter", f.deviation_ms),
    ]
    .into_iter()
    .enumerate()
    {
        let y = top + i as f32 * row_h;
        let value = duration(ms);
        summary.push_str(&format!("\n{}  {value}", tr(key)));
        rows = rows
            .child(
                at(0., y, w, row_h)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        label(tr(key), body, FontWeight::NORMAL, c.text)
                            .min_w_0()
                            .truncate(),
                    )
                    .child(label(value, body, FontWeight::NORMAL, c.text).flex_none()),
            )
            .child(rule(0., y + row_h, w, 1., c.outline));
    }
    summary.push_str(&format!("\n{}  {}", tr("Longest"), duration(f.max_ms)));
    let popup = if focus.is_focused(window) && window.last_input_was_keyboard() {
        let width = summary
            .lines()
            .map(|s| measure(window, s, 13., FontWeight::NORMAL))
            .fold(0., f32::max)
            + 26.;
        Some(
            at(w + 30., 50., width, 118.)
                .bg(rgb(c.surface))
                .border_1()
                .border_color(rgb(c.outline))
                .rounded(px(6.))
                .shadow_md()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(3.))
                .px(px(11.))
                .children(
                    summary
                        .lines()
                        .map(|line| label(line, 13., FontWeight::NORMAL, c.text)),
                ),
        )
    } else {
        None
    };
    let panel = rows
        .id("chart-metrics")
        .role(Role::Group)
        .aria_label(summary.clone())
        .track_focus(focus)
        .tooltip(hint(summary, theme))
        .focus_visible(|style| style.border_1().border_color(rgb(c.target)));
    (panel, popup)
}

const SECONDS: usize = (FrameSnapshot::WINDOW_US / 1_000_000) as usize;

#[derive(Clone, Copy)]
struct Plot {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    step: f64,
}

impl Plot {
    fn y(&self, ms: f64) -> f32 {
        self.height * (1. - (ms / (self.step * 4.)) as f32)
    }

    fn curve(&self, samples: &[Interval]) -> Vec<Point<f32>> {
        // Intervals have unequal widths. Anchor the newest frame to "Now".
        let mut elapsed = 0_u64;
        samples
            .iter()
            .rev()
            .map(|sample| {
                let fraction = elapsed as f64 / FrameSnapshot::WINDOW_US as f64;
                elapsed += u64::from(sample.duration_us);
                point(
                    self.width * (1. - fraction as f32),
                    self.y(f64::from(sample.duration_us) * 0.001),
                )
            })
            .collect()
    }

    fn draw(
        &self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        curve: &[Point<f32>],
        cursor: Option<Point<f32>>,
        budget: f64,
        (stroke, c): (u32, Colors),
    ) {
        let pos = |p: Point<f32>| bounds.origin + point(px(p.x), px(p.y));
        let line = |x: f32, y: f32, w: f32, h: f32, color: u32| {
            fill(
                Bounds::new(pos(point(x, y)), size(px(w), px(h))),
                rgb(color),
            )
        };
        for i in 0..=4 {
            let y = self.height * (i as f32 / 4.);
            window.paint_quad(line(
                0.,
                y,
                self.width,
                1.,
                if i == 4 { c.outline } else { c.edge },
            ));
        }
        for i in 0..=SECONDS {
            let x = self.width * (i as f32 / SECONDS as f32);
            window.paint_quad(line(
                x,
                0.,
                1.,
                self.height,
                if i == 0 { c.outline } else { c.edge },
            ));
            window.paint_quad(line(x, self.height, 1., 7., c.outline));
        }
        if let Some((first, rest)) = curve.split_first() {
            let mut path = PathBuilder::stroke(px(1.55));
            path.move_to(pos(*first));
            for p in rest {
                path.line_to(pos(*p));
            }
            if let Ok(path) = path.build() {
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: bounds.dilate(px(2.)),
                    }),
                    |window| {
                        window.paint_path(path, rgb(stroke));
                    },
                );
            }
        }
        // A steady trace may coincide exactly with the target.
        if budget > 0. {
            let mut x = 0.;
            while x < self.width {
                window.paint_quad(line(
                    x,
                    self.y(budget) - 0.75,
                    (self.width - x).min(6.),
                    1.5,
                    c.target,
                ));
                x += 10.;
            }
        }
        if let Some(end) = curve.first() {
            let dot = Bounds::centered_at(pos(*end), size(px(4.4), px(4.4)));
            window.paint_quad(fill(dot, rgb(stroke)).corner_radii(px(2.2)));
        }
        if let Some(p) = cursor {
            window.paint_quad(line(p.x, 0., 1., self.height, c.outline));
            let dot = Bounds::centered_at(pos(p), size(px(8.), px(8.)));
            window.paint_quad(
                fill(dot, rgb(c.surface))
                    .corner_radii(px(4.))
                    .border_widths(px(2.))
                    .border_color(rgb(stroke)),
            );
        }
    }
}

fn axes(
    window: &Window,
    cx: &mut Context<Desktop>,
    divider: f32,
    w: f32,
    h: f32,
    step: f64,
    c: Colors,
) -> (Div, Plot) {
    let font_size = if w - divider < 600. { 12. } else { 13. };
    let ticks = [0., 1., 2., 3., 4.].map(|i| tick(i * step));
    let width = ticks
        .iter()
        .map(|s| measure(window, s, font_size, FontWeight::NORMAL))
        .fold(34., f32::max)
        .ceil()
        + 1.;
    let left = divider + width + 21.;
    let plot = Plot {
        left,
        top: 62.,
        width: (w - left - 20.).max(1.),
        height: (h - 101.).max(1.),
        step,
    };
    let bottom = plot.top + plot.height;
    let mut axes = at(0., 0., w, h);
    for (i, text) in ticks.into_iter().enumerate() {
        let y = bottom - plot.height * (i as f32 / 4.);
        axes = axes.child(
            at(left - 8. - width, y - 10., width, 20.)
                .flex()
                .items_center()
                .justify_end()
                .child(label(text, font_size, FontWeight::NORMAL, c.text)),
        );
    }
    let spacing = plot.width / SECONDS as f32;
    let compact =
        spacing < 45_f32.max(measure(window, tr("Now"), font_size, FontWeight::NORMAL) + 8.);
    for i in 0..=SECONDS {
        if compact && i % 2 == 1 {
            continue;
        }
        let text = if i == 0 {
            tr("Now").to_owned()
        } else {
            format!("−{i} s")
        };
        let x = left + plot.width - spacing * i as f32;
        let width = measure(window, &text, font_size, FontWeight::NORMAL).ceil() + 2.;
        axes = axes.child(
            at(
                (x - width / 2.).min(w - 6. - width),
                bottom + 10.,
                width,
                20.,
            )
            .flex()
            .items_center()
            .justify_center()
            .child(label(text, font_size, FontWeight::NORMAL, c.text)),
        );
    }
    let axis = at(0., h - 27., w, 27.)
        .id("chart-time-axis")
        .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
            if ev.click_count() == 2 {
                this.model.open_running();
                cx.notify();
            }
        }));
    (axes.child(axis), plot)
}

fn trace(
    this: &mut Desktop,
    window: &Window,
    cx: &mut Context<Desktop>,
    plot: Plot,
    budget: f64,
    c: Colors,
) -> Stateful<Div> {
    let model = &this.model;
    let graph = &mut this.graph;
    let f = &model.frames;
    let count = f.samples.len();
    let frozen = model.frozen() && count > 0;
    if !frozen {
        graph.selected = None;
    }
    let focus = graph
        .trace
        .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
        .clone();
    let focused = frozen && focus.is_focused(window);
    let stroke = if frozen || !model.receiving {
        c.secondary
    } else if f.dropped > 0 || (budget > 0. && f.mean_ms > budget * 1.05) {
        c.warning
    } else {
        c.text
    };
    let curve = plot.curve(&f.samples);
    let index = graph.cursor(&curve, focused);
    let cursor = index.map(|i| curve[count - 1 - i]);
    let origin = graph.origin.clone();
    let mut chart = at(plot.left, plot.top, plot.width, plot.height)
        .id("chart-trace")
        .child(
            canvas(
                move |bounds, _, _| origin.set(bounds.origin.x),
                move |bounds, _, window, _| {
                    plot.draw(window, bounds, &curve, cursor, budget, (stroke, c));
                },
            )
            .size_full(),
        );

    if count == 0 {
        let message = empty_hint(model);
        return chart.child(
            at(0., 0., plot.width, plot.height)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .max_w(px(plot.width - 10.))
                        .px(px(16.))
                        .py(px(8.))
                        .bg(rgb(c.surface))
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .child(glyph(Glyph::Trace, c.target, 18.))
                        .child(
                            readable(
                                label(&message, 13.5, FontWeight::NORMAL, c.text)
                                    .id("chart-message"),
                                message,
                            )
                            .min_w_0(),
                        ),
                ),
        );
    }
    chart = chart
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            let graph = &mut this.graph;
            graph.pointer = Some((event.position.x - graph.origin.get()).into());
            graph.moved = true;
            cx.notify();
        }))
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if !hovered {
                this.graph.pointer = None;
                this.graph.moved = false;
                cx.notify();
            }
        }));
    if frozen {
        let selected = index.or(graph.selected).unwrap_or(count - 1).min(count - 1);
        chart = chart
            .track_focus(&focus)
            .role(Role::Slider)
            .aria_label(tr("Frame times"))
            .aria_min_numeric_value(1.)
            .aria_max_numeric_value(count as f64)
            .aria_numeric_value_step(1.)
            .aria_numeric_value((selected + 1) as f64)
            .aria_value(reading(&f.samples, selected, true))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers == Modifiers::default()
                    && this.graph.navigate(count, event.keystroke.key.as_str())
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        for (action, key, enabled) in [
            (AccessibleAction::Decrement, "left", selected > 0),
            (AccessibleAction::Increment, "right", selected + 1 < count),
        ] {
            if enabled {
                let view = cx.entity().downgrade();
                chart = chart.on_a11y_action(action, move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(handle) = &this.graph.trace {
                            handle.focus(window, cx);
                        }
                        this.graph.selected = Some(selected);
                        this.graph.navigate(count, key);
                        cx.notify();
                    });
                });
            }
        }
        if focused {
            chart = chart.child(
                at(-3., -3., plot.width + 6., plot.height + 6.)
                    .border_1()
                    .border_color(rgb(c.target))
                    .rounded(px(3.)),
            );
        }
    }
    if let (Some(p), Some(index)) = (cursor, index) {
        let text = reading(&f.samples, index, focused);
        let width =
            (measure(window, &text, 12.5, FontWeight::SEMIBOLD).ceil() + 22.).min(plot.width);
        let x = if p.x + width + 12. < plot.width {
            p.x + 12.
        } else {
            (p.x - width - 12.).max(0.)
        };
        let y = if p.y < plot.height / 2. {
            plot.height - 31.
        } else {
            4.
        };
        chart = chart.child(
            at(x, y, width, 27.)
                .bg(rgb(c.text))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .child(label(text, 12.5, FontWeight::SEMIBOLD, c.surface).truncate()),
        );
    }
    chart
}

pub fn show(this: &mut Desktop, window: &Window, cx: &mut Context<Desktop>, w: f32, h: f32) -> Div {
    let (theme, c) = palette(this.model.theme);
    let (toolbar, budget) = toolbar(&this.model, window, cx, w, theme, c);
    let divider = (w * 0.202).clamp(206., 330.);
    let f = &this.model.frames;
    let metrics_focus = this
        .graph
        .metrics
        .get_or_insert_with(|| cx.focus_handle().tab_stop(true));
    let (stats, popup) = metrics(
        &this.model,
        metrics_focus,
        window,
        divider - 32.,
        h - 72.,
        theme,
        c,
    );
    let step = scale(f.max_ms.max(budget));
    let (axes, plot) = axes(window, cx, divider, w, h, step, c);
    div()
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .bg(rgb(c.surface))
        .overflow_hidden()
        .child(toolbar)
        .child(stats)
        .child(rule(divider, 54., 1., h - 66., c.outline))
        .child(axes)
        .child(trace(this, window, cx, plot, budget, c))
        .children(popup)
}

#[cfg(test)]
mod tests {
    use super::{Graph, Plot, nearest_sample, reading, scale, tick};
    use buttercap_ipc::{FrameSnapshot, Interval};
    use gpui::point;

    #[test]
    fn pointer_selects_chronological_sample_across_uneven_intervals() {
        let curve = [point(100., 4.), point(95., 9.), point(30., 0.)];
        assert_eq!(nearest_sample(&curve, 25.), None);
        assert_eq!(nearest_sample(&curve, 50.), Some(0));
        assert_eq!(nearest_sample(&curve, 90.), Some(1));
        assert_eq!(nearest_sample(&curve, 99.), Some(2));
        assert_eq!(nearest_sample(&curve[..1], 100.), Some(0));
    }

    #[test]
    fn frozen_keyboard_cursor_follows_the_same_sample_after_resize() {
        let samples = [1, 2, 3].map(|n| Interval {
            duration_us: n * 1000,
            wait_us: n * 10,
        });
        let mut graph = Graph {
            pointer: Some(200.),
            ..Default::default()
        };
        let mut draw = |key: Option<&str>, scale: f32| {
            if let Some(key) = key {
                assert!(graph.navigate(samples.len(), key));
            }
            let curve = [300., 180., 100.].map(|x| point(x * scale, 45.));
            let index = graph.cursor(&curve, true).expect("frozen keyboard readout");
            (
                curve[curve.len() - 1 - index],
                reading(&samples, index, true),
            )
        };
        assert_eq!(draw(None, 1.).0.x, 300.);
        draw(None, 1.);
        let (_, reading) = draw(Some("left"), 1.);
        assert!(reading.starts_with("2 / 3   ·   2.000 ms   ·   0.020 ms"));
        assert_eq!(draw(None, 2.).0.x, 360.);
        assert_eq!(draw(Some("home"), 2.).0.x, 200.);
        assert_eq!(draw(Some("left"), 2.).0.x, 200.);
        assert_eq!(draw(Some("right"), 2.).0.x, 360.);
        assert_eq!(draw(Some("end"), 2.).0.x, 600.);
        assert_eq!(draw(Some("right"), 2.).0.x, 600.);
    }

    #[test]
    fn mouse_motion_moves_frozen_cursor_until_keyboard_navigation() {
        let curve = [300., 180., 100.].map(|x| point(x, 45.));
        let mut graph = Graph {
            pointer: Some(200.),
            moved: true,
            ..Default::default()
        };
        assert_eq!(graph.cursor(&curve, true), Some(1));
        assert!(graph.navigate(3, "left"));
        assert_eq!(graph.cursor(&curve, true), Some(0));
        assert_eq!(graph.cursor(&curve, false), None);
        graph.reset();
        assert_eq!(graph.cursor(&curve, true), Some(2));
        assert!(!graph.navigate(0, "end"));
        assert_eq!(graph.cursor(&[], true), None);
    }

    #[test]
    fn trace_spacing_matches_duration_instead_of_sample_count() {
        let plot = Plot {
            left: 10.,
            top: 20.,
            width: FrameSnapshot::WINDOW_US as f32 / 1000.,
            height: 100.,
            step: 25.,
        };
        let samples = [2, 5, 11].map(|n| Interval {
            duration_us: n * 1000,
            wait_us: 0,
        });
        let curve = plot.curve(&samples);
        assert_eq!(curve[0], point(plot.width, 89.));
        assert!((curve[0].x - curve[1].x - 11.).abs() < 0.001);
        assert!((curve[1].x - curve[2].x - 5.).abs() < 0.001);
    }

    #[test]
    fn target_and_outliers_fit() {
        for x in [0.4, 1., 2.8, 8.547, 16.68, 21.42, 50., 100., 1450.] {
            let extent = scale(x) * 4.;
            assert!(extent > x && extent <= x * 1.6);
        }
        assert_eq!(scale(14.93), 4.);
        assert_eq!(tick(2.5), "2.5 ms");
        assert_eq!(tick(10.), "10 ms");
    }
}
