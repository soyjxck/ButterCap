//! Opt-in end-to-end checks. The portable build omits this entire module.
//! cargo xtask desktop runs a separate copy in a new disposable directory.
use crate::state::{Controller, Panel};
use crate::theme::Theme;
use buttercap_controller::{Book, LaunchMode};
use buttercap_ipc::FrameSource;
use eframe::egui::{Context, Event, ViewportCommand as Window, vec2};
use std::{
    env, fs,
    io::Write,
    path::Path,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::Gdi::*,
    Storage::Xps::PrintWindow,
    UI::WindowsAndMessaging::*,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Idle,
    Settings,
    Advanced,
    Guide,
    Setup,
    GameOption,
    Game,
    AutoGeneration,
    ManualGeneration,
    Integrated,
    DirectX,
    Orbit,
    Frozen,
    Fractional,
    Released,
    SwitchRenderer,
    OpenGL,
    GlLive,
    Finish,
    Done,
}

pub struct Run {
    stage: Stage,
    since: Instant,
    capturing: bool,
    last_report: u64,
    renderer: Option<u32>,
    directx: Option<u32>,
    file: fs::File,
}

impl Run {
    pub fn start() -> Option<Self> {
        let dir = env::current_exe().ok()?.parent()?.to_owned();
        if env::args_os().nth(1)? != "--verify"
            || !dir.file_name()?.to_str()?.starts_with("desktop-")
            || dir.parent()?.file_name()? != "verification"
            || dir.parent()?.parent()?.file_name()? != "artifacts"
        {
            return None;
        }
        let file = fs::File::create_new(dir.join("report.txt")).ok()?;
        Some(Self {
            stage: Stage::Idle,
            since: Instant::now(),
            capturing: false,
            last_report: 0,
            renderer: None,
            directx: None,
            file,
        })
    }

