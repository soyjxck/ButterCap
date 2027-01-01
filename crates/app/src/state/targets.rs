//! Match the dashboard to a live session or saved profile. Several instances
//! can share one profile, but each graph belongs to a single connection.
use super::{Controller, Panel};
use crate::i18n::tr;
use buttercap_controller::same_path;
use buttercap_ipc::{FrameSource, Session};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Target {
    pub path: PathBuf,
    pub session: Option<Arc<Session>>,
    pub demo: bool,
}

impl Target {
    pub fn title(&self) -> String {
        if self.demo {
            "Orbit demo".into()
        } else {
            self.path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        }
    }
    /// Keep the EXE and its containing directory visible when space is tight.
    /// Hovering either identity row still shows the complete Windows path.
    pub fn location(&self) -> String {
        let full = self.path.to_string_lossy();
        if full.chars().count() <= 56 {
            return full.into_owned();
        }
        let mut tail = PathBuf::new();
        for item in self.path.components().rev() {
            let std::path::Component::Normal(name) = item else {
                break;
            };
            if tail.as_os_str().is_empty() {
                tail.push(name);
                continue;
            }
            let candidate = Path::new(name).join(&tail);
            if candidate.to_string_lossy().chars().count() > 43 {
                break;
            }
            tail = candidate;
        }
        let drive = self
            .path
            .components()
            .next()
            .map(|p| p.as_os_str().to_string_lossy())
            .unwrap_or_default();
        format!(r"{}\…\{}", drive, tail.display())
    }
    pub fn detail(&self, demo_gl: bool) -> String {
        match (self.demo, self.session.as_deref()) {
            (true, None) => format!(
                "{}  ·  144 FPS ceiling",
                if demo_gl { "OpenGL" } else { "Direct3D 11" }
            ),
            (true, Some(s)) => format!("{}  ·  PID {}  ·  144 FPS max", s.source, s.pid),
            (false, None) => format!("Saved profile  ·  {}", self.location()),
            (false, Some(s)) if !s.attached() => {
                format!("Detached  ·  {}  ·  PID {}", s.source, s.pid)
            }
            (false, Some(s)) if s.source == FrameSource::VulkanLayer => {
                format!("Vulkan  ·  ButterCap  ·  PID {}", s.pid)
            }
            (false, Some(s))
                if matches!(s.source, FrameSource::GodotD3D12 | FrameSource::GodotOpenGl) =>
            {
                format!("Godot  ·  {}  ·  PID {}", s.source, s.pid)
            }
            (false, Some(s)) if s.source.graphics_api().is_some() => {
                format!("{}  ·  ButterCap DLL  ·  PID {}", s.source, s.pid)
            }
            (false, Some(s)) if s.source == FrameSource::DxgiProxy => {
                format!("DXGI proxy  ·  PID {}", s.pid)
            }
            (false, Some(s))
                if matches!(
                    s.source,
                    FrameSource::DxgiInjection
                        | FrameSource::DirectDrawInjection
                        | FrameSource::D3d8Injection
                        | FrameSource::D3d9Injection
                        | FrameSource::OpenGlInjection
                ) =>
            {
                format!("{}  ·  PID {}", s.source, s.pid)
            }
            (false, Some(s)) if s.source != FrameSource::Sdk => {
                format!("ReShade  ·  {}  ·  PID {}", s.source, s.pid)
            }
            (false, Some(s)) => format!("SDK  ·  PID {}  ·  {}", s.pid, self.location()),
        }
    }
    pub fn id(&self) -> Option<u64> {
        self.session.as_ref().map(|s| s.id)
    }
    pub fn ceiling(&self) -> u32 {
        self.session
            .as_ref()
            .map_or(if self.demo { 144_000 } else { 0 }, |s| s.ceiling)
    }
}

impl Controller {
    pub fn detail(&self, target: &Target) -> String {
        if !target.demo
            && target.session.is_none()
            && !self
                .launches
                .iter()
                .any(|g| same_path(&g.path, &target.path))
            && let Some(game) = self.steam.title_for(&target.path)
        {
            return format!("Steam  ·  {}  ·  No connection", game.name);
        }
        target.detail(self.orbit_gl())
    }

    pub fn active_detail(&self) -> String {
        if let Some(app) = self.detected() {
            return format!(
                "{}  ·  PID {}  ·  {}",
                tr("Detected"),
                app.pid,
                tr("Click Attach to connect")
            );
        }
        if self.active.session.is_none()
            && let Some(capture) = &self.frozen
        {
            return format!(
                "Disconnected  ·  {}  ·  PID {}",
                capture.source, capture.pid
            );
        }
        if let Some(pid) = self.pending_pid {
            return format!("Attaching  ·  PID {pid}");
        }
        self.detail(&self.active)
    }

