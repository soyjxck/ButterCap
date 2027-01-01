use crate::{
    i18n::tr,
    running::Row,
    state::{Controller, Panel},
    theme::*,
};
use buttercap_controller::{LaunchMode, Profile, format_rate};
use eframe::egui::{
    self, Align2, Color32, Context, Frame, Id, Modal, Painter, Pos2, Rect, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use windows_sys::Win32::Foundation::HWND;

pub fn show(ctx: &Context, model: &mut Controller, owner: HWND) {
    let c = model.theme.palette();
    let panel = model.panel;
    if panel == Panel::Main {
        return;
    }
    let dialog = Modal::new(Id::new("ButterCap dialog"))
        .frame(
            Frame::NONE
                .fill(c.surface)
                .corner_radius(15)
                .shadow(ctx.style().visuals.window_shadow)
                .stroke(Stroke::new(1_f32, c.edge)),
        )
        .backdrop_color(c.backdrop)
        .show(ctx, |ui| {
            let (size, title, glyph) = match panel {
                Panel::Settings => (vec2(558., 516.), "Settings", Glyph::Settings),
                Panel::Options => (vec2(594., 542.), "Game options", Glyph::Settings),
                Panel::Guide => (vec2(574., 544.), "Using ButterCap", Glyph::Help),
                Panel::Running => (vec2(594., 466.), "Running games", Glyph::Game),
                Panel::Setup => (vec2(594., 542.), "Game setup", Glyph::Settings),
                Panel::Main => unreachable!(),
            };
            let (bounds, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let at = bounds.min;
            let p = ui.painter();
            p.rect_filled(rect(at.x + 27., at.y + 17., 32., 32.), 9, c.well);
            icon(p, at + vec2(43., 33.), glyph, c.trace);
            words(p, at + vec2(70., 33.), title, bold(20.), c.text);
            if c.button(
                ui,
                rect(bounds.right() - 61., at.y + 14., 38., 38.),
                "Close panel",
                Some(Glyph::Close),
                Kind::Bare,
                true,
            )
            .clicked()
            {
                ui.close();
            }
            match panel {
                Panel::Settings => crate::settings::show(ui, bounds, model),
                Panel::Options => options(ui, bounds, model, owner),
                Panel::Guide => {
                    guide(ui.painter(), bounds, model.theme);
                    let busy = model.update_busy();
                    model.updates.show(
                        ui,
                        rect(at.x + 27., at.y + 470., bounds.width() - 54., 48.),
                        model.theme,
                        &model.folder,
                        busy,
                    );
                }
                Panel::Running => running(ui, model, bounds, owner),
                Panel::Setup => setup(ui, model, bounds),
                Panel::Main => {}
            }
        });
    if dialog.should_close() && model.panel == panel {
        model.close_panel();
    }
}

fn paragraph(p: &Painter, at: Pos2, width: f32, text: &str, color: Color32) {
    let galley = p.layout(text.into(), body(14.), color, width);
    p.galley(at, galley, color);
}

fn guide(p: &Painter, bounds: Rect, theme: Theme) {
    let c = theme.palette();
    let left = bounds.left() + 27.;
    let top = bounds.top();
    let width = bounds.width() - 54.;
    for (y, glyph, title, description) in [
        (
            82.,
            Glyph::Game,
            "Attach to a running game",
            "Choose Attach to see running apps. Select an offline game to load ButterCap into it. Connected games use saved limits automatically. Detach releases one session until it reconnects.",
        ),
        (
            181.,
            Glyph::Settings,
            "Adjust the cap while playing",
            "When Live appears, choose a preset or type 10–1000 FPS with up to three decimals. Off or closing ButterCap releases the cap. Game option applies only at launch.",
        ),
        (
            280.,
            Glyph::Trace,
            "Try Orbit and read the graph",
            "Use the arrow by Start demo to pick Direct3D 11 or OpenGL. Space pauses Orbit and Esc closes it. Freeze the graph and hover to inspect a CPU frame interval and wait time.",
        ),
    ] {
        icon(p, pos2(left + 16., top + y), glyph, c.trace);
        words(p, pos2(left + 43., top + y), title, bold(16.), c.text);
        paragraph(
            p,
            pos2(left + 43., top + y + 15.),
            width - 43.,
            description,
            c.secondary,
        );
    }
    line(
        p,
        pos2(left, top + 378.),
        pos2(left + width, top + 378.),
        1.,
        c.edge,
    );
    for (index, (key, label)) in [
        ("Ctrl+R", "Attach"),
        ("Ctrl+O", "Add game"),
        ("Ctrl+L", "Edit limit"),
        ("Ctrl+S", "Export CSV"),
    ]
    .into_iter()
    .enumerate()
    {
        let x = left + index as f32 * width / 4.;
        let keycap = rect(x, top + 393., 53., 24.);
        p.rect(
            keycap,
            5,
            c.well,
            Stroke::new(1_f32, c.edge),
            StrokeKind::Inside,
        );
        middle(p, keycap.center(), key, bold(12.), c.text);
        words(p, pos2(x + 61., top + 405.), label, body(12.5), c.secondary);
    }
    line(
        p,
        pos2(left, top + 458.),
        pos2(left + width, top + 458.),
        1.,
        c.edge,
    );
    p.text(
        pos2(left + width, top + 436.),
        Align2::RIGHT_CENTER,
        format!("Theme  ·  {}", theme.name()),
        body(12.),
        c.secondary,
    );
    words(
        p,
        pos2(left, top + 436.),
        concat!(
            "ButterCap ",
            env!("CARGO_PKG_VERSION"),
            "     ·     MIT license"
        ),
        body(12.),
        c.secondary,
    );
}

enum RunningAction {
    Attach(u64),
    Process(crate::running::Process),
    Detach(u64),
    Profile(usize),
    Browse(Option<std::path::PathBuf>),
}

struct RunningEntry {
    name: String,
    subtitle: String,
    status: String,
    tooltip: String,
    live: bool,
    primary: &'static str,
    action: RunningAction,
    detach: Option<u64>,
    enabled: bool,
}

impl RunningEntry {
    fn describe(model: &Controller, item: &Row) -> Self {
        let index = match item {
            Row::Steam(game) => {
                return Self {
                    name: game.name.clone(),
                    subtitle: format!("Steam  ·  App {}", game.id),
                    status: "No connection  ·  Choose an EXE to save a limit".into(),
                    tooltip: game
                        .folder
                        .as_ref()
                        .map_or_else(|| game.name.clone(), |path| path.display().to_string()),
                    live: false,
                    primary: "Choose EXE",
                    action: RunningAction::Browse(game.folder.clone()),
                    detach: None,
                    enabled: true,
                };
            }
            Row::Process(process) => {
                let attaching = model.attaching(process.pid);
                return Self {
                    name: if process.window.trim().is_empty() {
                        process
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        process.window.clone()
                    },
                    subtitle: format!(
                        "{}  ·  PID {}",
                        process
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy(),
                        process.pid
                    ),
                    status: if !process.readable {
                        "Packaged app  ·  Windows restricts access".into()
                    } else if model.attach_waiting(process.pid) {
                        "Waiting for the game to connect…".into()
                    } else if attaching {
                        "Loading ButterCap into this process…".into()
                    } else if process.redirected {
                        "Launcher match  ·  Rendering executable".into()
                    } else if let Some(package) = &process.package {
                        format!("Windows package  ·  {package}")
                    } else if model.has_profile(&process.path) {
                        "Saved profile  ·  Ready to attach".into()
                    } else {
                        tr("Ready to attach").into()
                    },
                    tooltip: process.path.display().to_string(),
                    live: false,
                    primary: if attaching { "Attaching…" } else { "Attach" },
                    action: RunningAction::Process(process.clone()),
                    detach: None,
                    enabled: !attaching && process.readable,
                };
            }
            Row::Target(index) => *index,
        };
        let target = &model.targets[index];
        let title = model.steam.title_for(&target.path);
        let profile = model.profile_for(&target.path);
        let rate = if profile.enabled {
            format!("{} FPS", format_rate(profile.request()))
        } else {
            "Off".to_string()
        };
        let mut entry = Self {
            name: title.map_or_else(|| target.title(), |game| game.name.clone()),
            subtitle: if title.is_some() {
                format!("Steam  ·  {}", target.title())
            } else {
                "Launched by ButterCap".into()
            },
            status: format!("No connection  ·  Saved limit {rate}"),
            tooltip: target.path.display().to_string(),
            live: false,
            primary: "Profile",
            action: RunningAction::Profile(index),
            detach: None,
            enabled: true,
        };
        if let Some(session) = &target.session {
            let attached = session.attached();
            let reading = session.read(profile.request());
            entry.subtitle = format!(
                "{}  ·  PID {}  ·  {}",
                session.source,
                session.pid,
                target.title()
            );
            entry.live = reading.receiving && reading.applied;
            entry.status = if !attached {
                format!("Detached  ·  Saved limit {rate}")
            } else if !reading.applied {
                format!("Applying limit  ·  {rate}")
            } else if !reading.receiving {
                format!("Waiting for frames  ·  Limit {rate}")
            } else {
                let n = model.effective_multiplier(&target.path, reading.frame_multiplier);
                let unit = if n > 1 { tr("base FPS") } else { "FPS" };
                format!(
                    "{}  ·  {:.1} {unit}  ·  {} {rate}",
                    tr("Live"),
                    reading.frames.fps,
                    tr("Limit")
                )
            };
            if attached && (target.demo || model.has_profile(&target.path)) {
                entry.primary = "View";
                entry.detach = Some(session.id);
            } else {
                entry.primary = "Attach";
                entry.action = RunningAction::Attach(session.id);
            }
        }
        entry
    }

    fn show(self, ui: &mut Ui, row: Rect, key: Id, c: &Palette) -> Option<RunningAction> {
        let right = row.right() - 13.;
        let left = row.left() + 27.;
        let top = row.top();
        let width = right - left - 117.;
        let p = ui.painter();
        let fill = if self.live {
            c.surface.lerp_to_gamma(c.positive, 0.07)
        } else {
            c.input
        };
        p.rect(row, 9, fill, Stroke::new(1_f32, c.edge), StrokeKind::Inside);
        p.circle_filled(
            pos2(left - 13., top + 21.),
            4.,
            if self.live { c.positive } else { c.secondary },
        );
        clipped(
            p,
            rect(left, top + 8., width, 24.),
            &self.name,
            bold(16.),
            c.text,
        );
        clipped(
            p,
            rect(left, top + 32., width, 21.),
            &self.subtitle,
            body(12.5),
            c.secondary,
        );
        clipped(
            p,
            rect(left, top + 53., width, 22.),
            &self.status,
            body(13.),
            if self.live { c.positive } else { c.secondary },
        );
        let mut actions = ui.new_child(egui::UiBuilder::new().id_salt(key).max_rect(row));
        actions
            .interact(
                rect(left, top, width, 84.),
                key.with("detail"),
                egui::Sense::hover(),
            )
            .on_hover_text(self.tooltip);
        let main = rect(
            right - 104.,
            top + if self.detach.is_some() { 9. } else { 22. },
            104.,
            39.,
        );
        let kind = if self.detach.is_some() || matches!(self.action, RunningAction::Attach(_)) {
            Kind::Strong
        } else {
            Kind::Secondary
        };
        if c.button(&mut actions, main, self.primary, None, kind, self.enabled)
            .clicked()
        {
            return Some(self.action);
        }
        if let Some(id) = self.detach
            && c.button(
                &mut actions,
                rect(right - 104., top + 49., 104., 29.),
                "Detach",
                None,
                Kind::Bare,
                true,
            )
            .on_hover_text(
                "Release this session only. Keep the saved limit for the next connection.",
            )
            .clicked()
        {
            return Some(RunningAction::Detach(id));
        }
        None
    }
}

fn running(ui: &mut Ui, model: &mut Controller, bounds: Rect, owner: HWND) {
    let c = model.theme.palette();
    let x = bounds.left() + 26.;
    let y = bounds.top();
    let w = bounds.width() - 52.;
    let p = ui.painter().clone();
    words(
        &p,
        pos2(x, y + 74.),
        "Choose a visible game to load ButterCap and apply its saved cap.",
        body(14.),
        c.secondary,
    );
    let list = rect(x, y + 97., w, 276.);
    let mut choice = None;
    if model.running_games.is_empty() {
        p.rect_filled(list, 12, c.well);
        let center = list.center();
        icon(&p, center - vec2(0., 36.), Glyph::Game, c.trace);
        middle(
            &p,
            center,
            if model.steam.ready {
                "No running games found"
            } else {
                "Checking for games…"
            },
            bold(17.),
            c.text,
        );
        middle(
            &p,
            center + vec2(0., 27.),
            "Steam titles and connected games will appear here.",
            body(14.),
            c.secondary,
        );
    } else {
        let mut list_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("running games")
                .max_rect(list),
        );
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut list_ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                for item in &model.running_games {
                    let (row, _) = ui
                        .allocate_exact_size(vec2(ui.available_width(), 84.), egui::Sense::hover());
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    // A refresh can reorder the list between pointer down and up.
                    let key = match item {
                        Row::Steam(game) => Id::new(("steam", game.id)),
                        Row::Process(process) => Id::new(("process", process.pid)),
                        Row::Target(i) => {
                            Id::new(("game", &model.targets[*i].path, model.targets[*i].id()))
                        }
                    };
                    if let Some(action) = RunningEntry::describe(model, item).show(ui, row, key, c)
                    {
                        choice = Some(action);
                    }
                }
            });
    }
    line(&p, pos2(x, y + 389.), pos2(x + w, y + 389.), 1., c.edge);
    paragraph(
        &p,
        pos2(x, y + 403.),
        w - 145.,
        "Use only trusted offline games that allow in-process hooks and have no anti-cheat.",
        c.warning,
    );
    if c.button(
        ui,
        rect(x + w - 125., y + 403., 125., 40.),
        "Add game",
        Some(Glyph::Plus),
        Kind::Primary,
        true,
    )
    .clicked()
    {
        choice = Some(RunningAction::Browse(None));
    }
    match choice {
        Some(RunningAction::Attach(id)) => model.set_attached(id, true),
        Some(RunningAction::Detach(id)) => model.set_attached(id, false),
        Some(RunningAction::Process(process)) => model.attach_process(&process),
        Some(RunningAction::Profile(index)) => {
            model.select(index);
            model.close_panel();
        }
        Some(RunningAction::Browse(folder)) => model.choose_game_in(owner, folder.as_deref()),
        None => {}
    }
}

