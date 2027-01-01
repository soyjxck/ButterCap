//! Start and stop the standalone demo and keep its theme in sync.
use super::Controller;
use crate::platform;
use appearance::Theme;
use std::{process::Command, time::Instant};
use windows_sys::Win32::Foundation::HWND;

impl Controller {
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.orbit_theme_pending = self
            .demo
            .as_ref()
            .is_some_and(|demo| !platform::orbit_theme(demo.id(), theme));
    }
    pub fn orbit_gl(&self) -> bool {
        self.book.orbit_gl()
    }
    pub fn set_orbit_gl(&mut self, gl: bool) {
        if self.demo.is_none() && gl != self.book.orbit_gl() {
            self.book.set_orbit_gl(gl);
            self.schedule_save();
        }
    }
    pub fn toggle_demo(&mut self, window: HWND) {
        if self.demo.is_some() {
            self.stopping = true;
            self.request_demo_close();
        } else {
            let mut launch = Command::new(self.book.demo());
            launch.current_dir(&self.folder);
            if self.orbit_gl() {
                launch.arg("--opengl");
            }
            launch.arg("--theme").arg((self.theme as usize).to_string());
            if !window.is_null() {
                launch.arg("--beside").arg((window as usize).to_string());
            }
            match launch.spawn() {
                Ok(child) => {
                    self.demo = Some(child);
                    self.orbit_theme_pending = false;
                    self.pending_pid = None;
                    self.waiting_demo = true;
                    self.refresh_targets();
                }
                Err(_) => self.inform("Place ButterCapDemo.exe beside ButterCap to run Orbit."),
            }
        }
        self.next_refresh = Instant::now();
    }

    pub(super) fn request_demo_close(&mut self) {
        if let Some(child) = self.demo.as_mut()
            && matches!(child.try_wait(), Ok(None))
        {
            platform::request_orbit_close(child.id());
        }
    }

    pub(super) fn poll_demo(&mut self) {
        let Some(demo) = self.demo.as_mut() else {
            return;
        };
        match demo.try_wait() {
            Ok(Some(status)) => {
                self.demo = None;
                self.orbit_theme_pending = false;
                self.waiting_demo = false;
                self.stopping = false;
                if !status.success() {
                    self.inform("Orbit stopped. Check the graphics folder and selected renderer.");
                }
            }
            Ok(None) if self.stopping => platform::request_orbit_close(demo.id()),
            // A theme switch can arrive before the new process creates its window.
            Ok(None) if self.orbit_theme_pending => {
                self.orbit_theme_pending = !platform::orbit_theme(demo.id(), self.theme);
            }
            _ => {}
        }
    }
}
