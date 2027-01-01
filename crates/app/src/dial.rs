//! The dashboard's Orbit indicator. The dashboard owns the repaint cadence.
use appearance::Theme;
use gpui::*;
use std::f32::consts::TAU;

const MIDDLE: f32 = 197.;
const INNER: f32 = 143.;

pub fn show(theme: Theme, elapsed: f32, size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            let palette = theme.colors();
            let ink = rgb(palette.text);
            let scale = size / 548.;
            let track = (1.75 * scale).max(1. / window.scale_factor());
            let mut ticks = PathBuilder::stroke(px(track * 1.25));
            for i in 0..52 {
                let angle = (i as f32 + 0.5) * TAU / 52.;
                ticks.move_to(center + offset(angle, 261. * scale));
                ticks.line_to(center + offset(angle, 273. * scale));
            }
            if let Ok(path) = ticks.build() {
                window.paint_path(path, ink);
            }
            for radius in [248., MIDDLE, INNER] {
                let outer = radius * scale + track / 2.;
                window.paint_quad(
                    outline(circle(center, outer), ink, BorderStyle::default())
                        .corner_radii(px(outer))
                        .border_widths(px(track)),
                );
            }
            disc(window, center, 89. * scale, rgb(palette.sun));

            // Start at the resting pose. A paused plot does not stop Orbit.
            let phase = (elapsed % 20.) * TAU / 20.;
            let metal = if theme == Theme::Dark {
                [0x949494, 0xe2e2e2, 0xffffff]
            } else {
                [0, 0x111111, 0x3b3b3b]
            }
            .map(rgb);
            let gold = match theme {
                Theme::Dark => [0x8b5d14, 0xefc03d, 0xfffabf],
                Theme::Light => [0x673609, 0xba7f35, 0xfff5c5],
                Theme::ButterYellow => [0x563008, 0xa36618, 0xffe593],
            }
            .map(rgb);
            let gold_trail = if theme == Theme::Dark {
                gold[2]
            } else {
                gold[0]
            };
            // The outer ring frames the dial. The inner pair share a track and speed.
            for (orbit, bearing, rate, radius, finish, trail) in [
                (MIDDLE, 237., -1., 14., metal, ink),
                (INNER, 121., 2., 10., metal, ink),
                (INNER, -22., 2., 13.5, gold, gold_trail),
            ] {
                let angle = f32::to_radians(bearing) + rate * phase;
                for i in 0..4 {
                    let behind = rate.signum() * (radius + 9. + 12. * i as f32) / orbit;
                    let at = center + offset(angle - behind, (orbit + 9.) * scale);
                    disc(window, at, (2.95 - 0.63 * i as f32) * scale, trail);
                }
                let at = center + offset(angle, orbit * scale);
                sphere(window, at, radius * scale, finish);
            }
        },
    )
    .size(px(size))
    .flex_none()
}

fn offset(angle: f32, r: f32) -> Point<Pixels> {
    let (sin, cos) = angle.sin_cos();
    point(px(cos * r), px(sin * r))
}

fn circle(at: Point<Pixels>, radius: f32) -> Bounds<Pixels> {
    Bounds::centered_at(at, size(px(radius * 2.), px(radius * 2.)))
}

fn disc(window: &mut Window, at: Point<Pixels>, radius: f32, color: Rgba) {
    window.paint_quad(fill(circle(at, radius), color).corner_radii(px(radius)));
}

fn sphere(window: &mut Window, at: Point<Pixels>, radius: f32, [rim, body, glint]: [Rgba; 3]) {
    let shadow = at + point(px(0.), px(0.57 * radius));
    for i in 0..8 {
        disc(
            window,
            shadow,
            radius * (1.42 - i as f32 * 0.1),
            rgba(3 + 2 * i),
        );
    }
    // Shift each smaller disc toward the light as the marker travels.
    for i in 0..=16 {
        let t = i as f32 / 16.;
        let color = rim.blend(body.alpha(2. * t)).blend(glint.alpha(t.powi(4)));
        let center = at + point(px(-0.15 * radius * t), px(-0.31 * radius * t));
        disc(window, center, radius * (1. - 0.92 * t), color);
    }
}
