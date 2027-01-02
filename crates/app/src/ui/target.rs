//! The selected game, live session status and context-sensitive launch controls.
use super::{Desktop, Layout, Menu};
use crate::{
    i18n::tr,
    state::Controller,
    theme::{Glyph, Kind, button, glyph, hint, label, measure, readable},
};
use buttercap_controller::same_path;
use buttercap_ipc::RuntimeStatus;
use gpui::{prelude::*, *};

pub(crate) const ATTACH_TIMEOUT: &str =
    "No reply from the game after 10 s. The limit is unconfirmed.";

pub(crate) fn runtime_message(status: RuntimeStatus) -> &'static str {
    match status {
        RuntimeStatus::Starting => "Connected. Starting the graphics integration…",
        RuntimeStatus::WaitingForFrames => "Connected. Waiting for the game to present frames…",
        RuntimeStatus::DxgiUnavailable => {
            "DirectX frame timing is unavailable. No frames received."
        }
        RuntimeStatus::DxgiSurfaceUnavailable => "DirectX couldn’t create a test display surface.",
        RuntimeStatus::DxgiIncompatible => {
            "ButterCap couldn’t verify the DirectX presentation layer."
        }
        RuntimeStatus::NoRenderer => "ButterCap couldn’t start a supported graphics integration.",
        RuntimeStatus::AddonDeclined => "ReShade declined the ButterCap add-on.",
        RuntimeStatus::NonBlocking => "The game requested nonblocking frames. Pacing is paused.",
        RuntimeStatus::LimiterUnavailable => {
            "The limiter couldn’t start. Retrying on the next frames…"
        }
    }
}

pub(crate) fn connection_hint(model: &Controller) -> Option<&'static str> {
    model
        .active_runtime()
        .map(|(_, status)| runtime_message(status))
        .or_else(|| model.active_attach_timeout().map(|_| ATTACH_TIMEOUT))
        .or_else(|| {
            model
                .several_copies()
                .then_some("Several copies of this game are running. Choose one in Running games.")
        })
}

pub(crate) fn demo_starting(model: &Controller) -> bool {
    model.active.demo && model.active.session.is_none() && model.demo.is_some() && !model.stopping
}

