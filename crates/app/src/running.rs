//! Steam reports titles, while Windows supplies the open application list.
use crate::{
    state::{Controller, Target},
    steam,
};
use buttercap_controller::{Book, same_path};
use std::{
    collections::HashMap,
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    Storage::Packaging::Appx::GetPackageFamilyName,
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowTextLengthW,
        GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    },
};

#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub path: PathBuf,
    pub window: String,
    pub package: Option<String>,
    pub readable: bool,
    pub redirected: bool,
    pub game_layout: bool,
}

#[derive(Default)]
struct Snapshot {
    foreground: u32,
    steam: Vec<steam::Game>,
    processes: Vec<Process>,
}

type Redirects = std::sync::Arc<std::sync::Mutex<Vec<(PathBuf, PathBuf)>>>;
pub struct SteamStatus {
    games: Vec<steam::Game>,
    processes: Vec<Process>,
    updates: Receiver<Snapshot>,
    refresh: SyncSender<()>,
    redirects: Redirects,
    pub foreground: u32,
    pub ready: bool,
}

// Indexes refer to the snapshot in Controller::targets. Actions for a running
// process carry its PID and full image path, which are checked again on attach.
pub enum Row {
    Target(usize),
    Steam(steam::Game),
    /// Looks like a game or already has a profile.
    Process(Process),
    /// Any other open window, such as a browser. Attach asks first.
    Other(Process),
}

impl Row {
    pub fn is_game(&self, model: &Controller) -> bool {
        match self {
            // A connection shows that the app accepted ButterCap before.
            Self::Other(app) => {
                model.attaching(app.pid) || model.runtime_status(app.pid, &app.path).is_some()
            }
            _ => true,
        }
    }
}

impl SteamStatus {
    pub fn new() -> Self {
        let (sender, updates) = mpsc::sync_channel(1);
        let (refresh, wake) = mpsc::sync_channel(1);
        let redirects = Redirects::default();
        let rules = redirects.clone();
        let status = Self {
            games: vec![],
            processes: vec![],
            updates,
            refresh,
            ready: false,
            redirects,
            foreground: 0,
        };
        // Synthetic UI input must never be routed to a real foreground game.
        // Tests drive foreground changes explicitly and still use real IPC
        // sessions for the renderers they launch in disposable directories.
        if cfg!(test)
            || (cfg!(feature = "verification")
                && std::env::args_os().nth(1).as_deref() == Some("--verify".as_ref()))
        {
            return status;
        }
        let _ = thread::Builder::new()
            .name("Running games".into())
            .spawn(move || {
                let mut catalog = steam::Catalog::default();
                let mut layouts = HashMap::new();
                'scan: loop {
                    let mappings = rules.lock().unwrap().clone();
                    let mut foreground = 0;
                    // SAFETY: Windows writes just the process ID into a valid local.
                    let window = unsafe { GetForegroundWindow() };
                    unsafe { GetWindowThreadProcessId(window, &mut foreground) };
                    let mut processes = visible_processes(&mappings, &mut foreground, window);
                    // Keep the file probes off the UI thread and only perform
                    // them once while the corresponding window is open.
                    layouts.retain(|path, _| processes.iter().any(|p| p.path == *path));
                    for app in processes.iter_mut().filter(|p| p.readable) {
                        app.game_layout |= *layouts
                            .entry(app.path.clone())
                            .or_insert_with(|| game_layout(&app.path));
                    }
                    if sender
                        .send(Snapshot {
                            steam: catalog.running(),
                            processes,
                            foreground,
                        })
                        .is_err()
                    {
                        break;
                    }
                    // Track focus promptly while keeping expensive process,
                    // file and store queries off the fast polling path.
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_secs(2) {
                        match wake.recv_timeout(Duration::from_millis(150)) {
                            Ok(()) => break,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break 'scan,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                        // SAFETY: Only compare this borrowed handle, never dereference it.
                        if unsafe { GetForegroundWindow() } != window {
                            break;
                        }
                    }
                }
            });
        status
    }

