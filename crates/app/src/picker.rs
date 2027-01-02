//! File selection stays in the current GPUI window. The system dialog is
//! available on demand for shell locations that have no filesystem listing.

mod files;
mod input;
mod view;

pub use input::keyboard;
pub use view::show;

use crate::{
    i18n::tr,
    platform::FileDialog,
    shortcut,
    state::{Controller, Panel},
    ui::Desktop,
};
use buttercap_controller::{GameImage, LaunchMode, same_path};
use files::Entry;
use gpui::{Context, ScrollStrategy, Task, TextLayout, UniformListScrollHandle};
use input::Input;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone)]
enum Action {
    Game,
    Launcher {
        game: PathBuf,
        mode: LaunchMode,
        previous: Option<PathBuf>,
    },
    Export(Arc<[u8]>),
    Shortcut {
        game: PathBuf,
        id: String,
    },
}

impl Action {
    fn is_executable(&self) -> bool {
        matches!(self, Self::Game | Self::Launcher { .. })
    }

    fn extension(&self) -> &'static str {
        match self {
            Self::Game | Self::Launcher { .. } => "exe",
            Self::Export(_) => "csv",
            Self::Shortcut { .. } => "lnk",
        }
    }

    fn title(&self) -> &str {
        tr(match self {
            Self::Game => "Add game",
            Self::Launcher { .. } => "Choose launcher",
            Self::Export(_) => "Export CSV",
            Self::Shortcut { .. } => "Create game shortcut",
        })
    }
}

/// A Windows dialog or a check that is still running. Any change to the picker
/// drops it, so its result can never reach a different choice.
struct Job {
    status: &'static str,
    _cancel: Cancel,
    _task: Task<()>,
}

/// Tells the other thread that nobody waits for its work anymore.
#[derive(Default)]
struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Folder(PathBuf),
    Replace(PathBuf),
    Program(PathBuf),
    Saved,
}

pub(crate) struct Picker {
    action: Action,
    folder: Option<PathBuf>,
    rows: Option<Vec<Entry>>,
    scan: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    selected: Option<usize>,
    default_name: String,
    input: Input,
    layouts: Vec<(usize, TextLayout)>,
    error: Option<String>,
    job: Option<Job>,
    replace: Option<PathBuf>,
    /// The highlighted answer to the replace question. Starts at Back, so a
    /// second Enter on an existing name can't overwrite it.
    confirm: bool,
}

impl Picker {
    pub fn game(folder: Option<PathBuf>) -> Self {
        Self::new(Action::Game, folder, String::new())
    }

    pub fn launcher(model: &Controller) -> Self {
        let game = model.active.path.clone();
        let folder = game.parent().map(Path::to_owned);
        Self::new(
            Action::Launcher {
                game,
                mode: model.mode(),
                previous: model.launcher().map(Path::to_owned),
            },
            folder,
            String::new(),
        )
    }

    pub fn shortcut(game: PathBuf, id: String) -> Self {
        let stem = game.file_stem().unwrap_or_default().to_string_lossy();
        let name = format!("{stem} - ButterCap.lnk");
        Self::new(Action::Shortcut { game, id }, files::desktop(), name)
    }

    pub fn export(folder: PathBuf, csv: Vec<u8>) -> Self {
        Self::new(
            Action::Export(csv.into()),
            Some(folder),
            files::export_name(),
        )
    }

    fn new(action: Action, folder: Option<PathBuf>, name: String) -> Self {
        let mut input = Input::default();
        input.select(name.clone());
        Self {
            action,
            folder,
            rows: None,
            scan: None,
            scroll: Default::default(),
            selected: None,
            default_name: name,
            input,
            layouts: Vec::new(),
            error: None,
            job: None,
            replace: None,
            confirm: false,
        }
    }

