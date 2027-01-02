//! Opt-in end-to-end checks. The portable build omits this entire module.
//! cargo xtask desktop runs a separate copy in a new disposable directory.
use crate::state::{Controller, Panel};
use anyhow::{Context as _, Result, ensure};
use appearance::Theme;
use buttercap_controller::{Book, LaunchMode};
use buttercap_ipc::{FrameSource, Session};
use gpui::{Context, Window, px, size};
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
    Picker,
    Running,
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
    Dark,
    Light,
    Frozen,
    Fractional,
    Released,
    SwitchRenderer,
    OpenGL,
    GlLive,
    GlLight,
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
    pub fn requested(dir: &Path) -> bool {
        env::args_os().nth(1).as_deref() == Some("--verify".as_ref())
            && dir
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("desktop-"))
            && dir
                .parent()
                .is_some_and(|parent| parent.ends_with("artifacts/verification"))
    }

    pub fn start() -> Option<Self> {
        let dir = env::current_exe().ok()?.parent()?.to_owned();
        if !Self::requested(&dir) {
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

    pub fn tick(
        &mut self,
        window: &mut Window,
        cx: &mut Context<crate::ui::Desktop>,
        model: &mut Controller,
        owner: HWND,
    ) {
        // Do not put names of running programs from this PC in verification captures.
        if self.stage == Stage::Running {
            model.running_games.clear();
        }
        if let Err(err) = self.advance(window, model, owner) {
            let _ = writeln!(
                self.file,
                "FAIL {:?} ({:?}), target {}, receiving {}, samples {}, issue {:?}: {err:#}",
                self.stage,
                model.theme,
                model.active.title(),
                model.receiving,
                model.frames.samples.len(),
                model.issue()
            );
            self.stage = Stage::Done;
        }
        if self.stage == Stage::Done {
            cx.quit();
        } else {
            cx.notify();
        }
    }

    fn advance(&mut self, window: &mut Window, model: &mut Controller, owner: HWND) -> Result<()> {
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
            )?;
        }
        ensure!(secs <= 17, "Timed out after {secs} seconds");
        let n = model.frames.samples.len();
        if self.capturing {
            let panel = match self.stage {
                Stage::Picker => {
                    ensure!(model.picker.is_some(), "File picker closed unexpectedly");
                    Some(Panel::Main)
                }
                Stage::Running => Some(Panel::Running),
                Stage::Settings => Some(Panel::Settings),
                Stage::Guide => Some(Panel::Guide),
                Stage::Setup => Some(Panel::Setup),
                Stage::Advanced => Some(Panel::Options),
                _ => None,
            };
            let mut name = format!("{:?}", self.stage);
            if let Some(panel) = panel {
                ensure!(
                    model.panel == panel,
                    "{name} expected panel {panel:?}, found {:?}",
                    model.panel
                );
                match model.theme {
                    Theme::ButterYellow => {}
                    Theme::Dark => name.push_str("Dark"),
                    Theme::Light => name.push_str("Light"),
                }
            }
            let shot = window
                .render_to_image()
                .context("Capturing the GPUI scene")?;
            let dimensions = shot.size();
            save_bgra(
                &model.folder.join(format!("{name}.png")),
                shot.into_bytes(),
                dimensions.width.into(),
                dimensions.height.into(),
            )?;
            writeln!(
                self.file,
                "{name}  {}  {} samples  {:.2} FPS  {:.3} ms wait",
                model.active.title(),
                n,
                model.frames.fps,
                model.frames.mean_wait_ms
            )?;
            self.capturing = false;
            self.since = Instant::now();
            self.last_report = 0;
            // Keep the same dialog open across the live appearance changes.
            if panel.is_some() {
                let next = match model.theme {
                    Theme::ButterYellow => Theme::Dark,
                    Theme::Dark => Theme::Light,
                    Theme::Light => Theme::ButterYellow,
                };
                model.set_theme(next);
                ensure!(model.theme == next);
                if next != Theme::ButterYellow {
                    return Ok(());
                }
            }

            self.stage = match self.stage {
                Stage::Idle => {
                    ensure!(model.theme == Theme::ButterYellow);
                    ensure!(model.active.demo && model.profile().request() == 117_000);
                    // Select the same 60 FPS preset shown in the public Orbit walkthrough.
                    model.rate(60_000);
                    model.choose_game_in(Some(&model.folder.join("game")));
                    Stage::Picker
                }
                Stage::Picker => {
                    model.picker = None;
                    model.panel = Panel::Running;
                    model.running_games.clear();
                    Stage::Running
                }
                Stage::Running => {
                    model.close_panel();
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
                    ensure!(!model.profile().enabled);
                    ensure!(model.setup.as_ref().context("Missing game setup")?.bits() == 64);
                    ensure!(model.setup_error.is_none() && !model.running());
                    Stage::Setup
                }
                Stage::Setup => {
                    model.open_options();
                    ensure!(!model.auto_generation());
                    model.choose_generation(false, 2);
                    Stage::Advanced
                }
                Stage::Advanced => {
                    use buttercap_controller::AddonStatus;
                    ensure!(
                        model.addon.as_ref().context("Missing add-on")?.status()
                            == AddonStatus::Ready
                    );
                    model.change_addon();
                    ensure!(
                        model.addon.as_ref().context("Missing add-on")?.status()
                            == AddonStatus::Installed
                    );
                    model.change_addon();
                    ensure!(
                        model.addon.as_ref().context("Missing add-on")?.status()
                            == AddonStatus::Ready
                    );
                    ensure!(model.manual_multiplier() == 2);
                    model.choose_generation(false, 1);
                    model.setup_game();
                    model.choose_mode(LaunchMode::GodotLimit);
                    model.rate(30_000);
                    Stage::GameOption
                }
                Stage::GameOption => {
                    ensure!(model.mode() == LaunchMode::GodotLimit);
                    ensure!(!model.running());
                    model.choose_mode(LaunchMode::Vulkan);
                    self.renderer = Some(
                        model
                            .launch_fixture()
                            .context("Failed to launch our Vulkan renderer")?,
                    );
                    ensure!(model.launch_game().is_none());
                    ensure!(model.panel == Panel::Main && model.running());
                    Stage::Game
                }
                Stage::Game => {
                    ensure!(session(model)?.source == FrameSource::VulkanLayer);
                    ensure!(
                        (22.5..31.3).contains(&model.frames.fps) && model.frames.mean_wait_ms > 0.
                    );
                    model.open_options();
                    model.choose_generation(true, 1);
                    Stage::AutoGeneration
                }
                Stage::AutoGeneration => {
                    ensure!(model.auto_generation() && model.setup_error.is_none());
                    let saved = Book::open(&model.folder);
                    ensure!(saved.auto_frame_generation(&model.active.path));
                    ensure!(saved.multiplier(&model.active.path) == 1);
                    // The fixture has no SDK factor. Check the session's actual
                    // automatic selection without assuming a driver profile.
                    let reading = session(model)?.read(30_000);
                    ensure!(reading.automatic_multiplier == Some(model.multiplier()));
                    ensure!(model.profile().request() == 30_000);
                    model.choose_generation(false, 2);
                    ensure!(model.setup_error.is_none());
                    model.close_panel();
                    Stage::ManualGeneration
                }
                Stage::ManualGeneration => {
                    ensure!(!model.auto_generation());
                    let saved = Book::open(&model.folder);
                    ensure!(!saved.auto_frame_generation(&model.active.path));
                    ensure!(saved.multiplier(&model.active.path) == 2);
                    ensure!(model.profile().request() == 30_000);
                    ensure!(model.base_request() == 15_000);
                    let reading = session(model)?.read(30_000);
                    ensure!(reading.automatic_multiplier.is_none());
                    // The fixture renders base frames only. Use the same
                    // tolerance as the initial 30 FPS run at half the rate.
                    ensure!(
                        (22.5..31.3).contains(&(2. * model.frames.fps))
                            && model.frames.mean_wait_ms > 0.
                    );
                    close_owned(
                        self.renderer.context("Missing Vulkan PID")?,
                        "LocalGraphicsTest",
                    )?;
                    model.add_game(&model.folder.join("dx/DirectXGame.exe"));
                    ensure!(!model.auto_generation());
                    ensure!(model.manual_multiplier() == 1);
                    model.choose_mode(LaunchMode::Integrated);
                    model.rate(30_000);
                    ensure!(!model.running() && model.setup_error.is_none());
                    Stage::Integrated
                }
                Stage::Integrated => {
                    self.directx = Some(
                        model
                            .launch_fixture()
                            .context("The integrated D3D12 renderer must launch")?,
                    );
                    Stage::DirectX
                }
                Stage::DirectX => {
                    ensure!(session(model)?.source == FrameSource::Direct3D12Dll);
                    ensure!(
                        (22.5..31.3).contains(&model.frames.fps) && model.frames.mean_wait_ms > 0.
                    );
                    close_owned(
                        self.directx.context("Missing DirectX PID")?,
                        "LocalGraphicsTest",
                    )?;
                    ensure!(!model.orbit_gl());
                    model.toggle_demo(owner);
                    Stage::Orbit
                }
                Stage::Orbit => {
                    ensure!(session(model)?.source == FrameSource::Direct3D11Dll);
                    ensure!(model.active.demo && model.profile().request() == 60_000);
                    ensure!(n > 60 && model.frames.fps <= 62.4 && model.frames.mean_wait_ms > 0.);
                    save_orbit(model, "OrbitWindow.png", Theme::ButterYellow)?;
                    model.set_theme(Theme::Dark);
                    Stage::Dark
                }
                Stage::Dark => {
                    save_orbit(model, "OrbitWindowDark.png", Theme::Dark)?;
                    model.set_theme(Theme::Light);
                    Stage::Light
                }
                Stage::Light => {
                    save_orbit(model, "OrbitWindowLight.png", Theme::Light)?;
                    model.freeze();
                    ensure!(model.frozen());
                    let mut csv = fs::File::create(model.folder.join("Orbit.csv"))?;
                    model.write_csv(&mut csv)?;
                    model.set_theme(Theme::Dark);
                    let [w, h] = crate::MIN_SIZE;
                    window.resize(size(px(w), px(h)));
                    Stage::Frozen
                }
                Stage::Frozen => {
                    model.freeze();
                    model.set_theme(Theme::Light);
                    let [w, h] = crate::WINDOW_SIZE;
                    window.resize(size(px(w), px(h)));
                    model.edit = "59.94".into();
                    model.commit_edit(true);
                    ensure!(model.profile().request() == 59_940);
                    Stage::Fractional
                }
                Stage::Fractional => {
                    ensure!((43.0..62.4).contains(&model.frames.fps));
                    model.set_theme(Theme::ButterYellow);
                    model.set(buttercap_controller::Profile {
                        enabled: false,
                        ..model.profile()
                    });
                    Stage::Released
                }
                Stage::Released => {
                    ensure!(!model.profile().enabled && model.active.ceiling() == 144_000);
                    model.toggle_demo(owner);
                    Stage::SwitchRenderer
                }
                Stage::OpenGL => {
                    ensure!(session(model)?.source == FrameSource::OpenGlDll);
                    ensure!(model.active.ceiling() == 144_000);
                    ensure!(
                        (22.5..31.3).contains(&model.frames.fps) && model.frames.mean_wait_ms > 0.
                    );
                    save_orbit(model, "OpenGLWindow.png", Theme::ButterYellow)?;
                    model.set_theme(Theme::Dark);
                    model.rate(59_940);
                    Stage::GlLive
                }
                Stage::GlLive => {
                    ensure!(model.active.demo && model.orbit_gl());
                    ensure!(session(model)?.source == FrameSource::OpenGlDll);
                    ensure!((43.0..62.4).contains(&model.frames.fps));
                    save_orbit(model, "OpenGLWindowDark.png", Theme::Dark)?;
                    model.set_theme(Theme::Light);
                    Stage::GlLight
                }
                Stage::GlLight => {
                    save_orbit(model, "OpenGLWindowLight.png", Theme::Light)?;
                    model.set_theme(Theme::ButterYellow);
                    model.set(buttercap_controller::Profile {
                        enabled: false,
                        ..model.profile()
                    });
                    model.toggle_demo(owner);
                    Stage::Finish
                }
                Stage::SwitchRenderer | Stage::Finish | Stage::Done => unreachable!(),
            };
            return Ok(());
        }
        if self.since.elapsed() < Duration::from_millis(280) {
            return Ok(());
        }
        let ready = match self.stage {
            Stage::Idle
            | Stage::Picker
            | Stage::Running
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
            Stage::Dark | Stage::Light => model.applied && model.receiving && n > 60,
            Stage::Frozen => {
                model.frozen() && window.viewport_size().width < px(crate::MIN_SIZE[0] + 2.)
            }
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
            Stage::OpenGL | Stage::GlLive | Stage::GlLight => {
                model.active.demo && model.applied && model.receiving && n > 49
            }
            Stage::Done => false,
            Stage::Finish => {
                if model.demo.is_none()
                    && !model.saving()
                    && model.launch_finished(self.renderer.context("Missing Vulkan PID")?)
                    && model.launch_finished(self.directx.context("Missing DirectX PID")?)
                {
                    writeln!(self.file, "PASS")?;
                    self.stage = Stage::Done;
                }
                false
            }
        };
        // Request one redraw before reading back GPUI's last rendered scene.
        self.capturing = ready;
        Ok(())
    }
}