    pub fn update(&mut self) {
        match self.updates.try_recv() {
            Ok(snapshot) => {
                self.games = snapshot.steam;
                self.processes = snapshot.processes;
                self.foreground = snapshot.foreground;
                self.ready = true;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.games.clear();
                self.processes.clear();
                self.foreground = 0;
                self.ready = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    pub fn set_redirects(&self, book: &Book) {
        *self.redirects.lock().unwrap() = book
            .redirects()
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
            .collect();
        self.refresh();
    }
    pub fn foreground_process(&self) -> Option<&Process> {
        self.processes.iter().find(|p| p.pid == self.foreground)
    }
    pub fn recognised_games(&self) -> impl Iterator<Item = &Process> {
        self.processes
            .iter()
            .filter(|p| p.readable && (p.game_layout || self.title_for(&p.path).is_some()))
    }
    pub fn refresh(&self) {
        let _ = self.refresh.try_send(());
    }

    /// Tests have no discovery worker. Supply the snapshot it would send.
    #[cfg(test)]
    pub fn found(&mut self, foreground: u32, processes: Vec<Process>, steam: Vec<steam::Game>) {
        let (sender, updates) = mpsc::sync_channel(1);
        let _ = sender.send(Snapshot {
            foreground,
            steam,
            processes,
        });
        // A live worker keeps its end open between two snapshots.
        std::mem::forget(sender);
        self.updates = updates;
        self.update();
    }

    pub fn title_for(&self, path: &Path) -> Option<&steam::Game> {
        self.games.iter().find(|game| game.contains(path))
    }

    pub fn rows(&self, targets: &[Target], launched: impl Fn(&Path) -> bool) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut remaining: Vec<_> = self.games.iter().collect();
        let mut seen_pids = std::collections::HashSet::new();
        let listed = |path: &Path| self.processes.iter().any(|app| same_path(&app.path, path));
        for (index, target) in targets.iter().enumerate() {
            // A launched game without a connection has a row only until its
            // own window appears in the list.
            if target.session.is_some() || (launched(&target.path) && !listed(&target.path)) {
                rows.push(Row::Target(index));
                if let Some(session) = &target.session {
                    seen_pids.insert(session.pid);
                }
                remaining.retain(|game| !game.contains(&target.path));
            }
        }
        let self_path = std::env::current_exe().ok();
        for process in &self.processes {
            if seen_pids.contains(&process.pid)
                || self_path
                    .as_ref()
                    .is_some_and(|path| buttercap_controller::same_path(path, &process.path))
            {
                continue;
            }
            seen_pids.insert(process.pid);
            remaining.retain(|game| !game.contains(&process.path));
            // Saved profiles and the selected game are among the targets.
            let game = process.game_layout
                || process.redirected
                || self.title_for(&process.path).is_some()
                || targets.iter().any(|t| same_path(&t.path, &process.path));
            rows.push(if game {
                Row::Process(process.clone())
            } else {
                Row::Other(process.clone())
            });
        }
        for game in remaining {
            // A folder match can identify a Steam title. It never chooses a PID.
            let mut matches = targets
                .iter()
                .enumerate()
                .filter(|(_, target)| !target.demo && game.contains(&target.path));
            if let Some((index, _)) = matches.next()
                && matches.next().is_none()
            {
                rows.push(Row::Target(index));
            } else {
                rows.push(Row::Steam(game.clone()));
            }
        }
        rows
    }
}

// Recognise common game installations even when a store client isn't running.
// A match is only a dashboard suggestion. Never start a process or apply an
// existing profile by folder, and leave ambiguous titles in the manual list.
fn game_layout(image: &Path) -> bool {
    let (Some(dir), Some(stem)) = (image.parent(), image.file_stem()) else {
        return false;
    };
    let name = stem.to_string_lossy().to_ascii_lowercase();
    if ["launcher", "crashreport", "crashhandler", "unins", "setup"]
        .iter()
        .any(|s| name.contains(s))
    {
        return false;
    }
    if (name.ends_with("-win64-shipping") || name.ends_with("-win32-shipping"))
        && dir
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|s| s.eq_ignore_ascii_case("Binaries"))
    {
        return true;
    }
    let mut data = stem.to_os_string();
    data.push("_Data");
    (dir.join(data).is_dir() && dir.join("UnityPlayer.dll").is_file())
        || dir.join(".egstore").is_dir()
        || [
            "MicrosoftGame.config",
            "steam_api64.dll",
            "steam_api.dll",
            "Galaxy64.dll",
            "Galaxy.dll",
        ]
        .iter()
        .any(|name| dir.join(name).is_file())
}

unsafe extern "system" fn collect_window(window: HWND, state: LPARAM) -> i32 {
    let state = unsafe { &mut *(state as *mut Vec<(u32, String, HWND)>) };
    if unsafe { IsWindowVisible(window) } == 0 {
        return 1;
    }
    let length = unsafe { GetWindowTextLengthW(window) };
    if length <= 0 {
        return 1;
    }
    let mut title = vec![0u16; length as usize + 1];
    let actual = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    if actual <= 0 {
        return 1;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    if pid != 0 {
        state.push((
            pid,
            String::from_utf16_lossy(&title[..actual as usize]),
            window,
        ));
    }
    1
}

fn describe(pid: u32, window: String) -> Option<Process> {
    // SAFETY: Only limited query rights are requested. Lengths are in UTF-16 units.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut image = vec![0u16; 32768];
        let mut n = image.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, image.as_mut_ptr(), &mut n);
        let mut family = [0u16; 256];
        let mut len = family.len() as u32;
        let has_package = GetPackageFamilyName(handle, &mut len, family.as_mut_ptr()) == 0;
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let package = has_package
            .then(|| String::from_utf16_lossy(&family[..len.saturating_sub(1) as usize]));
        let path = PathBuf::from(OsString::from_wide(&image[..n as usize]));
        let readable = buttercap_controller::GameImage::inspect(&path).is_ok();
        (readable || package.is_some()).then_some(Process {
            pid,
            path,
            window,
            package,
            readable,
            redirected: false,
            game_layout: false,
        })
    }
}

