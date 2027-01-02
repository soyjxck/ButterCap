//! The limit switch, step buttons, presets and frame budget readout.
use super::{Desktop, Layout};
use crate::{
    i18n::tr,
    state::Controller,
    theme::{Glyph, Kind, PRESETS, button, glyph, hint, label, readable, switch},
};
use buttercap_controller::{Profile, format_rate, period_ms};
use gpui::{prelude::*, *};
use std::time::{Duration, Instant};

/// A released step button generates a click even after it has started repeating.
pub(super) struct HeldStep {
    delta: i32,
    next: Instant,
    repeated: bool,
}

pub(super) fn period_text(model: &Controller, profile: Profile) -> String {
    let (_, ceiling) = model.graph_limits();
    // A frozen chart retains its ceiling while the live request can still change.
    let effective = Profile {
        milli_fps: model.base_request(),
        ..profile
    }
    .effective(ceiling);
    match (effective, profile.enabled) {
        _ if model.detached() => format!("{}  ·  {}", tr("Detached"), tr("Edit limit")),
        _ if super::target::connection_hint(model).is_some() => {
            format!("{}  ·  {}", tr("Saved limit"), tr("No frames"))
        }
        _ if model.detected().is_some() => tr("Ready to attach").into(),
        (_, true) if model.multiplier() > 1 => format!(
            "{}×  ·  {} {}  ·  {:.2} ms",
            model.multiplier(),
            format_rate(effective),
            tr("base FPS"),
            period_ms(effective)
        ),
        _ if model.steam_waiting() => format!("Steam  ·  {}", tr("No connection")),
        _ if !model.mode().live() => "Applies at launch".into(),
        (0, _) => "No ButterCap limit".into(),
        (rate, true) if rate == profile.milli_fps => {
            format!("{:.2} {}", period_ms(rate), tr("ms per frame"))
        }
        (rate, _) => format!(
            "{}  ·  {} FPS  ·  {:.2} ms",
            tr("Ceiling"),
            format_rate(rate),
            period_ms(rate)
        ),
    }
}

impl Desktop {
    pub(super) fn repeat_step(&mut self, now: Instant, cx: &mut Context<Self>) {
        if let Some(held) = &mut self.repeat
            && now >= held.next
        {
            self.model.step(held.delta);
            held.next = now + Duration::from_millis(70);
            held.repeated = true;
            cx.notify();
        }
    }

