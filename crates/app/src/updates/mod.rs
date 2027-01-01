mod install;
mod release;

use crate::{
    i18n::tr,
    theme::{self, Kind, button, hint, switch},
    ui::Desktop,
};
use anyhow::Result;
use gpui::{prelude::*, *};
use std::{
    fs,
    io::Write,
    path::Path,
    sync::{
        OnceLock,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

// Only an explicit click can transfer the verified bytes to the exit path.
static INSTALL: OnceLock<Vec<u8>> = OnceLock::new();

pub fn finish() {
    if let Some(bytes) = INSTALL.get()
        && let Err(err) = install::apply(bytes)
    {
        crate::platform::alert(&format!("ButterCap update\n\n{err:#}"));
    }
}

pub fn recover(folder: &Path) -> Result<()> {
    install::recover(folder)
}

pub fn run_worker(pid: u32) -> Result<()> {
    install::worker(pid)
}

enum Status {
    Idle,
    Checking,
    Current,
    Available(release::Update),
    Downloading,
    Ready(String, Vec<u8>),
    Failed(String),
}

pub struct Updates {
    status: Status,
    pending: Option<Receiver<Result<Status>>>,
    automatic: bool,
    preference_error: bool,
}

const PREFERENCE: &str = "ButterCap.updates";

impl Updates {
    pub fn new(folder: &Path) -> Self {
        let automatic = match fs::read_to_string(folder.join(PREFERENCE)) {
            Ok(text) => text.trim() == "on",
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        let mut updates = Self {
            status: Status::Idle,
            pending: None,
            automatic,
            preference_error: false,
        };
        if automatic && !cfg!(any(test, feature = "verification")) && install::complete(folder) {
            updates.check();
        }
        updates
    }

    fn start(&mut self, status: Status, job: impl FnOnce() -> Result<Status> + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        match thread::Builder::new()
            .name("ButterCap updates".into())
            .spawn(move || {
                let _ = sender.send(job());
            }) {
            Ok(_) => {
                self.pending = Some(receiver);
                self.status = status;
            }
            Err(e) => self.status = Status::Failed(e.to_string()),
        }
    }

    fn check(&mut self) {
        self.start(Status::Checking, || {
            Ok(match release::check()? {
                Some(update) => Status::Available(update),
                None => Status::Current,
            })
        });
    }

    pub fn poll(&mut self) {
        let Some(worker) = &self.pending else { return };
        self.status = match worker.try_recv() {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => Status::Failed(error.to_string()),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Status::Failed("Update interrupted.".into()),
        };
        self.pending = None;
    }

    pub fn available(&self) -> bool {
        matches!(self.status, Status::Available(_) | Status::Ready(..))
    }

    fn save(&self, folder: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
        writeln!(tmp, "{}", if self.automatic { "on" } else { "off" })?;
        tmp.persist(folder.join(PREFERENCE))?;
        Ok(())
    }

    fn description(&self, busy: bool) -> (String, &'static str) {
        let (text, label) = match &self.status {
            Status::Idle => ("GitHub Releases".into(), "Check for updates"),
            Status::Checking => ("Checking GitHub Releases…".into(), "Checking…"),
            Status::Current => ("ButterCap is up to date".into(), "Check again"),
            Status::Available(update) => (
                format!("ButterCap {} is available", update.version),
                "Download update",
            ),
            Status::Downloading => ("Downloading and checking SHA-256…".into(), "Downloading…"),
            Status::Ready(_, _) if busy => (
                "Close connected games and Orbit first".into(),
                "Install & restart",
            ),
            Status::Ready(version, _) => (
                format!("Version {version} is ready. A backup will be kept."),
                "Install & restart",
            ),
            Status::Failed(message) => (message.clone(), "Retry"),
        };
        (text, label)
    }

    fn activate(&mut self, window: &mut Window) {
        match std::mem::replace(&mut self.status, Status::Idle) {
            Status::Available(update) => self.start(Status::Downloading, move || {
                let version = update.version.to_string();
                let bytes = update.download()?;
                let folder = std::env::current_exe()?;
                let staged = tempfile::TempDir::with_prefix_in(
                    ".buttercap-check-",
                    folder
                        .parent()
                        .ok_or_else(|| anyhow::anyhow!("Missing application folder."))?,
                )?;
                install::unpack(&bytes, staged.path())?;
                Ok(Status::Ready(version, bytes))
            }),
            Status::Ready(_, bytes) => {
                if INSTALL.set(bytes).is_ok() {
                    window.remove_window();
                }
            }
            _ => self.check(),
        }
    }
}

pub fn controls(this: &mut Desktop, cx: &mut Context<Desktop>) -> Div {
    let model = &this.model;
    let theme = model.theme;
    let c = theme.colors();
    let updater = &model.updates;
    let busy = model.update_busy();
    let (text, action) = updater.description(busy);
    let enabled = updater.pending.is_none()
        && (!matches!(updater.status, Status::Ready(..))
            || (!busy
                && install::complete(&model.folder)
                && std::env::current_exe()
                    .is_ok_and(|exe| exe == model.folder.join("ButterCap.exe"))));
    let color = if matches!(updater.status, Status::Failed(_)) {
        c.warning
    } else {
        c.text
    };
    let kind = if updater.available() {
        Kind::Primary
    } else {
        Kind::Secondary
    };
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    theme::label(text.clone(), 13., FontWeight::MEDIUM, color)
                        .id("update-status")
                        .truncate()
                        .tooltip(hint(text, theme)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            button(
                                cx,
                                theme,
                                "auto-check",
                                "",
                                Kind::Bare,
                                true,
                                |this, _, _| {
                                    let u = &mut this.model.updates;
                                    u.automatic = !u.automatic;
                                    u.preference_error = u.save(&this.model.folder).is_err();
                                },
                            )
                            .px_0()
                            .gap(px(6.))
                            .aria_label("Check on startup")
                            .child(switch(updater.automatic, theme, 32.))
                            .child(theme::label(
                                "Check on startup",
                                13.,
                                FontWeight::MEDIUM,
                                c.text,
                            )),
                        )
                        .when(updater.preference_error, |el| {
                            el.child(theme::label(
                                "Session only",
                                12.,
                                FontWeight::MEDIUM,
                                c.warning,
                            ))
                        })
                        .when(!updater.preference_error, |el| {
                            el.child(
                                button(
                                    cx,
                                    theme,
                                    "release-link",
                                    tr("Release notes"),
                                    Kind::Bare,
                                    true,
                                    |_, _, cx| {
                                        cx.open_url(
                                            "https://github.com/soyjxck/ButterCap/releases/latest",
                                        )
                                    },
                                )
                                .text_size(px(13.)),
                            )
                        }),
                ),
        )
        .child(button(
            cx,
            theme,
            "check-updates",
            tr(action),
            kind,
            enabled,
            |this, window, _| this.model.updates.activate(window),
        ))
}