    pub(super) fn refresh_targets(&mut self) {
        let sessions = self.host.sessions();
        // A late Attach result must respect an explicit switch back to Orbit.
        let new_client = sessions.len() == 1
            && !self.attaching(sessions[0].pid)
            && !self.targets.iter().any(|t| t.id() == Some(sessions[0].id));
        self.poll_attach_jobs(&sessions);
        let mut targets: Vec<_> = sessions
            .iter()
            .map(|s| Target {
                path: s.image_path.clone(),
                session: Some(s.clone()),
                demo: same_path(&s.image_path, self.book.demo()),
            })
            .collect();
        if !targets.iter().any(|t| t.demo) {
            targets.push(Target {
                path: self.book.demo().to_owned(),
                session: None,
                demo: true,
            });
        }
        // Book has already rejected duplicate paths. Only the live entries
        // and the built-in demo can overlap a saved profile.
        let candidates = targets.len();
        for (path, _) in self.book.entries() {
            if !targets[..candidates]
                .iter()
                .any(|t| same_path(path, &t.path))
            {
                targets.push(Target {
                    path: path.to_owned(),
                    session: None,
                    demo: false,
                });
            }
        }
        // A recognised game can be offered before its first profile.
        // Discovery never persists a path or starts an integration.
        if self.settings.follow {
            for app in self.steam.recognised_games() {
                if (app.pid == self.steam.foreground || same_path(&app.path, &self.active.path))
                    && !targets.iter().any(|t| same_path(&t.path, &app.path))
                {
                    targets.push(Target {
                        path: app.path.clone(),
                        demo: false,
                        session: None,
                    });
                }
            }
        }
        self.running_games = self.steam.rows(&targets, |path| {
            self.launches.iter().any(|game| same_path(&game.path, path))
        });
        let foreground = self.steam.foreground;
        let book = &self.book;
        self.running_games.sort_by_cached_key(|row| match row {
            crate::running::Row::Process(app) if app.pid == foreground || app.redirected => 0,
            crate::running::Row::Target(_) => 1,
            crate::running::Row::Process(app)
                if app.game_layout
                    || book.entries().any(|(p, _)| same_path(p, &app.path))
                    || self.steam.title_for(&app.path).is_some() =>
            {
                1
            }
            _ => 2,
        });
        let focused = targets.iter().position(|t| {
            t.session
                .as_ref()
                .is_some_and(|s| s.pid == foreground && s.attached())
                || (t.session.is_none()
                    && self
                        .steam
                        .foreground_process()
                        .is_some_and(|p| same_path(&t.path, &p.path)))
        });
        let changed = foreground != self.last_foreground;
        // A game's window can appear before Steam recognizes it or before
        // its renderer connects. Leave that focus change pending until we
        // have a candidate, unless the user selected another row meanwhile.
        if changed {
            self.last_foreground = if focused.is_some() { foreground } else { 0 };
        }
        self.targets = targets;
        // A frozen graph belongs to its original session. Do not silently
        // retitle its samples when a renderer exits or another copy connects.
        if self.frozen() {
            if let Some(id) = self.active.id()
                && !sessions.iter().any(|session| session.id == id)
            {
                self.active.session = None;
                self.read();
            }
            return;
        }
        let targets = &self.targets;
        let mut choice = targets
            .iter()
            .find(|t| t.id() == self.active.id() && same_path(&t.path, &self.active.path))
            .or_else(|| {
                targets
                    .iter()
                    .find(|t| same_path(&t.path, &self.active.path))
            });
        if let Some(pid) = self.pending_pid {
            if self.attaching(pid) {
                return;
            }
            self.pending_pid = None;
            choice = targets
                .iter()
                .find(|t| {
                    same_path(&t.path, &self.active.path)
                        && t.session.as_ref().is_some_and(|s| s.pid == pid)
                })
                .or(choice);
        } else if self.waiting_demo {
            choice = targets.iter().find(|t| t.demo);
            self.waiting_demo = choice.is_some_and(|t| t.session.is_none()) && self.demo.is_some();
        } else if changed
            && self.settings.follow
            && self.panel == Panel::Main
            && let Some(index) = focused
        {
            choice = Some(&targets[index]);
        } else if new_client
            && self.settings.follow
            && self.active.demo
            && self.demo.is_none()
            && self.active.session.is_none()
            && self.panel == Panel::Main
        {
            choice = targets.first();
        }
        let choice = choice.unwrap_or(&targets[0]);
        if self.active.id() != choice.id() || !same_path(&choice.path, &self.active.path) {
            self.use_target(choice.clone());
        }
    }

    pub(super) fn use_target(&mut self, target: Target) {
        self.active = target;
        self.reset_edit();
        self.frames = Arc::default();
        self.frozen = None;
        self.read();
    }
    pub fn select(&mut self, index: usize) {
        if let Some(target) = self.targets.get(index).cloned() {
            self.last_foreground = self.steam.foreground;
            self.waiting_demo = false;
            self.pending_pid = None;
            if self.book.remember(&target.path) {
                self.dirty = Some(Instant::now() + Duration::from_millis(400));
            }
            self.use_target(target);
        }
    }
}
