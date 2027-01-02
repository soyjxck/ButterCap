use super::*;
use crate::{i18n::tr, running::Process};

impl Controller {
    pub fn play_shortcut(&mut self, id: &str) -> io::Result<()> {
        let (image, _, _) = crate::shortcut::resolve(&self.book, &self.folder, id)?;
        let index = self
            .targets
            .iter()
            .position(|t| same_path(&t.path, image.image()))
            .ok_or_else(|| io::Error::other("Game profile unavailable."))?;
        self.select(index);
        self.setup_game();
        self.launch_game().ok_or_else(|| {
            io::Error::other(
                self.setup_error
                    .take()
                    .unwrap_or_else(|| "Could not start the game.".into()),
            )
        })
    }

    pub fn game_shortcut(&mut self) {
        if self.picker.is_some()
            || self.panel != Panel::Options
            || self.active.demo
            || !self.has_profile(&self.active.path)
        {
            return;
        }
        self.save();
        if self.book.read_only() || self.save_error.is_some() {
            self.setup_error = Some(tr("Save the game profile before creating a shortcut.").into());
            return;
        }
        if let Some(id) = self.book.shortcut_id(&self.active.path) {
            self.picker = Some(Picker::shortcut(self.active.path.clone(), id));
        }
    }

    /// The picker writes the shortcut in the background after this check.
    pub(crate) fn can_create_shortcut(&self, game: &Path, id: &str) -> io::Result<()> {
        if self.panel != Panel::Options
            || !same_path(game, &self.active.path)
            || self.book.shortcut_id(game).as_deref() != Some(id)
            || self.book.read_only()
            || self.save_error.is_some()
        {
            return Err(io::Error::other(
                tr("Save the game profile before creating a shortcut.").to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn shortcut_created(&mut self) {
        self.close_panel();
        self.inform(tr("Game shortcut created."));
    }

    /// Show why a shortcut couldn't start its game where the user can act on
    /// it. A cold start has no other place to report this.
    pub fn shortcut_failed(&mut self, id: Option<&str>, error: io::Error) {
        let game = id.and_then(|id| self.book.shortcut_target(id)).map(|t| t.0);
        let index =
            game.and_then(|game| self.targets.iter().position(|t| same_path(&t.path, game)));
        if let Some(index) = index {
            self.select(index);
        }
        if let Some(reason) = error
            .get_ref()
            .and_then(|err| err.downcast_ref::<ProtectionWarning>())
        {
            self.panel = Panel::Blocked(*reason);
        } else if error.kind() == io::ErrorKind::ResourceBusy {
            self.open_running();
            self.setup_error = Some(
                tr("This game is already running. Choose Attach to apply its saved limit.").into(),
            );
        } else if index.is_some() {
            self.setup_game();
            // Setup already explains an EXE that can't be read.
            if self.setup.is_some() {
                self.setup_error = Some(tr(&error.to_string()).into());
            }
        } else {
            // No saved game matches, so there is no setup to open. Leave more
            // time than usual to read this while the window appears.
            self.notice = Some((
                tr(&error.to_string()).into(),
                Instant::now() + Duration::from_secs(60),
            ));
        }
    }

    pub fn persist_settings(&mut self) {
        if !self.settings_read_only
            && let Err(e) = self.settings.save(&self.folder)
        {
            self.settings_message = Some(format!("Could not save settings. {e}"));
        }
    }

    pub fn manual_multiplier(&self) -> u32 {
        self.book.multiplier(&self.active.path)
    }
    pub fn effective_multiplier(&self, path: &Path, reported: u32, automatic: Option<u32>) -> u32 {
        if reported > 0 {
            reported
        } else if self.book.auto_frame_generation(path) {
            automatic.unwrap_or(1)
        } else {
            self.book.multiplier(path)
        }
    }
    pub fn multiplier(&self) -> u32 {
        if let Some(capture) = &self.frozen {
            return capture.multiplier;
        }
        self.effective_multiplier(
            &self.active.path,
            self.reported_multiplier,
            self.automatic_multiplier,
        )
    }
    pub fn base_request(&self) -> u32 {
        buttercap_ipc::base_rate(self.profile().request(), self.multiplier())
    }

    pub fn launcher(&self) -> Option<&Path> {
        self.book.launcher(&self.active.path)
    }

    pub fn save_options(&mut self, launcher: Option<PathBuf>, multiplier: u32) {
        self.update_options(launcher, multiplier, self.auto_generation());
    }

    pub fn choose_generation(&mut self, auto: bool, multiplier: u32) {
        self.update_options(
            self.launcher().map(Path::to_owned),
            if auto { 1 } else { multiplier },
            auto,
        );
    }

    fn update_options(&mut self, launcher: Option<PathBuf>, multiplier: u32, auto: bool) {
        let path = &self.active.path;
        let mode = self.mode();
        if !self.has_profile(path) && ensure_attach_profile(&mut self.book, path, mode).is_err() {
            self.setup_error = Some("Could not create the game profile.".into());
            return;
        }
        let old = self.manual_multiplier();
        let mode_changed = self.auto_generation() != auto;
        if self
            .book
            .set_options(path, launcher, multiplier)
            .and_then(|()| self.book.set_auto_frame_generation(path, auto))
            .is_err()
        {
            self.setup_error =
                Some(tr("Select a different launcher EXE and a valid multiplier.").into());
            return;
        }
        self.steam.set_redirects(&self.book);
        self.setup_error = None;
        self.save();
        if old != multiplier || mode_changed {
            self.host.set_limit_with_multiplier(
                &self.active.path,
                self.profile().request(),
                multiplier,
            );
            self.refresh_generation();
            self.clear();
        }
    }

    pub fn choose_launcher(&mut self) {
        if self.picker.is_none() && self.panel == Panel::Options && !self.active.demo {
            self.picker = Some(Picker::launcher(self));
        }
    }

    pub fn open_options(&mut self) {
        self.panel = Panel::Options;
        self.setup_error = None;
        self.setup_note = None;
        self.addon_error = None;
        self.addon = match buttercap_controller::GameAddon::inspect(
            &self.active.path,
            &self.folder.join("addons"),
        ) {
            Ok(addon) => Some(addon),
            Err(error) => {
                // Keep this visible even if changing a multiplier clears setup_error.
                self.addon_error = Some(format!("ReShade · {}", tr(&error.to_string())));
                None
            }
        };
    }

    /// Install the add-on, or take away one that ButterCap installed.
    pub fn change_addon(&mut self) {
        let installed = self.addon.as_ref().is_some_and(|a| a.status().installed());
        self.apply_addon(installed);
    }

    /// Replace an add-on from another ButterCap version.
    pub fn update_addon(&mut self) {
        self.apply_addon(false);
    }

    fn apply_addon(&mut self, remove: bool) {
        let Some(addon) = self.addon.as_ref() else {
            return;
        };
        if self.panel != Panel::Options
            || self.running()
            || !same_path(addon.image(), &self.active.path)
        {
            return;
        }
        let (message, result) = if remove {
            ("ReShade add-on removed.", addon.remove())
        } else if addon.status().installed() {
            ("ReShade add-on updated.", addon.install())
        } else {
            ("ReShade add-on installed.", addon.install())
        };
        self.open_options();
        match result {
            Ok(kept) => self.show_result(message, kept.as_deref()),
            Err(e) => self.setup_error = Some(format!("ReShade · {}", tr(&e.to_string()))),
        }
    }

    // A detected game is a suggestion. A new process still needs a click.
    pub fn detected(&self) -> Option<&Process> {
        if self.active.demo || self.running() || self.frozen() {
            return None;
        }
        // After a timeout, Attach retries the copy the user picked.
        let picked = self.active_attach_timeout();
        let mut available = self.running_games.iter().filter_map(|item| match item {
            Row::Process(app)
                if same_path(&self.active.path, &app.path)
                    && app.readable
                    && picked.is_none_or(|pid| pid == app.pid) =>
            {
                Some(app)
            }
            _ => None,
        });
        let first = available.next()?;
        if available.next().is_none() {
            Some(first)
        } else {
            None
        }
    }
}
