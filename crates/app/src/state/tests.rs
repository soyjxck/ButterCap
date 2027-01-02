use super::*;
use crate::running::Process;
use buttercap_ipc::{Client, RuntimeReporter, RuntimeStatus};
use std::{
    env, fs,
    io::Read,
    os::windows::fs::OpenOptionsExt,
    process::{Command, Stdio},
};

fn fixture() -> tempfile::TempDir {
    tempfile::tempdir_in(env::current_exe().unwrap().parent().unwrap()).unwrap()
}

fn listed(pid: u32, path: &Path) -> Process {
    Process {
        pid,
        path: path.to_owned(),
        window: "Test game".into(),
        package: None,
        readable: true,
        redirected: false,
        game_layout: true,
    }
}

const GAME: &str = "BUTTERCAP_TEST_GAME";

// Stands in for a game that sends no frames. It does nothing in a normal run.
// A copy started by another test waits until its input closes.
#[test]
fn game_without_frames() {
    if let Some(role) = env::var_os(GAME) {
        let _runtime = (role == "connected").then(|| RuntimeReporter::new().unwrap());
        let _proxy = (role == "proxy").then(|| Client::new(0, FrameSource::DxgiProxy).unwrap());
        let _ = io::stdin().read(&mut [0]);
    }
}