unsafe extern "system" fn collect_child(hwnd: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumChildWindows borrows this vector for the synchronous call.
    let pids = unsafe { &mut *(data as *mut Vec<u32>) };
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid != 0 && !pids.contains(&pid) {
        pids.push(pid);
    }
    1
}

fn engine_window(class: &str) -> bool {
    matches!(
        class,
        "UnityWndClass" | "UnrealWindow" | "Valve001" | "CryENGINE" | "Godot"
    )
}

fn visible_processes(
    mappings: &[(PathBuf, PathBuf)],
    foreground: &mut u32,
    focused_window: HWND,
) -> Vec<Process> {
    let mut windows = Vec::<(u32, String, HWND)>::new();
    // SAFETY: The callback writes only to this Vec for the duration of the call.
    unsafe {
        EnumWindows(Some(collect_window), (&raw mut windows) as LPARAM);
    }
    let mut processes = Vec::new();
    // ApplicationFrameHost can own several unrelated app windows. Resolve
    // the content of each one, with its focused window first.
    windows.sort_by_key(|(_, _, hwnd)| *hwnd != focused_window);
    for (pid, title, hwnd) in windows {
        if processes.iter().any(|p: &Process| p.pid == pid) {
            continue;
        }
        let Some(mut app) = describe(pid, title) else {
            continue;
        };
        let mut class = [0u16; 256];
        // SAFETY: Windows writes at most the provided number of UTF-16 units.
        let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        app.game_layout = engine_window(&String::from_utf16_lossy(&class[..length as usize]));
        if app
            .path
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("ApplicationFrameHost.exe"))
        {
            // A packaged app can own the content child of a Windows host.
            // Never offer the shared host itself as the game's executable.
            let mut pids = Vec::<u32>::new();
            unsafe {
                EnumChildWindows(hwnd, Some(collect_child), (&raw mut pids) as LPARAM);
            }
            let mut apps = pids
                .into_iter()
                .filter(|p| *p != pid)
                .filter_map(|p| describe(p, app.window.clone()))
                .filter(|p| p.package.is_some());
            let Some(child) = apps.next() else { continue };
            if apps.next().is_some() {
                continue;
            }
            if *foreground == pid && focused_window == hwnd {
                *foreground = child.pid;
            }
            app = child;
        }
        if !processes.iter().any(|p: &Process| p.pid == app.pid) {
            processes.push(app);
        }
    }
    if !mappings.is_empty() {
        let paths: Vec<_> = mappings
            .iter()
            .filter(|(launcher, _)| processes.iter().any(|p| same_path(&p.path, launcher)))
            .map(|(_, path)| path.as_path())
            .collect();
        if !paths.is_empty() {
            collect_renderers(&mut processes, &paths);
        }
        redirect(&mut processes, mappings, foreground);
    }
    processes
}