    pub fn tick(&mut self, ctx: &Context, model: &mut Controller, owner: HWND) {
        if self.stage == Stage::Done {
            ctx.send_viewport_cmd(Window::Close);
            return;
        }
        let secs = self.since.elapsed().as_secs();
        if secs > 0 && secs.is_multiple_of(3) && secs != self.last_report {
            self.last_report = secs;
            writeln!(
                self.file,
                "Waiting for {:?}  {secs} s  {}  {} intervals  applied {}  session {:?}",
                self.stage,
                model.active.title(),
                model.frames.samples.len(),
                model.applied,
                model.active.id()
            )
            .unwrap();
        }
        if secs > 17 {
            let _ = writeln!(
                self.file,
                "FAIL {:?}, target {}, receiving {}, samples {}, issue {:?}",
                self.stage,
                model.active.title(),
                model.receiving,
                model.frames.samples.len(),
                model.issue()
            );
            ctx.send_viewport_cmd(Window::Close);
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(60));
        let n = model.frames.samples.len();
        if self.capturing {
            let Some(shot) = ctx.input(|i| {
                i.events.iter().find_map(|event| {
                    if let Event::Screenshot { image, .. } = event {
                        Some(image.clone())
                    } else {
                        None
                    }
                })
            }) else {
                return;
            };
            let data: Vec<_> = shot
                .pixels
                .iter()
                .flat_map(|pixel| pixel.to_array())
                .collect();
            image::save_buffer(
                model.folder.join(format!("{:?}.png", self.stage)),
                &data,
                shot.width() as u32,
                shot.height() as u32,
                image::ColorType::Rgba8,
            )
            .unwrap();
            writeln!(
                self.file,
                "{:?}  {}  {} samples  {:.2} FPS  {:.3} ms wait",
                self.stage,
                model.active.title(),
                n,
                model.frames.fps,
                model.frames.mean_wait_ms
            )
            .unwrap();
            self.capturing = false;
            self.since = Instant::now();
            self.last_report = 0;
            self.stage = match self.stage {
                Stage::Idle => {
                    model.panel = Panel::Settings;
                    Stage::Settings
                }
                Stage::Settings => {
                    model.panel = Panel::Guide;
                    Stage::Guide
                }
                Stage::Guide => {
                    model.close_panel();
                    model.add_game(&model.folder.join("game/LocalGraphicsTest.exe"));
                    assert!(!model.profile().enabled);
                    assert_eq!(model.setup.as_ref().unwrap().bits(), 64);
                    assert!(model.setup_error.is_none() && !model.running());
                    Stage::Setup
                }
                Stage::Setup => {
                    model.open_options();
                    assert!(!model.auto_generation());
                    model.choose_generation(false, 2);
                    Stage::Advanced
                }
                Stage::Advanced => {
                    use buttercap_controller::AddonStatus;
                    assert_eq!(model.addon.as_ref().unwrap().status(), AddonStatus::Ready);
                    model.change_addon();
                    assert_eq!(
                        model.addon.as_ref().unwrap().status(),
                        AddonStatus::Installed
                    );
                    model.change_addon();
                    assert_eq!(model.addon.as_ref().unwrap().status(), AddonStatus::Ready);
                    assert_eq!(model.manual_multiplier(), 2);
                    model.choose_generation(false, 1);
                    model.setup_game();
                    model.choose_mode(LaunchMode::GodotLimit);
                    model.rate(30_000);
                    Stage::GameOption
                }
                Stage::GameOption => {
                    assert_eq!(model.mode(), LaunchMode::GodotLimit);
                    assert!(!model.running());
                    model.choose_mode(LaunchMode::Vulkan);
                    self.renderer = Some(
                        model
                            .launch_game()
                            .expect("Failed to launch our Vulkan renderer"),
                    );
                    assert!(model.launch_game().is_none());
                    assert!(model.panel == Panel::Main && model.running());
                    Stage::Game
                }
                Stage::Game => {
                    assert_eq!(
                        model.active.session.as_ref().unwrap().source,
                        FrameSource::VulkanLayer
                    );
                    assert!(
                        (22.5..31.3).contains(&model.frames.fps) && model.frames.mean_wait_ms > 0.
                    );
                    model.open_options();
                    model.choose_generation(true, 1);
                    Stage::AutoGeneration
                }
                Stage::AutoGeneration => {
                    assert!(model.auto_generation() && model.setup_error.is_none());
                    let saved = Book::open(&model.folder);
                    assert!(saved.auto_frame_generation(&model.active.path));
                    assert_eq!(saved.multiplier(&model.active.path), 1);
                    // The fixture has no SDK factor. Check the session's actual
                    // automatic selection without assuming a driver profile.
                    let reading = model.active.session.as_ref().unwrap().read(30_000);
                    assert_eq!(reading.automatic_multiplier, Some(model.multiplier()));
                    assert_eq!(model.profile().request(), 30_000);
                    model.choose_generation(false, 2);
                    assert!(model.setup_error.is_none());
                    model.close_panel();
                    Stage::ManualGeneration
                }
                Stage::ManualGeneration => {
                    assert!(!model.auto_generation());
                    let saved = Book::open(&model.folder);
                    assert!(!saved.auto_frame_generation(&model.active.path));
                    assert_eq!(saved.multiplier(&model.active.path), 2);
                    assert_eq!(model.profile().request(), 30_000);
                    assert_eq!(model.base_request(), 15_000);
                    let reading = model.active.session.as_ref().unwrap().read(30_000);
                    assert_eq!(reading.automatic_multiplier, None);
                    // The fixture renders base frames only. Use the same
                    // tolerance as the initial 30 FPS run at half the rate.
                    assert!(
                        (22.5..31.3).contains(&(2. * model.frames.fps))
                            && model.frames.mean_wait_ms > 0.
                    );
                    close_owned(self.renderer.unwrap(), "LocalGraphicsTest");
                    model.add_game(&model.folder.join("dx/DirectXGame.exe"));
                    assert!(!model.auto_generation());
                    assert_eq!(model.manual_multiplier(), 1);
                    model.choose_mode(LaunchMode::Integrated);
                    model.rate(30_000);
                    assert!(!model.running() && model.setup_error.is_none());
                    Stage::Integrated
                }
                Stage::Integrated => {
                    self.directx = Some(
                        model
                            .launch_game()
                            .expect("The integrated D3D12 renderer must launch"),
                    );
                    Stage::DirectX
                }
                Stage::DirectX => {
                    assert_eq!(
                        model.active.session.as_ref().unwrap().source,
                        FrameSource::Direct3D12Dll
                    );
                    assert!(
                        (22.5..31.3).contains(&model.frames.fps) && model.frames.mean_wait_ms > 0.
                    );
                    close_owned(self.directx.unwrap(), "LocalGraphicsTest");
                    assert!(!model.orbit_gl());
                    model.toggle_demo(owner);
                    Stage::Orbit
                }
                Stage::Orbit => {
                    assert_eq!(
                        model.active.session.as_ref().unwrap().source,
                        FrameSource::Direct3D11Dll
                    );
                    assert!(model.active.demo && model.profile().request() == 117_000);
                    assert!(n > 60 && model.frames.fps <= 121.68 && model.frames.mean_wait_ms > 0.);
                    save_orbit(
                        model.demo.as_ref().unwrap().id(),
                        &model.folder.join("OrbitWindow.png"),
                    );
                    model.freeze();
                    assert!(model.frozen());
                    let mut csv = fs::File::create(model.folder.join("Orbit.csv")).unwrap();
                    model.write_csv(&mut csv).unwrap();
                    model.theme = Theme::Dark;
                    model.theme.apply(ctx);
                    ctx.send_viewport_cmd(Window::InnerSize(vec2(684., 598.)));
                    Stage::Frozen
                }
                Stage::Frozen => {
                    model.freeze();
                    model.theme = Theme::Light;
                    model.theme.apply(ctx);
                    ctx.send_viewport_cmd(Window::InnerSize(vec2(794., 700.)));
                    model.edit = "59.94".into();
                    model.commit_edit(true);
                    assert_eq!(model.profile().request(), 59_940);
                    Stage::Fractional
                }
                Stage::Fractional => {
                    assert!((43.0..62.4).contains(&model.frames.fps));
                    model.theme = Theme::ButterYellow;
                    model.theme.apply(ctx);
                    model.set(buttercap_controller::Profile {
                        enabled: false,
                        ..model.profile()
                    });
                    Stage::Released
                }
                Stage::Released => {
                    assert!(!model.profile().enabled && model.active.ceiling() == 144_000);
                    model.toggle_demo(owner);
                    Stage::SwitchRenderer
                }
                Stage::OpenGL => {
                    assert_eq!(
                        model.active.session.as_ref().unwrap().source,
                        FrameSource::OpenGlDll
                    );
                    assert_eq!(model.active.ceiling(), 144_000);
                    assert!(
                        (22.5..31.3).contains(&model.frames.fps) && model.frames.mean_wait_ms > 0.
                    );
                    save_orbit(
                        model.demo.as_ref().unwrap().id(),
                        &model.folder.join("OpenGLWindow.png"),
                    );
                    model.rate(59_940);
                    Stage::GlLive
                }
                Stage::GlLive => {
                    assert!(model.active.demo && model.orbit_gl());
                    assert_eq!(
                        model.active.session.as_ref().unwrap().source,
                        FrameSource::OpenGlDll
                    );
                    assert!((43.0..62.4).contains(&model.frames.fps));
                    model.set(buttercap_controller::Profile {
                        enabled: false,
                        ..model.profile()
                    });
                    model.toggle_demo(owner);
                    Stage::Finish
                }
                Stage::SwitchRenderer | Stage::Finish | Stage::Done => unreachable!(),
            };
            return;
        }
        if self.since.elapsed() < Duration::from_millis(280) {
            return;
        }
        let ready = match self.stage {
            Stage::Idle
            | Stage::Settings
            | Stage::Guide
            | Stage::Setup
            | Stage::Advanced
            | Stage::GameOption
            | Stage::Integrated => true,
            Stage::DirectX => {
                model.applied
                    && model.receiving
                    && n > 36
                    && model
                        .active
                        .session
                        .as_ref()
                        .is_some_and(|s| Some(s.pid) == self.directx)
            }
            Stage::Game | Stage::AutoGeneration | Stage::ManualGeneration => {
                // Auto checks the live policy on fresh telemetry. Reserve the
                // fixture's nine-second lifetime for both pacing measurements.
                let ready = match self.stage {
                    Stage::AutoGeneration => n > 0,
                    _ => n > 36,
                };
                model.applied
                    && model.receiving
                    && !model.active.demo
                    && ready
                    && model
                        .active
                        .session
                        .as_ref()
                        .is_some_and(|s| Some(s.pid) == self.renderer)
            }
            Stage::Orbit => {
                model.applied
                    && model.receiving
                    && model.active.demo
                    && n > 0
                    && self.since.elapsed().as_secs_f32() > 10.8
            }
            Stage::Frozen => model.frozen() && ctx.content_rect().width() < 700.,
            Stage::Fractional | Stage::Released => model.receiving && model.applied && n > 49,
            Stage::SwitchRenderer => {
                if model.demo.is_none() && model.active.session.is_none() {
                    model.set_orbit_gl(true);
                    model.rate(30_000);
                    model.toggle_demo(owner);
                    self.stage = Stage::OpenGL;
                    self.since = Instant::now();
                }
                false
            }
            Stage::OpenGL | Stage::GlLive => {
                model.active.demo && model.applied && model.receiving && n > 49
            }
            Stage::Done => false,
            Stage::Finish => {
                if model.demo.is_none()
                    && !model.saving()
                    && model.launch_finished(self.renderer.unwrap())
                    && model.launch_finished(self.directx.unwrap())
                {
                    writeln!(self.file, "PASS").unwrap();
                    self.stage = Stage::Done;
                    ctx.send_viewport_cmd(Window::Close);
                }
                false
            }
        };
        if ready {
            ctx.send_viewport_cmd(Window::Screenshot(Default::default()));
            self.capturing = true;
        }
    }
}