fn setup(ui: &mut Ui, model: &mut Controller, bounds: Rect) {
    let c = model.theme.palette();
    let p = ui.painter().clone();
    let x = bounds.left() + 27.;
    let y = bounds.top();
    let w = bounds.width() - 54.;
    let r = x + w;
    let target = rect(x, y + 62., w, 63.);
    p.rect(
        target,
        12,
        c.well,
        Stroke::new(1_f32, c.edge),
        StrokeKind::Inside,
    );
    icon(&p, pos2(x + 28., y + 94.), Glyph::Game, c.trace);
    clipped(
        &p,
        rect(x + 53., y + 70., w - 149., 25.),
        &model.active.title(),
        bold(16.),
        c.text,
    );
    clipped(
        &p,
        rect(x + 53., y + 95., w - 65., 22.),
        &model.active.location(),
        body(12.5),
        c.secondary,
    );
    ui.interact(target, ui.id().with("selected game"), egui::Sense::hover())
        .on_hover_text(model.active.path.display().to_string());
    if let Some(setup) = &model.setup {
        p.text(
            pos2(r - 15., y + 83.),
            Align2::RIGHT_CENTER,
            format!("{}-bit", setup.bits()),
            bold(13.),
            c.secondary,
        );
    }
    let running = model.running();
    let live = model.active.session.is_some();
    use LaunchMode::*;
    if running {
        let (title, description) = if model.detached() {
            (
                "Detached from this session",
                "You can still edit the saved limit. Choose Attach to resume control of this session. Other connected instances keep using the same profile.",
            )
        } else if live {
            (
                "Connected to ButterCap",
                "Adjust the limit here or on the dashboard. All attached instances of this EXE share the limit. ButterCap applies it automatically when the game reconnects.",
            )
        } else if model.mode() == Integrated {
            (
                "Waiting for a ButterCap integration",
                "The EXE is running. Only a compatible game or plug-in can supply frames in this mode. An ordinary game will keep running without a ButterCap limit.",
            )
        } else if model.mode().uses_dxgi_injection() {
            (
                "Waiting for graphics hook",
                "The game is running. ButterCap loaded its runtime hook into this process and is waiting for DirectDraw, Direct3D 8–12 or desktop OpenGL presentation frames.",
            )
        } else if model.mode().uses_dxgi_proxy() {
            (
                "Waiting for DXGI proxy",
                "The game is running. The managed dxgi.dll proxy is waiting for a Direct3D 10, 11 or 12 Present call from this process.",
            )
        } else if model.mode().live() {
            (
                "Waiting for Vulkan",
                "The game is running. If the game allows it, select Vulkan in its graphics options. The dashboard will show Live when the rendering EXE presents frames.",
            )
        } else {
            (
                "Game launch option",
                "The game received a launch argument. There is no live feedback for this method. The engine may ignore the requested limit. Changes made here apply next time you launch.",
            )
        };
        words(&p, pos2(x, y + 162.), title, bold(17.), c.text);
        paragraph(&p, pos2(x, y + 187.), w, description, c.secondary);
    } else {
        let current = model.mode();
        let vulkan = match current {
            GodotLimit => GodotVulkan,
            UnrealLimit => UnrealVulkan,
            _ => Vulkan,
        };
        let startup = if current == UnrealVulkan {
            UnrealLimit
        } else {
            GodotLimit
        };
        let methods = [
            ("Live Vulkan", vulkan, current.uses_vulkan()),
            ("Runtime hook", DxgiInjection, current == DxgiInjection),
            ("DXGI proxy", DxgiProxy, current == DxgiProxy),
            ("DX / OpenGL", Integrated, current == Integrated),
            ("Game option", startup, !current.live()),
        ];
        let width = (w - 32.) / 5.;
        for (index, (label, mode, selected)) in methods.into_iter().enumerate() {
            if c.button(
                ui,
                rect(x + index as f32 * (width + 8.), y + 137., width, 38.),
                label,
                None,
                Kind::Choice(selected),
                model.setup.is_some(),
            )
            .clicked()
                && !selected
            {
                model.choose_mode(mode);
            }
        }
        if model.mode() == DxgiInjection {
            words(
                &p,
                pos2(x, y + 205.),
                "Runtime graphics injection",
                bold(15.),
                c.text,
            );
        } else if model.mode() == DxgiProxy {
            words(
                &p,
                pos2(x, y + 205.),
                "Managed DXGI proxy",
                bold(15.),
                c.text,
            );
            let state = model.dxgi_proxy_state();
            let installed = state
                .as_ref()
                .is_ok_and(|state| *state == buttercap_controller::DxgiProxyState::Installed);
            let label = if installed {
                "Remove proxy"
            } else {
                "Install proxy"
            };
            if c.button(
                ui,
                rect(r - 147., y + 187., 147., 34.),
                label,
                None,
                Kind::Secondary,
                model.setup.is_some(),
            )
            .on_hover_text(if installed {
                "Restore the original dxgi.dll and remove ButterCap metadata"
            } else {
                "Copy the matching proxy beside the selected EXE; the game must be closed"
            })
            .clicked()
            {
                if installed {
                    model.remove_dxgi_proxy();
                } else {
                    model.install_dxgi_proxy();
                }
            }
        } else if model.mode() == Integrated {
            words(
                &p,
                pos2(x, y + 205.),
                "Requires a ButterCap integration",
                bold(15.),
                c.text,
            );
            if let Some(game) = &model.setup {
                let bits = game.bits();
                let title = if bits == 64 {
                    "View x64 DLLs"
                } else {
                    "View x86 DLLs"
                };
                if c.button(
                    ui,
                    rect(r - 147., y + 187., 147., 34.),
                    title,
                    None,
                    Kind::Secondary,
                    true,
                )
                .on_hover_text("Open the matching folder in this ButterCap package")
                .clicked()
                    && crate::platform::show_graphics(&model.folder, bits).is_err()
                {
                    crate::platform::alert(
                        "Could not open the graphics folder. Extract the complete ButterCap ZIP.",
                    );
                }
            }
        } else {
            let modes: &[(LaunchMode, &str)] = if model.mode().uses_vulkan() {
                &[
                    (Vulkan, "Default"),
                    (UnityVulkan, "Unity"),
                    (UnrealVulkan, "Unreal"),
                    (GodotVulkan, "Godot"),
                ]
            } else {
                &[(GodotLimit, "Godot 4.2+"), (UnrealLimit, "Unreal Engine")]
            };
            let width = (w - 7. * (modes.len() - 1) as f32) / modes.len() as f32;
            for (index, &(mode, label)) in modes.iter().enumerate() {
                let selected = mode == model.mode();
                if c.button(
                    ui,
                    rect(x + index as f32 * (width + 7.), y + 184., width, 34.),
                    label,
                    None,
                    Kind::Choice(selected),
                    model.setup.is_some(),
                )
                .clicked()
                    && !selected
                {
                    model.choose_mode(mode);
                }
            }
        }
        let detail = match model.mode() {
            DxgiInjection => {
                "On launch, ButterCap loads its matching hook into the selected process and paces DirectDraw, Direct3D 8–12 or desktop OpenGL presentation. Use trusted offline games that permit in-process hooks and have no anti-cheat."
            }
            DxgiProxy => {
                "On launch, the selected EXE loads ButterCap's managed dxgi.dll proxy normally. It forwards the system DLL and paces DXGI Present/Present1 in that process."
            }
            Integrated => {
                "The game or its plug-in must load our DLL. ButterCap starts the EXE normally. Check for Live before adjusting the cap."
            }
            Vulkan => {
                "Launch using the game’s current renderer. Live control needs Vulkan. No setup or files in the game folder."
            }
            UnityVulkan => {
                "Request Vulkan with -force-vulkan. Use this only for Unity builds that include Vulkan support."
            }
            UnrealVulkan => {
                "Request Vulkan with -vulkan. The game must include Vulkan support and allow this startup option."
            }
            GodotVulkan => {
                "Request Vulkan with --rendering-driver vulkan. The Godot project must support this renderer."
            }
            GodotLimit => {
                "Use Godot’s --max-fps option for a whole-number limit. Works at startup only. No live frame data."
            }
            UnrealLimit => {
                "Request t.MaxFPS at launch. Many packaged games ignore console commands. No live control or frame data."
            }
        };
        paragraph(&p, pos2(x, y + 230.), w, detail, c.secondary);
    }
    let profile = model.profile();
    let summary = if profile.enabled {
        format!("Frame limit   ·   {} FPS", format_rate(profile.milli_fps))
    } else {
        "Frame limit   ·   Off".to_string()
    };
    words(&p, pos2(x, y + 304.), summary, bold(15.), c.text);
    let gap = 7.;
    let count = PRESETS.len() as f32 + 1.;
    let width = (w - gap * (count - 1.)) / count;
    for (i, rate) in std::iter::once(0).chain(PRESETS).enumerate() {
        let label = if rate == 0 {
            "Off".to_string()
        } else {
            rate.to_string()
        };
        let kind = Kind::Choice(profile.request() == rate * 1000);
        if c.button(
            ui,
            rect(x + i as f32 * (width + gap), y + 324., width, 37.),
            &label,
            None,
            kind,
            true,
        )
        .clicked()
        {
            if rate == 0 {
                model.set(Profile {
                    enabled: false,
                    ..profile
                });
            } else {
                model.rate(rate * 1000);
            }
        }
    }
    let invalid = model.mode().arguments(model.base_request()).err();
    let disabled = !model.mode().live() && !model.profile().enabled;
    if let Some(message) = &model.setup_error {
        let region = rect(x, y + 376., w, 70.);
        p.rect_filled(region, 8, c.surface.lerp_to_gamma(c.warning, 0.08));
        let mut error_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("setup error")
                .max_rect(region.shrink2(vec2(12., 6.))),
        );
        egui::ScrollArea::vertical().show(&mut error_ui, |ui| {
            ui.label(egui::RichText::new(message).color(c.warning));
        });
    } else {
        words(
            &p,
            pos2(x, y + 391.),
            "Use only in permitted offline games without anti-cheat.",
            bold(14.),
            c.warning,
        );
        paragraph(
            &p,
            pos2(x, y + 410.),
            w,
            if model.steam_waiting() {
                "Steam lists this title as running. Choose Later to save without launching another copy."
            } else if disabled {
                "Choose a limit to request when the game starts."
            } else if invalid.is_some() {
                "This option needs a whole-number FPS value."
            } else {
                "For a custom rate, edit the number on the dashboard."
            },
            c.secondary,
        );
    }
    line(&p, pos2(x, y + 458.), pos2(r, y + 458.), 1., c.edge);
    if c.button(
        ui,
        rect(x + 108., y + 477., 136., 40.),
        "Advanced",
        Some(Glyph::Settings),
        Kind::Secondary,
        model.setup.is_some(),
    )
    .on_hover_text("Frame generation, launcher handoff and ReShade")
    .clicked()
    {
        model.open_options();
        return;
    }
    if c.button(
        ui,
        rect(x - 6., y + 477., 106., 40.),
        "Forget profile",
        None,
        Kind::Bare,
        true,
    )
    .on_hover_text("Release the limit and remove the saved profile. Leave the game running.")
    .clicked()
    {
        model.forget_game();
        return;
    }
    if running {
        if c.button(
            ui,
            rect(r - 116., y + 477., 116., 40.),
            "Done",
            Some(Glyph::Check),
            Kind::Primary,
            true,
        )
        .clicked()
        {
            ui.close();
        }
    } else {
        if c.button(
            ui,
            rect(r - 267., y + 477., 95., 40.),
            "Later",
            None,
            Kind::Bare,
            true,
        )
        .clicked()
        {
            ui.close();
        }
        if model.setup_error.is_some() {
            if c.button(
                ui,
                rect(r - 162., y + 477., 162., 40.),
                "Check again",
                Some(Glyph::Reset),
                Kind::Primary,
                true,
            )
            .clicked()
            {
                model.setup_game();
            }
        } else if c
            .button(
                ui,
                rect(r - 162., y + 477., 162., 40.),
                "Launch game",
                Some(Glyph::Play),
                Kind::Primary,
                model.setup.is_some() && !disabled && invalid.is_none(),
            )
            .on_hover_text(format!(
                "Start {}\n{}",
                model.active.path.display(),
                model
                    .mode()
                    .arguments(model.base_request())
                    .unwrap_or_default()
                    .join(" ")
            ))
            .clicked()
        {
            model.launch_game();
        }
    }
}

