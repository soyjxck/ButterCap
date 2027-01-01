use super::{ATTACH_WARNING, body, close, column, heading, note, row, rule, warning};
use crate::{
    i18n::tr,
    running::{Process, Row},
    state::Controller,
    theme::{Glyph, Kind, button, glyph, hint, label},
    ui::Desktop,
};
use appearance::Theme;
use buttercap_controller::format_rate;
use gpui::{Div, FontWeight, div, prelude::*, px, rgb};
use std::path::PathBuf;

enum Action {
    Attach(u64),
    Process(Process),
    Profile(usize),
    Browse(Option<PathBuf>),
}

struct Entry {
    // Keep each click tied to the same row even if the live list reorders.
    key: String,
    name: String,
    subtitle: String,
    status: String,
    tooltip: String,
    live: bool,
    primary: &'static str,
    action: Action,
    detach: Option<u64>,
    enabled: bool,
}

impl Entry {
    fn describe(model: &Controller, item: &Row) -> Self {
        match item {
            Row::Steam(game) => Self {
                key: format!("steam-{}", game.id),
                name: game.name.clone(),
                subtitle: format!("Steam  ·  App {}", game.id),
                status: format!("{}  ·  {}", tr("No connection"), tr("Choose EXE")),
                tooltip: game
                    .folder
                    .as_ref()
                    .map_or_else(|| game.name.clone(), |path| path.display().to_string()),
                live: false,
                primary: "Choose EXE",
                action: Action::Browse(game.folder.clone()),
                detach: None,
                enabled: true,
            },
            Row::Process(process) => {
                let attaching = model.attaching(process.pid);
                let file_name = process
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                Self {
                    key: format!("process-{}-{}", process.pid, process.path.display()),
                    name: if process.window.trim().is_empty() {
                        file_name.to_string()
                    } else {
                        process.window.clone()
                    },
                    subtitle: format!("{file_name}  ·  PID {}", process.pid),
                    status: if !process.readable {
                        "Packaged app  ·  Windows restricts access".into()
                    } else if model.attach_waiting(process.pid) {
                        "Waiting for the game to connect…".into()
                    } else if attaching {
                        "Loading ButterCap into this process…".into()
                    } else if process.redirected {
                        format!(
                            "{}  ·  {}",
                            tr("Launcher match"),
                            tr("Rendering executable")
                        )
                    } else if let Some(package) = &process.package {
                        format!("{}  ·  {package}", tr("Windows package"))
                    } else if model.has_profile(&process.path) {
                        format!("{}  ·  {}", tr("Profile"), tr("Ready to attach"))
                    } else {
                        tr("Ready to attach").into()
                    },
                    tooltip: process.path.display().to_string(),
                    live: false,
                    primary: if attaching { "Attaching…" } else { "Attach" },
                    action: Action::Process(process.clone()),
                    detach: None,
                    enabled: !attaching && process.readable,
                }
            }
            Row::Target(index) => Self::target(model, *index),
        }
    }

    fn target(model: &Controller, index: usize) -> Self {
        let target = &model.targets[index];
        let title = model.steam.title_for(&target.path);
        let profile = model.profile_for(&target.path);
        let rate = if profile.enabled {
            format!("{} FPS", format_rate(profile.request()))
        } else {
            tr("Off").to_owned()
        };
        let mut entry = Self {
            key: format!("game-{:?}-{}", target.id(), target.path.display()),
            name: title.map_or_else(|| target.title(), |game| game.name.clone()),
            subtitle: if title.is_some() {
                format!("Steam  ·  {}", target.title())
            } else {
                "Launched by ButterCap".into()
            },
            status: format!("{}  ·  {} {rate}", tr("No connection"), tr("Saved limit")),
            tooltip: target.path.display().to_string(),
            live: false,
            primary: "Profile",
            action: Action::Profile(index),
            detach: None,
            enabled: true,
        };
        if let Some(session) = &target.session {
            let attached = session.attached();
            let reading = session.read(profile.request());
            entry.subtitle = format!(
                "{}  ·  PID {}  ·  {}",
                session.source,
                session.pid,
                target.title()
            );
            entry.live = reading.receiving && reading.applied;
            entry.status = if !attached {
                format!("{}  ·  {} {rate}", tr("Detached"), tr("Saved limit"))
            } else if !reading.applied {
                format!("{}  ·  {rate}", tr("Applying"))
            } else if !reading.receiving {
                format!("{}  ·  {} {rate}", tr("Waiting"), tr("Limit"))
            } else {
                let n = model.effective_multiplier(
                    &target.path,
                    reading.frame_multiplier,
                    reading.automatic_multiplier,
                );
                let unit = if n > 1 { tr("base FPS") } else { "FPS" };
                format!(
                    "{}  ·  {:.1} {unit}  ·  {} {rate}",
                    tr("Live"),
                    reading.frames.fps,
                    tr("Limit")
                )
            };
            if attached && (target.demo || model.has_profile(&target.path)) {
                entry.primary = "View";
                entry.detach = Some(session.id);
            } else {
                entry.primary = "Attach";
                entry.action = Action::Attach(session.id);
            }
        }
        entry
    }

