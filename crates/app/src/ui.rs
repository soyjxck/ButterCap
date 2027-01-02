//! GPUI desktop lifecycle, shell events, keyboard routing and overlay focus.
mod editor;
mod limit;
mod list;
mod target;

use editor::Selection;
use limit::HeldStep;
pub(crate) use target::{ATTACH_TIMEOUT, connection_hint, demo_starting, runtime_message};

use crate::{
    chart, dial, dialogs, platform,
    shell::{self, Action},
    state::{Controller, Panel},
    theme::at,
    toolbar,
};
use buttercap_controller::{MAX, MIN, same_path};
use gpui::{prelude::*, *};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsIconic};

const TICK: Duration = Duration::from_millis(42);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Themes,
    Profiles,
    Targets,
    Renderer,
}

pub struct Desktop {
    shell: shell::Shell,
    pub model: Controller,
    pub owner: HWND,
    pub graph: chart::Graph,
    pub menu: Option<Menu>,
    pub language_open: bool,
    pub(crate) question: Option<dialogs::Question>,
    pub(crate) list: list::List,
    focus: FocusHandle,
    /// Tracked by the panel or menu that is in front.
    pub(crate) overlay_focus: FocusHandle,
    // The picker temporarily replaces Game options in the render tree.
    // Keep its openers' handles alive until it returns.
    pub(crate) launcher_focus: FocusHandle,
    pub(crate) shortcut_focus: FocusHandle,
    // What had focus before each open panel or menu, the one in front last.
    openers: Vec<Option<FocusHandle>>,
    edit_focus: FocusHandle,
    selection: Selection,
    // What the limit switch showed when the mouse button went down.
    pressed: Option<bool>,
    repeat: Option<HeldStep>,
    started: Instant,
    redraw: Instant,
    #[cfg(feature = "verification")]
    testing: Option<crate::verification::Run>,
}

pub struct Layout {
    pub bar: f32,
    pub split: f32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub dial_x: f32,
    pub dial_y: f32,
    pub dial_size: f32,
}
impl Layout {
    fn new(w: f32, h: f32) -> Self {
        let bar = (h * 0.055).clamp(41., 54.);
        let split = (h * 0.65).min(h - 209.).round();
        let margin = (w * 0.022).max(16.);
        let x = (w * 0.534).min(w - margin - 363.);
        let height = (split - bar).min(w * 0.55).min(630.);
        let width = w - x - margin;
        let dial_size = (x - margin - 18.).min(height * 0.93);
        Self {
            bar,
            split,
            x,
            y: (bar + split - height) * 0.5,
            w: width,
            h: height,
            scale: (width / 705.).min(height / 590.),
            dial_x: (x + margin - 18. - dial_size) * 0.5,
            dial_y: (bar + split - dial_size) * 0.5,
            dial_size,
        }
    }
    fn row(&self, center: f32, height: f32) -> Div {
        at(
            self.x,
            self.y + self.h * center - height / 2.,
            self.w,
            height,
        )
        .flex()
        .items_center()
    }
}

