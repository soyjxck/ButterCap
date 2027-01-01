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
        self.launch_game().map(|_| ()).ok_or_else(|| {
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

    pub(crate) fn finish_shortcut(
        &mut self,
        game: &Path,
        id: &str,
        destination: PathBuf,
    ) -> io::Result<()> {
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
        crate::shortcut::create(destination, game, &self.book)?;
        self.close_panel();
        self.inform(tr("Game shortcut created."));
        Ok(())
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
        self.addon = buttercap_controller::GameAddon::inspect(
            &self.active.path,
            &self.folder.join("addons"),
        )
        .ok();
    }

    pub fn change_addon(&mut self) {
        let Some(addon) = self.addon.as_ref() else {
            return;
        };
        if self.panel != Panel::Options
            || self.running()
            || !same_path(addon.image(), &self.active.path)
        {
            return;
        }
        let installed = addon.status() == buttercap_controller::AddonStatus::Installed;
        let result = if installed {
            addon.remove()
        } else {
            addon.install()
        };
        self.open_options();
        if let Err(e) = result {
            self.setup_error = Some(format!("ReShade add-on unchanged. {e}"));
        }
    }

    // A detected game is a suggestion. A new process still needs a click.
    pub fn detected(&self) -> Option<&Process> {
        if self.active.demo || self.running() || self.frozen() {
            return None;
        }
        let mut available = self.running_games.iter().filter_map(|item| match item {
            Row::Process(app) if same_path(&self.active.path, &app.path) && app.readable => {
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