    fn show(self, theme: Theme, cx: &mut Context<Desktop>) -> gpui::Stateful<Div> {
        let c = theme.colors();
        let kind = if self.detach.is_some() || matches!(self.action, Action::Attach(_)) {
            Kind::Primary
        } else {
            Kind::Secondary
        };
        let action = self.action;
        let mut actions = column(3.).flex_none().min_w(px(108.)).child(button(
            cx,
            theme,
            "primary",
            tr(self.primary),
            kind,
            self.enabled,
            move |this, _, _| match &action {
                Action::Attach(id) => this.model.set_attached(*id, true),
                Action::Process(process) => this.model.attach_process(process),
                Action::Profile(index) => {
                    this.model.select(*index);
                    close(this);
                }
                Action::Browse(folder) => this.model.choose_game_in(folder.as_deref()),
            },
        ));
        if let Some(id) = self.detach {
            actions = actions.child(
                button(
                    cx,
                    theme,
                    "detach",
                    tr("Detach"),
                    Kind::Bare,
                    true,
                    move |this, _, _| this.model.set_attached(id, false),
                )
                .h(px(28.))
                .tooltip(hint(
                    "Release this session only. Keep the saved limit for the next connection.",
                    theme,
                )),
            );
        }
        let info = column(3.)
            .id("details")
            .flex_1()
            .min_w_0()
            .child(label(self.name, 15., FontWeight::BOLD, c.text).truncate())
            .child(label(self.subtitle, 12.5, FontWeight::NORMAL, c.secondary).truncate())
            .child(
                label(
                    self.status,
                    13.,
                    FontWeight::SEMIBOLD,
                    if self.live { c.positive } else { c.secondary },
                )
                .truncate(),
            )
            .tooltip(hint(self.tooltip, theme));
        row(12.)
            .id(self.key)
            .border_t_1()
            .border_color(rgb(c.edge))
            .py(px(11.))
            .child(
                div()
                    .flex_none()
                    .size(px(9.))
                    .rounded_full()
                    .bg(rgb(if self.live { c.positive } else { c.disabled })),
            )
            .child(info)
            .child(actions)
    }
}

pub(super) fn show(model: &Controller, cx: &mut Context<Desktop>) -> Div {
    let theme = model.theme;
    let c = theme.colors();
    let mut content = column(0.).child(
        note(
            "Choose a visible game to load ButterCap and apply its saved cap.",
            c,
        )
        .mb(px(14.)),
    );
    if model.running_games.is_empty() {
        let message = if model.steam.ready {
            "No running games found"
        } else {
            "Checking for games…"
        };
        content = content.child(rule(c)).child(
            column(7.)
                .py(px(100.))
                .items_center()
                .child(glyph(Glyph::Game, c.secondary, 28.))
                .child(heading(message, c))
                .child(note("Steam titles and connected games will appear here.", c).text_center()),
        );
    } else {
        for item in &model.running_games {
            content = content.child(Entry::describe(model, item).show(theme, cx));
        }
    }
    let add_game = button(
        cx,
        theme,
        "add-game",
        tr("Add game"),
        Kind::Primary,
        true,
        |this, _, _| this.model.choose_game(),
    )
    .h(px(36.))
    .min_w(px(116.))
    .flex_none();
    let footer = row(18.)
        .child(warning(ATTACH_WARNING, c).flex_1().min_w_0())
        .child(add_game);
    body("running-games", content, footer, c)
}