fn child_window(pid: u32, class: &str) -> HWND {
    struct Search<'a> {
        pid: u32,
        class: &'a str,
        found: HWND,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
        // SAFETY: EnumWindows is synchronous. The search remains alive on this stack.
        unsafe {
            let search = &mut *(data as *mut Search<'_>);
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, &mut pid);
            if pid != search.pid {
                return 1;
            }
            let mut name = [0u16; 64];
            let len = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32);
            if name[..len as usize]
                .iter()
                .copied()
                .eq(search.class.encode_utf16())
            {
                search.found = window;
                return 0;
            }
        }
        1
    }
    let mut search = Search {
        pid,
        class,
        found: std::ptr::null_mut(),
    };
    // SAFETY: The callback holds the only reference during enumeration.
    unsafe {
        EnumWindows(Some(visit), std::ptr::addr_of_mut!(search) as LPARAM);
    }
    assert!(!search.found.is_null(), "Missing test window {class}");
    search.found
}
fn close_owned(pid: u32, class: &str) {
    let window = child_window(pid, class);
    // SAFETY: Route the message only to the specified child and window class.
    unsafe {
        PostMessageW(window, WM_CLOSE, 0, 0);
    }
}
fn save_orbit(pid: u32, path: &Path) {
    let window = child_window(pid, "ButterCap.Motion");
    // SAFETY: Capture only our Orbit child, never the desktop or another app.
    // Read the DIB before restoring the original bitmap and freeing all GDI objects.
    unsafe {
        let mut bounds = RECT::default();
        assert_ne!(GetClientRect(window, &mut bounds), 0);
        let (w, h) = (bounds.right, bounds.bottom);
        assert!(w > 0 && h > 0 && w <= 4096 && h <= 4096);
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let mut bits = std::ptr::null_mut();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let bitmap = CreateDIBSection(
            dc,
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        assert!(!bitmap.is_null() && !bits.is_null());
        let old = SelectObject(dc, bitmap);
        let ok = PrintWindow(window, dc, 3);
        GdiFlush();
        let mut pixels =
            std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize).to_vec();
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        assert_ne!(ok, 0);
        for p in pixels.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            p[3] = 255;
        }
        image::save_buffer(path, &pixels, w as u32, h as u32, image::ColorType::Rgba8).unwrap();
    }
}
