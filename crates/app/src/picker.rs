//! File selection stays in the current GPUI window. The system dialog is
//! available on demand for shell locations that have no filesystem listing.

mod files;
mod input;
mod view;

pub use input::keyboard;
pub use view::show;

use crate::{
    i18n::tr,
    platform,
    state::{Controller, Panel},
    ui::Desktop,
};
use buttercap_controller::{GameImage, LaunchMode, same_path};
use files::Entry;
use gpui::{Context, ScrollStrategy, Task, UniformListScrollHandle, Window};
use input::Input;
use std::{
    io,
    path::{Path, PathBuf},
};

enum Action {
    Game,
    Launcher {
        game: PathBuf,
        mode: LaunchMode,
        previous: Option<PathBuf>,
    },
    Export(Vec<u8>),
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

pub(crate) struct Picker {
    action: Action,
    folder: Option<PathBuf>,
    rows: Option<Vec<Entry>>,
    scan: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    selected: Option<usize>,
    default_name: String,
    input: Input,
    error: Option<String>,
    replace: Option<PathBuf>,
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
        Self::new(Action::Export(csv), Some(folder), files::export_name())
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
            error: None,
            replace: None,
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
        self.selected = None;
        self.error = None;
        self.replace = None;
        self.scroll = Default::default();
        if self.action.is_executable() || self.input.text.contains(['\\', '/']) {
            self.input.select(self.default_name.clone());
        }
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
            self.selected = None;
            self.input.select(folder.display().to_string());
        }
    }

    fn select(&mut self, index: usize) {
        if let Some(entry) = self.rows.as_ref().and_then(|rows| rows.get(index)) {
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

    fn windows(&self, model: &Controller, window: &Window) -> io::Result<Option<PathBuf>> {
        let owner = platform::hwnd(window);
        match &self.action {
            Action::Game | Action::Launcher { .. } => {
                platform::choose_exe(owner, self.folder.as_deref())
            }
            Action::Shortcut { game, .. } => platform::choose_shortcut(owner, game),
            Action::Export(_) => {
                platform::choose_csv(owner, self.folder.as_deref().unwrap_or(&model.folder))
            }
        }
    }

    // A successful result closes the picker only when the action is complete.
    fn accept(&mut self, model: &mut Controller, native: Option<&Window>) -> io::Result<bool> {
        // Drive roots can be disconnected. Let the background scan determine
        // their availability rather than waiting for metadata on this thread.
        if native.is_none()
            && self.replace.is_none()
            && let Some(entry) = self.selected().filter(|entry| entry.directory)
        {
            self.navigate(Some(entry.path.clone()));
            return Ok(false);
        }
        let confirmed = self.replace.take();
        let mut path = if let Some(window) = native {
            let Some(path) = self.windows(model, window)? else {
                return Ok(false);
            };
            path
        } else if let Some(path) = &confirmed {
            path.clone()
        } else {
            self.path()?
        };
        if path.is_dir() {
            self.input.select(self.default_name.clone());
            self.navigate(Some(path));
            return Ok(false);
        }
        files::validate_extension(&mut path, self.action.extension())?;
        match &self.action {
            Action::Game | Action::Launcher { .. } => {
                if GameImage::inspect(&path).is_err()
                    || same_path(&path, &model.folder.join("ButterCap.exe"))
                {
                    let message = match self.action {
                        Action::Game => "Choose the game’s local 32-bit or 64-bit EXE.",
                        _ => tr("Choose a readable local launcher EXE."),
                    };
                    return Err(io::Error::other(message.to_owned()));
                }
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
            Action::Export(csv) => {
                let exists = path.try_exists()?;
                if exists && confirmed.is_none() && native.is_none() {
                    self.replace = Some(path);
                    return Ok(false);
                }
                files::save_csv(&path, csv, exists)?;
                model.inform("Frame times saved.");
            }
            Action::Shortcut { game, id } => {
                if path.try_exists()? {
                    return Err(io::Error::other(
                        "A shortcut already exists. Choose a new name.",
                    ));
                }
                model.finish_shortcut(game, id, path)?;
            }
        }
        Ok(true)
    }
}

fn submit(model: &mut Controller, native: Option<&Window>) {
    let Some(mut picker) = model.picker.take() else {
        return;
    };
    picker.error = None;
    match picker.accept(model, native) {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => picker.error = Some(e.to_string()),
    }
    model.picker = Some(picker);
}

fn cancel(model: &mut Controller) {
    if let Some(picker) = &mut model.picker
        && picker.replace.take().is_none()
    {
        model.picker = None;
    }
}
