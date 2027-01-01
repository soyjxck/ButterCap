use crate::{
    Interval, Session,
    protocol::{self, CAPACITY, HEADER, Report, SAMPLE},
    windows::{Endpoint, Event, MAX_CLIENTS, PathKey, Pipe},
};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    path::Path,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED};

/// One controller per Windows logon session. Sessions share per-image limits
/// but keep completely separate measurements and acknowledgements.
pub struct Host {
    state: Arc<State>,
    listener: Option<JoinHandle<()>>,
}

struct State {
    endpoint: Endpoint,
    stop: Arc<Event>,
    limits: Mutex<Vec<(PathKey, u32, u32)>>,
    sessions: Mutex<BTreeMap<u64, Arc<Session>>>,
    error: Mutex<Option<String>>,
}

impl Host {
    pub fn new() -> io::Result<Self> {
        let state = Arc::new(State {
            endpoint: Endpoint::local()?,
            stop: Arc::new(Event::new()?),
            limits: Mutex::default(),
            sessions: Mutex::default(),
            error: Mutex::default(),
        });
        // Bind before returning. A second controller fails synchronously.
        let first = state.endpoint.listen(true, state.stop.clone())?;
        let worker = state.clone();
        let listener = thread::Builder::new()
            .name("ButterCap listener".into())
            .spawn(move || {
                let mut workers = Vec::with_capacity(MAX_CLIENTS);
                if let Err(err) = worker.listen(first, &mut workers)
                    && !worker.stop.stopped(0)
                {
                    *worker.error.lock().unwrap() = Some(format!("Can't listen for games. {err}"));
                }
                worker.stop.signal();
                for thread in workers {
                    let _ = thread.join();
                }
            })?;
        Ok(Self {
            state,
            listener: Some(listener),
        })
    }

    /// Remember a limit in thousandths of an FPS, or use zero to release it.
    /// Newly connected games have no controller limit by default.
    pub fn set_limit(&self, path: &Path, request: u32) {
        self.set_limit_with_multiplier(path, request, 1);
    }

    /// The request is in output milli-FPS. Each renderer may report its own
    /// multiplier, which takes precedence over this per-game fallback.
    pub fn set_limit_with_multiplier(&self, path: &Path, request: u32, fallback: u32) {
        if !path.is_absolute() || !protocol::valid(request) || !(1..=8).contains(&fallback) {
            return;
        }
        let key = PathKey::new(path);
        let mut limits = self.state.limits.lock().unwrap();
        if let Some(i) = limits.iter().position(|(k, ..)| k == &key) {
            if request == 0 {
                limits.swap_remove(i);
            } else {
                limits[i] = (key, request, fallback);
            }
        } else if request != 0 {
            limits.push((key, request, fallback));
        }
    }