impl Desktop {
    pub fn new(model: Controller, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let edit_focus = cx.focus_handle().tab_stop(true);
        window.focus(&focus, cx);
        let owner = if cfg!(test) {
            std::ptr::null_mut()
        } else {
            platform::hwnd(window)
        };
        if !owner.is_null() {
            platform::set_icon(owner);
        }
        cx.on_focus(&edit_focus, window, |this, _, cx| {
            this.selection.all(&this.model.edit);
            cx.notify();
        })
        .detach();
        cx.on_blur(&edit_focus, window, |this, _, cx| {
            this.model.commit_edit(false);
            cx.notify();
        })
        .detach();
        // A control can disappear while it has focus, as Attach does once it is
        // pressed. Move on to its panel, or keys do nothing until a click.
        cx.on_focus_lost(window, |this, window, cx| {
            let next = window
                .focus_lost_restore_target(cx)
                .unwrap_or_else(|| this.focus.clone());
            window.focus(&next, cx);
        })
        .detach();
        if !cfg!(test) {
            // The native tray, hotkeys and child lifetime must keep working while hidden.
            every_tick(window, cx, Self::tick);
        }
        Self {
            shell: Default::default(),
            model,
            owner,
            graph: Default::default(),
            menu: None,
            language_open: false,
            question: None,
            list: Default::default(),
            focus,
            overlay_focus: cx.focus_handle(),
            launcher_focus: cx.focus_handle().tab_stop(true),
            shortcut_focus: cx.focus_handle().tab_stop(true),
            openers: Vec::new(),
            edit_focus,
            selection: Selection::default(),
            pressed: None,
            repeat: None,
            started: Instant::now(),
            redraw: Instant::now(),
            #[cfg(feature = "verification")]
            testing: crate::verification::Run::start(),
        }
    }
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // SAFETY: The handle belongs to this GPUI window for the duration of the update.
        let minimized = !self.owner.is_null() && unsafe { IsIconic(self.owner) != 0 };
        // The number field and an open menu keep their focus while a game is in
        // front. They only count as in use while this window is.
        let editing = window.is_window_active()
            && (self.edit_focus.is_focused(window) || self.menu.is_some())
            || self.model.picker.is_some();
        let delay = self.model.tick(editing, minimized);
        let settings = &self.model.settings;
        let options = shell::Options {
            theme: self.model.theme,
            hotkeys: settings.hotkeys,
            tray: settings.tray,
            topmost: settings.topmost,
            gamepad: settings.gamepad,
            pad_target: (settings.gamepad && self.model.panel == Panel::Main && !editing).then(
                || {
                    let mut hash = DefaultHasher::new();
                    (&self.model.active.path, self.model.active.id()).hash(&mut hash);
                    hash.finish()
                },
            ),
        };
        for action in self.shell.update(self.owner, options) {
            self.apply_action(action);
            cx.notify();
        }
        let now = Instant::now();
        if !window.is_window_active()
            || self.model.panel != Panel::Main
            || self.model.picker.is_some()
        {
            self.repeat = None;
            self.pressed = None;
        }
        self.repeat_step(now, cx);
        if !minimized && now >= self.redraw {
            self.redraw = now + delay;
            cx.notify();
        }
        #[cfg(feature = "verification")]
        if let Some(verification) = &mut self.testing {
            verification.tick(window, cx, &mut self.model, self.owner);
            cx.notify();
        }
    }
    fn keyboard(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let key = stroke.key.as_str();
        let modifiers = stroke.modifiers;
        if modifiers.alt && !modifiers.control && matches!(key, "f4" | "space") {
            // Windows closes the window or opens its menu, even from a text field.
            return;
        }
        if self.model.picker.is_some() {
            // The picker leaves characters and Alt+F4 to Windows.
            return crate::picker::keyboard(self, event, window, cx);
        } else if key == "tab" {
            self.move_focus(modifiers.shift, window, cx);
        } else if key == "escape" {
            if self.language_open {
                self.language_open = false;
            } else if self.question.take().is_none() && self.menu.take().is_none() {
                if self.model.panel != Panel::Main {
                    self.model.close_panel();
                } else if self.edit_focus.is_focused(window) {
                    self.model.reset_edit();
                }
            }
            window.focus(&self.focus, cx);
        } else if key == "f1" {
            self.menu = None;
            self.language_open = false;
            if self.model.panel == Panel::Main {
                self.model.panel = Panel::Guide;
            } else {
                self.model.close_panel();
            }
            self.leave_field(window, cx);
        } else if self.model.panel != Panel::Main || self.menu.is_some() {
            return;
        } else if stroke.modifiers.control && matches!(key, "," | "l" | "s" | "o" | "r") {
            if key != "l" {
                self.leave_field(window, cx);
            }
            match key {
                "," => self.model.panel = Panel::Settings,
                "l" => {
                    window.focus(&self.edit_focus, cx);
                    self.selection.all(&self.model.edit);
                }
                "s" => self.model.export(),
                "o" => self.model.choose_game(),
                "r" => self.model.open_running(),
                _ => {}
            }
        } else if self.edit_focus.is_focused(window) {
            self.edit_key(stroke, window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    // Apply a typed rate before a panel opens. Any other control keeps the
    // focus, so closing the panel can return to it.
    fn leave_field(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit_focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
    }

    fn move_focus(&self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        let overlay = &self.overlay_focus;
        if !self.openers.is_empty() && !overlay.contains_focused(window, cx) {
            // Tab must never activate a dashboard control beneath a panel or
            // menu. Wrap around the controls inside it instead.
            let mut stops = Vec::new();
            window.focus(overlay, cx);
            loop {
                window.focus_next(cx);
                match window.focused(cx) {
                    Some(stop)
                        if overlay.contains(&stop, window) && stops.first() != Some(&stop) =>
                    {
                        stops.push(stop);
                    }
                    _ => break,
                }
            }
            let next = if back { stops.last() } else { stops.first() };
            window.focus(next.unwrap_or(overlay), cx);
        }
        self.list.reveal(window);
    }

    // Move focus into a panel or menu that opened, and back to the control that
    // opened it afterwards. If that is gone, on_focus_lost finds another.
    fn follow_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picking = self.model.picker.is_some();
        let open = [
            self.model.panel != Panel::Main,
            picking,
            self.menu.is_some(),
            self.language_open,
            self.question.is_some(),
        ];
        let depth = open.into_iter().filter(|open| *open).count();
        let next = if depth > self.openers.len() {
            self.openers.resize(depth, window.focused(cx));
            Some(self.overlay_focus.clone())
        } else if depth < self.openers.len() {
            let opener = self.openers.drain(depth..).next().flatten();
            Some(opener.unwrap_or_else(|| self.focus.clone()))
        } else if depth > 0 && (picking || !self.overlay_focus.contains_focused(window, cx)) {
            Some(self.overlay_focus.clone())
        } else {
            None
        };
        if let Some(next) = next {
            window.focus(&next, cx);
        }
        if depth == 0 {
            self.list = Default::default();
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
            Action::NextTarget(offset)
                if m.panel == Panel::Main && m.picker.is_none() && !m.targets.is_empty() =>
            {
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

/// Call `step` for as long as the view exists. Skip a turn while the app is
/// busy, such as behind a system dialog. Nothing else restarts this loop.
fn every_tick<V: 'static>(
    window: &Window,
    cx: &mut Context<V>,
    step: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    cx.spawn_in(window, async move |view, cx| {
        while view.upgrade().is_some() {
            cx.background_executor().timer(TICK).await;
            let _ = view.update_in(cx, &step);
        }
    })
    .detach();
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let w = f32::from(viewport.width).max(crate::MIN_SIZE[0]);
        let h = f32::from(viewport.height).max(crate::MIN_SIZE[1]);
        let layout = Layout::new(w, h);
        let theme = self.model.theme;
        let c = theme.colors();
        let active = self.model.panel == Panel::Main && self.model.picker.is_none();
        if !active {
            self.menu = None;
        }
        if self.model.panel != Panel::Settings {
            self.language_open = false;
        }
        if self.model.panel != Panel::Running {
            self.question = None;
        }
        let moving =
            self.model.receiving && active && (self.model.active.demo || window.is_window_active());
        if moving {
            window.request_animation_frame();
        }
        let elapsed = if self.model.receiving {
            self.started.elapsed().as_secs_f32()
        } else {
            0.
        };
        let mut surface = div()
            .id("desktop")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .font_family("Segoe UI")
            .text_color(rgb(c.text))
            .bg(rgb(c.canvas))
            .on_key_down(cx.listener(Self::keyboard))
            .child(toolbar::show(self, window, cx, w, layout.bar))
            .child(
                at(
                    layout.dial_x,
                    layout.dial_y,
                    layout.dial_size,
                    layout.dial_size,
                )
                .child(dial::show(theme, elapsed, layout.dial_size)),
            )
            .child(self.target(&layout, window, cx))
            .child(self.limit(&layout, window, cx))
            .child(at(0., layout.split, w, h - layout.split).child(chart::show(
                self,
                window,
                cx,
                w,
                h - layout.split,
            )));
        if active {
            surface = surface
                .drag_over::<ExternalPaths>(move |style, _paths, _, _| {
                    style.border_2().border_color(rgb(c.trace))
                })
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    if let Some(path) = paths.0.first() {
                        this.menu = None;
                        this.model.add_game(path);
                        cx.notify();
                    }
                }));
        }
        let overlay = if self.model.picker.is_some() {
            Some(crate::picker::show(self, cx))
        } else if self.model.panel != Panel::Main {
            Some(dialogs::show(self, cx))
        } else {
            self.menu
                .map(|menu| toolbar::menu(self, cx, menu, w, h, &layout))
        };
        self.follow_panels(window, cx);
        if let Some(layer) = overlay {
            surface = surface.child(
                div()
                    .absolute()
                    .inset_0()
                    .tab_group()
                    .tab_index(0)
                    .tab_stop(false)
                    .child(layer),
            );
        }
        surface
    }
}

#[cfg(test)]
#[path = "controls_test.rs"]
mod controls_test;
