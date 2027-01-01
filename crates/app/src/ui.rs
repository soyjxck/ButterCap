use crate::{
    chart, dialogs,
    i18n::tr,
    platform,
    shell::{self, Action},
    state::{Controller, Panel},
    theme::*,
};
use buttercap_controller::{MAX, MIN, format_rate, parse_rate, period_ms, same_path};
use eframe::egui::{
    self, Align, Align2, CentralPanel, Color32, Context, CursorIcon, Frame, Id, Key, Modifiers,
    Popup, ResizeDirection, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, Ui,
    ViewportCommand as Window, WidgetInfo, WidgetType, pos2, vec2,
};
use std::time::Duration;
use windows_sys::Win32::Foundation::HWND;

pub struct Desktop {
    shell: shell::Shell,
    model: Controller,
    logo: TextureHandle,
    repeat: Option<(i32, f64, bool)>,
    #[cfg(feature = "verification")]
    testing: Option<crate::verification::Run>,
}

fn edit_id() -> Id {
    Id::new("fps field")
}

impl Desktop {
    pub fn new(model: Controller, logo: TextureHandle) -> Self {
        Self {
            shell: shell::Shell::default(),
            model,
            logo,
            repeat: None,
            #[cfg(feature = "verification")]
            testing: crate::verification::Run::start(),
        }
    }