    fn load(&mut self, cx: &mut Context<Desktop>) {
        if self.scan.is_some() {
            return;
        }
        let folder = self.folder.clone();
        let ext = self.action.extension();
        // Dropping the task on navigation or cancellation prevents stale results
        // from replacing another folder's contents. Never scan on the UI thread.
        let scan = cx
            .background_executor()
            .spawn(async move { files::entries(folder.as_deref(), ext) });
        self.scan = Some(cx.spawn(async move |this, cx| {
            let result = scan.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(picker) = &mut this.model.picker {
                    picker.rows = Some(result.unwrap_or_else(|e| {
                        picker.error = Some(e.to_string());
                        Vec::new()
                    }));
                    cx.notify();
                }
            });
        }));
    }

    fn navigate(&mut self, folder: Option<PathBuf>) {
        self.folder = folder;
        self.rows = None;
        self.scan = None;
        self.edited();
        self.replace = None;
        self.scroll = Default::default();
        if self.action.is_executable() || self.input.text.contains(['\\', '/']) {
            self.input.select(self.default_name.clone());
        }
    }

    /// The name or folder changed. Forget everything about the previous choice.
    fn edited(&mut self) {
        self.job = None;
        self.selected = None;
        self.error = None;
    }

    fn up(&mut self) {
        self.navigate(
            self.folder
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_owned),
        );
    }

    fn address(&mut self) {
        if let Some(folder) = &self.folder {
            let folder = folder.display().to_string();
            self.edited();
            self.input.select(folder);
        }
    }

    fn select(&mut self, index: usize) {
        if let Some(entry) = self.rows.as_ref().and_then(|rows| rows.get(index)) {
            self.job = None;
            self.selected = Some(index);
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            self.error = None;
            if !entry.directory {
                self.input.select(entry.name.clone());
            }
        }
    }

    fn selected(&self) -> Option<&Entry> {
        self.rows.as_ref()?.get(self.selected?)
    }

    fn path(&self) -> io::Result<PathBuf> {
        if let Some(entry) = self.selected() {
            return Ok(entry.path.clone());
        }
        files::resolve_path(self.folder.as_deref(), &self.input.text)
    }

    fn dialog(&self, root: &Path) -> FileDialog {
        let (title, filter, name) = match &self.action {
            Action::Game | Action::Launcher { .. } => (
                "Select the game's executable",
                "Windows games (*.exe)",
                String::new(),
            ),
            Action::Export(_) => (
                "Export frame times",
                "CSV files (*.csv)",
                self.default_name.clone(),
            ),
            Action::Shortcut { .. } => (
                "Create game shortcut",
                "Windows shortcut (*.lnk)",
                self.default_name.clone(),
            ),
        };
        FileDialog {
            save: !self.action.is_executable(),
            title: tr(title).to_owned(),
            filter: tr(filter),
            extension: self.action.extension(),
            name,
            // Windows opens the Desktop or the last used folder for shortcuts.
            folder: match &self.action {
                Action::Shortcut { .. } => None,
                Action::Export(_) => self.folder.clone().or_else(|| Some(root.to_owned())),
                _ => self.folder.clone(),
            },
        }
    }

    fn wait_for(
        &mut self,
        choice: Task<io::Result<Option<PathBuf>>>,
        cancel: Cancel,
        cx: &mut Context<Desktop>,
    ) {
        self.error = None;
        self.job = Some(Job {
            status: "",
            _cancel: cancel,
            _task: cx.spawn(async move |this, cx| {
                let choice = choice.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(picker) = &mut this.model.picker else {
                        return;
                    };
                    picker.job = None;
                    match choice {
                        Ok(Some(path)) => start_check(this, path, true, cx),
                        Ok(None) => {}
                        Err(e) => picker.error = Some(e.to_string()),
                    }
                    cx.notify();
                });
            }),
        });
    }

    // A successful result closes the picker only when the action is complete.
    fn apply(&mut self, model: &mut Controller, outcome: Outcome) -> io::Result<bool> {
        match outcome {
            Outcome::Folder(path) => {
                self.input.select(self.default_name.clone());
                self.navigate(Some(path));
                return Ok(false);
            }
            Outcome::Replace(path) => {
                self.replace = Some(path);
                self.confirm = false;
                return Ok(false);
            }
            Outcome::Program(path) => {
                if let Action::Launcher {
                    game,
                    mode,
                    previous,
                } = &self.action
                {
                    if model.panel != Panel::Options
                        || !same_path(game, &model.active.path)
                        || model.mode() != *mode
                        || model.launcher() != previous.as_deref()
                    {
                        return Err(io::Error::other(
                            "The game profile changed. Reopen Game options.",
                        ));
                    }
                    model.save_options(Some(path), model.manual_multiplier());
                    if let Some(error) = &model.setup_error {
                        return Err(io::Error::other(error.clone()));
                    }
                } else {
                    model.close_panel();
                    model.add_game(&path);
                }
            }
            Outcome::Saved => match &self.action {
                Action::Shortcut { .. } => model.shortcut_created(),
                _ => model.inform("Frame times saved."),
            },
        }
        Ok(true)
    }
}