// Only a user-selected exact executable can be listed without a window.
// No profile, title, basename or parent PID alone authorises an attachment.
fn collect_renderers(apps: &mut Vec<Process>, paths: &[&Path]) {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let pid = entry.th32ProcessID;
            let end = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = OsString::from_wide(&entry.szExeFile[..end]);
            if paths
                .iter()
                .any(|p| p.file_name().is_some_and(|s| s.eq_ignore_ascii_case(&name)))
                && !apps.iter().any(|p| p.pid == pid)
                && let Some(app) = describe(pid, String::new())
                && paths.iter().any(|p| same_path(&app.path, p))
            {
                apps.push(app);
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
}

fn redirect(apps: &mut Vec<Process>, mappings: &[(PathBuf, PathBuf)], foreground: &mut u32) {
    let mut replaced = Vec::new();
    for index in 0..apps.len() {
        let launcher = &apps[index];
        let mut matches = apps.iter().enumerate().filter(|(_, app)| {
            mappings
                .iter()
                .any(|(a, b)| same_path(a, &launcher.path) && same_path(b, &app.path))
        });
        let Some((i, game)) = matches.next() else {
            continue;
        };
        // A renderer that is also an active launcher is ambiguous, including
        // circular A -> B -> A mappings. Keep both rows available.
        if matches.next().is_some()
            || mappings.iter().any(|(from, to)| {
                same_path(from, &game.path) && apps.iter().any(|p| same_path(&p.path, to))
            })
        {
            continue;
        }
        if *foreground == launcher.pid {
            *foreground = game.pid;
        }
        replaced.push(launcher.pid);
        let title = launcher.window.clone();
        if apps[i].window.is_empty() {
            apps[i].window = title;
        }
        apps[i].redirected = true;
    }
    apps.retain(|p| !replaced.contains(&p.pid));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_dashboard_has_no_live_discovery_worker() {
        let mut status = SteamStatus::new();
        status.update();
        assert!(status.ready);
        assert!(status.processes.is_empty() && status.games.is_empty());
        assert_eq!(status.foreground, 0);
        assert!(status.refresh.try_send(()).is_err());
    }
    #[test]
    fn engine_window_matches_only_known_classes() {
        for class in ["UnityWndClass", "UnrealWindow", "Godot", "Valve001"] {
            assert!(engine_window(class));
        }
        for class in ["", "UnityWndClassHelper", "Chrome_WidgetWin_1", "SDL_app"] {
            assert!(!engine_window(class));
        }
    }
    #[test]
    fn installed_game_layouts_suggest_renderers_and_skip_helpers() {
        let fixture =
            tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let dir = fixture.path();
        let game = dir.join("Racer.exe");
        assert!(!game_layout(&game));
        std::fs::write(dir.join("UnityPlayer.dll"), []).unwrap();
        assert!(!game_layout(&game));
        std::fs::create_dir(dir.join("Racer_Data")).unwrap();
        assert!(game_layout(&game));
        assert!(!game_layout(&dir.join("Editor.exe")));
        assert!(game_layout(
            &dir.join(r"Binaries\Win64\Race-Win64-Shipping.exe")
        ));
        for marker in ["MicrosoftGame.config", "steam_api64.dll", "Galaxy.dll"] {
            let store = dir.join(marker).with_extension("test");
            std::fs::create_dir(&store).unwrap();
            std::fs::write(store.join(marker), []).unwrap();
            assert!(game_layout(&store.join("Racer.exe")));
            assert!(!game_layout(&store.join("RacerLauncher.exe")));
        }
    }
    #[test]
    fn other_windows_are_kept_apart_and_a_launched_game_has_one_row() {
        let app = |pid, path: &str| Process {
            pid,
            path: path.into(),
            window: "Window".into(),
            package: None,
            readable: true,
            redirected: false,
            game_layout: false,
        };
        let mut status = SteamStatus::new();
        status.games = vec![steam::Game {
            id: 7,
            name: "Racer".into(),
            folder: Some(r"F:\Steam\Racer".into()),
        }];
        status.processes = vec![
            app(1, r"F:\Browser.exe"),
            app(2, r"F:\Steam\Racer\Racer.exe"),
            app(3, r"F:\Saved.exe"),
            Process {
                game_layout: true,
                ..app(4, r"F:\Unity.exe")
            },
            Process {
                redirected: true,
                ..app(5, r"F:\Renderer.exe")
            },
            app(6, r"F:\Launched.exe"),
            app(7, r"F:\Mail.exe"),
        ];
        let targets =
            [r"f:\saved.exe", r"F:\Launched.exe", r"F:\Starting.exe"].map(|path| Target {
                path: path.into(),
                session: None,
                demo: false,
            });
        let launched = |path: &Path| [&targets[1].path, &targets[2].path].contains(&&path.into());
        let rows = status.rows(&targets, launched);
        let (mut waiting, mut games, mut others) = (vec![], vec![], vec![]);
        for row in &rows {
            match row {
                Row::Target(index) => waiting.push(*index),
                Row::Process(app) => games.push(app.pid),
                Row::Other(app) => others.push(app.pid),
                Row::Steam(_) => panic!("the running title is listed again"),
            }
        }
        assert_eq!(waiting, [2], "only a game without a window needs this row");
        assert_eq!(games, [2, 3, 4, 5, 6]);
        assert_eq!(others, [1, 7]);
    }
    #[test]
    fn launcher_requires_one_exact_match_and_points_at_the_renderer() {
        let app = |pid, path: &str| Process {
            pid,
            path: path.into(),
            window: String::new(),
            package: None,
            readable: true,
            redirected: false,
            game_layout: false,
        };
        let mut apps = vec![app(1, r"F:\Start.exe"), app(2, r"F:\Elsewhere\game.exe")];
        apps[0].window = "Launcher".into();
        let pairs = vec![(
            PathBuf::from(r"F:\Start.exe"),
            PathBuf::from(r"F:\Game.exe"),
        )];
        let mut pid = 1;
        redirect(&mut apps, &pairs, &mut pid);
        assert_eq!(pid, 1);
        apps.push(app(3, r"F:\GAME.exe"));
        apps.push(app(4, r"F:\Game.exe"));
        redirect(&mut apps, &pairs, &mut pid);
        assert_eq!(pid, 1);
        apps.pop();
        let cycle = vec![pairs[0].clone(), (pairs[0].1.clone(), pairs[0].0.clone())];
        redirect(&mut apps, &cycle, &mut pid);
        assert_eq!(pid, 1);
        assert_eq!(apps.len(), 3);
        assert!(apps.iter().all(|p| !p.redirected));
        redirect(&mut apps, &pairs, &mut pid);
        assert_eq!(pid, 3);
        assert!(apps.iter().all(|p| p.pid != 1));
        assert!(apps[1].redirected);
        assert_eq!(apps[1].window, "Launcher");
    }
}
