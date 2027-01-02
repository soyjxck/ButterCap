mod install;
mod lock;
mod release;

use crate::{
    i18n::tr,
    theme::{self, Kind, button, hint, switch},
    ui::Desktop,
};
use anyhow::Result;
use buttercap_controller::same_path;
use gpui::{prelude::*, *};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

// Only an explicit click can transfer the verified bytes to the exit path.
static INSTALL: OnceLock<Vec<u8>> = OnceLock::new();

pub fn finish() {
    if let Some(bytes) = INSTALL.get()
        && let Err(err) = install::apply(bytes)
    {
        crate::platform::alert(&format!("ButterCap update\n\n{}", explain(&err)));
    }
}

/// An error with each underlying cause, such as a timeout or a locked file.
pub fn explain(error: &anyhow::Error) -> String {
    let mut text = String::new();
    for cause in error.chain() {
        let cause = cause.to_string();
        // Some errors already repeat the one that they wrap.
        if text.contains(&cause) {
            continue;
        }
        if !text.is_empty() {
            text.push_str(if text.ends_with(['.', ':']) {
                " "
            } else {
                ". "
            });
        }
        text.push_str(tr(&cause));
    }
    text
}

/// False if an update is still replacing this copy's files. The caller must
/// then end without a message, because this process keeps ButterCap.exe in
/// use. The helper opens ButterCap when it is done.
pub fn recover(folder: &Path) -> Result<bool> {
    let Some(_lock) = lock::Lock::take(folder, Duration::from_secs(1))? else {
        return Ok(false);
    };
    install::recover(folder)?;
    Ok(true)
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
    folder: PathBuf,
    // Cached, because the Guide is redrawn far more often than files change.
    missing: Option<&'static str>,
    next_check: Instant,
}

const PREFERENCE: &str = "ButterCap.updates";
const RELEASES: &str = "https://github.com/soyjxck/buttercap/releases/latest";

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
            folder: folder.to_owned(),
            missing: None,
            next_check: Instant::now(),
        };
        if automatic && !cfg!(any(test, feature = "verification")) {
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
        self.receive();
        // Only an offered update needs the complete package. Notice when a
        // missing file has been put back.
        let now = Instant::now();
        if self.available() && now >= self.next_check {
            self.next_check = now + Duration::from_secs(2);
            self.missing = install::missing(&self.folder);
        }
    }

    fn receive(&mut self) {
        let Some(worker) = &self.pending else { return };
        self.status = match worker.try_recv() {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => Status::Failed(explain(&error)),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Status::Failed(tr("Update interrupted.").into()),
        };
        self.pending = None;
        self.next_check = Instant::now();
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
        let version = |text: &str, version: &str| tr(text).replace("{version}", version);
        let (text, label) = match &self.status {
            Status::Idle => ("GitHub Releases".into(), "Check for updates"),
            Status::Checking => (tr("Checking GitHub Releases…").into(), "Checking…"),
            Status::Current => (tr("ButterCap is up to date").into(), "Check again"),
            Status::Available(_) | Status::Ready(..) if self.missing.is_some() => (
                format!(
                    "{} {}. {}",
                    tr("An update is available, but this folder is missing"),
                    self.missing.unwrap_or_default(),
                    tr("Extract the full ZIP to update.")
                ),
                "Get full ZIP",
            ),
            Status::Available(update) => (
                version(
                    "ButterCap {version} is available",
                    &update.version.to_string(),
                ),
                "Download update",
            ),
            Status::Downloading => (
                tr("Downloading and checking SHA-256…").into(),
                "Downloading…",
            ),
            Status::Ready(_, _) if busy => (
                tr("Close connected games and Orbit first").into(),
                "Install & restart",
            ),
            Status::Ready(number, _) => (
                version("Version {version} is ready. A backup will be kept.", number),
                "Install & restart",
            ),
            Status::Failed(message) => (message.clone(), "Retry"),
        };
        (text, label)
    }

    fn activate(&mut self, window: &mut Window, cx: &mut App) {
        if self.available() && self.missing.is_some() {
            cx.open_url(RELEASES);
            return;
        }
        match std::mem::replace(&mut self.status, Status::Idle) {
            Status::Available(update) => {
                let folder = self.folder.clone();
                self.start(Status::Downloading, move || {
                    let version = update.version.clone();
                    let bytes = update.download()?;
                    install::verify(&bytes, &version, &folder)?;
                    Ok(Status::Ready(version.to_string(), bytes))
                })
            }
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
            || updater.missing.is_some()
            || (!busy
                && std::env::current_exe()
                    .is_ok_and(|exe| same_path(&exe, &model.folder.join(install::APP)))));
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
                    theme::readable(
                        theme::label(&text, 13., FontWeight::MEDIUM, color).id("update-status"),
                        text.clone(),
                    )
                    .line_clamp(3)
                    .tooltip(hint(text, theme)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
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
                            .aria_label(tr("Check on startup"))
                            .role(Role::Switch)
                            .aria_toggled(updater.automatic.into())
                            .child(switch(updater.automatic, theme, 32.))
                            .child(theme::label(
                                tr("Check on startup"),
                                13.,
                                FontWeight::MEDIUM,
                                c.text,
                            )),
                        )
                        .when(updater.preference_error, |el| {
                            el.child(theme::label(
                                tr("Session only"),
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
                                    |_, _, cx| cx.open_url(RELEASES),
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
            |this, window, cx| this.model.updates.activate(window, cx),
        ))
}

#[cfg(test)]
impl Updates {
    /// Show a downloaded update without contacting GitHub.
    pub fn offer(&mut self, version: &str) {
        self.status = Status::Ready(version.into(), vec![]);
        self.next_check = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::explain;
    use anyhow::Context as _;

    #[test]
    fn errors_keep_their_cause_without_repeating_it() {
        let cause = std::io::Error::other("timed out");
        let error = Err::<(), _>(cause).context("Couldn’t reach GitHub Releases.");
        let error = error.context("Could not check: timed out").unwrap_err();
        assert_eq!(
            explain(&error),
            "Could not check: timed out. Couldn’t reach GitHub Releases."
        );
        let error = Err::<(), _>(std::io::Error::from_raw_os_error(5))
            .context("Could not restore Usage.md.")
            .unwrap_err();
        assert!(explain(&error).starts_with("Could not restore Usage.md. "));
        assert!(explain(&error).ends_with("(os error 5)"));
    }
}
