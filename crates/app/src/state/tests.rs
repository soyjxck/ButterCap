use super::*;
use buttercap_ipc::Client;
use std::{
    env,
    io::Read,
    process::{Command, Stdio},
};

fn fixture() -> tempfile::TempDir {
    tempfile::tempdir_in(env::current_exe().unwrap().parent().unwrap()).unwrap()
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
    let client = Client::new(0, FrameSource::DxgiInjection).unwrap();
    let publish = |api, multiplier| {
        client.set_driver_status(Some(DriverStatus {
            api,
            multiplier,
            dynamic: multiplier > 2,
            ..Default::default()
        }))
    };
    publish(12, 0);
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
    publish(12, 4);
    check(&mut model, 30_000);
    assert!(model.generation_label().contains("NVAPI"));
    publish(12, 1);
    check(&mut model, 120_000);
    publish(11, 0);
    until(|| model.active.session.as_ref().unwrap().renderer_api() == Some(11));
    check(&mut model, 120_000);
    model.choose_generation(false, 3);
    publish(12, 4);
    check(&mut model, 40_000);
    assert!(!model.auto_generation());
    drop(client);
    until(|| model.host.sessions().is_empty());
    model.refresh_generation();
    assert!(model.generation.cache.is_empty());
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