/// Check the chosen path and save to it. Every step can wait for a sleeping
/// disk or an offline server, so never call this on the UI thread. `asked` means
/// that the person already agreed to replace exactly this path.
fn check(
    action: &Action,
    own: &Path,
    mut path: PathBuf,
    asked: bool,
    cancelled: &Arc<AtomicBool>,
) -> io::Result<Outcome> {
    if path.is_dir() {
        return Ok(Outcome::Folder(path));
    }
    let chosen = path.clone();
    files::validate_extension(&mut path, action.extension())?;
    match action {
        Action::Game | Action::Launcher { .. } => {
            let message = match action {
                Action::Game => "Choose the game’s local 32-bit or 64-bit EXE.",
                _ => "Choose a readable local launcher EXE.",
            };
            let image = GameImage::inspect(&path).map_err(|_| io::Error::other(message))?;
            if same_path(
                image.image(),
                &buttercap_controller::resolve_local_path(own),
            ) {
                return Err(io::Error::other(message));
            }
            Ok(Outcome::Program(image.image().to_owned()))
        }
        Action::Export(csv) => {
            let exists = path.try_exists()?;
            // The Windows dialog asked about the name as typed. In quotation
            // marks that name can still lack the extension added above.
            if exists && !(asked && path == chosen) {
                return Ok(Outcome::Replace(path));
            }
            files::save_csv(&path, csv, exists, cancelled)?;
            Ok(Outcome::Saved)
        }
        Action::Shortcut { game, id } => {
            if path.try_exists()? {
                return Err(io::Error::other(
                    "A shortcut already exists. Choose a new name.",
                ));
            }
            shortcut::create(path, game, id, cancelled.clone())?;
            Ok(Outcome::Saved)
        }
    }
}

fn submit(this: &mut Desktop, cx: &mut Context<Desktop>) {
    let Some(picker) = &mut this.model.picker else {
        return;
    };
    if picker.job.is_some() {
        return;
    }
    picker.error = None;
    if let Some(path) = picker.replace.clone() {
        start_check(this, path, true, cx);
        return;
    }
    // Drive roots can be disconnected. Let the background scan determine
    // their availability rather than checking them here first.
    if let Some(entry) = picker.selected().filter(|entry| entry.directory) {
        let folder = entry.path.clone();
        picker.navigate(Some(folder));
        return;
    }
    match picker.path() {
        Ok(path) => start_check(this, path, false, cx),
        Err(e) => picker.error = Some(e.to_string()),
    }
}

fn start_check(this: &mut Desktop, path: PathBuf, asked: bool, cx: &mut Context<Desktop>) {
    let model = &mut this.model;
    let Some(mut picker) = model.picker.take() else {
        return;
    };
    let ready = match &picker.action {
        Action::Shortcut { game, id } => model.can_create_shortcut(game, id),
        _ => Ok(()),
    };
    if let Err(e) = ready {
        picker.error = Some(e.to_string());
    } else {
        let action = picker.action.clone();
        let own = model.folder.join("ButterCap.exe");
        let cancel = Cancel::default();
        let cancelled = cancel.0.clone();
        let checked = cx
            .background_executor()
            .spawn_blocking(move || check(&action, &own, path, asked, &cancelled));
        picker.job = Some(Job {
            status: if picker.action.is_executable() {
                "Checking…"
            } else {
                "Saving…"
            },
            _cancel: cancel,
            _task: cx.spawn(async move |this, cx| {
                let outcome = checked.await;
                let _ = this.update(cx, |this, cx| {
                    finish(&mut this.model, outcome);
                    cx.notify();
                });
            }),
        });
    }
    model.picker = Some(picker);
}

fn finish(model: &mut Controller, outcome: io::Result<Outcome>) {
    let Some(mut picker) = model.picker.take() else {
        return;
    };
    picker.job = None;
    match outcome.and_then(|outcome| picker.apply(model, outcome)) {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            picker.replace = None;
            // The language is only known on this thread.
            picker.error = Some(tr(&e.to_string()).to_owned());
        }
    }
    model.picker = Some(picker);
}

/// Open the Windows dialog with ButterCap's window as its owner.
fn windows(this: &mut Desktop, cx: &mut Context<Desktop>) {
    let owner = this.owner;
    let Some(picker) = &mut this.model.picker else {
        return;
    };
    if picker.job.is_some() || picker.replace.is_some() {
        return;
    }
    let cancel = Cancel::default();
    let choice =
        picker
            .dialog(&this.model.folder)
            .open(owner, cancel.0.clone(), cx.background_executor());
    picker.wait_for(choice, cancel, cx);
}

/// Leave the replace question or close the picker, and drop any running job.
fn cancel(model: &mut Controller) {
    if let Some(picker) = &mut model.picker {
        picker.job = None;
        if picker.replace.take().is_none() {
            model.picker = None;
        }
    }
}

#[cfg(test)]
mod tests;