fn options(ui: &mut Ui, bounds: Rect, model: &mut Controller, owner: HWND) {
    let c = model.theme.palette();
    let x = bounds.left() + 27.;
    let w = bounds.width() - 54.;
    let y = bounds.top();
    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(rect(x, y + 66., w, 393.)));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(&mut content, |ui| option_controls(ui, model, owner));

    if c.button(
        ui,
        rect(x + w - 112., y + 477., 112., 40.),
        "Back",
        None,
        Kind::Primary,
        true,
    )
    .clicked()
    {
        model.setup_game();
    }
}

fn option_controls(ui: &mut Ui, model: &mut Controller, owner: HWND) {
    use buttercap_controller::AddonStatus;
    use std::path::Path;
    let c = model.theme.palette();
    ui.spacing_mut().item_spacing.y = 8.;
    ui.strong(format!(
        "{}   ·   {}",
        tr("Frame generation"),
        model.active.title()
    ));
    ui.horizontal(|ui| {
        for n in 1..=8 {
            if ui
                .selectable_label(
                    model.manual_multiplier() == n,
                    if n == 1 {
                        tr("Off").to_owned()
                    } else {
                        format!("{n}×")
                    },
                )
                .clicked()
            {
                model.save_options(model.launcher().map(Path::to_owned), n);
            }
        }
    });
    let base = buttercap_ipc::base_rate(model.profile().milli_fps, model.multiplier());
    ui.label(format!(
        "{} FPS ÷ {}× → {} {}   ·   {}",
        format_rate(model.profile().milli_fps),
        model.multiplier(),
        format_rate(base),
        tr("base FPS"),
        if model.reported_multiplier > 0 {
            tr("Reported by SDK")
        } else {
            tr("Manual fallback")
        }
    ));
    ui.small(tr("Match the game's output multiplier. SDK reports take priority. Graph and CSV show base frames."));
    if model.profile().milli_fps < model.multiplier() * 10_000 {
        ui.colored_label(
            c.warning,
            tr("The minimum base rate is 10 FPS. This combination exceeds the requested output."),
        );
    }
    ui.separator();
    ui.strong(tr("Launcher"));
    ui.horizontal(|ui| {
        if ui.button(tr("Choose launcher")).clicked() {
            model.choose_launcher(owner);
        }
        if model.launcher().is_some() && ui.button(tr("Remove")).clicked() {
            model.save_options(None, model.manual_multiplier());
        }
    });
    if let Some(path) = model.launcher() {
        ui.add(egui::Label::new(path.display().to_string()).truncate())
            .on_hover_text(path.display().to_string());
    }
    ui.small(tr("Link a launcher to the game's rendering EXE. When one process matches, select Attach to connect."));
    ui.separator();
    if let Some(addon) = &model.addon {
        let status = addon.status();
        ui.horizontal(|ui| {
            ui.strong("ReShade");
            let label = if status == AddonStatus::Installed {
                "Remove add-on"
            } else {
                "Install add-on"
            };
            if ui
                .add_enabled(
                    !model.running()
                        && matches!(status, AddonStatus::Ready | AddonStatus::Installed),
                    egui::Button::new(tr(label)),
                )
                .clicked()
            {
                model.change_addon();
            }
        });
        let note = match status {
            AddonStatus::Ready => {
                "Close the game first. Installs the ButterCap add-on beside this EXE. Requires ReShade with full add-on support."
            }
            AddonStatus::Installed => {
                "Installed. Use the game's normal shortcut or DX / OpenGL mode. Close the game before removal."
            }
            AddonStatus::NeedsReShade => {
                "Optional. Requires ReShade with full add-on support and a local ReShade.ini."
            }
            AddonStatus::CustomFolder => {
                "Custom add-on directory detected. Automatic installation is unavailable."
            }
            AddonStatus::Conflict => {
                "A different add-on is already present. No files will be overwritten."
            }
            AddonStatus::MissingPackage => {
                "Extract the complete ButterCap package for ReShade integration."
            }
        };
        ui.small(note);
    }
    if let Some(error) = &model.setup_error {
        ui.colored_label(c.warning, error);
    }
}
