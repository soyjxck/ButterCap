//! Steam reports titles, while Windows supplies the open application list.
use crate::{state::Target, steam};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible,
    },
};

#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub path: PathBuf,
    pub window: String,
}

#[derive(Default)]
struct Snapshot {
    steam: Vec<steam::Game>,
    processes: Vec<Process>,
}

pub struct SteamStatus {
    games: Vec<steam::Game>,
    processes: Vec<Process>,
    updates: Receiver<Snapshot>,
    refresh: SyncSender<()>,
    pub ready: bool,
}

// Indexes refer to the snapshot in Controller::targets. Actions for a running
// process carry its PID and full image path, which are checked again on attach.
pub enum Row {
    Target(usize),
    Steam(steam::Game),
    Process(Process),
}

impl SteamStatus {
    pub fn new() -> Self {
        let (sender, updates) = mpsc::sync_channel(1);
        let (refresh, wake) = mpsc::sync_channel(1);
        let _ = thread::Builder::new()
            .name("Running games".into())
            .spawn(move || {
                let mut catalog = steam::Catalog::default();
                while sender
                    .send(Snapshot {
                        steam: catalog.running(),
                        processes: visible_processes(),
                    })
                    .is_ok()
                {
                    if let Err(mpsc::RecvTimeoutError::Disconnected) =
                        wake.recv_timeout(Duration::from_secs(2))
                    {
                        break;
                    }
                }
            });
        Self {
            games: vec![],
            processes: vec![],
            updates,
            refresh,
            ready: false,
        }
    }

    pub fn update(&mut self) {
        match self.updates.try_recv() {
            Ok(snapshot) => {
                self.games = snapshot.steam;
                self.processes = snapshot.processes;
                self.ready = true;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.games.clear();
                self.processes.clear();
                self.ready = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    pub fn refresh(&self) {
        let _ = self.refresh.try_send(());
    }

    pub fn title_for(&self, path: &Path) -> Option<&steam::Game> {
        self.games.iter().find(|game| game.contains(path))
    }

    pub fn rows(&self, targets: &[Target], launched: impl Fn(&Path) -> bool) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut remaining: Vec<_> = self.games.iter().collect();
        let mut seen_pids = std::collections::HashSet::new();
        for (index, target) in targets.iter().enumerate() {
            if target.session.is_some() || launched(&target.path) {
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
            rows.push(Row::Process(process.clone()));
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

unsafe extern "system" fn collect_window(window: HWND, state: LPARAM) -> i32 {
    let state = unsafe { &mut *(state as *mut Vec<(u32, String)>) };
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
    if pid != 0 && !state.iter().any(|(seen, _)| *seen == pid) {
        state.push((pid, String::from_utf16_lossy(&title[..actual as usize])));
    }
    1
}

fn visible_processes() -> Vec<Process> {
    let mut windows = Vec::<(u32, String)>::new();
    // SAFETY: The callback writes only to this Vec for the duration of the call.
    unsafe { EnumWindows(Some(collect_window), (&raw mut windows) as LPARAM) };
    windows
        .into_iter()
        .filter_map(|(pid, window)| {
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if process.is_null() {
                return None;
            }
            let mut image = vec![0u16; 32_768];
            let mut length = image.len() as u32;
            let read =
                unsafe { QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut length) };
            unsafe { CloseHandle(process) };
            if read == 0 {
                return None;
            }
            let path = PathBuf::from(OsString::from_wide(&image[..length as usize]));
            buttercap_controller::GameImage::inspect(&path)
                .ok()
                .map(|_| Process { pid, path, window })
        })
        .collect()
}