pub(super) fn status(model: &Controller) -> (&'static str, u32) {
    let c = model.theme.colors();
    if model.frozen() {
        ("Frozen", c.secondary)
    } else if model.detached() {
        ("Detached", c.secondary)
    } else if let Some((_, runtime)) = model.active_runtime() {
        match runtime {
            RuntimeStatus::Starting => ("Starting", c.secondary),
            RuntimeStatus::WaitingForFrames => ("Waiting", c.secondary),
            _ => ("No frames", c.warning),
        }
    } else if model.active_attach_timeout().is_some() {
        ("No connection", c.warning)
    } else if model.several_copies() {
        ("Several copies", c.secondary)
    } else if model.detected().is_some() {
        ("Detected", c.secondary)
    } else if model.steam_waiting() {
        ("Steam detected", c.secondary)
    } else if !model.mode().live() {
        ("Launch only", c.secondary)
    } else if demo_starting(model) {
        ("Starting", c.secondary)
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

fn session_message(model: &Controller) -> &'static str {
    if model.frozen() && model.active.session.is_none() {
        "Graph frozen  ·  Disconnected. You can still export these frames."
    } else if model.frozen() {
        "Graph frozen  ·  The limiter keeps running."
    } else if model.detached() {
        "Choose Attach to resume live control."
    } else if let Some(message) = connection_hint(model) {
        message
    } else if model.steam_waiting() {
        "Steam reports this title running. Waiting for a ButterCap connection."
    } else if model.detected().is_some() {
        "Click Attach to connect"
    } else if demo_starting(model) {
        "Waiting for the next frame…"
    } else if let Some(session) = &model.active.session {
        if matches!(
            session.source,
            buttercap_ipc::FrameSource::GodotD3D12 | buttercap_ipc::FrameSource::GodotOpenGl
        ) {
            "Godot main loop intervals  ·  Last 10 seconds"
        } else {
            "CPU intervals before presentation  ·  Last 10 seconds"
        }
    } else if model.active.demo {
        "Add a game or start the built-in demo."
    } else if !model.mode().live() {
        "The engine handles this limit. Changes apply on the next launch."
    } else if model.launch_age().is_some() {
        if model.mode().uses_vulkan() {
            "Waiting for the selected EXE to present a Vulkan frame."
        } else if model.mode().uses_dxgi_injection() {
            "Waiting for the selected EXE to present through the runtime DirectDraw, Direct3D 8–12 or OpenGL hook."
        } else if model.mode().uses_dxgi_proxy() {
            "Waiting for the selected EXE to present through the managed DXGI proxy."
        } else {
            "Waiting for the game's ButterCap integration."
        }
    } else {
        "Choose Play options to start your game with ButterCap."
    }
}

fn status_hint(model: &Controller, detail: &str) -> String {
    let issue = model.issue();
    let summary = if model.frames.samples.is_empty() {
        if model.saving() {
            "Saving profile…".to_owned()
        } else {
            "Settings saved per app".to_owned()
        }
    } else {
        format!(
            "{} {}  ·  {:.2} ms {}",
            model.frames.samples.len(),
            tr("intervals"),
            model.frames.mean_wait_ms,
            tr("average wait")
        )
    };

    let message = issue.as_deref().unwrap_or_else(|| session_message(model));
    format!(
        "{}\n{}\n{}\n{}  ·  Ctrl+R",
        detail,
        tr(message),
        tr(&summary),
        tr("Running games")
    )
}

fn actions(width: f32) -> Div {
    div()
        .flex()
        .items_center()
        .w(px(width))
        .gap(px(4.))
        .justify_end()
}

impl Desktop {
    fn status_row(&self, layout: &Layout, detail: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let model = &self.model;
        let theme = model.theme;
        let c = theme.colors();
        let scale = layout.scale;
        let (state, dot) = status(model);
        let subtitle = if model.active.demo && !(model.frozen() && model.active.session.is_none()) {
            model.active.session.as_ref().map_or_else(
                || {
                    if model.orbit_gl() {
                        "OpenGL".into()
                    } else {
                        "Direct3D 11".into()
                    }
                },
                |s| s.source.to_string(),
            )
        } else {
            detail.to_owned()
        };

        let size = 25. * scale;
        let row = layout.row(0.078, 40. * scale).id("session-status");
        readable(row, format!("{}, {subtitle}", tr(state)))
            .gap(px(13. * scale))
            .pl(px(5. * scale))
            .tooltip(hint(status_hint(model, detail), theme))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.model.open_running();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .size(px(19. * scale))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(dot)),
            )
            .child(label(tr(state), size, FontWeight::BOLD, c.text).flex_none())
            .child(
                div()
                    .h(px(size))
                    .w(px(1.))
                    .mx(px(8. * scale))
                    .flex_none()
                    .bg(rgb(c.outline)),
            )
            .child(label(subtitle, size, FontWeight::NORMAL, c.text).truncate())
    }

    fn demo_actions(&self, width: f32, scale: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let model = &self.model;
        let theme = model.theme;
        let c = theme.colors();
        let running = model.demo.is_some();

        let size = 25. * scale;
        let caption = tr(if model.stopping {
            "Stopping…"
        } else if running {
            "Stop demo"
        } else {
            "Start demo"
        });
        let side = 49. * scale;
        let text_size = (size
            * ((width - side - 12. - if running { 0. } else { 34. })
                / measure(window, caption, size, FontWeight::NORMAL))
            .min(1.))
        .max(12.);
        let mut action = actions(width).child(
            button(
                cx,
                theme,
                "demo-action",
                "",
                Kind::Bare,
                !model.stopping,
                |this, _, _| this.model.toggle_demo(this.owner),
            )
            .aria_label(caption.to_owned())
            .tooltip(hint(caption, theme))
            .flex_1()
            .min_w_0()
            .px_0()
            .h(px((64. * scale).max(38.)))
            .gap(px(10. * scale))
            .child(
                div()
                    .w(px(side))
                    .h(px(side * 0.94))
                    .flex_none()
                    .border_1()
                    .border_color(rgb(c.text))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(glyph(
                        if running { Glyph::Stop } else { Glyph::Play },
                        c.text,
                        26. * scale,
                    )),
            )
            .child(label(caption, text_size, FontWeight::NORMAL, c.text).truncate()),
        );
        if !running {
            action = action.child(
                button(cx, theme, "renderer", "", Kind::Bare, true, |this, _, _| {
                    this.menu = Some(Menu::Renderer)
                })
                .aria_label(tr("Demo renderer").to_owned())
                .w(px(30.))
                .px_0()
                .child(glyph(Glyph::Down, c.text, 19.))
                .tooltip(hint("Choose Direct3D 11 or OpenGL for Orbit", theme)),
            );
        }

        action
    }

    fn game_actions(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let model = &self.model;
        let theme = model.theme;
        let c = theme.colors();

        let setup = button(
            cx,
            theme,
            "game-setup",
            "",
            Kind::Secondary,
            true,
            |this, _, _| this.model.setup_game(),
        );
        let action = actions(width);
        if let Some(app) = model.detected().cloned() {
            let info = format!("{}  ·  PID {}", app.path.display(), app.pid);
            action
                .child(
                    button(
                        cx,
                        theme,
                        ("attach-game", app.pid as usize),
                        tr("Attach"),
                        Kind::Strong,
                        true,
                        move |this, _, _| {
                            if this
                                .model
                                .detected()
                                .is_some_and(|a| a.pid == app.pid && same_path(&a.path, &app.path))
                            {
                                this.model.attach_process(&app);
                            }
                        },
                    )
                    .w(px(width - 44.))
                    .tooltip(hint(info, theme)),
                )
                .child(
                    setup
                        .aria_label(tr("Game setup").to_owned())
                        .tooltip(hint(tr("Game setup"), theme))
                        .child(glyph(Glyph::Settings, c.text, 16.)),
                )
        } else {
            let (caption, icon) = if model.running() {
                (tr("Game setup"), Glyph::Game)
            } else {
                (tr("Play options"), Glyph::Play)
            };
            action.child(
                setup
                    .aria_label(caption.to_owned())
                    .w_full()
                    .h(px(39.))
                    .gap(px(7.))
                    .tooltip(hint(caption, theme))
                    .child(glyph(icon, c.text, 18.))
                    .child(label(caption, 14., FontWeight::SEMIBOLD, c.text).truncate()),
            )
        }
    }

    pub(super) fn target(&self, layout: &Layout, window: &Window, cx: &mut Context<Self>) -> Div {
        let model = &self.model;
        let theme = model.theme;
        let c = theme.colors();
        let scale = layout.scale;

        let detail = model.active_detail();
        let status = self.status_row(layout, &detail, cx);
        let action_width = if model.active.demo && model.demo.is_some() {
            (194. * scale).max(120.)
        } else {
            (234. * scale).max(148.)
        };
        let title = model.active.title();
        let title_width = layout.w - action_width - 43. * scale;
        let natural = measure(window, &title, 71. * scale, FontWeight::BLACK);
        let title_size = (71. * scale * (title_width / natural).min(1.)).max(21.);
        let title_button = button(
            cx,
            theme,
            "select-profile",
            "",
            Kind::Bare,
            true,
            |this, _, _| this.menu = Some(Menu::Targets),
        )
        .aria_label(format!("{}, {title}", tr("Game profiles")))
        .aria_expanded(self.menu == Some(Menu::Targets))
        .tooltip(hint(
            format!(
                "{}\n{}\n{}",
                tr("Game profiles"),
                detail,
                model.active.path.display()
            ),
            theme,
        ))
        .w(px(layout.w - action_width))
        .h_full()
        .px_0()
        .justify_start()
        .gap(px(7. * scale))
        .child(
            label(title, title_size, FontWeight::BLACK, c.text)
                .max_w(px(title_width))
                .truncate(),
        )
        .child(glyph(Glyph::Down, c.text, 34. * scale));

        let action = if model.active.demo {
            self.demo_actions(action_width, scale, window, cx)
        } else {
            self.game_actions(action_width, cx)
        };
        div()
            .child(status)
            .child(
                layout
                    .row(0.19, 94. * scale)
                    .child(title_button)
                    .child(action),
            )
            .child(layout.row(0.29, 1.).bg(rgb(c.outline)))
    }
}