fn session(model: &Controller) -> Result<&Session> {
    model.active.session.as_deref().context("Missing session")
}

fn child_window(pid: u32, class: &str) -> Result<HWND> {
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
    ensure!(!search.found.is_null(), "Missing test window {class}");
    Ok(search.found)
}

fn close_owned(pid: u32, class: &str) -> Result<()> {
    let window = child_window(pid, class)?;
    // SAFETY: Route the message only to the specified child and window class.
    unsafe {
        ensure!(
            PostMessageW(window, WM_CLOSE, 0, 0) != 0,
            "Failed to close {class}"
        );
    }
    Ok(())
}

fn save_bgra(path: &Path, mut pixels: Vec<u8>, width: u32, height: u32) -> Result<()> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8)
        .with_context(|| format!("Saving {}", path.display()))
}

fn save_orbit(model: &Controller, name: &str, theme: Theme) -> Result<()> {
    ensure!(model.theme == theme, "{name} expected {theme:?}");
    let pid = model.demo.as_ref().context("Missing Orbit process")?.id();
    let window = child_window(pid, "ButterCap.Motion")?;
    // SAFETY: Capture only our Orbit child, never the desktop or another app.
    // Read the DIB before restoring the original bitmap and freeing all GDI objects.
    let (mut pixels, w, h) = unsafe {
        let mut bounds = RECT::default();
        ensure!(GetClientRect(window, &mut bounds) != 0);
        let (w, h) = (bounds.right, bounds.bottom);
        ensure!(w > 0 && h > 0 && w <= 4096 && h <= 4096);
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        ensure!(!dc.is_null(), "Creating the Orbit capture DC failed");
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
        let old = if bitmap.is_null() {
            std::ptr::null_mut()
        } else {
            SelectObject(dc, bitmap)
        };
        let mut pixels = None;
        if !old.is_null() {
            if !bits.is_null() && PrintWindow(window, dc, 3) != 0 && GdiFlush() != 0 {
                pixels = Some(
                    std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize).to_vec(),
                );
            }
            SelectObject(dc, old);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        (
            pixels.context("Capturing Orbit's client area failed")?,
            w,
            h,
        )
    };
    for p in pixels.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    // This point sits on the unobstructed canvas for both Orbit renderers.
    let [b, g, r, _] = pixels.as_chunks::<4>().0[((h / 2) * w + w / 8) as usize];
    let actual = u32::from_be_bytes([0, r, g, b]);
    let expected = theme.colors().canvas;
    save_bgra(&model.folder.join(name), pixels, w as u32, h as u32)?;
    ensure!(
        actual == expected,
        "{name} canvas was #{actual:06x}, expected #{expected:06x} for {theme:?}"
    );
    Ok(())
}
