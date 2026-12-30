//! Right-aligned, elapsed-time plot. A slow interval gets its full horizontal
//! duration. The axes, cursor and statistics use the same immutable snapshot.
use crate::{state::Controller, theme::*};
use buttercap_controller::period_ms;
use buttercap_ipc::FrameSnapshot;
use eframe::egui::{
    Align2, Color32 as Color, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
    pos2, vec2,
};
use windows_sys::Win32::Foundation::HWND;

const GRID: Color = Color::from_rgb(234, 215, 139);
const TRACE: Color = Color::from_rgb(159, 83, 0);
const TARGET: Color = Color::from_rgb(91, 66, 22);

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

fn dashed(p: &Painter, from: Pos2, end: f32, weight: f32) {
    let mut x = from.x;
    while x < end {
        line(
            p,
            pos2(x, from.y),
            pos2((x + 6.).min(end), from.y),
            weight,
            TARGET,
        );
        x += 10.;
    }
}

fn status(model: &Controller) -> (&'static str, Color) {
    if model.frozen {
        ("Frozen", TEXT)
    } else if model.detached() {
        ("Detached", TEXT)
    } else if model.steam_waiting() {
        ("Steam detected", TEXT)
    } else if !model.mode().live() {
        ("Launch only", TEXT)
    } else if model.active.session.is_none()
        && let Some(age) = model.launch_age()
    {
        if age.as_secs() >= 15 {
            ("No frames", AMBER)
        } else {
            ("Starting", TEXT)
        }
    } else if model.active.session.is_none() {
        ("Idle", TEXT)
    } else if !model.applied {
        ("Applying", AMBER)
    } else if !model.receiving {
        ("Waiting", TEXT)
    } else {
        ("Live", OLIVE)
    }
}

pub fn show(ui: &mut Ui, model: &mut Controller, bounds: Rect, owner: HWND) {
    let p = ui.painter().clone();
    card(&p, bounds);
    let l = bounds.left() + 22.;
    let r = bounds.right() - 22.;
    let t = bounds.top();
    let h = t + 34.;
    let title = words(&p, pos2(l, h), "Frame times", bold(18.), INK);
    let (label, color) = status(model);
    p.circle_filled(pos2(title.right() + 18., h + 1.), 3.6, color);
    words(
        &p,
        pos2(title.right() + 29., h + 1.),
        label,
        body(13.),
        color,
    );
    let request = model.profile().request();
    let ceiling = model.active.ceiling();
    let budget = match (request, ceiling) {
        (a, 0) | (0, a) => period_ms(a),
        (a, b) => period_ms(a.min(b)),
    };
    if budget > 0. {
        dashed(&p, pos2(r - 249., h), r - 231., 2.);
        words(
            &p,
            pos2(r - 224., h),
            if ceiling > 0 && (request == 0 || request > ceiling) {
                "Ceiling"
            } else {
                "Target"
            },
            body(12.5),
            TEXT,
        );
    }
    let ready = !model.frames.samples.is_empty();
    let (pause, sym) = if model.frozen {
        ("Resume graph", Glyph::Play)
    } else {
        ("Freeze graph", Glyph::Pause)
    };
    if button(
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
    if button(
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
    if button(
        ui,
        rect(r - 106., h - 16., 106., 32.),
        "Export CSV",
        Some(Glyph::Export),
        Kind::Bare,
        ready,
    )
    .on_hover_text("Save the visible frame intervals  ·  Ctrl+S")
    .clicked()
    {
        model.export(owner);
    }

    let f = &model.frames;
    let col = (r - l) / 5.;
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
        let x = l + i as f32 * col;
        words(&p, pos2(x, t + 73.), k, body(13.), TEXT);
        let value = if f.samples.is_empty() {
            "—".into()
        } else if i == 0 {
            format!("{v:.1}")
        } else {
            format!("{v:.2}")
        };
        let font = if value.len() >= 7 || (col < 126. && value.len() >= 6) {
            19.
        } else {
            24.
        };
        let value = words(
            &p,
            pos2(x, t + 101.),
            value,
            bold(font),
            if i == 0 && ready { TRACE } else { INK },
        );
        words(
            &p,
            pos2(value.right() + 5., t + 105.),
            if i == 0 { "FPS" } else { "ms" },
            body(12.5),
            TEXT,
        );
    }
    let graph = Rect::from_min_max(
        pos2(l + 51., t + 145.),
        pos2(r - 15., bounds.bottom() - 45.),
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
            GRID,
        );
        p.text(
            pos2(graph.left() - 9., yy),
            Align2::RIGHT_CENTER,
            tick(v),
            body(12.),
            TEXT,
        );
    }
    for (i, label) in ["−10 s", "−7.5 s", "−5 s", "−2.5 s", "Now"]
        .into_iter()
        .enumerate()
    {
        let xx = graph.left() + graph.width() * i as f32 * 0.25;
        p.text(
            pos2(xx, graph.bottom() + 17.),
            if i == 0 {
                Align2::LEFT_CENTER
            } else {
                Align2::CENTER_CENTER
            },
            label,
            body(12.),
            TEXT,
        );
    }
    if budget > 0. {
        dashed(&p, pos2(graph.left(), y(budget)), graph.right(), 1.6);
    }
    if f.samples.is_empty() {
        let label;
        let hint = if model.detached() {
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
        let text = p.layout_no_wrap(hint.into(), body(14.), TEXT);
        let message = Rect::from_center_size(graph.center(), text.size() + vec2(32., 16.));
        p.rect_filled(message, 9, LIGHT);
        p.galley(graph.center() - text.size() / 2., text, TEXT);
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
    for (i, pt) in curve.iter().enumerate() {
        let k = (i * 2) as u32;
        fill.colored_vertex(*pt, GOLD);
        fill.colored_vertex(
            pos2(pt.x, graph.bottom()),
            Color::from_rgba_unmultiplied(255, 220, 39, 34),
        );
        if i > 0 {
            fill.add_triangle(k - 2, k - 1, k);
            fill.add_triangle(k, k - 1, k + 1);
        }
    }
    let trace = p.with_clip_rect(graph.expand(2.));
    trace.add(Shape::mesh(fill));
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
    trace.add(Shape::line(curve, Stroke::new(1.5_f32, TRACE)));
    p.circle(end, 3.8, GOLD, Stroke::new(1.5_f32, INK));
    if let Some((point, sample)) = cursor {
        line(
            &p,
            pos2(point.x, graph.top()),
            pos2(point.x, graph.bottom()),
            1.3,
            TEXT,
        );
        p.circle(point, 4., GOLD, Stroke::new(1.5_f32, INK));
        let label = format!(
            "{:.3} ms   ·   {:.3} ms wait",
            f64::from(sample.duration_us) * 0.001,
            f64::from(sample.wait_us) * 0.001
        );
        let text = p.layout_no_wrap(label, bold(13.), GOLD);
        let size = text.size() + vec2(22., 10.);
        let x = if point.x + size.x + 12. < graph.right() {
            point.x + 12.
        } else {
            point.x - 12. - size.x
        };
        let box_rect = Rect::from_min_size(pos2(x, graph.top() + 3.), size);
        p.rect(box_rect, 8, INK, Stroke::NONE, StrokeKind::Inside);
        p.galley(box_rect.center() - text.size() / 2., text, GOLD);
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
