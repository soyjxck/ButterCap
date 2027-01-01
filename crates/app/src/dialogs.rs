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
            let badge = rect(at.x + 27., at.y + 16., 32., 32.);
            p.rect_filled(badge, 9, c.surface.lerp_to_gamma(c.accent, 0.24));
            icon(p, badge.center(), glyph, c.text);
            words(p, at + vec2(71., 32.), title, bold(19.), c.text);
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
    let galley = p.layout(tr(text).into(), body(14.), color, width);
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
            "Running games",
            "Choose Attach, then an offline game. ButterCap applies its saved limit. Detach affects only this session.",
        ),
        (
            181.,
            Glyph::Settings,
            "Edit limit",
            "When Live, pick a preset or enter 10–1000 FPS with up to 3 decimals. Turn the limit off or close ButterCap to remove it.",
        ),
        (
            280.,
            Glyph::Trace,
            "Frame times",
            "Use the demo arrow to pick Direct3D 11 or OpenGL. Space pauses Orbit. Esc exits. Freeze the graph and hover to see CPU and wait times.",
        ),
    ] {
        let badge = rect(left, top + y - 12., 32., 32.);
        p.rect_filled(badge, 8, c.well);
        icon(p, badge.center(), glyph, c.secondary);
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
        pos2(left, top + 363.),
        pos2(left + width, top + 363.),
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
        let keycap = rect(x + width / 8. - 28., top + 375., 56., 24.);
        p.rect(
            keycap,
            6,
            c.input,
            Stroke::new(1_f32, c.edge),
            StrokeKind::Inside,
        );
        middle(p, keycap.center(), key, bold(12.), c.text);
        middle(
            p,
            pos2(x + width / 8., top + 412.),
            label,
            body(12.5),
            c.secondary,
        );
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
        format!("{}  ·  {}", tr("Theme"), tr(theme.name())),
        body(12.),
        c.secondary,
    );
    words(
        p,
        pos2(left, top + 436.),
        concat!("ButterCap ", env!("CARGO_PKG_VERSION"), "     ·     MIT"),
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
                    status: format!("{}  ·  {}", tr("No connection"), tr("Choose EXE")),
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
                        format!(
                            "{}  ·  {}",
                            tr("Launcher match"),
                            tr("Rendering executable")
                        )
                    } else if let Some(package) = &process.package {
                        format!("{}  ·  {package}", tr("Windows package"))
                    } else if model.has_profile(&process.path) {
                        format!("{}  ·  {}", tr("Profile"), tr("Ready to attach"))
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
            tr("Off").to_owned()
        };
        let mut entry = Self {
            name: title.map_or_else(|| target.title(), |game| game.name.clone()),
            subtitle: if title.is_some() {
                format!("Steam  ·  {}", target.title())
            } else {
                "Launched by ButterCap".into()
            },
            status: format!("{}  ·  {} {rate}", tr("No connection"), tr("Saved limit")),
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
                format!("{}  ·  {} {rate}", tr("Detached"), tr("Saved limit"))
            } else if !reading.applied {
                format!("{}  ·  {rate}", tr("Applying"))
            } else if !reading.receiving {
                format!("{}  ·  {} {rate}", tr("Waiting"), tr("Limit"))
            } else {
                let n = model.effective_multiplier(
                    &target.path,
                    reading.frame_multiplier,
                    reading.automatic_multiplier,
                );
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
        p.rect(
            row,
            10,
            c.surface,
            Stroke::new(1_f32, c.edge),
            StrokeKind::Inside,
        );
        if self.live {
            p.circle_filled(
                pos2(left - 13., top + 21.),
                7.,
                c.surface.lerp_to_gamma(c.positive, 0.12),
            );
        }
        p.circle_filled(
            pos2(left - 13., top + 21.),
            4.,
            if self.live { c.positive } else { c.disabled },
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
    let intro = p.layout(
        tr("Choose a visible game to load ButterCap and apply its saved cap.").into(),
        body(14.),
        c.secondary,
        w,
    );
    p.galley(pos2(x, y + 74. - intro.size().y / 2.), intro, c.secondary);
    let list = rect(x, y + 97., w, 276.);
    let mut choice = None;
    if model.running_games.is_empty() {
        p.rect_filled(list, 10, c.well);
        let center = list.center();
        let badge = Rect::from_center_size(center - vec2(0., 40.), vec2(44., 44.));
        p.rect_filled(badge, 13, c.surface);
        icon(&p, badge.center(), Glyph::Game, c.text);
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
        let hint = p.layout(
            tr("Steam titles and connected games will appear here.").into(),
            body(13.5),
            c.secondary,
            w - 32.,
        );
        p.galley(
            pos2(center.x - hint.size().x / 2., center.y + 17.),
            hint,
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
    p.rect_filled(target, 10, c.well);
    let badge = Rect::from_center_size(pos2(x + 30., target.center().y), vec2(36., 36.));
    p.rect_filled(badge, 9, c.surface);
    icon(&p, badge.center(), Glyph::Game, c.text);
    clipped(
        &p,
        rect(x + 60., y + 70., w - 127., 25.),
        &model.active.title(),
        bold(16.),
        c.text,
    );
    clipped(
        &p,
        rect(x + 60., y + 95., w - 74., 22.),
        &model.active.location(),
        body(12.5),
        c.secondary,
    );
    ui.interact(target, ui.id().with("selected game"), egui::Sense::hover())
        .on_hover_text(model.active.path.display().to_string());
    if let Some(setup) = &model.setup {
        let bits = rect(r - 54., y + 71., 41., 22.);
        p.rect_filled(bits, 6, c.surface);
        middle(
            &p,
            bits.center(),
            if setup.bits() == 64 { "x64" } else { "x86" },
            bold(12.),
            c.secondary,
        );
    }
    let running = model.running();
    let live = model.active.session.is_some();
    use LaunchMode::*;
    const INTEGRATION: &str = "The game or its plug-in must load the ButterCap DLL.";
    const VULKAN: &str =
        "The game keeps its current renderer. Select Vulkan in the game for live control.";
    const STARTUP: &str = "Changes apply at launch only. No live control or frame data.";
    const INTEGER_FPS: &str = "Godot requires a whole FPS value.";
    const HOOK_APIS: &str = "DirectDraw  ·  Direct3D 8–12  ·  OpenGL";
    if running {
        let (title, description) = if model.detached() {
            ("Detached", "Choose Attach to resume live control.")
        } else if live {
            (
                "Live",
                "All connected instances of this EXE share the saved limit.",
            )
        } else if model.mode() == Integrated {
            ("Waiting for renderer", INTEGRATION)
        } else if model.mode().uses_dxgi_injection() {
            ("Waiting for renderer", HOOK_APIS)
        } else if model.mode().uses_dxgi_proxy() {
            (
                "Waiting for renderer",
                "dxgi.dll  ·  Direct3D 10–12  ·  Present",
            )
        } else if model.mode().live() {
            ("Waiting for renderer", VULKAN)
        } else {
            ("Game option", STARTUP)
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
            words(&p, pos2(x, y + 205.), HOOK_APIS, bold(15.), c.text);
        } else if model.mode() == DxgiProxy {
            words(
                &p,
                pos2(x, y + 205.),
                "dxgi.dll  ·  DXGI Present / Present1",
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
            .on_hover_text(tr(if installed {
                "Restore the original dxgi.dll and remove the proxy settings."
            } else {
                "Close the game first. Install dxgi.dll beside the EXE."
            }))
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
                "ButterCap SDK  ·  ReShade",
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
                .on_hover_text(
                    model
                        .folder
                        .join("graphics")
                        .join(if bits == 64 { "x64" } else { "x86" })
                        .display()
                        .to_string(),
                )
                .clicked()
                    && crate::platform::show_graphics(&model.folder, bits).is_err()
                {
                    crate::platform::alert(crate::i18n::native(
                        "Could not open the graphics folder. Extract the complete ButterCap ZIP.",
                    ));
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
        let vulkan_option = "The game must support Vulkan and allow this launch option.";
        let (detail, note) = match model.mode() {
            DxgiInjection => (
                "ButterCap loads a graphics hook into the game at launch.",
                "Use only trusted offline games that allow in-process hooks and have no anti-cheat.",
            ),
            DxgiProxy => (
                "The game loads the local dxgi.dll. It forwards calls to Windows and paces DXGI frames.",
                "",
            ),
            Integrated => (INTEGRATION, ""),
            Vulkan => (VULKAN, ""),
            UnityVulkan => (vulkan_option, "-force-vulkan"),
            UnrealVulkan => (vulkan_option, "-vulkan"),
            GodotVulkan => (vulkan_option, "--rendering-driver vulkan"),
            GodotLimit => (INTEGER_FPS, STARTUP),
            UnrealLimit => ("The game may ignore t.MaxFPS.", STARTUP),
        };
        let detail = if note.is_empty() {
            tr(detail).to_owned()
        } else if model.mode() == GodotLimit {
            format!("--max-fps  ·  {}\n{}", tr(detail), tr(note))
        } else {
            format!("{}\n{}", tr(detail), tr(note))
        };
        paragraph(&p, pos2(x, y + 230.), w, &detail, c.secondary);
    }
    let profile = model.profile();
    let summary = if profile.enabled {
        format!(
            "{}   ·   {} FPS",
            tr("Frame limit"),
            format_rate(profile.milli_fps)
        )
    } else {
        format!("{}   ·   {}", tr("Frame limit"), tr("Off"))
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
            ui.label(egui::RichText::new(tr(message)).color(c.warning));
        });
    } else {
        let warning = p.layout(
            tr("Use only in permitted offline games without anti-cheat.").into(),
            bold(14.),
            c.warning,
            w,
        );
        let detail_y = (y + 385. + warning.size().y).max(y + 410.);
        p.galley(pos2(x, y + 380.), warning, c.warning);
        paragraph(
            &p,
            pos2(x, detail_y),
            w,
            if model.steam_waiting() {
                "Steam says the game is running. Choose Later to save without starting another copy."
            } else if disabled {
                "Choose a limit for the next launch."
            } else if invalid.is_some() {
                INTEGER_FPS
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
    .on_hover_text(format!(
        "{}  ·  {}  ·  ReShade",
        tr("Frame generation"),
        tr("Launcher")
    ))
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
    .on_hover_text(tr("Remove the limit and profile without closing the game."))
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
                "{}\n{}\n{}",
                tr("Launch game"),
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
    let mut content = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("game options")
            .max_rect(rect(x, y + 66., w, 393.)),
    );
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(&mut content, |ui| option_controls(ui, model, owner));

    line(
        ui.painter(),
        pos2(x, y + 466.),
        pos2(x + w, y + 466.),
        1.,
        c.edge,
    );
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

fn option_note(ui: &mut Ui, c: &Palette, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(tr(text))
                .font(body(12.5))
                .color(c.secondary),
        )
        .wrap(),
    );
}

fn option_action(ui: &mut Ui, c: &Palette, heading: &str, label: &str, enabled: bool) -> bool {
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 32.));
    let text = ui
        .painter()
        .layout_no_wrap(tr(label).into(), bold(15.), c.text);
    let width = (text.size().x + 30.).clamp(148., row.width() * 0.65);
    let button = row.with_min_x(row.right() - width);
    clipped(
        ui.painter(),
        row.with_max_x(button.left() - 10.),
        heading,
        bold(15.),
        c.text,
    );
    c.button(ui, button, label, None, Kind::Secondary, enabled)
        .clicked()
}

fn multiplier_choices(ui: &mut Ui, model: &mut Controller) {
    let c = model.theme.palette();
    let auto = model.auto_generation();
    let selected = if auto { 0 } else { model.manual_multiplier() };
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 34.));
    // Localized Auto and Off can be longer than the numeric choices. Share
    // the balance equally across the seven fixed multipliers.
    let gap = 5.;
    let available = row.width() - 8. * gap;
    let [automatic, off] = ["Auto", "Off"].map(|key| {
        let text = ui
            .painter()
            .layout_no_wrap(tr(key).into(), bold(13.), c.text);
        (text.size().x + 22.).clamp(available / 9., available / 4.)
    });
    let fixed = (available - automatic - off) / 7.;
    let mut left = row.left();
    for n in 0..=8 {
        let (width, label) = match n {
            0 => (automatic, "Auto".to_owned()),
            1 => (off, "Off".to_owned()),
            _ => (fixed, format!("{n}×")),
        };
        let bounds = rect(left, row.top(), width, row.height());
        if c.button(ui, bounds, &label, None, Kind::Choice(selected == n), true)
            .clicked()
        {
            model.choose_generation(n == 0, n.max(1));
        }
        left += width + gap;
    }
}

fn option_controls(ui: &mut Ui, model: &mut Controller, owner: HWND) {
    use buttercap_controller::AddonStatus;
    let c = model.theme.palette();
    ui.spacing_mut().item_spacing.y = 6.;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Frame generation")).font(bold(15.)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let name = egui::RichText::new(model.active.title())
                .font(body(13.))
                .color(c.secondary);
            ui.add(egui::Label::new(name).truncate())
                .on_hover_text(model.active.path.display().to_string());
        });
    });
    multiplier_choices(ui, model);
    let base = buttercap_ipc::base_rate(model.profile().milli_fps, model.multiplier());
    ui.label(
        egui::RichText::new(format!(
            "{} FPS ÷ {}× → {} {}   ·   {}",
            format_rate(model.profile().milli_fps),
            model.multiplier(),
            format_rate(base),
            tr("base FPS"),
            model.generation_label()
        ))
        .font(bold(13.5)),
    );
    if let Some(status) = model.driver_status {
        let mut flags = Vec::new();
        if status.multiplier != 0 {
            flags.push(format!("NVAPI {}×", status.multiplier));
        }
        if status.dynamic {
            flags.push("Dynamic MFG".to_owned());
        }
        if status.low_latency {
            flags.push("Low Latency".to_owned());
        }
        if status.game_sleep {
            flags.push("NvAPI_D3D_Sleep".to_owned());
        }
        if !flags.is_empty() {
            option_note(
                ui,
                c,
                &format!("Direct3D {}   ·   {}", status.api, flags.join("   ·   ")),
            );
        }
    }
    if model.auto_generation() {
        option_note(
            ui,
            c,
            "Automatically use 2× when the NVIDIA profile enables Smooth Motion for this renderer.",
        );
    }
    option_note(
        ui,
        c,
        "Match the game's output multiplier. SDK reports take priority. Graph and CSV show base frames.",
    );
    if model.profile().milli_fps < model.multiplier() * 10_000 {
        ui.colored_label(
            c.warning,
            tr("The minimum base rate is 10 FPS. This combination exceeds the requested output."),
        );
    }
    ui.separator();
    if option_action(ui, c, "Launcher", "Create game shortcut", true) {
        model.game_shortcut(owner);
    }
    option_note(
        ui,
        c,
        "Start this saved profile from a shortcut with its selected launch mode.",
    );
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 32.));
    let linked = model.launcher().is_some();
    let choose = if linked {
        row.with_max_x(row.right() - 125.)
    } else {
        row
    };
    if c.button(ui, choose, "Choose launcher", None, Kind::Secondary, true)
        .clicked()
    {
        model.choose_launcher(owner);
    }
    if linked
        && c.button(
            ui,
            row.with_min_x(row.right() - 117.),
            "Remove",
            None,
            Kind::Bare,
            true,
        )
        .clicked()
    {
        model.save_options(None, model.manual_multiplier());
    }
    if let Some(path) = model.launcher() {
        ui.add(egui::Label::new(path.display().to_string()).truncate())
            .on_hover_text(path.display().to_string());
    }
    option_note(
        ui,
        c,
        "Link a launcher to the game's rendering EXE. When one process matches, select Attach to connect.",
    );
    if let Some(addon) = &model.addon {
        ui.separator();
        let status = addon.status();
        let label = if status == AddonStatus::Installed {
            "Remove add-on"
        } else {
            "Install add-on"
        };
        let enabled =
            !model.running() && matches!(status, AddonStatus::Ready | AddonStatus::Installed);
        if option_action(ui, c, "ReShade", label, enabled) {
            model.change_addon();
        }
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
        option_note(ui, c, note);
    }
    if let Some(error) = &model.setup_error {
        ui.colored_label(c.warning, error);
    }
}