    fn keyboard(&mut self, ctx: &Context, owner: HWND) {
        let model = &mut self.model;
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
            if model.panel == Panel::Main {
                model.panel = Panel::Guide;
            } else {
                model.close_panel();
            }
            return;
        }
        if model.panel != Panel::Main || Popup::is_any_open(ctx) {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Comma)) {
            model.panel = Panel::Settings;
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::L)) {
            model.focus_edit = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::S)) {
            model.export(owner);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
            model.choose_game(owner);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::R)) {
            model.open_running();
            return;
        }
        if ctx.memory(|mem| mem.has_focus(edit_id())) {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                model.step(1000);
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                model.step(-1000);
            }
        }
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            model.add_game(&path);
        }
    }

    fn titlebar(&mut self, ui: &mut Ui, w: f32, maximized: bool) -> Option<Theme> {
        let c = self.model.theme.palette();
        let p = ui.painter().clone();
        p.rect_filled(rect(0., 0., w, 56.), 0, c.bar);
        line(&p, pos2(0., 55.5), pos2(w, 55.5), 1., c.edge);
        p.image(
            self.logo.id(),
            rect(23., 11., 34., 34.),
            rect(0., 0., 1., 1.),
            Color32::WHITE,
        );
        words(&p, pos2(66., 28.5), "ButterCap", bold(20.), c.text);
        let bar = ui.interact(
            rect(5., 5., w - 530., 50.),
            ui.id().with("drag"),
            Sense::click_and_drag(),
        );
        if bar.double_clicked() {
            ui.ctx().send_viewport_cmd(Window::Maximized(!maximized));
        } else if bar.drag_started() {
            ui.ctx().send_viewport_cmd(Window::StartDrag);
        }
        if c.button(
            ui,
            rect(w - 524., 10., 40., 36.),
            "Settings",
            Some(Glyph::Settings),
            Kind::Bare,
            true,
        )
        .on_hover_text("Ctrl+,")
        .clicked()
        {
            self.model.panel = Panel::Settings;
        }
        let next_theme = self.model.theme.menu(ui, rect(w - 478., 10., 102., 36.));
        let count = self.model.running_games.len();
        if c.button(
            ui,
            rect(w - 369., 10., 136., 36.),
            "Attach",
            Some(Glyph::Game),
            if count == 0 {
                Kind::Secondary
            } else {
                Kind::Strong
            },
            true,
        )
        .on_hover_text(format!("Running games ({count})  ·  Ctrl+R"))
        .clicked()
        {
            self.model.open_running();
        }
        if count > 0 {
            let at = pos2(w - 248., 28.);
            p.circle_filled(at, 10., c.on_selected);
            middle(
                &p,
                at,
                if count > 9 {
                    "9+".into()
                } else {
                    count.to_string()
                },
                bold(11.),
                c.selected,
            );
        }
        if c.button(
            ui,
            rect(w - 228., 10., 81., 36.),
            if self.model.updates.available() {
                "Update"
            } else {
                "Guide"
            },
            (!self.model.updates.available()).then_some(Glyph::Help),
            if self.model.updates.available() {
                Kind::Strong
            } else {
                Kind::Bare
            },
            true,
        )
        .on_hover_text("Guide and updates  ·  F1")
        .clicked()
        {
            self.model.panel = Panel::Guide;
        }
        line(&p, pos2(w - 139., 18.), pos2(w - 139., 38.), 1., c.outline);
        let zoom = if maximized {
            ("Restore", Glyph::Restore)
        } else {
            ("Maximize", Glyph::Max)
        };
        for (i, (name, glyph)) in [("Minimize", Glyph::Minus), zoom, ("Close", Glyph::Close)]
            .into_iter()
            .enumerate()
        {
            if c.button(
                ui,
                rect(w - 130. + i as f32 * 41.5, 7., 40., 42.),
                name,
                Some(glyph),
                Kind::Bare,
                true,
            )
            .clicked()
            {
                ui.ctx().send_viewport_cmd(match i {
                    0 => Window::Minimized(true),
                    1 => Window::Maximized(!maximized),
                    _ => Window::Close,
                });
            }
        }
        next_theme
    }

    fn target(&mut self, ui: &mut Ui, w: f32, owner: HWND) {
        let c = self.model.theme.palette();
        let model = &mut self.model;
        let p = ui.painter().clone();
        let bounds = rect(24., 76., w - 344., 63.);
        let active = &model.active;
        let pick = action(ui, "choose target", bounds, true, || {
            WidgetInfo::labeled(
                WidgetType::ComboBox,
                true,
                format!("Select application, {}", active.title()),
            )
        });
        let open = Popup::is_id_open(ui.ctx(), Id::new("targets menu"));
        let border = if pick.hovered() || open {
            c.trace
        } else {
            c.edge
        };
        p.rect(
            bounds,
            11,
            c.surface,
            Stroke::new(1_f32, border),
            StrokeKind::Inside,
        );
        p.rect_filled(rect(36., 87.5, 39., 39.), 10, c.well);
        icon(
            &p,
            pos2(55.5, 107.),
            if active.demo {
                Glyph::Orbit
            } else {
                Glyph::Game
            },
            c.trace,
        );
        clipped(
            &p,
            rect(86., 87., bounds.width() - 102., 24.),
            &active.title(),
            bold(16.),
            c.text,
        );
        clipped(
            &p,
            rect(86., 109., bounds.width() - 102., 19.),
            &model.active_detail(),
            body(12.5),
            c.secondary,
        );
        icon(
            &p,
            pos2(bounds.right() - 23., 107.5),
            Glyph::Down,
            c.secondary,
        );
        c.focus(&p, &pick, 11);
        let pick = pick.on_hover_text(format!("Select an application\n{}", active.path.display()));
        let mut next = None;
        Popup::menu(&pick)
            .id(Id::new("targets menu"))
            .width(bounds.width())
            .frame(Frame::popup(ui.style()).inner_margin(6).corner_radius(11))
            .show(|ui| {
                ui.set_min_width(bounds.width() - 12.);
                ScrollArea::vertical()
                    .max_height(332.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (i, target) in model.targets.iter().enumerate() {
                            let selected =
                                target.id() == active.id() && same_path(&target.path, &active.path);
                            let (row, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 53.),
                                Sense::click(),
                            );
                            response.widget_info(|| {
                                WidgetInfo::selected(
                                    WidgetType::SelectableLabel,
                                    true,
                                    selected,
                                    target.title(),
                                )
                            });
                            let p = ui.painter();
                            if response.hovered() || response.has_focus() || selected {
                                p.rect_filled(
                                    row,
                                    8,
                                    if response.hovered() { c.hover } else { c.well },
                                );
                            }
                            let l = row.left() + 14.;
                            clipped(
                                p,
                                rect(l, row.top() + 4., row.width() - 48., 23.),
                                &target.title(),
                                bold(15.),
                                c.text,
                            );
                            clipped(
                                p,
                                rect(l, row.top() + 26., row.width() - 48., 20.),
                                &model.detail(target),
                                body(12.),
                                c.secondary,
                            );
                            if selected {
                                icon(
                                    p,
                                    pos2(row.right() - 19., row.center().y),
                                    Glyph::Check,
                                    c.text,
                                );
                            }
                            c.focus(p, &response, 8);
                            if response
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text(target.path.display().to_string())
                                .clicked()
                            {
                                next = Some(i);
                                ui.close();
                            }
                        }
                    });
            });
        if let Some(index) = next {
            model.select(index);
        }
        let second = rect(w - 309., 76., 138., 63.);
        if model.active.demo {
            if model.demo.is_some() {
                let label = if model.stopping {
                    "Stopping…"
                } else {
                    "Stop demo"
                };
                if c.button(
                    ui,
                    second,
                    label,
                    Some(Glyph::Stop),
                    Kind::Secondary,
                    !model.stopping,
                )
                .clicked()
                {
                    model.toggle_demo(owner);
                }
            } else {
                p.rect(
                    second,
                    11,
                    c.surface,
                    Stroke::new(1_f32, c.edge),
                    StrokeKind::Inside,
                );
                let split = second.right() - 40.;
                line(
                    &p,
                    pos2(split, second.top() + 15.),
                    pos2(split, second.bottom() - 15.),
                    1.,
                    c.edge,
                );
                let start = second.with_max_x(split).shrink(3.);
                if c.button(ui, start, "Start demo", None, Kind::Bare, true)
                    .clicked()
                {
                    model.toggle_demo(owner);
                }
                let chooser = c
                    .button(
                        ui,
                        second.with_min_x(split).shrink(3.),
                        "Demo renderer",
                        Some(Glyph::Down),
                        Kind::Bare,
                        true,
                    )
                    .on_hover_text("Choose Direct3D 11 or OpenGL for Orbit");
                Popup::menu(&chooser)
                    .id(Id::new("orbit renderer"))
                    .width(174.)
                    .frame(
                        Frame::popup(ui.style())
                            .inner_margin(6)
                            .fill(c.surface)
                            .corner_radius(12),
                    )
                    .show(|ui| {
                        for (gl, label) in [(false, "Direct3D 11"), (true, "OpenGL")] {
                            let (row, _) = ui.allocate_exact_size(vec2(162., 36.), Sense::hover());
                            let kind = Kind::Choice(model.orbit_gl() == gl);
                            if c.button(ui, row, label, None, kind, true).clicked() {
                                model.set_orbit_gl(gl);
                                ui.close();
                            }
                        }
                    });
            }
        } else if let Some(app) = model.detected().cloned() {
            // Keep this shortcut distinct from the title bar's Attach button.
            // A process change between press and release must cancel the click.
            let mut quick = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("detected", app.pid, &app.path))
                    .max_rect(second),
            );
            if c.button(
                &mut quick,
                second.with_max_x(second.right() - 44.),
                "Attach",
                None,
                Kind::Strong,
                true,
            )
            .on_hover_text(format!("{}  ·  PID {}", app.path.display(), app.pid))
            .clicked()
            {
                model.attach_process(&app);
            }
            if c.button(
                &mut quick,
                second.with_min_x(second.right() - 41.),
                "Game setup",
                Some(Glyph::Settings),
                Kind::Secondary,
                true,
            )
            .clicked()
            {
                model.setup_game();
            }
        } else if c
            .button(
                ui,
                second,
                if model.running() {
                    "Game setup"
                } else {
                    "Play options"
                },
                Some(if model.running() {
                    Glyph::Game
                } else {
                    Glyph::Play
                }),
                Kind::Secondary,
                true,
            )
            .clicked()
        {
            model.setup_game();
        }
        if c.button(
            ui,
            rect(w - 162., 76., 138., 63.),
            "Add game",
            Some(Glyph::Plus),
            Kind::Primary,
            true,
        )
        .on_hover_text("Select a game EXE or drop it here  ·  Ctrl+O")
        .clicked()
        {
            model.choose_game(owner);
        }
    }

    fn limit(&mut self, ui: &mut Ui, w: f32) {
        let c = self.model.theme.palette();
        let p = ui.painter().clone();
        let model = &mut self.model;
        let profile = model.profile();
        let (_, ceiling) = model.graph_limits();
        let base = model.base_request();
        let effective = if ceiling == 0 {
            base
        } else if base == 0 {
            ceiling
        } else {
            base.min(ceiling)
        };
        c.card(&p, rect(24., 154., w - 48., 143.));
        let title = words(&p, pos2(46., 187.), "Frame limit", bold(18.), c.text);
        let x = title.right() + 16.;
        line(&p, pos2(x, 180.), pos2(x, 196.), 1., c.edge);
        let msg = match (effective, profile.enabled) {
            _ if model.detached() => format!("{}  ·  {}", tr("Detached"), tr("Edit limit")),
            (_, true) if model.multiplier() > 1 => format!(
                "{}×  ·  {} {}  ·  {:.2} ms",
                model.multiplier(),
                format_rate(effective),
                tr("base FPS"),
                period_ms(effective)
            ),
            _ if model.steam_waiting() => format!("Steam  ·  {}", tr("No connection")),
            _ if !model.mode().live() => "Applies at launch".into(),
            (0, _) => "No ButterCap limit".into(),
            (rate, true) if rate == profile.milli_fps => {
                format!("{:.2} {}", period_ms(rate), tr("ms per frame"))
            }
            (rate, _) => format!(
                "{}  ·  {} FPS  ·  {:.2} ms",
                tr("Ceiling"),
                format_rate(rate),
                period_ms(rate)
            ),
        };
        let toggle_label = tr(if profile.enabled { "On" } else { "Off" });
        let toggle_text = p.layout_no_wrap(
            toggle_label.into(),
            bold(14.),
            if profile.enabled { c.text } else { c.secondary },
        );
        let toggle_width = (toggle_text.size().x + 68.).max(88.);
        let toggle = rect(w - 42. - toggle_width, 166., toggle_width, 43.);
        clipped(
            &p,
            rect(x + 15., 174., toggle.left() - x - 22., 28.),
            &msg,
            body(13.5),
            c.secondary,
        );

        let response = ui
            .interact(toggle, ui.id().with("limit on"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::Checkbox,
                true,
                profile.enabled,
                tr("Frame limit"),
            )
        });
        p.galley(
            pos2(
                w - 103. - toggle_text.size().x,
                188. - toggle_text.size().y / 2.,
            ),
            toggle_text,
            c.text,
        );
        let track = rect(w - 93., 175., 46., 25.);
        p.rect(
            track,
            13,
            if profile.enabled { c.selected } else { c.well },
            Stroke::new(
                1_f32,
                if response.hovered() {
                    c.trace
                } else if profile.enabled {
                    c.selected
                } else {
                    c.outline
                },
            ),
            StrokeKind::Inside,
        );
        p.circle_filled(
            pos2(
                track.left() + if profile.enabled { 33.5 } else { 12.5 },
                track.center().y,
            ),
            8.3,
            if profile.enabled {
                c.on_selected
            } else {
                c.secondary
            },
        );
        c.focus(&p, &response, 13);
        if response
            .on_hover_text(if model.mode().live() {
                tr("Toggle limit")
            } else {
                "Save a request for the next launch. The running game is unchanged."
            })
            .clicked()
        {
            model.set(buttercap_controller::Profile {
                enabled: !profile.enabled,
                ..profile
            });
        }

        let field = rect(46., 217., 237., 60.);
        let focused = ui.ctx().memory(|mem| mem.has_focus(edit_id()));
        let confirmed = focused && ui.input(|i| i.key_pressed(Key::Enter));
        let invalid = focused && parse_rate(&model.edit).is_none();
        let color = if invalid {
            c.warning
        } else if focused {
            c.trace
        } else {
            c.outline
        };
        p.rect(
            field,
            10,
            c.input,
            Stroke::new(if focused { 1.7_f32 } else { 1_f32 }, color),
            StrokeKind::Inside,
        );
        let value_font = bold(if model.edit.chars().count() > 6 {
            22.
        } else {
            28.
        });
        let editor = rect(93., 223., 114., 48.);
        let mut edit_ui = ui.new_child(egui::UiBuilder::new().max_rect(editor));
        let mut edit = TextEdit::singleline(&mut model.edit)
            .id(edit_id())
            .font(value_font)
            .frame(false)
            .margin(0)
            .char_limit(8)
            .text_color(if invalid { c.warning } else { c.text })
            .min_size(editor.size())
            .desired_width(editor.width())
            .horizontal_align(Align::Center)
            .vertical_align(Align::Center)
            .show(&mut edit_ui);
        let width = edit.galley.size().x;
        words(
            &p,
            pos2((editor.center().x + width / 2. + 8.).min(210.), 248.5),
            "FPS",
            bold(12.),
            c.secondary,
        );
        if model.focus_edit || edit.response.gained_focus() {
            model.focus_edit = false;
            edit.response.request_focus();
            use egui::text::{CCursor, CCursorRange};
            edit.state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(model.edit.chars().count()),
            )));
            edit.state.store(ui.ctx(), edit_id());
        }
        if edit.response.lost_focus() {
            // egui surrenders focus for Escape at the beginning of the pass.
            // Check here, before treating ordinary focus loss as a commit.
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                model.reset_edit();
            } else {
                model.commit_edit(confirmed);
            }
        }
        edit.response
            .on_hover_text("10–1000 FPS  ·  Up to three decimals  ·  Ctrl+L");
        let now = ui.input(|i| i.time);
        let mut held = false;
        for (x, name, symbol, delta, enabled) in [
            (
                50.,
                "Decrease by 1 FPS",
                Glyph::Minus,
                -1000,
                profile.milli_fps > MIN,
            ),
            (
                237.,
                "Increase by 1 FPS",
                Glyph::Plus,
                1000,
                profile.milli_fps < MAX,
            ),
        ] {
            let b = c.button(
                ui,
                rect(x, 224., 42., 46.),
                name,
                Some(symbol),
                Kind::Bare,
                enabled,
            );
            let (due, repeated) = self
                .repeat
                .filter(|(d, _, _)| *d == delta)
                .map(|(_, t, b)| (t, b))
                .unwrap_or((now + 0.42, false));
            if b.is_pointer_button_down_on() && enabled {
                held = true;
                if now >= due {
                    model.step(delta);
                    self.repeat = Some((delta, now + 0.085, true));
                } else {
                    self.repeat = Some((delta, due, repeated));
                }
                ui.ctx().request_repaint_after(Duration::from_millis(35));
            }
            if b.clicked() && !repeated {
                model.step(delta);
            }
        }
        if !held {
            self.repeat = None;
        }
        let room = w - 350.;
        let count = PRESETS.len() as f32;
        let width = (room - (count - 1.) * 6.) / count;
        for (i, value) in PRESETS.into_iter().enumerate() {
            let active = profile.enabled && profile.milli_fps == value * 1000;
            let bounds = rect(303. + i as f32 * (width + 6.), 226., width, 42.);
            if c.button(
                ui,
                bounds,
                &value.to_string(),
                None,
                Kind::Choice(active),
                true,
            )
            .on_hover_text(format!(
                "{}  ·  {value} FPS  ·  {:.2} ms",
                tr("Limit"),
                period_ms(buttercap_ipc::base_rate(value * 1000, model.multiplier()))
            ))
            .clicked()
            {
                model.rate(value * 1000);
            }
        }
    }

    fn footer(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let c = self.model.theme.palette();
        let model = &self.model;
        let p = ui.painter();
        let issue = model.issue();
        let summary = if model.frames.samples.is_empty() {
            if model.saving() {
                "Saving profile…".to_owned()
            } else {
                "Settings saved per app".to_owned()
            }
        } else {
            format!(
                "{} {}  ·  {:.2} ms {}",
                model.frames.samples.len(),
                tr("intervals"),
                model.frames.mean_wait_ms,
                tr("average wait")
            )
        };
        let right = p.text(
            pos2(w - 27., h - 24.),
            Align2::RIGHT_CENTER,
            tr(&summary),
            body(12.5),
            c.secondary,
        );
        let message = issue.as_deref().unwrap_or_else(|| {
            if model.frozen() && model.active.session.is_none() {
                "Graph frozen  ·  Disconnected. You can still export these frames."
            } else if model.frozen() {
                "Graph frozen  ·  The limiter keeps running."
            } else if model.detached() {
                "Choose Attach to resume live control."
            } else if model.steam_waiting() {
                "Steam reports this title running. Waiting for a ButterCap connection."
            } else if model.active.session.is_some() {
                if model.active.session.as_ref().is_some_and(|s| {
                    matches!(
                        s.source,
                        buttercap_ipc::FrameSource::GodotD3D12
                            | buttercap_ipc::FrameSource::GodotOpenGl
                    )
                }) {
                    "Godot main loop intervals  ·  Last 10 seconds"
                } else {
                    "CPU intervals before presentation  ·  Last 10 seconds"
                }
            } else if model.active.demo {
                "Add a game or start the built-in demo."
            } else if !model.mode().live() {
                "The engine handles this limit. Changes apply on the next launch."
            } else if model.launch_age().is_some() {
                if model.mode().uses_vulkan() {
                    "Waiting for the selected EXE to present a Vulkan frame."
                } else if model.mode().uses_dxgi_injection() {
                    "Waiting for the selected EXE to present through the runtime DirectDraw, Direct3D 8–12 or OpenGL hook."
                } else if model.mode().uses_dxgi_proxy() {
                    "Waiting for the selected EXE to present through the managed DXGI proxy."
                } else {
                    "Waiting for the game's ButterCap integration."
                }
            } else {
                "Choose Play options to start your game with ButterCap."
            }
        });
        let left = rect(27., h - 40., right.left() - 42., 32.);
        let elided = clipped(
            p,
            left,
            message,
            body(12.5),
            if issue.is_some() {
                c.warning
            } else {
                c.secondary
            },
        );
        if model.panel == Panel::Main && !Popup::is_any_open(ui.ctx()) {
            let hint = format!("{}  ·  Ctrl+R", tr("Running games"));
            let tooltip = if elided || issue.is_some() {
                format!("{}\n{hint}", tr(message))
            } else {
                hint
            };
            if ui
                .interact(
                    rect(24., h - 40., w - 48., 32.),
                    ui.id().with("notification"),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(tooltip)
                .double_clicked()
            {
                self.model.open_running();
            }
        }
    }

    fn draw(&mut self, ctx: &Context, owner: HWND) {
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let editing = ctx
            .memory(|mem| mem.has_focus(edit_id()) || mem.had_focus_last_frame(edit_id()))
            || Popup::is_any_open(ctx);
        let delay = self.model.tick(editing, minimized);
        let settings = &self.model.settings;
        let options = shell::Options {
            hotkeys: settings.hotkeys,
            tray: settings.tray,
            topmost: settings.topmost,
            gamepad: settings.gamepad,
            pad_target: (settings.gamepad && self.model.panel == Panel::Main && !editing)
                .then(|| Id::new((&self.model.active.path, self.model.active.id()))),
        };
        for action in self.shell.update(owner, ctx, options) {
            self.apply_action(action);
        }
        ctx.request_repaint_after(delay);
        if minimized {
            return;
        }
        self.keyboard(ctx, owner);
        let c = self.model.theme.palette();
        let next_theme = CentralPanel::default()
            .frame(Frame::NONE.fill(c.canvas))
            .show(ctx, |ui| {
                let size = ui.max_rect().size();
                let (w, h) = (size.x.max(684.), size.y.max(598.));
                let next_theme = self.titlebar(ui, w, maximized);
                self.target(ui, w, owner);
                self.limit(ui, w);
                chart::show(
                    ui,
                    &mut self.model,
                    rect(24., 313., w - 48., h - 361.),
                    owner,
                );
                self.footer(ui, w, h);
                if !maximized && self.model.panel == Panel::Main && !Popup::is_any_open(ctx) {
                    resize(ctx, w, h);
                }
                if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
                    ui.painter()
                        .rect_filled(rect(0., 0., w, h), 0, c.canvas.gamma_multiply(0.96));
                    ui.painter().rect_stroke(
                        rect(18., 18., w - 36., h - 36.),
                        16,
                        Stroke::new(2_f32, c.trace),
                        StrokeKind::Inside,
                    );
                    icon(
                        ui.painter(),
                        pos2(w / 2., h / 2. - 29.),
                        Glyph::Game,
                        c.trace,
                    );
                    middle(
                        ui.painter(),
                        pos2(w / 2., h / 2. + 9.),
                        "Drop the game’s EXE to add a profile",
                        bold(22.),
                        c.text,
                    );
                }
                next_theme
            })
            .inner;
        dialogs::show(ctx, &mut self.model, owner);
        if let Some(theme) = next_theme {
            self.model.theme = theme;
            theme.apply(ctx);
            if theme.save(&self.model.folder).is_err() {
                self.model.inform(
                    "Couldn’t save ButterCap.theme. This theme applies for this session only.",
                );
            }
        }
        #[cfg(feature = "verification")]
        if let Some(verification) = &mut self.testing {
            verification.tick(ctx, &mut self.model, owner);
        }
    }

    fn apply_action(&mut self, action: Action) {
        let m = &mut self.model;
        match action {
            Action::ToggleLimit => {
                let mut profile = m.profile();
                profile.enabled = !profile.enabled;
                m.set(profile);
            }
            Action::Step(delta) => m.rate(
                m.profile()
                    .milli_fps
                    .saturating_add_signed(delta)
                    .clamp(MIN, MAX),
            ),
            Action::TogglePin => {
                m.settings.topmost = !m.settings.topmost;
                m.persist_settings();
            }
            Action::NextTarget(offset) if m.panel == Panel::Main && !m.targets.is_empty() => {
                let i = m
                    .targets
                    .iter()
                    .position(|t| t.id() == m.active.id() && same_path(&t.path, &m.active.path))
                    .unwrap_or_default();
                m.select((i as i32 + offset).rem_euclid(m.targets.len() as i32) as usize);
            }
            Action::NextTarget(_) => {}
            Action::Error(message) => {
                if m.panel == Panel::Settings {
                    m.settings_message = Some(message.clone());
                }
                m.inform(message);
            }
        }
    }
}

