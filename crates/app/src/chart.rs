//! Right-aligned, elapsed-time plot. A slow interval gets its full horizontal
//! duration. The axes, cursor and statistics use the same immutable snapshot.
use crate::{i18n::tr, state::Controller, theme::*};
use buttercap_controller::period_ms;
use buttercap_ipc::FrameSnapshot;
use eframe::egui::{
    Align2, Color32 as Color, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2,
};
use windows_sys::Win32::Foundation::HWND;

fn scale(high: f64) -> f64 {
    let rough = (if high <= 0. { 10. } else { high }) * 1.08 / 4.;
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

fn dashed(p: &Painter, from: Pos2, end: f32, weight: f32, color: Color) {
    let mut x = from.x;
    while x < end {
        line(
            p,
            pos2(x, from.y),
            pos2((x + 6.).min(end), from.y),
            weight,
            color,
        );
        x += 10.;
    }
}

fn status(model: &Controller) -> (&'static str, Color) {
    let c = model.theme.palette();
    if model.frozen() {
        ("Frozen", c.secondary)
    } else if model.detached() {
        ("Detached", c.secondary)
    } else if model.detected().is_some() {
        ("Detected", c.secondary)
    } else if model.steam_waiting() {
        ("Steam detected", c.secondary)
    } else if !model.mode().live() {
        ("Launch only", c.secondary)
    } else if model.active.session.is_none()
        && let Some(age) = model.launch_age()
    {
        if age.as_secs() >= 15 {
            ("No frames", c.warning)
        } else {
            ("Starting", c.secondary)
        }
    } else if model.active.session.is_none() {
        ("Idle", c.secondary)
    } else if !model.applied {
        ("Applying", c.warning)
    } else if !model.receiving {
        ("Waiting", c.secondary)
    } else {
        ("Live", c.positive)
    }
}

fn toolbar(
    ui: &mut Ui,
    model: &mut Controller,
    row: Rect,
    owner: HWND,
    budget: f64,
    ceiling: bool,
) {
    let c = model.theme.palette();
    let p = ui.painter().clone();
    let h = row.center().y;
    let title = words(&p, row.left_center(), "Frame times", bold(16.), c.text);
    let (label, color) = status(model);
    let status = p.layout_no_wrap(tr(label).into(), bold(11.5), color);
    let chip = rect(title.right() + 11., h - 10., status.size().x + 28., 20.);
    p.rect_filled(chip, 10, c.surface.lerp_to_gamma(color, 0.09));
    p.circle_filled(chip.left_center() + vec2(10., 0.), 2.8, color);
    p.galley(
        chip.left_center() + vec2(18., -status.size().y / 2.),
        status,
        color,
    );
    // Give translated labels priority over the optional numerical readout.
    let csv = p.layout_no_wrap(tr("Export CSV").into(), bold(13.5), c.text);
    let legend = tr(if ceiling { "Ceiling" } else { "Target" });
    let key = p.layout_no_wrap(legend.into(), body(12.), c.secondary);
    let reserved = if budget > 0. { key.size().x + 68. } else { 12. };
    let csv_width = csv.size().x + 44.;
    let width = if row.right() - chip.right() >= csv_width + 76. + reserved {
        csv_width
    } else {
        32.
    };
    let export = rect(row.right() - width, h - 16., width, 32.);
    let pause = rect(export.left() - 76., h - 16., 32., 32.);
    if budget > 0. {
        let end = pause.left() - 24.;
        let value = p.layout_no_wrap(format!("{legend}  {budget:.2} ms"), body(12.), c.secondary);
        let caption = if end - chip.right() > value.size().x + 40. {
            value
        } else {
            key
        };
        let x = end - caption.size().x;
        dashed(&p, pos2(x - 24., h), x - 8., 1.5, c.target);
        p.galley(pos2(x, h - caption.size().y / 2.), caption, c.secondary);
        line(
            &p,
            pos2(end + 14., h - 8.),
            pos2(end + 14., h + 8.),
            1.,
            c.edge,
        );
    }
    let ready = !model.frames.samples.is_empty();
    let (action, sym) = if model.frozen() {
        ("Resume graph", Glyph::Play)
    } else {
        ("Freeze graph", Glyph::Pause)
    };
    if c.button(ui, pause, action, Some(sym), Kind::Bare, ready)
        .clicked()
    {
        model.freeze();
    }
    if c.button(
        ui,
        pause.translate(vec2(34., 0.)),
        "Clear history",
        Some(Glyph::Reset),
        Kind::Bare,
        ready,
    )
    .clicked()
    {
        model.clear();
    }
    if c.button(
        ui,
        export,
        "Export CSV",
        Some(Glyph::Export),
        Kind::Secondary,
        ready,
    )
    .on_hover_text(format!("{}  ·  Ctrl+S", tr("Export CSV")))
    .clicked()
    {
        model.export(owner);
    }
}

fn metrics(ui: &mut Ui, model: &Controller, stats: Rect, compact: bool, stroke: Color) {
    let p = ui.painter().clone();
    let c = model.theme.palette();
    let f = &model.frames;
    // Keep the first and last columns flush with the panel's inner margins.
    let gutter = (stats.width() * 0.045).clamp(24., 40.);
    let col = (stats.width() + gutter) / 5.;
    let content = col - gutter;
    for (i, (k, v)) in [
        ("Frame rate", f.fps),
        ("Average", f.mean_ms),
        ("99th percentile", f.p99_ms),
        ("Jitter", f.deviation_ms),
        ("Longest", f.max_ms),
    ]
    .into_iter()
    .enumerate()
    {
        let x = stats.left() + i as f32 * col;
        if i > 0 {
            let divider = x - gutter / 2.;
            line(
                &p,
                pos2(divider, stats.top() + 6.),
                pos2(divider, stats.bottom() - 6.),
                1.,
                c.edge,
            );
        }
        let caption = rect(x, stats.top(), content, 18.);
        if clipped(&p, caption, k, body(12.), c.secondary) {
            ui.interact(caption, ui.id().with(("metric", i)), Sense::hover())
                .on_hover_text(tr(k));
        }
        let value = if f.samples.is_empty() {
            "—".into()
        } else if i == 0 {
            format!("{v:.1}")
        } else {
            format!("{v:.2}")
        };
        let color = if f.samples.is_empty() {
            c.secondary
        } else if i == 0 {
            stroke
        } else {
            c.text
        };
        let unit = if i == 0 { "FPS" } else { "ms" };
        let unit = p.layout_no_wrap(unit.into(), body(11.5), c.secondary);
        let available = content - unit.size().x - 5.;
        let size = if compact { 21. } else { 25. };
        let mut number = p.layout_no_wrap(value.clone(), bold(size), color);
        if number.size().x > available {
            number = p.layout_no_wrap(
                value,
                bold((size * available / number.size().x).floor()),
                color,
            );
        }
        let base = stats.bottom() - if compact { 13. } else { 16. };
        let unit_x = x + number.size().x + 5.;
        p.galley(pos2(x, base - number.size().y / 2.), number, color);
        p.galley(
            pos2(unit_x, base + 4. - unit.size().y / 2.),
            unit,
            c.secondary,
        );
    }
}

pub fn show(ui: &mut Ui, model: &mut Controller, bounds: Rect, owner: HWND) {
    let p = ui.painter().clone();
    let c = model.theme.palette();
    c.card(&p, bounds);
    let (request, ceiling) = model.graph_limits();
    let capped = ceiling > 0 && (request == 0 || request > ceiling);
    let budget = period_ms(if capped { ceiling } else { request });
    let compact = bounds.height() < 276.;
    let inner = bounds.shrink2(vec2(22., 0.));
    let row = rect(
        inner.left(),
        inner.top(),
        inner.width(),
        if compact { 49. } else { 55. },
    );
    toolbar(ui, model, row, owner, budget, capped);
    line(&p, row.left_bottom(), row.right_bottom(), 1., c.edge);
    let stats = rect(
        inner.left(),
        row.bottom() + if compact { 6. } else { 11. },
        inner.width(),
        if compact { 46. } else { 54. },
    );
    let f = &model.frames;
    let stroke = if model.frozen() || !model.receiving {
        c.secondary
    } else if f.dropped > 0 || (budget > 0. && f.mean_ms > budget * 1.05) {
        c.warning
    } else if request > 0 {
        c.positive
    } else {
        c.trace
    };
    metrics(ui, model, stats, compact, stroke);
    let step = scale(f.max_ms.max(budget));
    let ticks =
        [0., 1., 2., 3., 4.].map(|i| p.layout_no_wrap(tick(i * step), body(11.5), c.secondary));
    let label_width = ticks.iter().map(|t| t.size().x).fold(38., f32::max);
    let graph = Rect::from_min_max(
        pos2(
            inner.left() + label_width + 12.,
            stats.bottom() + if compact { 16. } else { 22. },
        ),
        pos2(
            inner.right() - 6.,
            bounds.bottom() - if compact { 33. } else { 38. },
        ),
    );
    let y = |ms: f64| graph.bottom() - graph.height() * (ms / (step * 4.)) as f32;
    let empty = f.samples.is_empty();
    let grid = c
        .surface
        .lerp_to_gamma(c.edge, if empty { 0.55 } else { 0.8 });
    for (i, text) in ticks.into_iter().enumerate() {
        if graph.height() < 80. && i % 2 != 0 {
            continue;
        }
        let yy = y(i as f64 * step);
        line(
            &p,
            pos2(graph.left(), yy),
            pos2(graph.right(), yy),
            1.,
            if i == 0 { c.edge } else { grid },
        );
        p.galley(
            pos2(graph.left() - 12. - text.size().x, yy - text.size().y / 2.),
            text,
            c.secondary,
        );
    }
    for (i, label) in ["−10 s", "−7.5 s", "−5 s", "−2.5 s", "Now"]
        .into_iter()
        .enumerate()
    {
        let xx = graph.left() + graph.width() * i as f32 * 0.25;
        if (1..4).contains(&i) {
            line(
                &p,
                pos2(xx, graph.top()),
                pos2(xx, graph.bottom()),
                1.,
                c.surface.lerp_to_gamma(grid, 0.55),
            );
        }
        p.text(
            pos2(xx, graph.bottom() + 16.),
            if i == 0 {
                Align2::LEFT_CENTER
            } else if i == 4 {
                Align2::RIGHT_CENTER
            } else {
                Align2::CENTER_CENTER
            },
            tr(label),
            body(11.5),
            c.secondary,
        );
    }
    let draw_target = || {
        if budget > 0. {
            dashed(
                &p,
                pos2(graph.left(), y(budget)),
                graph.right(),
                1.25,
                c.target,
            );
        }
    };
    if empty {
        draw_target();
        let label;
        let hint = if model.detected().is_some() {
            "Click Attach to connect"
        } else if model.detached() {
            "Choose Attach to resume live control."
        } else if model.steam_waiting() {
            "Steam is running the game. Live control needs a ButterCap connection."
        } else if model.active.session.is_some() {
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
        // Leave the axes and actual target visible while waiting for frames.
        // Keep the hint on one row when possible at the minimum window size.
        let text = p.layout(tr(hint).into(), body(13.), c.secondary, graph.width() - 76.);
        let stacked = graph.height() >= text.size().y + 84.;
        let space = if stacked {
            vec2(32., 65.)
        } else {
            vec2(64., 16.)
        };
        let message = Rect::from_center_size(graph.center(), text.size() + space);
        p.rect_filled(message, 12, c.surface);
        let (at, left) = if stacked {
            let at = message.center_top() + vec2(0., 24.);
            p.circle_filled(at, 17., c.well);
            (at, message.left_top() + vec2(16., 49.))
        } else {
            (
                message.left_center() + vec2(24., 0.),
                message.left_top() + vec2(46., 8.),
            )
        };
        icon(&p, at, Glyph::Trace, c.trace);
        p.galley(left, text, c.secondary);
        return;
    }
    let hover = ui
        .interact(graph, ui.id().with("trace"), Sense::hover())
        .hover_pos();
    let mut curve = Vec::with_capacity(f.samples.len());
    let mut elapsed: u64 = 0;
    for sample in f.samples.iter().rev() {
        let fraction = elapsed as f64 / FrameSnapshot::WINDOW_US as f64;
        curve.push(pos2(
            graph.right() - graph.width() * fraction as f32,
            y(f64::from(sample.duration_us) * 0.001),
        ));
        elapsed += u64::from(sample.duration_us);
    }
    let end = curve[0];
    let mut fill = Mesh::default();
    fill.reserve_vertices(curve.len() * 2);
    let top_fill = stroke.gamma_multiply(0.16);
    let bottom_fill = stroke.gamma_multiply(0.005);
    for (i, pt) in curve.iter().enumerate() {
        let k = (i * 2) as u32;
        fill.colored_vertex(*pt, top_fill);
        fill.colored_vertex(pos2(pt.x, graph.bottom()), bottom_fill);
        if i > 0 {
            fill.add_triangle(k - 2, k - 1, k);
            fill.add_triangle(k, k - 1, k + 1);
        }
    }
    let trace = p.with_clip_rect(graph.expand(2.));
    trace.add(Shape::mesh(fill));
    draw_target();
    let cursor = hover.and_then(|h| {
        if h.x < curve.last()?.x - 3. {
            return None;
        }
        let n = curve.partition_point(|pt| pt.x > h.x).min(curve.len() - 1);
        let i = if n > 0 && (curve[n - 1].x - h.x).abs() < (curve[n].x - h.x).abs() {
            n - 1
        } else {
            n
        };
        Some((curve[i], f.samples[f.samples.len() - 1 - i]))
    });
    trace.add(Shape::line(curve, Stroke::new(1.65_f32, stroke)));
    if model.receiving && !model.frozen() {
        p.circle_filled(end, 7., stroke.gamma_multiply(0.15));
    }
    p.circle(end, 4., stroke, Stroke::new(1.4_f32, c.surface));
    if let Some((point, sample)) = cursor {
        line(
            &p,
            pos2(point.x, graph.top()),
            pos2(point.x, graph.bottom()),
            1.,
            c.secondary.gamma_multiply(0.6),
        );
        p.circle(point, 4., c.surface, Stroke::new(2_f32, stroke));
        let label = format!(
            "{:.3} ms   ·   {:.3} ms {}",
            f64::from(sample.duration_us) * 0.001,
            f64::from(sample.wait_us) * 0.001,
            tr("wait")
        );
        let text = p.layout(label, bold(12.5), c.surface, graph.width() - 22.);
        let size = text.size() + vec2(22., 10.);
        let x = if point.x + size.x + 12. < graph.right() {
            point.x + 12.
        } else {
            (point.x - 12. - size.x).max(graph.left())
        };
        let top = if point.y < graph.center().y {
            graph.bottom() - size.y - 4.
        } else {
            graph.top() + 4.
        };
        let box_rect = Rect::from_min_size(pos2(x, top), size);
        p.rect_filled(box_rect, 7, c.text);
        p.galley(box_rect.center() - text.size() / 2., text, c.surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_and_outliers_fit() {
        for x in [0.4, 1., 2.8, 8.547, 16.68, 21.42, 50., 100., 1450.] {
            let extent = scale(x) * 4.;
            assert!(extent > x && extent <= x * 1.6);
        }
        assert_eq!(tick(2.5), "2.5 ms");
        assert_eq!(tick(10.), "10 ms");
    }
}
