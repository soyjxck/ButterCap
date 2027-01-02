//! Read driver preferences off the UI thread, at most once per opted-in session.
//! A pending or missing preference leaves the renderer on its live reading.
use super::*;
use crate::{
    i18n::tr,
    smooth_motion::{self, Preference},
};
use buttercap_ipc::GenerationMode;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Preferences {
    pub(super) cache: HashMap<u64, Option<Preference>>,
    pending: Option<(u64, Receiver<Option<Preference>>)>,
}

impl Preferences {
    fn poll(&mut self, sessions: &[Arc<Session>]) {
        if let Some((id, rx)) = self.pending.take() {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => self.pending = Some((id, rx)),
                result => {
                    self.cache.insert(id, result.ok().flatten());
                }
            }
        }
        self.cache
            .retain(|id, _| sessions.iter().any(|s| s.id == *id));
    }

    fn mode(&mut self, session: &Session) -> GenerationMode {
        if session.source.counts_generated_frames() {
            return GenerationMode::Auto;
        }
        let Some(api) = session.renderer_api() else {
            return GenerationMode::Auto;
        };
        match self.cache.get(&session.id) {
            Some(Some(pref)) if pref.allows(session.source) => {
                return GenerationMode::SmoothMotion(api);
            }
            None if self.pending.is_none() => {
                let path = session.image_path.clone();
                let (tx, rx) = mpsc::channel();
                self.pending = Some((session.id, rx));
                // A failed spawn disconnects the channel. Poll caches that as
                // unavailable instead of retrying once per refresh.
                let _ = thread::Builder::new()
                    .name("ButterCap driver profile".into())
                    .spawn(move || {
                        let _ = tx.send(smooth_motion::preference(&path));
                    });
            }
            _ => {}
        }
        GenerationMode::Auto
    }
}

impl Controller {
    pub fn auto_generation(&self) -> bool {
        self.book.auto_frame_generation(&self.active.path)
    }

    pub(super) fn refresh_generation(&mut self) {
        let sessions = self.host.sessions();
        self.generation.poll(&sessions);
        for session in sessions {
            let mode = if self.book.auto_frame_generation(&session.image_path) {
                self.generation.mode(&session)
            } else {
                GenerationMode::Manual
            };
            session.set_generation_mode(mode);
        }
    }

    pub fn generation_label(&self) -> String {
        if self.reported_multiplier > 0 {
            return tr("Reported by SDK").into();
        }
        if !self.auto_generation() {
            return tr("Manual override").into();
        }
        let Some(session) = &self.active.session else {
            return tr("Waiting for renderer").into();
        };
        if session.source.counts_generated_frames() {
            return format!("{} · 1×", tr("Auto"));
        }
        if self
            .driver_status
            .is_some_and(|s| s.multiplier > 0 && self.automatic_multiplier == Some(s.multiplier))
        {
            return format!("{} · NVAPI", tr("Auto"));
        }
        if self.automatic_multiplier == Some(2) {
            return format!(
                "{} · {}",
                tr("Driver preference"),
                tr("NVIDIA Smooth Motion")
            );
        }
        if self
            .generation
            .pending
            .as_ref()
            .is_some_and(|(id, _)| *id == session.id)
        {
            return format!("{} …", tr("Auto"));
        }
        tr("Auto").into()
    }
}
