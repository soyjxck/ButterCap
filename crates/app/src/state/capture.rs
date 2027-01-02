//! Live readings, frozen captures and exports must agree on the frame budget.
use super::{Controller, FrozenCapture};
use crate::picker::Picker;
use std::{
    io::{self, Write},
    sync::Arc,
};

impl Controller {
    pub(super) fn read(&mut self) {
        if let Some(session) = &self.active.session {
            let current = session.read(self.profile().request());
            self.applied = current.applied;
            self.receiving = current.receiving;
            if !self.frozen() {
                self.reported_multiplier = current.frame_multiplier;
                self.automatic_multiplier = current.automatic_multiplier;
                self.driver_status = current.driver_status;
                // Readings from before a switch to nonblocking frames would
                // hide the message about them, and no longer describe the game.
                self.frames = if self.active_runtime().is_some() {
                    Arc::default()
                } else {
                    current.frames
                };
            }
        } else {
            self.reported_multiplier = 0;
            self.automatic_multiplier = None;
            self.driver_status = None;
            self.applied = false;
            self.receiving = false;
        }
    }
    pub fn clear(&mut self) {
        self.frames = Arc::default();
        self.frozen = None;
        if let Some(session) = &self.active.session {
            session.clear();
        }
        self.read();
    }
    pub fn frozen(&self) -> bool {
        self.frozen.is_some()
    }
    pub fn graph_limits(&self) -> (u32, u32) {
        match &self.frozen {
            Some(capture) => (capture.request, capture.ceiling),
            None => (self.base_request(), self.active.ceiling()),
        }
    }
    pub fn freeze(&mut self) {
        if self.frozen.take().is_some() {
            self.frames = Arc::default();
            self.refresh_targets();
            self.read();
        } else if !self.frames.samples.is_empty()
            && let Some(session) = &self.active.session
        {
            self.frozen = Some(FrozenCapture {
                request: self.base_request(),
                multiplier: self.multiplier(),
                ceiling: session.ceiling,
                source: session.source,
                pid: session.pid,
            });
        }
    }

    pub fn write_csv(&self, writer: impl Write) -> io::Result<()> {
        let (request, ceiling) = self.graph_limits();
        self.frames.write_csv(writer, request, ceiling)
    }

    pub fn export(&mut self) {
        if self.picker.is_some() || self.frames.samples.is_empty() {
            return;
        }
        // Live readings and the active target can change while the picker is open.
        let mut csv = Vec::new();
        match self.write_csv(&mut csv) {
            Ok(()) => self.picker = Some(Picker::export(self.folder.clone(), csv)),
            Err(_) => self.inform("Couldn’t prepare the frame times for export."),
        }
    }
}
