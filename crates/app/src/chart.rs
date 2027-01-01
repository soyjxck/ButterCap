//! Right-aligned, elapsed-time plot. A slow interval gets its full horizontal
//! duration. The axes, cursor and statistics use the same immutable snapshot.
use crate::{i18n::tr, state::Controller, theme::*};
use buttercap_controller::period_ms;
use buttercap_ipc::FrameSnapshot;
use eframe::egui::{
    Align2, Color32 as Color, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
    pos2, vec2,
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

pub fn show(ui: &mut Ui, model: &mut Controller, bounds: Rect, owner: HWND) {
    let c = model.theme.palette();
    let p = ui.painter().clone();
    c.card(&p, bounds);
    let l = bounds.left() + 22.;
    let r = bounds.right() - 22.;
    let t = bounds.top();
    let h = t + 30.;
    let title = words(&p, pos2(l, h), "Frame times", bold(18.), c.text);
    let (label, color) = status(model);
    let status = p.layout_no_wrap(tr(label).into(), bold(12.5), color);
    let chip = rect(title.right() + 13., h - 12., status.size().x + 32., 24.);
    p.rect_filled(chip, 12, c.surface.lerp_to_gamma(color, 0.10));
    p.circle_filled(chip.left_center() + vec2(12., 0.), 3.3, color);
    p.galley(
        chip.left_center() + vec2(21., -status.size().y / 2.),
        status,
        color,
    );
    let (request, ceiling) = model.graph_limits();
    let budget = match (request, ceiling) {
        (a, 0) | (0, a) => period_ms(a),
        (a, b) => period_ms(a.min(b)),
    };
    if budget > 0. {
        dashed(&p, pos2(r - 259., h), r - 240., 1.8, c.target);
        words(
            &p,
            pos2(r - 234., h),
            if ceiling > 0 && (request == 0 || request > ceiling) {
                "Ceiling"
            } else {
                "Target"
            },
            bold(12.5),
            c.target,
        );
    }
    let ready = !model.frames.samples.is_empty();
    let (pause, sym) = if model.frozen() {
        ("Resume graph", Glyph::Play)
    } else {
        ("Freeze graph", Glyph::Pause)
    };
    if c.button(
        ui,
        rect(r - 172., h - 16., 32., 32.),
        pause,
        Some(sym),
        Kind::Bare,
        ready,
    )
    .clicked()
    {
        model.freeze();
    }
    if c.button(
        ui,
        rect(r - 139., h - 16., 32., 32.),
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
        rect(r - 104., h - 16., 110., 32.),
        "Export CSV",
        Some(Glyph::Export),
        Kind::Bare,
        ready,
    )
    .on_hover_text(format!("{}  ·  Ctrl+S", tr("Export CSV")))
    .clicked()
    {
        model.export(owner);
    }

    let f = &model.frames;
    let compact = bounds.height() < 276.;
    let stats = rect(l, t + 56., r - l, if compact { 60. } else { 68. });
    p.rect_filled(stats, 9, c.well);
    let col = stats.width() / 5.;
    let inset = (col * 0.10).min(18.);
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
        let left = l + i as f32 * col;
        if i > 0 {
            line(
                &p,
                pos2(left, stats.top() + 12.),
                pos2(left, stats.bottom() - 12.),
                1.,
                c.edge,
            );
        }
        let x = left + inset;
        clipped(
            &p,
            rect(x, stats.center().y - 23., col - inset * 2., 20.),
            k,
            body(12.5),
            c.secondary,
        );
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
            c.trace
        } else {
            c.text
        };
        let unit = if i == 0 { "FPS" } else { "ms" };
        let unit = p.layout_no_wrap(unit.into(), body(12.), c.secondary);
        let available = col - inset * 2. - unit.size().x - 4.;
        let size = if compact { 21. } else { 24. };
        let mut number = p.layout_no_wrap(value.clone(), bold(size), color);
        if number.size().x > available {
            number = p.layout_no_wrap(
                value,
                bold((size * available / number.size().x).floor()),
                color,
            );
        }
        let base = stats.center().y + 10.;
        let unit_x = x + number.size().x + 4.;
        p.galley(pos2(x, base - number.size().y / 2.), number, color);
        p.galley(
            pos2(unit_x, base + 3. - unit.size().y / 2.),
            unit,
            c.secondary,
        );
    }
    let graph = Rect::from_min_max(
        pos2(l + 59., stats.bottom() + if compact { 19. } else { 25. }),
        pos2(r - 15., bounds.bottom() - 38.),
    );
    let step = scale(f.max_ms.max(budget));
    let y = |ms: f64| graph.bottom() - graph.height() * (ms / (step * 4.)) as f32;
    for i in 0..=4 {
        if graph.height() < 86. && i % 2 != 0 {
            continue;
        }
        let v = f64::from(i) * step;
        let yy = y(v);
        line(
            &p,
            pos2(graph.left(), yy),
            pos2(graph.right(), yy),
            1.,
            c.edge,
        );
        p.text(
            pos2(graph.left() - 9., yy),
            Align2::RIGHT_CENTER,
            tick(v),
            body(12.),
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
                c.edge.gamma_multiply(0.5),
            );
        }
        p.text(
            pos2(xx, graph.bottom() + 17.),
            if i == 0 {
                Align2::LEFT_CENTER
            } else if i == 4 {
                Align2::RIGHT_CENTER
            } else {
                Align2::CENTER_CENTER
            },
            tr(label),
            body(12.),
            c.secondary,
        );
    }
    let draw_target = || {
        if budget > 0. {
            dashed(
                &p,
                pos2(graph.left(), y(budget)),
                graph.right(),
                1.5,
                c.target,
            );
        }
    };
    if f.samples.is_empty() {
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
        let text = p.layout(tr(hint).into(), body(14.), c.text, graph.width() - 84.);
        let message = Rect::from_center_size(graph.center(), text.size() + vec2(58., 16.));
        p.rect(
            message,
            9,
            c.surface,
            Stroke::new(1_f32, c.edge),
            StrokeKind::Inside,
        );
        icon(
            &p,
            message.left_center() + vec2(22., 0.),
            Glyph::Trace,
            c.trace,
        );
        p.galley(
            message.left_center() + vec2(41., -text.size().y / 2.),
            text,
            c.text,
        );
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
    let stroke = if model.frozen() || !model.receiving {
        c.secondary
    } else if f.dropped > 0 || (budget > 0. && f.mean_ms > budget * 1.05) {
        c.warning
    } else if request > 0 {
        c.positive
    } else {
        c.trace
    };
    let top_fill = stroke.gamma_multiply(0.22);
    let bottom_fill = stroke.gamma_multiply(0.04);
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
    trace.add(Shape::line(curve, Stroke::new(1.8_f32, stroke)));
    p.circle(end, 3.8, c.surface, Stroke::new(2_f32, stroke));
    if let Some((point, sample)) = cursor {
        line(
            &p,
            pos2(point.x, graph.top()),
            pos2(point.x, graph.bottom()),
            1.3,
            c.secondary,
        );
        p.circle(point, 4., c.surface, Stroke::new(2_f32, stroke));
        let label = format!(
            "{:.3} ms   ·   {:.3} ms {}",
            f64::from(sample.duration_us) * 0.001,
            f64::from(sample.wait_us) * 0.001,
            tr("wait")
        );
        let text = p.layout_no_wrap(label, bold(13.), c.on_selected);
        let size = text.size() + vec2(22., 10.);
        let x = if point.x + size.x + 12. < graph.right() {
            point.x + 12.
        } else {
            point.x - 12. - size.x
        };
        let box_rect = Rect::from_min_size(pos2(x, graph.top() + 3.), size);
        p.rect_filled(box_rect, 7, c.selected);
        p.galley(box_rect.center() - text.size() / 2., text, c.on_selected);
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