impl eframe::App for Desktop {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.draw(ctx, platform::hwnd(frame));
    }
}

fn resize(ctx: &Context, w: f32, h: f32) {
    use ResizeDirection::*;
    let Some(pt) = ctx.pointer_hover_pos() else {
        return;
    };
    let (x, y) = (pt.x, pt.y);
    let (dir, icon) = if x < 10. && y < 10. {
        (NorthWest, CursorIcon::ResizeNwSe)
    } else if x > w - 10. && y < 10. {
        (NorthEast, CursorIcon::ResizeNeSw)
    } else if x < 10. && y > h - 10. {
        (SouthWest, CursorIcon::ResizeNeSw)
    } else if x > w - 10. && y > h - 10. {
        (SouthEast, CursorIcon::ResizeNwSe)
    } else if x < 5. {
        (West, CursorIcon::ResizeHorizontal)
    } else if x > w - 5. {
        (East, CursorIcon::ResizeHorizontal)
    } else if y < 5. {
        (North, CursorIcon::ResizeVertical)
    } else if y > h - 5. {
        (South, CursorIcon::ResizeVertical)
    } else {
        return;
    };
    ctx.set_cursor_icon(icon);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(Window::BeginResize(dir));
    }
}

#[cfg(test)]
#[path = "controls_test.rs"]
mod controls_test;
