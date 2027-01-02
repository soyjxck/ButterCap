//! Games may add protection after a proxy was installed. A launch outside
//! ButterCap skips its preflight, so check the game's own files when its
//! proxy connects. This advisory never authorizes an install or launch.
use super::*;
use std::collections::HashMap;

const WARNING: &str = "Possible anti-cheat detected. Close the game and remove the DXGI proxy.";
const UNAVAILABLE: &str = "ButterCap couldn’t check the game folder for anti-cheat. Check the folder permissions and restart the game.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Advisory {
    Clear,
    Match,
    Unavailable,
}

impl Advisory {
    fn from_check(result: io::Result<()>) -> Self {
        match result {
            Ok(()) => Self::Clear,
            Err(e)
                if e.get_ref()
                    .is_some_and(|cause| cause.is::<ProtectionWarning>()) =>
            {
                Self::Match
            }
            Err(_) => Self::Unavailable,
        }
    }
}

#[derive(Default)]
pub(super) struct Checks {
    results: HashMap<u64, Advisory>,
    pending: Option<(u64, Receiver<Advisory>)>,
}

impl Checks {
    #[cfg(test)]
    pub(super) fn checked(&self, id: u64) -> bool {
        self.results.contains_key(&id)
    }

    pub(super) fn poll(&mut self, sessions: &[Arc<Session>]) {
        if let Some((id, rx)) = self.pending.take() {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => self.pending = Some((id, rx)),
                result => {
                    self.results
                        .insert(id, result.unwrap_or(Advisory::Unavailable));
                }
            }
        }
        self.results
            .retain(|id, _| sessions.iter().any(|s| s.id == *id));
        if self.pending.is_none()
            && let Some(session) = sessions
                .iter()
                .find(|s| s.source == FrameSource::DxgiProxy && !self.results.contains_key(&s.id))
        {
            let path = session.image_path.clone();
            let (tx, rx) = mpsc::channel();
            self.pending = Some((session.id, rx));
            let _ = thread::Builder::new()
                .name("ButterCap proxy advisory".into())
                .spawn(move || {
                    let _ = tx.send(Advisory::from_check(
                        buttercap_controller::check_game_files(&path),
                    ));
                });
        }
    }
}

impl Controller {
    pub fn proxy_warning(&self) -> Option<&'static str> {
        let id = self.active.id()?;
        match self.proxy_checks.results.get(&id)? {
            Advisory::Clear => None,
            Advisory::Match => Some(WARNING),
            Advisory::Unavailable => Some(UNAVAILABLE),
        }
    }
}

#[test]
fn only_a_protection_warning_reports_a_match() {
    assert_eq!(Advisory::from_check(Ok(())), Advisory::Clear);
    let denied = io::Error::from(io::ErrorKind::PermissionDenied);
    assert_eq!(Advisory::from_check(Err(denied)), Advisory::Unavailable);
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("EasyAntiCheat")).unwrap();
    let result = buttercap_controller::check_game_files(&folder.path().join("Game.exe"));
    assert_eq!(Advisory::from_check(result), Advisory::Match);
}
