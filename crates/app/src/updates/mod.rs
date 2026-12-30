mod install;
mod release;

use crate::theme::{Kind, Theme, bold, clipped, rect};
use anyhow::Result;
use eframe::egui::{self, Rect, Ui, ViewportCommand};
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

    pub fn show(&mut self, ui: &mut Ui, bounds: Rect, theme: Theme, folder: &Path, busy: bool) {
        let c = theme.palette();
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
        let start = bounds.left();
        let top = bounds.top();
        let status = rect(start, top, bounds.width() - 188., 24.);
        clipped(
            ui.painter(),
            status,
            &text,
            bold(13.5),
            if matches!(self.status, Status::Failed(_)) {
                c.warning
            } else {
                c.text
            },
        );
        ui.interact(status, ui.id().with("update status"), egui::Sense::hover())
            .on_hover_text(text);
        if ui
            .put(
                rect(start, top + 26., 212., 22.),
                egui::Checkbox::new(&mut self.automatic, "Check on startup"),
            )
            .changed()
        {
            self.preference_error = self.save(folder).is_err();
        }
        if self.preference_error {
            clipped(
                ui.painter(),
                rect(start + 171., top + 26., 150., 22.),
                "Session only",
                bold(12.),
                c.warning,
            );
        } else {
            ui.put(
                rect(start + 171., top + 26., 144., 22.),
                egui::Hyperlink::from_label_and_url(
                    "Release notes",
                    "https://github.com/soyjxck/ButterCap/releases/latest",
                ),
            );
        }
        let eligible = install::complete(folder)
            && std::env::current_exe().is_ok_and(|exe| exe == folder.join("ButterCap.exe"));
        let enabled = self.pending.is_none()
            && !(matches!(self.status, Status::Ready(..)) && (busy || !eligible));
        if c.button(
            ui,
            rect(bounds.right() - 178., top + 4., 178., 40.),
            label,
            None,
            if self.available() {
                Kind::Primary
            } else {
                Kind::Secondary
            },
            enabled,
        )
        .clicked()
            && enabled
        {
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
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                _ => self.check(),
            }
        }
    }
}
