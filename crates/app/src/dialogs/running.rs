use super::{ATTACH_WARNING, body, close, column, frame, heading, note, row, rule, warning};
use crate::{
    i18n::tr,
    running::{Process, Row},
    state::Controller,
    theme::{Glyph, Kind, button, glyph, hint, label, readable},
    ui::{ATTACH_TIMEOUT, Desktop, runtime_message},
};
use appearance::Theme;
use buttercap_controller::format_rate;
use buttercap_ipc::RuntimeStatus;
use gpui::{
    AccessibleAction, Div, FocusHandle, FontWeight, Role, Stateful, Window, div, prelude::*, px,
    rgb,
};
use std::{path::PathBuf, rc::Rc};

const OTHERS: &str = "These don’t look like games. ButterCap asks before attaching to one.";
const ASK: &str = "This doesn’t look like a game. Attaching loads ButterCap into the app and can make it unstable.";

/// An app that doesn't look like a game. Attach waits for an answer.
#[derive(Clone)]
pub(crate) struct Question {
    app: Process,
    pub(super) name: String,
    detail: String,
}

#[derive(Clone)]
enum Action {
    Attach(u64),
    Process(Process),
    Ask(Question),
    ViewRuntime(Process),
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
            Row::Process(process) | Row::Other(process) => {
                let game = item.is_game(model);
                let attaching = model.attaching(process.pid) || model.starting(&process.path);
                let runtime = model.runtime_status(process.pid, &process.path);
                let timeout = model.attach_timed_out(process.pid, &process.path);
                let file_name = process
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let name = if process.window.trim().is_empty() {
                    file_name.to_string()
                } else {
                    process.window.clone()
                };
                let subtitle = format!("{file_name}  ·  PID {}", process.pid);
                Self {
                    status: if !process.readable {
                        tr("Packaged app  ·  Windows restricts access").into()
                    } else if let Some(status) = runtime {
                        tr(runtime_message(status)).into()
                    } else if timeout {
                        tr(ATTACH_TIMEOUT).into()
                    } else if model.attach_waiting(process.pid) {
                        tr("Waiting for the game to connect…").into()
                    } else if attaching {
                        tr("Loading ButterCap into this process…").into()
                    } else if model.launched(&process.path) {
                        let source = tr("Launched by ButterCap");
                        format!("{source}  ·  {}", tr("No connection"))
                    } else if process.redirected {
                        format!(
                            "{}  ·  {}",
                            tr("Launcher match"),
                            tr("Rendering executable")
                        )
                    } else if !game {
                        String::new()
                    } else if let Some(package) = &process.package {
                        format!("{}  ·  {package}", tr("Windows package"))
                    } else if model.has_profile(&process.path) {
                        format!("{}  ·  {}", tr("Profile"), tr("Ready to attach"))
                    } else {
                        tr("Ready to attach").into()
                    },
                    // The list cuts off a long window title.
                    tooltip: format!("{name}\n{}", process.path.display()),
                    live: false,
                    primary: if runtime.is_some() {
                        "View"
                    } else if attaching {
                        "Attaching…"
                    } else if timeout {
                        "Retry"
                    } else {
                        "Attach"
                    },
                    action: if runtime.is_some() {
                        Action::ViewRuntime(process.clone())
                    } else if game {
                        Action::Process(process.clone())
                    } else {
                        Action::Ask(Question {
                            app: process.clone(),
                            name: name.clone(),
                            detail: subtitle.clone(),
                        })
                    },
                    detach: None,
                    enabled: runtime.is_some() || (!attaching && process.readable),
                    key: format!("process-{}-{}", process.pid, process.path.display()),
                    name,
                    subtitle,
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
                tr("Launched by ButterCap").into()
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
            } else if model.nonblocking(session, reading.receiving) {
                tr(runtime_message(RuntimeStatus::NonBlocking)).into()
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

    fn control(
        &self,
        (id, caption, kind, focus): (&'static str, &'static str, Kind, &FocusHandle),
        press: impl Fn(&mut Desktop) + 'static,
        theme: Theme,
        cx: &mut Context<Desktop>,
    ) -> Stateful<Div> {
        let c = theme.colors();
        let press = Rc::new(press);
        let (view, accessible) = (cx.weak_entity(), press.clone());
        let click = move |this: &mut Desktop, _: &mut Window, _: &mut Context<Desktop>| press(this);
        button(cx, theme, id, tr(caption), kind, self.enabled, click)
            // Attach keeps the focus while it waits, then becomes View or Retry.
            .track_focus(&focus.clone().tab_stop(self.enabled))
            .when(!self.enabled, |el| {
                el.focus_visible(move |el| el.border_2().border_color(rgb(c.trace)))
            })
            // Every row has the same captions, so a button also names its app.
            .aria_label(format!("{}, {}, {}", tr(caption), self.name, self.subtitle))
            .aria_description(self.status.clone())
            // GPUI turns an accessible click into a mouse click at the button's
            // position. For a row out of view, that is another control.
            .on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    accessible(this);
                    cx.notify();
                });
            })
    }

    fn show(
        self,
        [primary, detach]: &[FocusHandle; 2],
        theme: Theme,
        cx: &mut Context<Desktop>,
    ) -> Stateful<Div> {
        let c = theme.colors();
        let kind = if self.detach.is_some() || matches!(self.action, Action::Attach(_)) {
            Kind::Primary
        } else {
            Kind::Secondary
        };
        let action = self.action.clone();
        let press = move |this: &mut Desktop| match &action {
            Action::Attach(id) => this.model.set_attached(*id, true),
            Action::Process(process) => this.model.attach_process(process),
            Action::Ask(question) => this.question = Some(question.clone()),
            Action::ViewRuntime(process) => this.model.select_runtime(process.pid, &process.path),
            Action::Profile(index) => {
                this.model.select(*index);
                close(this);
            }
            Action::Browse(folder) => this.model.choose_game_in(folder.as_deref()),
        };
        let mut actions = column(3.).flex_none().min_w(px(108.)).child(self.control(
            ("primary", self.primary, kind, primary),
            press,
            theme,
            cx,
        ));
        if let Some(id) = self.detach {
            let release = move |this: &mut Desktop| this.model.set_attached(id, false);
            actions = actions.child(
                self.control(("detach", "Detach", Kind::Bare, detach), release, theme, cx)
                    .h(px(28.))
                    .tooltip(hint(
                        "Release this session only. Keep the saved limit for the next connection.",
                        theme,
                    )),
            );
        }
        let mut summary = format!("{}, {}", self.name, self.subtitle);
        if !self.status.is_empty() {
            summary = format!("{summary}, {}", self.status);
        }
        let info = column(3.)
            .id("details")
            .flex_1()
            .min_w_0()
            .child(label(self.name, 15., FontWeight::BOLD, c.text).truncate())
            .child(label(self.subtitle, 12.5, FontWeight::NORMAL, c.secondary).truncate())
            .when(!self.status.is_empty(), |info| {
                let color = if self.live { c.positive } else { c.secondary };
                info.child(label(self.status, 13., FontWeight::SEMIBOLD, color).truncate())
            })
            .tooltip(hint(self.tooltip, theme));
        row(12.)
            .id(self.key)
            .role(Role::ListItem)
            .aria_label(summary)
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

pub(super) fn show(this: &mut Desktop, cx: &mut Context<Desktop>) -> Div {
    let model = &this.model;
    let theme = model.theme;
    let c = theme.colors();
    let (games, others): (Vec<_>, Vec<_>) = model
        .running_games
        .iter()
        .partition(|item| item.is_game(model));
    let count = games.len();
    let entries: Vec<_> = games
        .into_iter()
        .chain(others)
        .map(|item| Entry::describe(model, item))
        .collect();
    this.list
        .track(entries.iter().map(|entry| entry.key.clone()), cx);
    let mut above = column(0.);
    if let Some(message) = &model.setup_error {
        above = above.child(warning(message, c).mb(px(8.)));
    }
    // Headings share the scroll item of the row below them.
    above = above.child(
        note(
            "Choose a visible game to load ButterCap and apply its saved cap.",
            c,
        )
        .mb(px(14.)),
    );
    if count == 0 {
        let message = if model.steam.ready {
            "No running games found"
        } else {
            "Checking for games…"
        };
        above = above.child(rule(c)).child(
            column(7.)
                .py(px(if entries.is_empty() { 100. } else { 30. }))
                .items_center()
                .child(glyph(Glyph::Game, c.secondary, 28.))
                .child(heading(message, c))
                .child(note("Steam titles and connected games will appear here.", c).text_center()),
        );
    }
    let mut list = div()
        .id("running-games")
        .role(Role::List)
        .aria_label(tr("Running games"))
        .track_scroll(this.list.scroll())
        .flex()
        .flex_col()
        .py(px(16.));
    for (index, (entry, buttons)) in entries.into_iter().zip(this.list.rows()).enumerate() {
        if index == count {
            above = above
                .child(rule(c))
                .child(heading("Other apps", c).mt(px(20.)))
                .child(note(OTHERS, c).mt(px(2.)).mb(px(12.)));
        }
        let above = std::mem::replace(&mut above, div());
        list = list.child(
            div()
                .flex_none()
                .child(above)
                .child(entry.show(buttons, theme, cx)),
        );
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
    frame(list.child(above), footer, c)
}

pub(super) fn confirm(question: &Question, theme: Theme, cx: &mut Context<Desktop>) -> Div {
    let c = theme.colors();
    let path = question.app.path.display().to_string();
    let name = label(&question.name, 17., FontWeight::BOLD, c.text)
        .id("app-name")
        .truncate()
        .tooltip(hint(format!("{}\n{path}", question.name), theme));
    let content = column(2.)
        .child(readable(name, question.name.clone()))
        .child(note(&question.detail, c))
        .child(
            readable(
                label(tr(ASK), 15., FontWeight::NORMAL, c.text).id("app-warning"),
                tr(ASK),
            )
            .mt(px(10.)),
        );
    let back = button(
        cx,
        theme,
        "back",
        tr("Back"),
        Kind::Secondary,
        true,
        |this, _, _| this.question = None,
    )
    .min_w(px(100.))
    .h(px(36.));
    let attach = button(
        cx,
        theme,
        "attach",
        tr("Attach"),
        Kind::Primary,
        true,
        |this, _, _| {
            if let Some(question) = this.question.take() {
                this.model.attach_process(&question.app);
            }
        },
    )
    .aria_label(format!("{}, {}", tr("Attach"), question.name))
    .min_w(px(100.))
    .h(px(36.));
    body(
        "attach-question",
        content,
        row(10.).justify_end().child(back).child(attach),
        c,
    )
}