    pub fn sessions(&self) -> Vec<Arc<Session>> {
        self.state
            .sessions
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    /// Listener failures are reported here. Individual client failures stay isolated.
    pub fn error(&self) -> Option<String> {
        self.state.error.lock().unwrap().clone()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.state.stop.signal();
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

impl State {
    fn listen(
        self: &Arc<Self>,
        mut pending: Pipe,
        workers: &mut Vec<JoinHandle<()>>,
    ) -> io::Result<()> {
        let mut id = 0u64;
        while !self.stop.stopped(0) {
            workers.retain(|handle| !handle.is_finished());
            if workers.len() == MAX_CLIENTS {
                self.stop.wait_for_slot(workers)?;
                continue;
            }
            let accept = pending.accept();
            if self.stop.stopped(0) {
                return Ok(());
            }
            // Reserve the next instance before releasing the previous one.
            // This keeps ownership even if a new client disconnects immediately.
            let next = self.endpoint.listen(false, self.stop.clone())?;
            let connected = std::mem::replace(&mut pending, next);
            if let Err(error) = accept {
                match error.raw_os_error().map(|code| code as u32) {
                    Some(ERROR_NO_DATA | ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED) => continue,
                    _ => return Err(error),
                }
            }
            id += 1;
            let worker = self.clone();
            let handle = thread::Builder::new()
                .name(format!("ButterCap stream {id}"))
                .spawn(move || {
                    // Malformed reports, stale clients and timeouts never kill the listener.
                    let _ = worker.serve(id, connected);
                    worker.sessions.lock().unwrap().remove(&id);
                })?;
            workers.push(handle);
        }
        Ok(())
    }

    fn serve(&self, id: u64, mut pipe: Pipe) -> io::Result<()> {
        let (pid, path) = self.endpoint.identify_client(&pipe)?;
        let key = PathKey::new(&path);
        let mut header = [0; HEADER];
        let mut payload = [0; CAPACITY * SAMPLE];
        let mut frames = [Interval::default(); CAPACITY];
        let mut session: Option<Arc<Session>> = None;
        let mut requested = 0;
        loop {
            let deadline = Instant::now() + Duration::from_secs(3);
            pipe.read(&mut header, deadline)?;
            let report = Report::decode(&header, requested)?;
            if session
                .as_ref()
                .is_some_and(|s| s.source != report.source || s.ceiling != report.ceiling)
            {
                return Err(ErrorKind::InvalidData.into());
            }
            let bytes = &mut payload[..report.count * SAMPLE];
            pipe.read(bytes, deadline)?;
            let samples = report.decode_samples(bytes, &mut frames)?;
            let stream = session.get_or_insert_with(|| {
                let value = Arc::new(Session::new(
                    id,
                    pid,
                    path.clone(),
                    report.ceiling,
                    report.source,
                ));
                self.sessions.lock().unwrap().insert(id, value.clone());
                value
            });
            let (output, fallback) = self
                .limits
                .lock()
                .unwrap()
                .iter()
                .find_map(|(k, limit, fallback)| (k == &key).then_some((*limit, *fallback)))
                .unwrap_or((0, 1));
            requested = stream.report(
                report.acknowledged,
                output,
                (report.multiplier, report.driver),
                fallback,
                samples,
                report.dropped,
            );
            pipe.write(&protocol::command(requested), deadline)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Client, FrameSource};

    #[test]
    fn local_paths_match_without_lossy_conversion() {
        let key = |name: &str| PathKey::new(Path::new(name));
        assert!(key(r"C:\Games\Ärena\GAME.exe") == key("c:/games/ärena/game.exe"));
        assert!(key(r"\\?\C:\Games\Sea\Game.exe") == key(r"c:\games\sea\game.exe"));
        assert!(key(r"C:\Games\Sea\Game.exe") != key(r"D:\Games\Sea\Game.exe"));
        assert!(key(r"C:\Games\Sea\Game.exe") != key(r"C:\Games\Sky\Game.exe"));
    }

    #[test]
    fn invalid_clients_fail_before_touching_the_pipe() {
        assert!(Client::new(1, FrameSource::Sdk).is_err());
        assert!(Client::new(1_000_001, FrameSource::Sdk).is_err());
        assert!(Client::new(10_000, FrameSource::Vulkan).is_err());
    }

    fn until(mut predicate: impl FnMut() -> bool, description: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !predicate() {
            assert!(Instant::now() < deadline, "{description}");
            thread::sleep(Duration::from_millis(12));
        }
    }

    #[test]
    #[ignore = "Requires the local ButterCap endpoint to be free"]
    fn endpoint_lifecycle() -> io::Result<()> {
        let host = Host::new()?;
        assert!(
            Host::new().is_err(),
            "duplicate controller unexpectedly bound"
        );
        let endpoint = Endpoint::local()?;
        let stop = Arc::new(Event::new()?);
        // A malformed stream and a mid-session graphics API change must not
        // disturb later connections, publish fake readings or take the host down.
        {
            let mut invalid = endpoint.connect(stop.clone())?;
            let deadline = Instant::now() + Duration::from_secs(2);
            invalid.write(&[0; HEADER], deadline)?;
            let error = invalid.read(&mut [0; 8], deadline).unwrap_err();
            assert_ne!(error.kind(), ErrorKind::TimedOut);
        }
        {
            let mut changing = endpoint.connect(stop.clone())?;
            let mut packet = [0; HEADER];
            packet[..4].copy_from_slice(b"FPA2");
            packet[4] = 9;
            let deadline = Instant::now() + Duration::from_secs(2);
            // Fragment a report to exercise the byte-stream read loop.
            changing.write(&packet[..7], deadline)?;
            changing.write(&packet[7..], deadline)?;
            let mut reply = [0; 8];
            changing.read(&mut reply, deadline)?;
            assert_eq!(reply, protocol::command(0));
            packet[4] = 10;
            changing.write(&packet, deadline)?;
            let error = changing.read(&mut reply, deadline).unwrap_err();
            assert_ne!(error.kind(), ErrorKind::TimedOut);
        }
        until(
            || host.sessions().is_empty(),
            "malformed session did not close",
        );

        let image = std::env::current_exe()?;
        let sdk = Client::new(144_000, FrameSource::Sdk)?;
        let addon = Client::new(0, FrameSource::OpenGL)?;
        until(
            || sdk.request() == Some(0) && addon.request() == Some(0),
            "default must be off",
        );
        let sessions = host.sessions();
        assert_eq!(sessions.len(), 2);
        assert_ne!(sessions[0].id, sessions[1].id);
        for session in &sessions {
            assert_eq!(session.pid, std::process::id());
            assert!(PathKey::new(&session.image_path) == PathKey::new(&image));
            assert_eq!(
                session.ceiling,
                if session.source == FrameSource::Sdk {
                    144_000
                } else {
                    0
                }
            );
        }
        let game = sessions
            .iter()
            .find(|s| s.source == FrameSource::OpenGL)
            .unwrap();
        host.set_limit(&image, 59_940);
        until(
            || sdk.request() == Some(59_940) && addon.request() == Some(59_940),
            "clients of one image did not receive the same request",
        );
        addon.report(59_940, 16_683, 10_000);
        sdk.report(59_940, 16_685, 5000);
        until(
            || sessions.iter().all(|s| s.read(59_940).receiving),
            "missing reports",
        );
        let frozen = game.read(59_940).frames;
        assert_eq!(
            frozen.samples,
            [Interval {
                duration_us: 16_683,
                wait_us: 10_000
            }]
        );
        host.set_limit(&image, 0);
        until(|| addon.request() == Some(0), "disable failed");
        addon.report(0, 10_000, 0);
        until(
            || game.read(0).receiving,
            "released session did not send reports",
        );
        assert_eq!(game.read(0).frames.mean_wait_ms, 0.0);
        assert_eq!(frozen.mean_wait_ms, 10.0);
        assert!(host.error().is_none());

        // The same EXE can host a legacy client and a renderer which switches
        // generation mode while a profile is active.
        host.set_limit_with_multiplier(&image, 120_000, 2);
        sdk.set_frame_multiplier(3);
        let integrated = sessions
            .iter()
            .find(|s| s.source == FrameSource::Sdk)
            .unwrap();
        until(
            || {
                sdk.request() == Some(40_000)
                    && addon.request() == Some(60_000)
                    && integrated.read(120_000).applied
                    && game.read(120_000).applied
            },
            "per-session multipliers failed",
        );
        assert_eq!(integrated.frame_multiplier(), 3);
        assert_eq!(game.frame_multiplier(), 0);
        sdk.set_frame_multiplier(1);
        until(
            || sdk.request() == Some(120_000),
            "generation off must override fallback",
        );
        sdk.set_frame_multiplier(0);
        until(
            || sdk.request() == Some(60_000),
            "fallback was not restored",
        );

        {
            use crate::{DriverStatus, GenerationMode};
            let dxgi = Client::new(0, FrameSource::DxgiInjection)?;
            let status = |api, multiplier| {
                Some(DriverStatus {
                    api,
                    multiplier,
                    dynamic: multiplier > 2,
                    ..Default::default()
                })
            };
            dxgi.set_driver_status(status(12, 3));
            until(|| dxgi.request() == Some(60_000), "manual control failed");
            let session = host
                .sessions()
                .into_iter()
                .find(|s| s.source == FrameSource::DxgiInjection)
                .unwrap();
            session.set_generation_mode(GenerationMode::SmoothMotion(12));
            for (driver, rate) in [
                (status(12, 3), 40_000),
                (status(12, 4), 30_000),
                (status(12, 1), 120_000),
                (status(12, 0), 60_000),
                (status(11, 0), 120_000),
                (None, 120_000),
            ] {
                dxgi.set_driver_status(driver);
                until(
                    || {
                        dxgi.request() == Some(rate)
                            && session.driver_status() == driver
                            && session.read(120_000).applied
                    },
                    "driver status did not update",
                );
                assert_eq!(sdk.request(), Some(60_000));
            }
            session.set_generation_mode(GenerationMode::Manual);
            until(
                || dxgi.request() == Some(60_000),
                "manual fallback did not resume",
            );
        }

        // Leave an incomplete header pending at shutdown. The listener and all
        // workers must release their handles before the new instance starts.
        let mut stalled = endpoint.connect(stop)?;
        stalled.write(b"F", Instant::now() + Duration::from_secs(2))?;
        drop(host);
        drop(stalled);
        until(
            || sdk.request().is_none() && addon.request().is_none(),
            "lost controller retained a request",
        );
        let restarted = Host::new()?;
        restarted.set_limit(&image, 30_000);
        until(
            || sdk.request() == Some(30_000) && addon.request() == Some(30_000),
            "clients failed to reconnect",
        );
        drop(sdk);
        drop(addon);
        until(
            || restarted.sessions().is_empty(),
            "session survived client shutdown",
        );
        assert!(restarted.error().is_none());
        Ok(())
    }
}
