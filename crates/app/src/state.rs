use crate::{
    platform,
    running::{Row, SteamStatus},
    theme::Theme,
};
use buttercap_controller::{
    Book, GameImage, LaunchMode, MAX, MIN, Profile, format_rate, same_path,
};
use buttercap_ipc::{FrameSnapshot, FrameSource, Host, Session};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Foundation::HWND;

mod generation;
mod options;
mod targets;
pub use targets::Target;

fn session_mode(source: FrameSource) -> LaunchMode {
    match source {
        FrameSource::VulkanLayer => LaunchMode::Vulkan,
        FrameSource::DxgiProxy => LaunchMode::DxgiProxy,
        FrameSource::DxgiInjection
        | FrameSource::D3d8Injection
        | FrameSource::D3d9Injection
        | FrameSource::DirectDrawInjection
        | FrameSource::OpenGlInjection => LaunchMode::DxgiInjection,
        _ => LaunchMode::Integrated,
    }
}

// Attaching is a choice for this instance. Only a new profile needs a
// default for future launches, even if the attachment subsequently fails.
fn ensure_attach_profile(book: &mut Book, path: &Path, mode: LaunchMode) -> io::Result<bool> {
    if book.entries().any(|(saved, _)| same_path(path, saved)) {
        return Ok(false);
    }
    book.select_game(path)?;
    book.set_launch_mode(path, mode)?;
    Ok(true)
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Panel {
    Main,
    Settings,
    Options,
    Guide,
    Running,
    Setup,
}

struct Launch {
    path: PathBuf,
    child: Child,
    mode: LaunchMode,
    request: u32,
    started: Instant,
    connected: bool,
}

struct AttachJob {
    pid: u32,
    path: PathBuf,
    result: Option<Receiver<Result<(), String>>>,
    deadline: Instant,
    started: Instant,
}

struct FrozenCapture {
    request: u32,
    multiplier: u32,
    ceiling: u32,
    source: FrameSource,
    pid: u32,
}

pub struct Controller {
    pub folder: PathBuf,
    pub theme: Theme,
    pub settings: crate::settings::Settings,
    pub settings_read_only: bool,
    pub settings_message: Option<String>,
    pub startup: bool,
    last_foreground: u32,
    pub updates: crate::updates::Updates,
    pub targets: Vec<Target>,
    pub steam: SteamStatus,
    pub running_games: Vec<Row>,
    pub active: Target,
    pub frames: Arc<FrameSnapshot>,
    frozen: Option<FrozenCapture>,
    pub receiving: bool,
    pub applied: bool,
    pub edit: String,
    pub focus_edit: bool,
    pub panel: Panel,
    pub setup: Option<GameImage>,
    pub addon: Option<buttercap_controller::GameAddon>,
    pub reported_multiplier: u32,
    automatic_multiplier: Option<u32>,
    pub driver_status: Option<buttercap_ipc::DriverStatus>,
    generation: generation::Preferences,
    launches: Vec<Launch>,
    attach_jobs: Vec<AttachJob>,
    pending_pid: Option<u32>,
    pub setup_error: Option<String>,
    pub demo: Option<Child>,
    pub stopping: bool,
    book: Book,
    host: Host,
    dirty: Option<Instant>,
    save_error: Option<String>,
    notice: Option<(String, Instant)>,
    waiting_demo: bool,
    next_refresh: Instant,
}

impl Controller {
    pub fn new(folder: PathBuf) -> io::Result<Self> {
        let book = Book::open(&folder);
        let host = Host::new().map_err(|e| io::Error::other(format!(
            "Could not open the local connection. Close any other copy of ButterCap in this Windows session.\n{e}"
        )))?;
        host.set_limit(book.demo(), book.get(book.demo()).request());
        for (path, profile) in book.entries() {
            host.set_limit_with_multiplier(path, profile.request(), book.multiplier(path));
        }
        let settings = crate::settings::Settings::read(&folder);
        let settings_read_only = settings.is_err();
        let settings = settings.unwrap_or_default();
        crate::i18n::set(&settings.language);
        let steam = SteamStatus::new();
        steam.set_redirects(&book);
        let path = book.selected_game().unwrap_or(book.demo());
        let active = Target {
            path: path.to_owned(),
            session: None,
            demo: same_path(path, book.demo()),
        };
        let edit = format_rate(book.get(path).milli_fps);
        let save_error = book
            .read_only()
            .then(|| "Unreadable profiles.json kept intact. Changes last for this session.".into());
        let mut result = Self {
            theme: Theme::load(&folder),
            settings,
            settings_read_only,
            settings_message: None,
            startup: crate::shell::startup_enabled(),
            last_foreground: 0,
            updates: crate::updates::Updates::new(&folder),
            folder,
            active,
            edit,
            book,
            host,
            save_error,
            targets: Vec::new(),
            steam,
            running_games: Vec::new(),
            frames: Arc::default(),
            frozen: None,
            receiving: false,
            applied: false,
            focus_edit: false,
            panel: Panel::Main,
            setup: None,
            addon: None,
            reported_multiplier: 0,
            automatic_multiplier: None,
            driver_status: None,
            generation: Default::default(),
            launches: vec![],
            attach_jobs: vec![],
            pending_pid: None,
            setup_error: None,
            demo: None,
            stopping: false,
            dirty: None,
            notice: None,
            waiting_demo: false,
            next_refresh: Instant::now(),
        };
        result.refresh_targets();
        Ok(result)
    }

    pub fn profile(&self) -> Profile {
        self.book.get(&self.active.path)
    }

    pub fn set(&mut self, next: Profile) {
        let changed = self.profile() != next;
        if changed {
            // An SDK game can connect before the user creates a profile.
            // Remember its live mode only on the very first edit.
            let path = &self.active.path;
            let source = self
                .active
                .session
                .as_ref()
                .map(|s| s.source)
                .or_else(|| self.frozen.as_ref().map(|capture| capture.source))
                .or_else(|| self.detected().map(|_| FrameSource::DxgiInjection));
            let mode = source
                .filter(|_| !self.active.demo && !self.has_profile(path))
                .map(session_mode);
            if self.book.set(path, next).is_err()
                || mode.is_some_and(|mode| self.book.set_launch_mode(path, mode).is_err())
            {
                self.inform("Unable to store that limit.");
                return;
            }
            let request = next.request();
            self.host.set_limit_with_multiplier(
                &self.active.path,
                request,
                self.manual_multiplier(),
            );
            self.dirty = Some(Instant::now() + Duration::from_millis(400));
            self.clear();
        }
        self.reset_edit();
    }

    pub fn rate(&mut self, milli_fps: u32) {
        self.set(Profile {
            milli_fps,
            enabled: true,
        });
    }

    pub fn step(&mut self, delta: i32) {
        let rate = buttercap_controller::parse_rate(&self.edit).unwrap_or(self.profile().milli_fps);
        self.rate(rate.saturating_add_signed(delta).clamp(MIN, MAX));
    }
    pub fn reset_edit(&mut self) {
        self.edit = format_rate(self.profile().milli_fps);
    }
    pub fn commit_edit(&mut self, confirmed: bool) {
        if let Some(rate) = buttercap_controller::parse_rate(&self.edit) {
            if confirmed || rate != self.profile().milli_fps {
                self.rate(rate);
            }
        } else {
            self.inform("Unchanged. Enter 10–1000 FPS with up to three decimal places.");
        }
        self.reset_edit();
    }

    fn save(&mut self) {
        self.dirty = None;
        if !self.book.read_only() {
            self.save_error = self
                .book
                .save()
                .err()
                .map(|_| "Couldn’t save profiles.json. Use a writable folder.".into());
        }
    }
    pub fn inform(&mut self, message: impl Into<String>) {
        self.notice = Some((message.into(), Instant::now() + Duration::from_secs(6)));
    }
    pub fn issue(&self) -> Option<String> {
        self.host
            .error()
            .or_else(|| {
                self.notice
                    .as_ref()
                    .filter(|(_, until)| *until > Instant::now())
                    .map(|(s, _)| s.clone())
            })
            .or_else(|| self.save_error.clone())
            .or_else(|| {
                (self.frames.dropped > 0).then(|| {
                    format!(
                        "{} intervals lost since the last reset",
                        self.frames.dropped
                    )
                })
            })
    }
    pub fn saving(&self) -> bool {
        self.dirty.is_some()
    }

    pub fn update_busy(&self) -> bool {
        self.demo.is_some()
            || !self.launches.is_empty()
            || !self.attach_jobs.is_empty()
            || !self.host.sessions().is_empty()
    }

    pub fn open_running(&mut self) {
        self.panel = Panel::Running;
        self.steam.update();
        self.steam.refresh();
        self.refresh_targets();
    }

    pub fn has_profile(&self, path: &Path) -> bool {
        self.book.entries().any(|(saved, _)| same_path(path, saved))
    }

    pub fn profile_for(&self, path: &Path) -> Profile {
        self.book.get(path)
    }

    pub fn detached(&self) -> bool {
        self.active.session.as_ref().is_some_and(|s| !s.attached())
    }

    pub fn steam_waiting(&self) -> bool {
        !self.active.demo
            && self.active.session.is_none()
            && self.launch_age().is_none()
            && self.steam.title_for(&self.active.path).is_some()
    }

    /// A session ID belongs to one connection for this host's lifetime. A new
    /// connection from the same EXE must never receive an old row's action.
    pub fn set_attached(&mut self, id: u64, attached: bool) {
        self.refresh_targets();
        let Some(index) = self.targets.iter().position(|t| t.id() == Some(id)) else {
            self.close_panel();
            self.inform("The game disconnected. Check Running games again.");
            return;
        };
        let target = &self.targets[index];
        let session = target.session.as_ref().unwrap();
        if attached {
            if !target.demo {
                match ensure_attach_profile(
                    &mut self.book,
                    &target.path,
                    session_mode(session.source),
                ) {
                    Ok(true) => self.dirty = Some(Instant::now() + Duration::from_millis(400)),
                    Ok(false) => {}
                    Err(_) => {
                        self.close_panel();
                        self.inform("Couldn’t save this game profile.");
                        return;
                    }
                }
            }
            self.host.set_limit_with_multiplier(
                &target.path,
                self.book.get(&target.path).request(),
                self.book.multiplier(&target.path),
            );
            session.set_attached(true);
            self.select(index);
            self.close_panel();
            if !self.profile().enabled && !self.active.demo {
                self.inform("Attached. Choose a frame limit to start capping.");
            }
        } else {
            session.set_attached(false);
            if self.active.id() == Some(id) {
                self.frames = Arc::default();
                self.frozen = None;
                self.read();
            }
        }
    }

    pub fn attaching(&self, pid: u32) -> bool {
        self.attach_jobs.iter().any(|job| job.pid == pid)
    }

    pub fn attach_waiting(&self, pid: u32) -> bool {
        self.attach_jobs
            .iter()
            .any(|job| job.pid == pid && job.result.is_none())
    }

    pub fn attach_process(&mut self, process: &crate::running::Process) {
        if self.attaching(process.pid)
            || self
                .host
                .sessions()
                .iter()
                .any(|session| session.pid == process.pid)
        {
            return;
        }
        let image = match GameImage::inspect(&process.path) {
            Ok(image) => image,
            Err(error) => {
                self.inform(format!("Cannot attach to this application. {error}"));
                return;
            }
        };
        if let Err(e) = buttercap_controller::check_game(image.image()) {
            self.close_panel();
            self.inform(format!("Cannot attach. {e}"));
            return;
        }
        if ensure_attach_profile(&mut self.book, image.image(), LaunchMode::DxgiInjection).is_err()
        {
            self.inform("Couldn’t save this game profile.");
            return;
        }
        let profile = self.book.get(image.image());
        self.host.set_limit_with_multiplier(
            image.image(),
            profile.request(),
            self.book.multiplier(image.image()),
        );
        self.dirty = Some(Instant::now() + Duration::from_millis(400));
        let (sender, result) = mpsc::sync_channel(1);
        let folder = self.folder.clone();
        let path = image.image().to_owned();
        let worker_path = path.clone();
        let pid = process.pid;
        let spawn = thread::Builder::new()
            .name(format!("Attach to game {pid}"))
            .spawn(move || {
                let result = GameImage::inspect(&worker_path)
                    .and_then(|selected| selected.inject_dxgi(pid, &folder))
                    .map_err(|error| error.to_string());
                let _ = sender.send(result);
            });
        match spawn {
            Ok(_) => {
                self.follow_attachment(&path, pid);
                self.attach_jobs.push(AttachJob {
                    pid,
                    path,
                    result: Some(result),
                    deadline: Instant::now() + Duration::from_secs(10),
                    started: Instant::now(),
                });
            }
            Err(error) => self.inform(format!("Couldn’t start game attachment. {error}")),
        }
        self.steam.refresh();
    }

    fn follow_attachment(&mut self, path: &Path, pid: u32) {
        self.waiting_demo = false;
        self.pending_pid = Some(pid);
        self.book.remember(path);
        // A live copy of this EXE may already have a different graph.
        self.use_target(Target {
            path: path.to_owned(),
            session: None,
            demo: false,
        });
    }

    fn poll_attach_jobs(&mut self, sessions: &[Arc<Session>]) {
        let mut index = 0;
        while index < self.attach_jobs.len() {
            let pid = self.attach_jobs[index].pid;
            if sessions.iter().any(|session| {
                session.pid == pid && same_path(&session.image_path, &self.attach_jobs[index].path)
            }) {
                self.attach_jobs.swap_remove(index);
                self.steam.refresh();
                continue;
            }
            let result = self.attach_jobs[index]
                .result
                .as_ref()
                .map(Receiver::try_recv);
            match result {
                Some(Ok(Ok(()))) => {
                    let job = &mut self.attach_jobs[index];
                    job.result = None;
                    job.deadline = Instant::now() + Duration::from_secs(10);
                    index += 1;
                }
                Some(Ok(Err(error))) => {
                    let job = self.attach_jobs.swap_remove(index);
                    self.inform(format!(
                        "Couldn’t attach to {}. {error}",
                        job.path.display()
                    ));
                }
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.attach_jobs.swap_remove(index);
                    self.inform("The game attachment worker ended unexpectedly.");
                }
                None if Instant::now() >= self.attach_jobs[index].deadline => {
                    let job = self.attach_jobs.swap_remove(index);
                    self.inform(format!(
                        "ButterCap loaded into {} but the game reported no frame connection.",
                        job.path.display()
                    ));
                }
                Some(Err(mpsc::TryRecvError::Empty)) | None => index += 1,
            }
        }
    }

    fn read(&mut self) {
        if let Some(session) = &self.active.session {
            let current = session.read(self.profile().request());
            self.applied = current.applied;
            self.receiving = current.receiving;
            if !self.frozen() {
                self.reported_multiplier = current.frame_multiplier;
                self.automatic_multiplier = current.automatic_multiplier;
                self.driver_status = current.driver_status;
                self.frames = current.frames;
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
    pub fn tick(&mut self, editing: bool, minimized: bool) -> Duration {
        self.updates.poll();
        let now = Instant::now();
        if self.dirty.is_some_and(|due| now >= due) {
            self.save();
        }
        if now >= self.next_refresh {
            self.refresh_generation();
            self.track_launches();
            if let Some(demo) = self.demo.as_mut() {
                match demo.try_wait() {
                    Ok(Some(status)) => {
                        self.demo = None;
                        self.waiting_demo = false;
                        self.stopping = false;
                        if !status.success() {
                            self.inform(
                                "Orbit stopped. Check the graphics folder and selected renderer.",
                            );
                        }
                    }
                    Ok(None) if self.stopping => platform::request_orbit_close(demo.id()),
                    _ => {}
                }
            }
            if !editing && !matches!(self.panel, Panel::Setup | Panel::Options) {
                self.steam.update();
                self.refresh_targets();
            }
            if !minimized {
                self.read();
            }
            let delay = if minimized {
                1000
            } else if self.active.session.is_some() || self.demo.is_some() {
                125
            } else {
                400
            };
            self.next_refresh = now + Duration::from_millis(delay);
        }
        self.next_refresh
            .min(self.dirty.unwrap_or(self.next_refresh))
            .saturating_duration_since(now)
    }
    pub fn orbit_gl(&self) -> bool {
        self.book.orbit_gl()
    }
    pub fn set_orbit_gl(&mut self, gl: bool) {
        if self.demo.is_none() && gl != self.book.orbit_gl() {
            self.book.set_orbit_gl(gl);
            self.dirty = Some(Instant::now() + Duration::from_millis(400));
        }
    }
    pub fn toggle_demo(&mut self, window: HWND) {
        if let Some(child) = self.demo.as_mut() {
            self.stopping = true;
            if matches!(child.try_wait(), Ok(None)) {
                platform::request_orbit_close(child.id());
            }
        } else {
            let mut launch = Command::new(self.book.demo());
            launch.current_dir(&self.folder);
            if self.orbit_gl() {
                launch.arg("--opengl");
            }
            if !window.is_null() {
                launch.arg("--beside").arg((window as usize).to_string());
            }
            match launch.spawn() {
                Ok(child) => {
                    self.demo = Some(child);
                    self.pending_pid = None;
                    self.waiting_demo = true;
                    self.refresh_targets();
                }
                Err(_) => self.inform("Place ButterCapDemo.exe beside ButterCap to run Orbit."),
            }
        }
        self.next_refresh = Instant::now();
    }

    pub fn write_csv(&self, writer: impl Write) -> io::Result<()> {
        let (request, ceiling) = self.graph_limits();
        self.frames.write_csv(writer, request, ceiling)
    }

    pub fn export(&mut self, owner: HWND) {
        if self.frames.samples.is_empty() {
            return;
        }
        let result = platform::choose_csv(owner, &self.folder).and_then(|chosen| {
            let Some(file) = chosen else {
                return Ok(false);
            };
            let mut writer = BufWriter::new(File::create(file)?);
            self.write_csv(&mut writer)?;
            writer.flush()?;
            Ok(true)
        });
        match result {
            Ok(true) => self.inform("Frame times saved."),
            Ok(false) => {}
            Err(_) => self.inform("Couldn’t save the CSV. Choose a writable location."),
        }
    }

    pub fn add_game(&mut self, path: &Path) {
        let live_mode = if !self.has_profile(path) {
            self.host
                .sessions()
                .iter()
                .find(|session| same_path(&session.image_path, path))
                .map(|session| session_mode(session.source))
        } else {
            None
        };
        if GameImage::inspect(path).is_err()
            || same_path(&self.folder.join("ButterCap.exe"), path)
            || self.book.select_game(path).is_err()
        {
            self.inform("Choose the game’s local 32-bit or 64-bit EXE.");
            return;
        }
        if let Some(mode) = live_mode
            && self.book.set_launch_mode(path, mode).is_err()
        {
            self.inform("Unable to save the game launch mode.");
            return;
        }
        self.save();
        self.waiting_demo = false;
        self.refresh_targets();
        if let Some(index) = self.targets.iter().position(|t| same_path(&t.path, path)) {
            self.select(index);
        }
        self.setup_game();
    }
    pub fn choose_game(&mut self, owner: HWND) {
        self.choose_game_in(owner, None);
    }
    pub fn choose_game_in(&mut self, owner: HWND, folder: Option<&Path>) {
        match platform::choose_exe(owner, folder) {
            Ok(Some(path)) => {
                self.close_panel();
                self.add_game(&path);
            }
            Ok(None) => {}
            Err(e) => {
                self.close_panel();
                self.inform(e.to_string());
            }
        }
    }
    pub fn setup_game(&mut self) {
        if !self.active.demo && !self.has_profile(&self.active.path) {
            let mode = self
                .active
                .session
                .as_ref()
                .map(|s| session_mode(s.source))
                .unwrap_or(LaunchMode::DxgiInjection);
            if ensure_attach_profile(&mut self.book, &self.active.path, mode).is_err() {
                self.inform("Could not save this game profile.");
                return;
            }
            self.dirty = Some(Instant::now() + Duration::from_millis(400));
        }
        self.panel = Panel::Setup;
        self.setup = GameImage::inspect(&self.active.path).ok();
        self.setup_error = match &self.setup {
            None => Some("Couldn’t read the game EXE. Check the path and permissions.".into()),
            Some(game) if !self.running() && self.mode().uses_vulkan() => {
                game.check_layer(&self.folder).err().map(|e| e.to_string())
            }
            Some(game) if !self.running() && self.mode().uses_dxgi_proxy() => {
                match game.dxgi_proxy_state(&self.folder) {
                    Ok(buttercap_controller::DxgiProxyState::Installed) => None,
                    Ok(buttercap_controller::DxgiProxyState::NotInstalled) => {
                        Some("Install the managed DXGI proxy for this EXE before launching.".into())
                    }
                    Err(error) => Some(error.to_string()),
                }
            }
            Some(_) => None,
        };
    }

    pub fn dxgi_proxy_state(&self) -> io::Result<buttercap_controller::DxgiProxyState> {
        self.setup
            .as_ref()
            .ok_or_else(|| io::Error::other("No game is selected."))?
            .dxgi_proxy_state(&self.folder)
    }

    pub fn install_dxgi_proxy(&mut self) {
        let Some(image) = self.setup.clone() else {
            self.inform("Choose a game EXE first.");
            return;
        };
        match image.install_dxgi_proxy(&self.folder) {
            Ok(()) => {
                self.setup_game();
                self.inform("DXGI proxy installed. It will apply on the next launch.");
            }
            Err(error) => self.setup_error = Some(error.to_string()),
        }
    }

    pub fn remove_dxgi_proxy(&mut self) {
        let Some(image) = self.setup.clone() else {
            self.inform("Choose a game EXE first.");
            return;
        };
        match image.remove_dxgi_proxy(&self.folder) {
            Ok(()) => {
                self.setup_game();
                self.inform("DXGI proxy removed and the original dxgi.dll restored.");
            }
            Err(error) => self.setup_error = Some(error.to_string()),
        }
    }

    pub fn mode(&self) -> LaunchMode {
        if self.pending_pid.is_some() {
            return LaunchMode::DxgiInjection;
        }
        if let Some(session) = self.active.session.as_ref() {
            return session_mode(session.source);
        }
        if self.active.demo {
            return LaunchMode::Integrated;
        }
        self.launches
            .iter()
            .find(|l| same_path(&l.path, &self.active.path))
            .map(|l| l.mode)
            .unwrap_or_else(|| self.book.launch_mode(&self.active.path))
    }

    pub fn choose_mode(&mut self, mode: LaunchMode) {
        if !self.running()
            && self.panel == Panel::Setup
            && self.setup.is_some()
            && self.book.set_launch_mode(&self.active.path, mode).is_ok()
        {
            self.dirty = Some(Instant::now() + Duration::from_millis(400));
            self.setup_game();
        }
    }

    pub fn startup_request(&self) -> Option<u32> {
        self.launches
            .iter()
            .find(|g| !g.mode.live() && same_path(&g.path, &self.active.path))
            .map(|g| g.request)
    }

    pub fn launch_age(&self) -> Option<Duration> {
        self.launches
            .iter()
            .find(|l| same_path(&l.path, &self.active.path))
            .map(|l| l.started.elapsed())
            .or_else(|| {
                self.attach_jobs
                    .iter()
                    .find(|job| same_path(&job.path, &self.active.path))
                    .map(|job| job.started.elapsed())
            })
    }

    pub fn running(&self) -> bool {
        // Steam activity is title-wide and can be stale. Only a live session
        // or our own launch establishes that this particular EXE is running.
        self.active.session.is_some() || self.launch_age().is_some()
    }

    /// Selecting a profile, dropping a file or restoring old settings cannot
    /// start a game. Launch game and saved game shortcuts are explicit actions.
    pub fn launch_game(&mut self) -> Option<u32> {
        let image = self.setup.as_ref()?;
        if self.panel != Panel::Setup
            || self.active.demo
            || self.running()
            || !same_path(image.image(), &self.active.path)
            || same_path(image.image(), &self.folder.join("ButterCap.exe"))
            || self
                .host
                .sessions()
                .iter()
                .any(|s| same_path(&s.image_path, image.image()))
        {
            self.setup_error =
                Some("Already connected or unavailable. Check the selected game.".into());
            return None;
        }
        let mode = self.mode();
        let request = self.base_request();
        if !mode.live() && request == 0 {
            return None;
        }
        let result = crate::shortcut::start(&self.folder, image, mode, request);
        match result {
            Ok(child) => {
                let pid = child.id();
                self.launches.push(Launch {
                    path: image.image().to_owned(),
                    child,
                    mode,
                    request,
                    started: Instant::now(),
                    connected: false,
                });
                self.close_panel();
                self.next_refresh = Instant::now();
                Some(pid)
            }
            Err(e) => {
                self.setup_error = Some(format!("Couldn’t launch. {e}"));
                None
            }
        }
    }

    fn track_launches(&mut self) {
        if self.launches.is_empty() {
            return;
        }
        let sessions = self.host.sessions();
        let mut note = None;
        self.launches.retain_mut(|game| {
            game.connected |= sessions
                .iter()
                .any(|s| s.pid == game.child.id() && same_path(&game.path, &s.image_path));
            let status = game.child.try_wait();
            if matches!(status, Ok(None)) {
                return true;
            }
            if same_path(&game.path, &self.active.path) {
                if game.mode.live() && !game.connected {
                    note = Some(if game.mode == LaunchMode::Integrated {
                        "No frames received. This mode requires a ButterCap integration."
                    } else if game.mode == LaunchMode::DxgiInjection {
                        "No runtime-hook frames received. Check whether the game uses DirectDraw, Direct3D 8–12 or desktop OpenGL and whether the hook was blocked."
                    } else if game.mode == LaunchMode::DxgiProxy {
                        "No DXGI frames received. Confirm the game uses Direct3D 10, 11 or 12 and the proxy is beside the rendering EXE."
                    } else {
                        "No Vulkan connection. Select the rendering EXE and use Vulkan mode."
                    });
                } else if !status.is_ok_and(|code| code.is_some_and(|c| c.success())) {
                    note = Some("The game closed unexpectedly.");
                }
            }
            false
        });
        if let Some(message) = note {
            self.inform(message);
        }
    }

    #[cfg(feature = "verification")]
    pub fn launch_finished(&self, pid: u32) -> bool {
        !self.launches.iter().any(|g| g.child.id() == pid)
    }
    pub fn forget_game(&mut self) {
        if self.active.demo {
            return;
        }
        self.host.set_limit(&self.active.path, 0);
        self.book.forget(&self.active.path);
        self.steam.set_redirects(&self.book);
        self.save();
        self.close_panel();
        if let Some(index) = self.targets.iter().position(|t| t.demo) {
            self.select(index);
        }
        self.inform("Profile removed. The game and its files are unchanged.");
    }
    pub fn close_panel(&mut self) {
        self.addon = None;
        self.panel = Panel::Main;
        self.setup = None;
        self.setup_error = None;
        self.next_refresh = Instant::now();
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if self.dirty.is_some() {
            self.save();
        }
        if let Some(child) = self.demo.as_mut()
            && matches!(child.try_wait(), Ok(None))
        {
            platform::request_orbit_close(child.id());
        }
    }
}

#[cfg(test)]
mod tests;
