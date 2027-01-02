use crate::{
    i18n::tr,
    picker::Picker,
    running::{Row, SteamStatus},
};
use appearance::Theme;
use buttercap_controller::{
    Book, GameImage, LaunchMode, MAX, MIN, Profile, ProtectionWarning, format_rate,
    resolve_local_path, same_path,
};
use buttercap_ipc::{FrameSnapshot, FrameSource, Host, RuntimeConnection, Session};
use std::{
    io,
    path::{Path, PathBuf},
    process::Child,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

mod capture;
mod generation;
mod options;
mod orbit;
mod proxy_checks;
mod targets;
pub use targets::Target;

const PROFILE_SAVE_DELAY: Duration = Duration::from_millis(400);
// Backup tools and virus scanners can hold profiles.json for a moment.
const PROFILE_SAVE_RETRY: Duration = Duration::from_secs(2);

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

fn launch_failure(error: &io::Error) -> String {
    format!("{} {}", tr("Couldn’t launch."), tr(&error.to_string()))
}

// Windows protects a game that runs as administrator from a standard user.
// The 32-bit helper only passes on text, so look for the code printed in it.
fn explain_denied(error: io::Error) -> io::Error {
    if error.to_string().contains("(os error 5)") {
        io::Error::other("Windows denied access. The game may be running as administrator.")
    } else {
        error
    }
}

// The notice has little room. Give the reason first and only name the EXE.
fn attach_failure(reason: &str, game: &Path) -> String {
    format!(
        "{}\n{}  ·  {}",
        tr(reason),
        tr("Couldn’t attach"),
        game.file_name().unwrap_or_default().to_string_lossy()
    )
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Panel {
    Main,
    Settings,
    Options,
    Guide,
    Running,
    Blocked(ProtectionWarning),
    Setup,
}

struct Launch {
    path: PathBuf,
    child: Child,
    mode: LaunchMode,
    request: u32,
    started: Instant,
    // The startup channel can report a game that never sends a frame.
    reported: bool,
    connected: bool,
}

struct LaunchJob {
    path: PathBuf,
    started: Instant,
    result: Receiver<io::Result<Launch>>,
}

struct AttachJob {
    pid: u32,
    path: PathBuf,
    result: Option<Receiver<io::Result<()>>>,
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
    orbit_theme_pending: bool,
    pub panel: Panel,
    pub picker: Option<Picker>,
    pub setup: Option<GameImage>,
    proxy: Option<buttercap_controller::DxgiProxyState>,
    pub addon: Option<buttercap_controller::GameAddon>,
    pub addon_error: Option<String>,
    pub reported_multiplier: u32,
    automatic_multiplier: Option<u32>,
    pub driver_status: Option<buttercap_ipc::DriverStatus>,
    generation: generation::Preferences,
    proxy_checks: proxy_checks::Checks,
    launches: Vec<Launch>,
    launch_jobs: Vec<LaunchJob>,
    attach_jobs: Vec<AttachJob>,
    // Startup connections without a frame session, and the processes that
    // went on to present frames ButterCap must not delay.
    runtimes: Vec<RuntimeConnection>,
    nonblocking: Vec<u32>,
    attach_timeouts: Vec<(u32, PathBuf)>,
    pending_pid: Option<u32>,
    // Processes chosen by hand. A late connection from one of them must not
    // take the dashboard back after the user has moved on to Orbit.
    picked: Vec<u32>,
    // Whether the game was running when Game setup was last put together.
    setup_running: bool,
    pub setup_error: Option<String>,
    pub setup_note: Option<String>,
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
            orbit_theme_pending: false,
            panel: Panel::Main,
            picker: None,
            setup: None,
            proxy: None,
            addon: None,
            addon_error: None,
            reported_multiplier: 0,
            automatic_multiplier: None,
            driver_status: None,
            generation: Default::default(),
            proxy_checks: Default::default(),
            launches: vec![],
            launch_jobs: vec![],
            attach_jobs: vec![],
            runtimes: vec![],
            nonblocking: vec![],
            attach_timeouts: vec![],
            pending_pid: None,
            picked: vec![],
            setup_running: false,
            setup_error: None,
            setup_note: None,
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
                .map(session_mode)
                .or_else(|| self.active_runtime().map(|_| self.mode()))
                .filter(|_| !self.active.demo && !self.has_profile(path));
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
            self.schedule_save();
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

    fn schedule_save(&mut self) {
        // Rapid edits share one write, even when they come from different controls.
        self.dirty = Some(Instant::now() + PROFILE_SAVE_DELAY);
    }

    fn save(&mut self) {
        self.dirty = None;
        if self.book.read_only() {
            return;
        }
        // Windows reports a file in use and a protected folder the same way.
        self.save_error = self.book.save().err().map(|_| {
            "Couldn’t save profiles.json. It may be in use or in a read-only folder. Trying again…"
                .into()
        });
        if self.save_error.is_some() {
            self.dirty = Some(Instant::now() + PROFILE_SAVE_RETRY);
        }
    }
    pub fn inform(&mut self, message: impl Into<String>) {
        self.notice = Some((message.into(), Instant::now() + Duration::from_secs(6)));
    }
    pub fn issue(&self) -> Option<String> {
        if let Some(message) = self.proxy_warning() {
            return Some(tr(message).to_owned());
        }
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
            || !self.launch_jobs.is_empty()
            || !self.attach_jobs.is_empty()
            // The hook DLL can stay loaded in a game that never answered.
            || !self.attach_timeouts.is_empty()
            || !self.host.runtimes().is_empty()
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
        !self.active.demo && !self.running() && self.steam.title_for(&self.active.path).is_some()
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
            let added_profile = if target.demo {
                false
            } else {
                match ensure_attach_profile(
                    &mut self.book,
                    &target.path,
                    session_mode(session.source),
                ) {
                    Ok(added) => added,
                    Err(_) => {
                        self.close_panel();
                        self.inform("Couldn’t save this game profile.");
                        return;
                    }
                }
            };
            self.host.set_limit_with_multiplier(
                &target.path,
                self.book.get(&target.path).request(),
                self.book.multiplier(&target.path),
            );
            session.set_attached(true);
            if added_profile {
                self.schedule_save();
            }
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

    pub fn launched(&self, path: &Path) -> bool {
        self.launches.iter().any(|game| same_path(&game.path, path)) || self.starting(path)
    }

    pub fn starting(&self, path: &Path) -> bool {
        self.launch_jobs
            .iter()
            .any(|job| same_path(&job.path, path))
    }

    pub fn attach_waiting(&self, pid: u32) -> bool {
        self.attach_jobs
            .iter()
            .any(|job| job.pid == pid && job.result.is_none())
    }

    fn attach_error(&mut self, error: io::Error, game: &Path) {
        if let Some(reason) = error
            .get_ref()
            .and_then(|err| err.downcast_ref::<ProtectionWarning>())
        {
            // Keep the reason visible even if Running games covered the dashboard.
            self.panel = Panel::Blocked(*reason);
            return;
        }
        let message = attach_failure(&error.to_string(), game);
        match self.panel {
            Panel::Running => self.close_panel(),
            // Game setup covers the notice as well, but has its own place for it.
            Panel::Setup if same_path(game, &self.active.path) => {
                self.setup_game();
                self.setup_error = Some(message.clone());
            }
            _ => {}
        }
        self.inform(message);
    }

    pub fn attach_process(&mut self, process: &crate::running::Process) {
        if self.starting(&process.path)
            || self.attaching(process.pid)
            || self
                .host
                .runtimes()
                .iter()
                .any(|runtime| runtime.pid == process.pid)
            || self
                .host
                .sessions()
                .iter()
                .any(|session| session.pid == process.pid)
        {
            return;
        }
        self.attach_timeouts
            .retain(|(pid, path)| *pid != process.pid || !same_path(path, &process.path));
        let image = match GameImage::inspect(&process.path) {
            Ok(image) => image,
            Err(error) => {
                self.attach_error(error, &process.path);
                return;
            }
        };
        if let Err(e) = buttercap_controller::check_game(image.image()) {
            self.attach_error(e, image.image());
            return;
        }
        if let Err(error) = buttercap_controller::check_standard_user() {
            self.attach_error(error, image.image());
            return;
        }
        if ensure_attach_profile(&mut self.book, image.image(), LaunchMode::DxgiInjection).is_err()
        {
            let error = io::Error::other("Couldn’t save this game profile.");
            self.attach_error(error, image.image());
            return;
        }
        let profile = self.book.get(image.image());
        self.host.set_limit_with_multiplier(
            image.image(),
            profile.request(),
            self.book.multiplier(image.image()),
        );
        self.schedule_save();
        let (sender, result) = mpsc::sync_channel(1);
        let folder = self.folder.clone();
        let path = image.image().to_owned();
        let worker_path = path.clone();
        let pid = process.pid;
        let spawn = thread::Builder::new()
            .name(format!("Attach to game {pid}"))
            .spawn(move || {
                let result = GameImage::inspect(&worker_path)
                    .and_then(|selected| selected.inject_dxgi(pid, &folder));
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
            Err(error) => self.attach_error(error, &path),
        }
        self.steam.refresh();
    }

    fn follow_attachment(&mut self, path: &Path, pid: u32) {
        self.waiting_demo = false;
        self.pending_pid = Some(pid);
        if !self.picked.contains(&pid) {
            self.picked.push(pid);
        }
        if self.book.remember(path) {
            self.schedule_save();
        }
        // A live copy of this EXE may already have a different graph.
        self.use_target(Target {
            path: path.to_owned(),
            session: None,
            demo: false,
        });
    }

    // The window list can lose a game for a moment while it changes its
    // display mode. Ask Windows before telling the user that it has closed.
    fn closed_before_connecting(&self, job: &AttachJob) -> bool {
        self.steam.ready
            && !self
                .running_games
                .iter()
                .any(|row| matches!(row, Row::Process(app) if app.pid == job.pid))
            && GameImage::inspect(&job.path)
                .and_then(|game| game.is_running())
                .is_ok_and(|running| !running)
    }

    fn poll_attach_jobs(&mut self, sessions: &[Arc<Session>]) {
        let mut index = 0;
        while index < self.attach_jobs.len() {
            let job = &self.attach_jobs[index];
            if self.runtime_status(job.pid, &job.path).is_some()
                || sessions.iter().any(|session| {
                    session.pid == job.pid && same_path(&session.image_path, &job.path)
                })
            {
                self.attach_jobs.swap_remove(index);
                self.steam.refresh();
                continue;
            }
            match job.result.as_ref().map(Receiver::try_recv) {
                Some(Ok(Ok(()))) => {
                    let job = &mut self.attach_jobs[index];
                    job.result = None;
                    job.deadline = Instant::now() + Duration::from_secs(10);
                    index += 1;
                }
                Some(Ok(Err(error))) => {
                    let job = self.attach_jobs.swap_remove(index);
                    self.attach_error(explain_denied(error), &job.path);
                }
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.attach_jobs.swap_remove(index);
                    self.inform("The game attachment worker ended unexpectedly.");
                }
                None if self.closed_before_connecting(job) => {
                    self.attach_jobs.swap_remove(index);
                    self.inform("The game closed before it connected.");
                }
                None if Instant::now() >= job.deadline => {
                    let job = self.attach_jobs.swap_remove(index);
                    self.attach_timeouts.push((job.pid, job.path));
                }
                Some(Err(mpsc::TryRecvError::Empty)) | None => index += 1,
            }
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
            self.poll_demo();
            if !editing {
                self.steam.update();
                self.refresh_targets();
            }
            // Game setup can ask for the game to be closed. Return to the launch
            // methods once it has, and run the checks that were skipped before.
            if self.panel == Panel::Setup && self.setup_running != self.running() {
                self.setup_game();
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
    pub fn add_game(&mut self, path: &Path) {
        let Ok(image) = GameImage::inspect(path) else {
            self.inform("Choose the game’s local 32-bit or 64-bit EXE.");
            return;
        };
        // Match the game's identity after following a local folder junction.
        let path = image.image();
        let live_mode = if !self.has_profile(path) {
            self.host
                .sessions()
                .iter()
                .find(|session| same_path(&session.image_path, path))
                .map(|session| session_mode(session.source))
        } else {
            None
        };
        if same_path(
            &resolve_local_path(&self.folder.join("ButterCap.exe")),
            path,
        ) || self.book.select_game(path).is_err()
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
    pub fn choose_game(&mut self) {
        self.choose_game_in(None);
    }
    pub fn choose_game_in(&mut self, folder: Option<&Path>) {
        if self.picker.is_none() {
            self.picker = Some(Picker::game(folder.map(Path::to_owned)));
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
            self.schedule_save();
        }
        self.panel = Panel::Setup;
        self.setup_running = self.running();
        self.setup = GameImage::inspect(&self.active.path).ok();
        self.setup_note = None;
        // Drawing the panel never reads the disk. Look while the game runs
        // too, because it can close with the panel still open.
        let proxy = self
            .setup
            .as_ref()
            .filter(|_| {
                self.mode().uses_dxgi_proxy()
                    || self.book.launch_mode(&self.active.path).uses_dxgi_proxy()
            })
            .map(|game| game.dxgi_proxy_state(&self.folder));
        self.proxy = match &proxy {
            Some(Ok(state)) => Some(*state),
            _ => None,
        };
        self.setup_error = match &self.setup {
            None => Some("Couldn’t read the game EXE. Check the path and permissions.".into()),
            Some(game) if !self.running() && self.mode().uses_vulkan() => {
                game.check_layer(&self.folder).err().map(|e| e.to_string())
            }
            Some(_) if !self.running() && self.mode().uses_dxgi_proxy() => match proxy {
                Some(Ok(state)) if state.installed() => None,
                Some(Err(error)) => Some(error.to_string()),
                _ => Some("Install the managed DXGI proxy for this EXE before launching.".into()),
            },
            Some(_) => None,
        };
    }

    /// What `setup_game` found beside the selected game. `None` also covers a
    /// folder that it couldn't read, which `setup_error` explains.
    pub fn dxgi_proxy_state(&self) -> Option<buttercap_controller::DxgiProxyState> {
        self.proxy
    }

    pub fn install_dxgi_proxy(&mut self) {
        use buttercap_controller::DxgiProxyState;
        let Some(image) = self.setup.clone() else {
            self.inform("Choose a game EXE first.");
            return;
        };
        let before = self.proxy;
        // A mod may have been installed while this panel was open. Review a
        // changed state before allowing a click to replace anyone else's file.
        if !image
            .dxgi_proxy_state(&self.folder)
            .is_ok_and(|current| Some(current) == before)
        {
            self.setup_game();
            if self.proxy.is_some() {
                self.setup_error = Some(
                    tr("The game files changed. Review the proxy settings and try again.").into(),
                );
            }
            return;
        }
        let result = image.install_dxgi_proxy(&self.folder);
        // A failed change can leave another state behind as well.
        self.setup_game();
        match result {
            Ok(kept) => {
                let message = if before == Some(DxgiProxyState::Outdated) {
                    "DXGI proxy updated. It will apply on the next launch."
                } else if before.is_some_and(DxgiProxyState::replaces) {
                    "DXGI proxy installed. The other dxgi.dll stays off until you choose Remove proxy."
                } else {
                    "DXGI proxy installed. It will apply on the next launch."
                };
                self.show_result(message, kept.as_deref());
            }
            Err(error) => self.setup_error = Some(error.to_string()),
        }
    }

    pub fn remove_dxgi_proxy(&mut self) {
        let Some(image) = self.setup.clone() else {
            self.inform("Choose a game EXE first.");
            return;
        };
        let result = image.remove_dxgi_proxy(&self.folder);
        self.setup_game();
        match result {
            Ok(removal) => {
                let message = if removal.restored {
                    "DXGI proxy removed and the original dxgi.dll restored."
                } else {
                    "DXGI proxy removed."
                };
                self.show_result(message, removal.kept.as_deref());
            }
            Err(error) => self.setup_error = Some(error.to_string()),
        }
    }

    /// Show a result in the open panel, and on the dashboard if it closes soon.
    /// `kept` is a file from an older version that was renamed, not deleted.
    fn show_result(&mut self, message: &str, kept: Option<&Path>) {
        use crate::i18n::tr;
        let mut text = tr(message).to_owned();
        if let Some(name) = kept.and_then(Path::file_name) {
            let note = tr("The old file was kept as {name}.");
            text = format!("{text} {}", note.replace("{name}", &name.to_string_lossy()));
        }
        self.inform(text.clone());
        self.setup_note = Some(text);
    }

    pub fn mode(&self) -> LaunchMode {
        if self.pending_pid.is_some_and(|pid| self.attaching(pid)) {
            return LaunchMode::DxgiInjection;
        }
        if let Some(session) = self.active.session.as_ref() {
            return session_mode(session.source);
        }
        if self.active.demo {
            return LaunchMode::Integrated;
        }
        let mode = self
            .launches
            .iter()
            .find(|l| same_path(&l.path, &self.active.path))
            .map(|l| l.mode)
            .unwrap_or_else(|| self.book.launch_mode(&self.active.path));
        // The startup channel is shared by Attach and the managed proxy.
        // Keep the configured proxy mode until the renderer identifies itself.
        if !mode.uses_dxgi_proxy() && self.active_runtime().is_some() {
            LaunchMode::DxgiInjection
        } else {
            mode
        }
    }

    pub fn choose_mode(&mut self, mode: LaunchMode) {
        if !self.running()
            && self.panel == Panel::Setup
            && self.setup.is_some()
            && self.book.set_launch_mode(&self.active.path, mode).is_ok()
        {
            self.schedule_save();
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
                self.launch_jobs
                    .iter()
                    .find(|job| same_path(&job.path, &self.active.path))
                    .map(|job| job.started.elapsed())
            })
            .or_else(|| {
                self.attach_jobs
                    .iter()
                    .find(|job| same_path(&job.path, &self.active.path))
                    .map(|job| job.started.elapsed())
            })
    }

    pub fn running(&self) -> bool {
        // A runtime can confirm its process before the first frame arrives.
        self.active.session.is_some()
            || self.launch_age().is_some()
            || self
                .runtimes
                .iter()
                .any(|runtime| same_path(&runtime.image_path, &self.active.path))
    }

    /// Selecting a profile, dropping a file or restoring old settings cannot
    /// start a game. Launch game and saved game shortcuts are explicit actions.
    pub fn launch_game(&mut self) -> Option<()> {
        let image = self.setup.as_ref()?;
        if self.panel != Panel::Setup
            || self.active.demo
            || self.running()
            || !same_path(image.image(), &self.active.path)
            || same_path(
                image.image(),
                &resolve_local_path(&self.folder.join("ButterCap.exe")),
            )
            || self
                .host
                .runtimes()
                .iter()
                .any(|r| same_path(&r.image_path, image.image()))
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
        // A copy that never connected is missing from the lists above.
        match image.is_running() {
            Ok(false) => {}
            Ok(true) => {
                self.setup_error =
                    Some("The game is already running. Use Running games instead.".into());
                return None;
            }
            Err(error) => {
                self.setup_error = Some(launch_failure(&error));
                return None;
            }
        }
        let mode = self.mode();
        let request = self.base_request();
        if !mode.live() && request == 0 {
            return None;
        }
        let path = image.image().to_owned();
        let started = Instant::now();
        let image = image.clone();
        let folder = self.folder.clone();
        let launch = move || {
            let child = crate::shortcut::start(&folder, &image, mode, request)?;
            Ok(Launch {
                path: image.image().to_owned(),
                child,
                mode,
                request,
                started,
                reported: false,
                connected: false,
            })
        };
        // Runtime startup can take seconds. Never block the dashboard or its
        // hotkeys while waiting. The pending job counts as a running game.
        let result = if mode.uses_dxgi_injection() {
            let (tx, result) = mpsc::channel();
            thread::Builder::new()
                .name("ButterCap game launch".into())
                .spawn(move || {
                    let _ = tx.send(launch());
                })
                .map(|_| {
                    self.launch_jobs.push(LaunchJob {
                        path,
                        started,
                        result,
                    })
                })
        } else {
            launch().map(|game| self.launches.push(game))
        };
        match result {
            Ok(()) => {
                self.close_panel();
                self.next_refresh = Instant::now();
                Some(())
            }
            Err(e) => {
                self.setup_error = Some(launch_failure(&e));
                None
            }
        }
    }

    fn track_launches(&mut self) {
        let mut index = 0;
        while index < self.launch_jobs.len() {
            let result = match self.launch_jobs[index].result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => {
                    index += 1;
                    continue;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(io::Error::other("Game launch interrupted."))
                }
            };
            let job = self.launch_jobs.swap_remove(index);
            match result {
                Ok(game) => self.launches.push(game),
                Err(error) => self.attach_error(error, &job.path),
            }
        }
        if self.launches.is_empty() {
            return;
        }
        let sessions = self.host.sessions();
        let runtimes = self.host.runtimes();
        let mut note = None;
        self.launches.retain_mut(|game| {
            game.connected |= sessions
                .iter()
                .any(|s| s.pid == game.child.id() && same_path(&game.path, &s.image_path));
            game.reported |= runtimes
                .iter()
                .any(|r| r.pid == game.child.id() && same_path(&game.path, &r.image_path));
            let status = game.child.try_wait();
            if matches!(status, Ok(None)) {
                return true;
            }
            if same_path(&game.path, &self.active.path) {
                if game.mode.live() && !game.connected {
                    note = Some(if game.reported {
                        "ButterCap connected, but the game closed without sending any frames."
                    } else if game.mode == LaunchMode::Integrated {
                        "No frames received. This mode requires a ButterCap integration."
                    } else if game.mode == LaunchMode::DxgiInjection {
                        "No runtime-hook frames received. The game may use another renderer or have blocked the hook."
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
    pub fn launch_fixture(&mut self) -> Option<u32> {
        // The Vulkan and SDK fixtures return the child immediately.
        self.launch_game()?;
        self.launches
            .last()
            .filter(|game| same_path(&game.path, &self.active.path))
            .map(|game| game.child.id())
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
        self.addon_error = None;
        self.panel = Panel::Main;
        self.setup = None;
        self.proxy = None;
        self.setup_error = None;
        self.setup_note = None;
        self.next_refresh = Instant::now();
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.request_demo_close();
        // This is the last chance to keep an edit, so outwait a brief lock.
        for delay in [0, 100, 300, 600] {
            if self.dirty.is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(delay));
            self.save();
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub use tests::start_game;