    fn stepper(&self, delta: i32, dim: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = self.model.theme;
        let c = theme.colors();
        let (id, caption, icon) = if delta > 0 {
            ("increase", "Increase FPS", Glyph::Plus)
        } else {
            ("decrease", "Decrease FPS", Glyph::Minus)
        };
        button(
            cx,
            theme,
            id,
            "",
            Kind::Secondary,
            true,
            move |this, _, _| {
                if !this.repeat.take().is_some_and(|held| held.repeated) {
                    this.model.step(delta);
                }
            },
        )
        .size(px(dim))
        .px_0()
        .bg(rgb(c.canvas))
        .aria_label(tr(caption).to_owned())
        .child(glyph(icon, c.text, dim * 0.55))
        .tooltip(hint(tr(caption), theme))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, _| {
                this.repeat = Some(HeldStep {
                    delta,
                    next: Instant::now() + Duration::from_millis(420),
                    repeated: false,
                });
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.repeat = None),
        )
        .on_hover(cx.listener(|this, inside: &bool, _, _| {
            if !inside {
                this.repeat = None
            }
        }))
    }

    fn presets(&self, layout: &Layout, profile: Profile, cx: &mut Context<Self>) -> Div {
        let model = &self.model;
        let theme = model.theme;
        let c = theme.colors();
        let scale = layout.scale;
        let gap = (9. * scale).max(5.);
        let mut presets = layout
            .row(0.755, (56. * scale).max(33.))
            .gap(px(gap))
            .pr(px(1.));
        for fps in PRESETS {
            let rate = fps * 1000;
            let selected = profile.enabled && profile.milli_fps == rate;
            let hint_text = format!(
                "{:.2} {}",
                period_ms(buttercap_ipc::base_rate(rate, model.multiplier())),
                tr("ms per frame")
            );
            let mut key = button(
                cx,
                theme,
                ("preset", fps as usize),
                fps.to_string(),
                Kind::Choice(selected),
                true,
                move |this, _, _| this.model.rate(rate),
            )
            .px_0()
            .h_full()
            .flex_1()
            .min_w_0()
            .text_size(px(33. * scale))
            .font_weight(FontWeight::BOLD)
            .tooltip(hint(hint_text, theme));
            if selected {
                key = key.bg(rgb(c.selected)).text_color(rgb(c.on_selected));
            } else {
                key = key.bg(rgb(c.canvas));
            }
            presets = presets.child(key);
        }

        presets
    }

    pub(super) fn limit(&self, layout: &Layout, window: &Window, cx: &mut Context<Self>) -> Div {
        let model = &self.model;
        let theme = model.theme;
        let c = theme.colors();
        let scale = layout.scale;
        let profile = model.profile();

        let msg = period_text(model, profile);
        let toggle = button(
            cx,
            theme,
            "toggle-limit",
            "",
            Kind::Bare,
            true,
            |this, _, _| {
                let pressed = this.pressed.take();
                let shown = pressed.unwrap_or(this.model.profile().enabled);
                // A quick tap arrives before the number field lost its focus.
                this.model.commit_edit(false);
                this.model.set(Profile {
                    enabled: !shown,
                    ..this.model.profile()
                });
            },
        )
        // Pressing the switch leaves the number field. That applies a typed
        // rate and turns the limit on, so keep what the switch showed.
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, _| this.pressed = Some(profile.enabled)),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.pressed = None),
        )
        .aria_label(tr("Toggle limit").to_owned())
        .role(Role::Switch)
        .aria_toggled(if profile.enabled {
            Toggled::True
        } else {
            Toggled::False
        })
        .tooltip(hint(
            if model.mode().live() {
                tr("Toggle limit")
            } else {
                "Save a request for the next launch. The running game is unchanged."
            },
            theme,
        ))
        .px(px(5. * scale))
        .h(px(58. * scale))
        .child(switch(profile.enabled, theme, 90. * scale));
        let mut content = div().child(
            layout
                .row(0.374, 60. * scale)
                .justify_between()
                .child(label(tr("Frame limit"), 37. * scale, FontWeight::BLACK, c.text).truncate())
                .child(toggle),
        );

        let dim = 67. * scale;

        content = content.child(
            layout
                .row(0.545, 180. * scale)
                .justify_between()
                .child(self.rate_field(layout, window, cx))
                .child(
                    div()
                        .flex()
                        .gap(px(34. * scale))
                        .pr(px(10. * scale))
                        .child(self.stepper(-1000, dim, cx))
                        .child(self.stepper(1000, dim, cx)),
                ),
        );

        content = content.child(self.presets(layout, profile, cx)).child(
            layout.row(0.872, 36. * scale).child(
                readable(
                    label(tr(&msg), 27. * scale, FontWeight::NORMAL, c.text).id("period"),
                    tr(&msg).to_owned(),
                )
                .truncate()
                .tooltip(hint(tr(&msg), theme)),
            ),
        );
        if let Some(issue) = model.issue() {
            content = content.child(
                layout.row(0.947, 34.).child(
                    readable(
                        label(tr(&issue), 13., FontWeight::SEMIBOLD, c.warning).id("notice"),
                        tr(&issue).to_owned(),
                    )
                    .line_clamp(2)
                    .text_ellipsis()
                    .tooltip(hint(tr(&issue), theme)),
                ),
            );
        }
        content
    }
}