pub fn start_game(image: &Path, role: &str) -> Child {
    Command::new(image)
        .args(["--exact", "state::tests::game_without_frames"])
        .env(GAME, role)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn attach_sets_the_launch_method_only_for_new_profiles() {
    let dir = fixture();
    let mut book = Book::open(dir.path());
    let existing = dir.path().join("Existing.exe");
    book.select_game(&existing).unwrap();
    book.set_launch_mode(&existing, LaunchMode::UnityVulkan)
        .unwrap();
    assert!(!ensure_attach_profile(&mut book, &existing, LaunchMode::DxgiInjection).unwrap());
    for (source, expected) in [
        (FrameSource::VulkanLayer, LaunchMode::Vulkan),
        (FrameSource::DxgiProxy, LaunchMode::DxgiProxy),
        (FrameSource::D3d9Injection, LaunchMode::DxgiInjection),
        (FrameSource::Sdk, LaunchMode::Integrated),
    ] {
        let path = dir.path().join(format!("{source:?}.exe"));
        assert!(ensure_attach_profile(&mut book, &path, session_mode(source)).unwrap());
        book.save().unwrap();
        let saved = Book::open(dir.path());
        assert_eq!(saved.launch_mode(&path), expected);
        assert_eq!(saved.launch_mode(&existing), LaunchMode::UnityVulkan);
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the test client"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn proxy_advisory_follows_the_session_and_rechecks_on_restart() {
    let dir = fixture();
    let game = dir.path().join("Game.exe");
    fs::copy(env::current_exe().unwrap(), &game).unwrap();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    app.add_game(&game);
    app.choose_mode(LaunchMode::DxgiProxy);
    app.close_panel();
    let mut first = start_game(&game, "proxy");
    until(|| {
        app.refresh_targets();
        app.active
            .id()
            .is_some_and(|id| app.proxy_checks.checked(id))
    });
    assert!(app.proxy_warning().is_none());
    // The first session's result is cached. No frame or render tick reads
    // the game directory again while that session is open.
    fs::create_dir(dir.path().join("EasyAntiCheat")).unwrap();
    app.refresh_targets();
    assert!(app.proxy_warning().is_none());
    assert!(first.wait().unwrap().success());
    until(|| {
        app.refresh_targets();
        app.active.session.is_none()
    });
    let mut second = start_game(&game, "proxy");
    until(|| {
        app.refresh_targets();
        app.proxy_warning().is_some()
    });
    assert!(app.issue().unwrap().contains("remove the DXGI proxy"));
    app.select(app.targets.iter().position(|t| t.demo).unwrap());
    assert!(app.proxy_warning().is_none());
    assert!(second.wait().unwrap().success());
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn runtime_status_precedes_the_frame_session_and_never_counts_as_frames() {
    let dir = fixture();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let path = env::current_exe().unwrap();
    let pid = std::process::id();
    app.book.select_game(&path).unwrap();
    app.follow_attachment(&path, pid);
    app.attach_jobs.push(AttachJob {
        pid,
        path: path.clone(),
        result: None,
        started: Instant::now(),
        deadline: Instant::now() + Duration::from_secs(5),
    });
    let runtime = RuntimeReporter::new().unwrap();
    until(|| {
        app.refresh_targets();
        app.active_runtime() == Some((pid, RuntimeStatus::Starting))
    });
    assert!(!app.attaching(pid) && app.running() && app.update_busy());
    assert!(app.active.session.is_none() && !app.receiving && !app.applied);
    assert_eq!(app.mode(), LaunchMode::DxgiInjection);
    app.book
        .set_launch_mode(&path, LaunchMode::DxgiProxy)
        .unwrap();
    assert_eq!(app.mode(), LaunchMode::DxgiProxy);
    assert!(!app.attach_timed_out(pid, &path));
    assert!(app.runtime_status(pid + 1, &path).is_none());
    assert!(
        app.runtime_status(pid, &dir.path().join("Other.exe"))
            .is_none()
    );
    runtime.set(RuntimeStatus::WaitingForFrames);
    until(|| {
        app.refresh_targets();
        app.active_runtime() == Some((pid, RuntimeStatus::WaitingForFrames))
    });
    let demo = app.targets.iter().position(|t| t.demo).unwrap();
    app.select(demo);
    app.refresh_targets();
    assert!(app.active.demo && app.active_runtime().is_none());
    app.select_runtime(pid, &path);
    assert_eq!(
        app.active_runtime(),
        Some((pid, RuntimeStatus::WaitingForFrames))
    );
    app.rate(60_000);
    let client = Client::new(0, FrameSource::DxgiInjection).unwrap();
    until(|| {
        app.refresh_targets();
        client.request() == Some(60_000) && app.active.session.is_some()
    });
    // The startup stream can overlap the first valid, empty frame report.
    assert!(app.active_runtime().is_none() && app.runtime_status(pid, &path).is_none());
    assert_eq!(app.mode(), LaunchMode::DxgiInjection);
    assert_eq!(app.book.launch_mode(&path), LaunchMode::DxgiProxy);
    assert!(!app.receiving && app.frames.samples.is_empty());
    runtime.finish();
    app.select_runtime(pid, &path);
    until(|| {
        client.report(60_000, 16_667, 5_000);
        app.read();
        app.receiving
    });
    assert_eq!(app.active.session.as_ref().unwrap().pid, pid);
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn timeout_follows_only_the_selected_process_and_clears_on_recovery_or_exit() {
    let dir = fixture();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let path = env::current_exe().unwrap();
    let pid = std::process::id();
    app.book.select_game(&path).unwrap();
    app.follow_attachment(&path, pid);
    let (sender, result) = mpsc::sync_channel(1);
    app.attach_jobs.push(AttachJob {
        pid,
        path: path.clone(),
        result: Some(result),
        started: Instant::now(),
        deadline: Instant::now(),
    });
    app.refresh_targets();
    assert!(app.attaching(pid) && app.active_attach_timeout().is_none());
    sender.send(Ok(())).unwrap();
    app.refresh_targets();
    assert!(app.attach_waiting(pid) && app.active_attach_timeout().is_none());
    app.attach_jobs[0].deadline = Instant::now();
    app.refresh_targets();
    assert_eq!(app.active_attach_timeout(), Some(pid));
    assert!(!app.running() && app.issue().is_none());
    assert!(!app.attach_timed_out(pid + 1, &path));
    assert!(!app.attach_timed_out(pid, &dir.path().join("Other.exe")));
    app.select(app.targets.iter().position(|t| t.demo).unwrap());
    assert!(app.active_attach_timeout().is_none());
    assert!(app.attach_timed_out(pid, &path));
    let runtime = RuntimeReporter::new().unwrap();
    until(|| {
        app.refresh_targets();
        !app.attach_timed_out(pid, &path)
    });
    assert!(app.active.demo);
    let client = Client::new(0, FrameSource::Sdk).unwrap();
    until(|| {
        app.refresh_targets();
        app.targets.iter().any(|t| t.session.is_some())
    });
    assert!(app.active.demo);
    runtime.finish();
    drop(client);
    until(|| app.host.runtimes().is_empty() && app.host.sessions().is_empty());
    app.attach_timeouts.push((pid, path));
    app.steam.ready = true;
    app.refresh_targets();
    assert!(app.attach_timeouts.is_empty());
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn frozen_graph_and_csv_survive_disconnect() {
    let dir = fixture();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let client = Client::new(60_000, FrameSource::Direct3D11Dll).unwrap();
    until(|| client.request().is_some());
    app.refresh_targets();
    app.set_attached(app.active.id().unwrap(), true);
    app.rate(117_000);
    until(|| client.request() == Some(117_000));
    until(|| {
        client.report(117_000, 16_667, 5_000);
        app.read();
        !app.frames.samples.is_empty()
    });
    app.freeze();
    let mut before = Vec::new();
    app.write_csv(&mut before).unwrap();
    drop(client);
    until(|| app.host.sessions().is_empty());
    app.refresh_targets();
    assert!(app.frozen() && app.active.session.is_none());
    assert!(!app.receiving && !app.applied);
    assert_eq!(app.graph_limits(), (117_000, 60_000));
    assert!(app.active_detail().contains("Disconnected"));
    let mut after = Vec::new();
    app.write_csv(&mut after).unwrap();
    assert_eq!(before, after);
    app.freeze();
    assert!(!app.frozen() && app.frames.samples.is_empty());
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn attach_follows_the_chosen_process_until_another_selection() {
    // The second test process uses the same executable, with a distinct
    // PID and frame rate. Both clients opt in directly through the SDK.
    const CHILD: &str = "BUTTERCAP_TEST_SECOND_CLIENT";
    if env::var_os(CHILD).is_some() {
        let client = Client::new(0, FrameSource::Sdk).unwrap();
        until(|| client.request() == Some(0));
        client.report(0, 20_000, 0);
        let _ = io::stdin().read(&mut [0]);
        return;
    }
    let dir = fixture();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let first = Client::new(0, FrameSource::DxgiProxy).unwrap();
    until(|| first.request() == Some(0));
    app.refresh_targets();
    let path = env::current_exe().unwrap();
    let first_id = app.active.id().unwrap();
    app.set_attached(first_id, true);
    assert_eq!(app.book.launch_mode(&path), LaunchMode::DxgiProxy);
    let mut child = Command::new(&path)
        .args([
            "--ignored",
            "attach_follows_the_chosen_process_until_another_selection",
        ])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    app.follow_attachment(&path, pid);
    app.attach_jobs.push(AttachJob {
        pid,
        path: path.clone(),
        result: None,
        started: Instant::now(),
        deadline: Instant::now() + Duration::from_secs(5),
    });
    until(|| {
        app.refresh_targets();
        app.read();
        assert_ne!(app.active.id(), Some(first_id));
        app.receiving
    });
    assert_eq!(app.active.session.as_ref().unwrap().pid, pid);
    assert_eq!(app.frames.fps, 50.0);
    app.freeze();
    app.clear();
    assert!(!app.frozen() && app.frames.samples.is_empty());
    app.follow_attachment(&path, pid);
    app.select(
        app.targets
            .iter()
            .position(|t| t.id() == Some(first_id))
            .unwrap(),
    );
    app.refresh_targets();
    assert_eq!(app.active.id(), Some(first_id));
    assert!(child.wait().unwrap().success());
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn auto_generation_selects_one_source_and_keeps_manual_control() {
    use crate::smooth_motion::Preference;
    use buttercap_ipc::DriverStatus;
    let dir = fixture();
    let mut model = Controller::new(dir.path().into()).unwrap();
    let client = Client::new(0, FrameSource::Direct3D12Dll).unwrap();
    let publish = |multiplier| {
        client.set_driver_status(Some(DriverStatus {
            api: 12,
            multiplier,
            dynamic: multiplier > 2,
            ..Default::default()
        }))
    };
    publish(0);
    until(|| client.request() == Some(0));
    model.refresh_targets();
    let id = model.active.id().unwrap();
    model.set_attached(id, true);
    model.rate(120_000);
    model.generation.cache.insert(id, Some(Preference::On(1)));
    model.choose_generation(true, 1);
    assert!(model.auto_generation());
    assert!(Book::open(dir.path()).auto_frame_generation(&model.active.path));
    let check = |model: &mut Controller, rate: u32| {
        until(|| {
            model.refresh_generation();
            model.read();
            model.applied && client.request() == Some(rate) && model.graph_limits().0 == rate
        });
    };
    check(&mut model, 60_000);
    assert!(model.generation_label().contains("NVIDIA Smooth Motion"));
    publish(1);
    check(&mut model, 120_000);
    publish(4);
    check(&mut model, 30_000);
    assert!(model.generation_label().contains("NVAPI"));
    // A preference for Direct3D 11 says nothing about this renderer.
    model.generation.cache.insert(id, Some(Preference::On(2)));
    publish(0);
    check(&mut model, 120_000);
    model.choose_generation(false, 3);
    publish(4);
    check(&mut model, 40_000);
    assert!(!model.auto_generation());
    drop(client);
    until(|| model.host.sessions().is_empty());
    model.refresh_generation();
    assert!(model.generation.cache.is_empty());
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn auto_generation_keeps_the_full_rate_for_hooks_that_time_generated_frames() {
    use crate::smooth_motion::Preference;
    use buttercap_ipc::DriverStatus;
    for (source, api) in [
        (FrameSource::DxgiProxy, 12),
        (FrameSource::DxgiInjection, 11),
        (FrameSource::VulkanLayer, 14),
    ] {
        let dir = fixture();
        let mut model = Controller::new(dir.path().into()).unwrap();
        let client = Client::new(0, source).unwrap();
        client.set_driver_status(Some(DriverStatus {
            api,
            multiplier: 2,
            ..Default::default()
        }));
        until(|| client.request() == Some(0));
        model.refresh_targets();
        let id = model.active.id().unwrap();
        model.set_attached(id, true);
        model.rate(120_000);
        let every_renderer = Preference::On(7);
        model.generation.cache.insert(id, Some(every_renderer));
        for (auto, multiplier, rate) in [(false, 3, 40_000), (true, 1, 120_000), (false, 2, 60_000)]
        {
            model.choose_generation(auto, multiplier);
            until(|| {
                model.refresh_generation();
                model.read();
                model.applied && client.request() == Some(rate) && model.graph_limits().0 == rate
            });
            let label = model.generation_label();
            assert!(!label.contains("NVAPI") && !label.contains("Smooth Motion"));
        }
    }
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn frame_generation_uses_reported_factor_once_and_freezes_the_base_request() {
    let dir = fixture();
    let mut model = Controller::new(dir.path().into()).unwrap();
    let client = Client::new(0, FrameSource::Sdk).unwrap();
    until(|| client.request() == Some(0));
    model.refresh_targets();
    model.set_attached(model.active.id().unwrap(), true);
    model.rate(120_000);
    model.save_options(None, 2);
    until(|| client.request() == Some(60_000));
    client.set_frame_multiplier(3);
    until(|| {
        client.report(40_000, 25_000, 10_000);
        model.read();
        client.request() == Some(40_000) && !model.frames.samples.is_empty()
    });
    assert_eq!(model.graph_limits(), (40_000, 0));
    assert_eq!(model.frames.fps, 40.);
    model.freeze();
    client.set_frame_multiplier(1);
    until(|| client.request() == Some(120_000));
    model.read();
    let mut csv = Vec::new();
    model.write_csv(&mut csv).unwrap();
    assert!(
        String::from_utf8(csv)
            .unwrap()
            .lines()
            .skip(1)
            .all(|l| l.contains(",40,0,"))
    );
    assert_eq!(model.multiplier(), 3);
    model.freeze();
    assert_eq!(model.graph_limits(), (120_000, 0));
    client.set_frame_multiplier(0);
    until(|| client.request() == Some(60_000));
    model.read();
    assert_eq!(model.base_request(), 60_000);
    assert_eq!(model.profile().request(), 120_000);
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn foreground_window_can_precede_its_renderer_connection() {
    let dir = fixture();
    let mut app = Controller::new(dir.path().into()).unwrap();
    let saved = dir.path().join("Other game.exe");
    app.book.select_game(&saved).unwrap();
    app.refresh_targets();
    app.select(app.targets.iter().position(|t| t.path == saved).unwrap());
    app.steam.foreground = std::process::id();
    app.refresh_targets();
    assert_eq!(app.active.path, saved);
    let client = Client::new(0, FrameSource::Sdk).unwrap();
    until(|| client.request() == Some(0));
    app.refresh_targets();
    assert_eq!(app.active.session.as_ref().unwrap().pid, std::process::id());
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn foreground_switching_respects_manual_selection_and_disabled_preference() {
    let dir = fixture();
    let mut app = Controller::new(dir.path().into()).unwrap();
    let client = Client::new(0, FrameSource::Sdk).unwrap();
    until(|| client.request() == Some(0));
    app.refresh_targets();
    let pid = std::process::id();
    let demo = app.targets.iter().position(|t| t.demo).unwrap();
    app.select(demo);
    app.settings.follow = false;
    app.steam.foreground = pid;
    app.refresh_targets();
    assert!(app.active.demo);
    app.steam.foreground = 0;
    app.refresh_targets();
    app.settings.follow = true;
    app.steam.foreground = pid;
    app.refresh_targets();
    assert_eq!(app.active.session.as_ref().unwrap().pid, pid);
    app.select(demo);
    app.refresh_targets();
    assert!(app.active.demo);
}

#[test]
fn a_failed_attachment_starts_with_the_reason_and_only_names_the_exe() {
    let game = Path::new(r"C:\Program Files (x86)\Steam\steamapps\common\Hades\x64\Hades.exe");
    let text = |error| attach_failure(&explain_denied(error).to_string(), game);
    let refused = io::Error::from_raw_os_error(5);
    // The injector wraps the Windows error, and its 32-bit helper prints it.
    for error in [
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Could not open the launched game process: {refused}"),
        ),
        io::Error::other(format!("The 32-bit helper failed. {refused}")),
    ] {
        assert_eq!(
            text(error),
            "Windows denied access. The game may be running as administrator.\nCouldn’t attach  ·  Hades.exe"
        );
    }
    let other = "A ButterCap ReShade add-on is present. Use only one limiter.";
    let message = text(io::Error::other(other));
    assert!(message.starts_with(other) && message.ends_with("Hades.exe"));
    assert!(!message.contains("steamapps"));
    assert!(!text(io::Error::from_raw_os_error(50)).contains("administrator"));
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn a_refused_attachment_is_explained_where_the_user_is_looking() {
    let dir = fixture();
    let game = dir.path().join("Game.exe");
    fs::copy(env::current_exe().unwrap(), &game).unwrap();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let refuse = |app: &mut Controller, panel| {
        app.follow_attachment(&game, 42);
        let (sender, result) = mpsc::sync_channel(1);
        app.attach_jobs.push(AttachJob {
            pid: 42,
            path: game.clone(),
            result: Some(result),
            started: Instant::now(),
            deadline: Instant::now() + Duration::from_secs(10),
        });
        app.panel = panel;
        if panel == Panel::Setup {
            app.setup_game();
            assert!(app.running() && app.setup_error.is_none());
        }
        sender.send(Err(io::Error::from_raw_os_error(5))).unwrap();
        app.next_refresh = Instant::now();
        app.tick(false, false);
        assert!(!app.attaching(42) && !app.running());
    };
    let reason = "Windows denied access. The game may be running as administrator.";
    for panel in [Panel::Main, Panel::Running] {
        refuse(&mut app, panel);
        assert!(app.panel == Panel::Main);
        assert!(app.issue().unwrap().starts_with(reason));
    }
    // The dialog covers the notice, and its launch methods have to come back.
    refuse(&mut app, Panel::Setup);
    assert!(app.panel == Panel::Setup);
    assert!(app.setup_error.as_ref().unwrap().starts_with(reason));
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn pending_runtime_launch_accepts_edits_but_prevents_a_duplicate_launch() {
    let dir = fixture();
    let game = dir.path().join("Game.exe");
    fs::copy(env::current_exe().unwrap(), &game).unwrap();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    app.add_game(&game);
    app.choose_mode(LaunchMode::DxgiInjection);
    app.close_panel();
    let (send, result) = mpsc::channel();
    app.launch_jobs.push(LaunchJob {
        path: game.clone(),
        started: Instant::now(),
        result,
    });
    app.tick(false, false);
    assert!(app.running() && app.update_busy() && app.starting(&game));
    app.setup_game();
    assert!(app.launch_game().is_none());
    app.close_panel();
    // A pending result must not block new controller actions.
    app.rate(60_000);
    assert_eq!(app.profile().request(), 60_000);
    send.send(Err(io::Error::other("Connection timed out.")))
        .unwrap();
    app.track_launches();
    assert!(!app.starting(&game));
    assert!(app.issue().unwrap().starts_with("Connection timed out."));
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn a_timed_out_game_can_be_attached_again_but_not_started_twice() {
    let dir = fixture();
    let game = dir.path().join("Game.exe");
    fs::copy(env::current_exe().unwrap(), &game).unwrap();
    let mut child = start_game(&game, "silent");
    let pid = child.id();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let steam = crate::steam::Game {
        id: 7,
        name: "Test game".into(),
        folder: Some(dir.path().to_owned()),
    };
    // Another copy is open. Attach must stay with the one that was picked.
    app.steam
        .found(0, vec![listed(1, &game), listed(pid, &game)], vec![steam]);
    app.book.select_game(&game).unwrap();
    app.follow_attachment(&game, pid);
    app.attach_timeouts.push((pid, game.clone()));
    app.refresh_targets();
    assert_eq!(app.active_attach_timeout(), Some(pid));
    assert_eq!(
        crate::ui::connection_hint(&app),
        Some(crate::ui::ATTACH_TIMEOUT)
    );
    assert_eq!(app.detected().map(|found| found.pid), Some(pid));
    assert!(app.steam_waiting());
    // Its hook can still be loaded, so an update has to wait for it.
    assert!(app.update_busy());

    app.setup_game();
    assert!(app.launch_game().is_none() && app.launches.is_empty());
    let id = app.book.shortcut_id(&game).unwrap();
    let refused = crate::shortcut::resolve(&app.book, dir.path(), &id).unwrap_err();
    assert_eq!(app.setup_error, Some(refused.to_string()));

    // The refusal ends with the game. There is no Vulkan layer in this folder,
    // so the launch itself still fails before it starts anything.
    assert!(child.wait().unwrap().success());
    assert!(app.launch_game().is_none());
    assert_ne!(app.setup_error, Some(refused.to_string()));
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn a_locked_profile_file_is_saved_as_soon_as_possible() {
    let dir = fixture();
    let file = dir.path().join("profiles.json");
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let demo = app.book.demo().to_owned();
    let saved = || Book::open(dir.path()).get(&demo).milli_fps;
    app.rate(90_000);
    app.save();
    assert!(saved() == 90_000 && !app.saving() && app.issue().is_none());

    // A reader that does not share deletion blocks the replacement.
    let lock = || {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&file)
            .unwrap()
    };
    let reader = lock();
    app.rate(75_000);
    app.save();
    assert!(app.saving() && saved() == 90_000);
    let message = app.issue().unwrap();
    assert!(message.contains("in use") && message.contains("Trying again"));
    drop(reader);
    until(|| {
        app.tick(false, false);
        !app.saving()
    });
    assert!(saved() == 75_000 && app.issue().is_none());

    let reader = lock();
    app.rate(60_000);
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        drop(reader);
    });
    drop(app);
    release.join().unwrap();
    assert_eq!(saved(), 60_000);

    // A profile file that could not be read is never replaced or retried.
    fs::write(&file, "{}").unwrap();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    app.rate(45_000);
    app.save();
    assert!(!app.saving() && app.issue().unwrap().contains("kept intact"));
    drop(app);
    assert_eq!(fs::read(&file).unwrap(), b"{}");
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn following_continues_in_every_panel_that_leaves_the_game_alone() {
    let dir = fixture();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let client = Client::new(0, FrameSource::Sdk).unwrap();
    until(|| client.request() == Some(0));
    let pid = std::process::id();
    for (panel, follows) in [
        (Panel::Running, true),
        (Panel::Guide, true),
        (Panel::Settings, true),
        (Panel::Setup, false),
        (Panel::Options, false),
    ] {
        app.panel = Panel::Main;
        app.steam.foreground = 0;
        app.refresh_targets();
        app.select(app.targets.iter().position(|t| t.demo).unwrap());
        app.panel = panel;
        app.steam.foreground = pid;
        app.refresh_targets();
        assert_eq!(!app.active.demo, follows);
    }
    // The same applies while another attachment waits for its first frame.
    let other = dir.path().join("Other.exe");
    app.panel = Panel::Running;
    app.follow_attachment(&other, pid + 1);
    app.attach_timeouts.push((pid + 1, other.clone()));
    app.steam.foreground = 0;
    app.refresh_targets();
    assert_eq!(app.active.path, other);
    app.steam.foreground = pid;
    app.refresh_targets();
    assert_eq!(app.active.session.as_ref().unwrap().pid, pid);
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn a_focus_change_during_an_attachment_is_followed_once_it_ends() {
    let dir = fixture();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let client = Client::new(0, FrameSource::Sdk).unwrap();
    until(|| client.request() == Some(0));
    let pid = std::process::id();
    let other = dir.path().join("Other.exe");
    app.follow_attachment(&other, pid + 1);
    app.attach_jobs.push(AttachJob {
        pid: pid + 1,
        path: other.clone(),
        result: None,
        started: Instant::now(),
        deadline: Instant::now() + Duration::from_secs(60),
    });
    app.steam.foreground = pid;
    app.refresh_targets();
    assert_eq!(app.active.path, other);
    app.attach_jobs[0].deadline = Instant::now();
    app.refresh_targets();
    assert!(app.attach_timed_out(pid + 1, &other));
    assert_eq!(app.active.session.as_ref().unwrap().pid, pid);
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn a_detected_game_stays_selected_when_follow_is_turned_off() {
    let dir = fixture();
    let game = dir.path().join("Game.exe");
    let other = dir.path().join("Other.exe");
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    app.steam.found(42, vec![listed(42, &game)], vec![]);
    app.refresh_targets();
    assert!(app.active.path == game && app.detected().is_some());
    app.settings.follow = false;
    app.steam
        .found(43, vec![listed(42, &game), listed(43, &other)], vec![]);
    app.refresh_targets();
    assert!(app.active.path == game && app.detected().is_some());
    // With Follow off, other games are no longer suggested.
    assert!(!app.targets.iter().any(|t| t.path == other));
    app.steam.found(0, vec![], vec![]);
    app.refresh_targets();
    assert!(app.active.demo);
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn game_setup_returns_to_the_launch_methods_when_the_game_closes() {
    let dir = fixture();
    let path = env::current_exe().unwrap();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    app.book.select_game(&path).unwrap();
    app.book
        .set_launch_mode(&path, LaunchMode::DxgiProxy)
        .unwrap();
    let refresh = |app: &mut Controller| {
        app.next_refresh = Instant::now();
        app.tick(false, false);
    };
    for panel in [Panel::Setup, Panel::Options] {
        let client = Client::new(0, FrameSource::DxgiProxy).unwrap();
        until(|| client.request() == Some(0));
        app.refresh_targets();
        app.select(app.targets.iter().position(|t| t.path == path).unwrap());
        app.setup_game();
        if panel == Panel::Options {
            app.open_options();
        }
        refresh(&mut app);
        assert!(app.running() && app.setup_error.is_none());
        drop(client);
        until(|| {
            refresh(&mut app);
            !app.running()
        });
        // The proxy check is skipped for a running game. It fails in this
        // folder, so its message shows that the page was put together again.
        assert!(app.panel == panel && app.active.path == path);
        assert_eq!(app.setup_error.is_some(), panel == Panel::Setup);
        app.close_panel();
    }
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn nonblocking_frames_explain_a_quiet_session_and_never_hide_a_live_one() {
    let dir = fixture();
    let pid = std::process::id();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let runtime = RuntimeReporter::new().unwrap();
    let client = Client::new(0, FrameSource::DxgiInjection).unwrap();
    let reported = |app: &mut Controller, status| {
        until(|| {
            app.refresh_targets();
            app.host.runtimes().iter().any(|r| r.status == status)
        });
        app.refresh_targets();
        app.read();
    };
    let live = |app: &mut Controller| {
        until(|| {
            client.report(0, 16_667, 0);
            app.refresh_targets();
            app.read();
            // The first report after a pause can have no usable interval.
            app.receiving && !app.frames.samples.is_empty()
        });
    };
    live(&mut app);
    runtime.set(RuntimeStatus::NonBlocking);
    until(|| {
        client.report(0, 16_667, 0);
        app.host
            .runtimes()
            .iter()
            .any(|r| r.status == RuntimeStatus::NonBlocking)
    });
    live(&mut app);
    assert!(app.active_runtime().is_none() && !app.frames.samples.is_empty());

    until(|| {
        app.refresh_targets();
        app.read();
        !app.receiving
    });
    assert_eq!(
        app.active_runtime(),
        Some((pid, RuntimeStatus::NonBlocking))
    );
    // The old frame rate no longer describes the game. Its renderer still does.
    assert!(app.frames.samples.is_empty());
    assert!(app.active_detail().contains("DXGI injection"));
    assert_eq!(app.mode(), LaunchMode::DxgiInjection);
    let session = app.active.session.clone().unwrap();
    session.set_attached(false);
    assert!(app.active_runtime().is_none());
    session.set_attached(true);

    // Any other startup status is out of date once a session has opened.
    reported(&mut app, RuntimeStatus::NonBlocking);
    assert!(app.active_runtime().is_some());
    runtime.set(RuntimeStatus::WaitingForFrames);
    reported(&mut app, RuntimeStatus::WaitingForFrames);
    assert!(app.active_runtime().is_none());
    runtime.set(RuntimeStatus::NonBlocking);
    reported(&mut app, RuntimeStatus::NonBlocking);
    live(&mut app);
    assert!(app.active_runtime().is_none() && !app.frames.samples.is_empty());
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn a_connected_game_without_a_profile_is_saved_with_the_runtime_hook() {
    let dir = fixture();
    let path = env::current_exe().unwrap();
    let pid = std::process::id();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    let _runtime = RuntimeReporter::new().unwrap();
    until(|| {
        app.refresh_targets();
        app.runtime_status(pid, &path).is_some()
    });
    // Forget profile leaves the game connected. The next edit saves it again.
    app.select_runtime(pid, &path);
    assert!(!app.has_profile(&path));
    app.rate(60_000);
    assert_eq!(app.book.launch_mode(&path), LaunchMode::DxgiInjection);

    // It is already running, so it can be chosen again but not launched.
    app.setup_game();
    assert!(app.launch_game().is_none() && app.launches.is_empty());
    let refused = app.setup_error.as_ref().unwrap();
    assert!(refused.starts_with("Already connected"));
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn the_exit_notice_knows_whether_the_game_ever_connected() {
    let dir = fixture();
    let path = env::current_exe().unwrap();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    app.book.select_game(&path).unwrap();
    app.refresh_targets();
    app.select(app.targets.iter().position(|t| t.path == path).unwrap());
    for (role, notice) in [
        ("silent", "No DXGI frames received."),
        ("connected", "ButterCap connected, but the game closed"),
    ] {
        let child = start_game(&path, role);
        let pid = child.id();
        app.launches.push(Launch {
            path: path.clone(),
            child,
            mode: LaunchMode::DxgiProxy,
            request: 0,
            started: Instant::now(),
            reported: false,
            connected: false,
        });
        if role == "connected" {
            until(|| app.host.runtimes().iter().any(|r| r.pid == pid));
        }
        app.track_launches();
        assert_eq!(app.launches.len(), 1);
        drop(app.launches[0].child.stdin.take());
        until(|| {
            app.track_launches();
            app.launches.is_empty()
        });
        assert!(app.issue().unwrap().starts_with(notice));
    }
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn an_attachment_ends_with_its_game() {
    let dir = fixture();
    let game = dir.path().join("Game.exe");
    fs::copy(env::current_exe().unwrap(), &game).unwrap();
    let mut child = start_game(&game, "silent");
    let pid = child.id();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    app.book.select_game(&game).unwrap();
    app.follow_attachment(&game, pid);
    app.attach_jobs.push(AttachJob {
        pid,
        path: game.clone(),
        result: None,
        started: Instant::now(),
        deadline: Instant::now() + Duration::from_secs(60),
    });
    // Its window can be missing for a moment while the display mode changes.
    app.steam.found(0, vec![], vec![]);
    app.refresh_targets();
    assert!(app.attaching(pid) && app.issue().is_none());
    assert!(child.wait().unwrap().success());
    app.refresh_targets();
    assert!(!app.attaching(pid) && !app.running());
    assert!(app.active_attach_timeout().is_none());
    assert_eq!(
        app.issue().as_deref(),
        Some("The game closed before it connected.")
    );
}

#[test]
#[ignore = "Requires the local ButterCap endpoint to be free"]
fn a_game_that_connects_on_its_own_replaces_orbit() {
    let dir = fixture();
    let path = env::current_exe().unwrap();
    let pid = std::process::id();
    let mut app = Controller::new(dir.path().to_owned()).unwrap();
    for picked in [false, true] {
        let runtime = RuntimeReporter::new().unwrap();
        until(|| {
            app.refresh_targets();
            app.runtime_status(pid, &path).is_some()
        });
        if picked {
            app.select_runtime(pid, &path);
            app.select(app.targets.iter().position(|t| t.demo).unwrap());
        }
        assert!(app.active.demo);
        let client = Client::new(0, FrameSource::DxgiProxy).unwrap();
        until(|| {
            app.refresh_targets();
            app.targets.iter().any(|t| t.session.is_some())
        });
        // An explicit choice of Orbit wins over a game attached before it.
        assert_eq!(app.active.demo, picked);
        drop((runtime, client));
        until(|| app.host.runtimes().is_empty() && app.host.sessions().is_empty());
        app.refresh_targets();
        app.select(app.targets.iter().position(|t| t.demo).unwrap());
    }
}
