//! GPUI desktop lifecycle, shell events, keyboard routing and overlay focus.
mod editor;
mod limit;
mod target;

use editor::Selection;
use limit::HeldStep;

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
    focus: FocusHandle,
    overlay_focus: FocusHandle,
    overlay_visible: bool,
    edit_focus: FocusHandle,
    selection: Selection,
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
        if !cfg!(test) {
            // The native tray, hotkeys and child lifetime must keep working while hidden.
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(42))
                        .await;
                    if this
                        .update_in(cx, |this, window, cx| this.tick(window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        Self {
            shell: Default::default(),
            model,
            owner,
            graph: Default::default(),
            menu: None,
            language_open: false,
            focus,
            overlay_focus: cx.focus_handle(),
            overlay_visible: false,
            edit_focus,
            selection: Selection::default(),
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
        let editing = self.edit_focus.is_focused(window)
            || self.menu.is_some()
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
        if self.model.picker.is_some() {
            crate::picker::keyboard(self, event, window, cx);
        } else if key == "tab" {
            let advance = |window: &mut Window, cx: &mut App| {
                if stroke.modifiers.shift {
                    window.focus_prev(cx)
                } else {
                    window.focus_next(cx)
                }
            };
            advance(window, cx);
            // When a modal is up, Tab must never activate a dashboard control beneath it.
            if self.overlay_visible && !self.overlay_focus.contains_focused(window, cx) {
                window.focus(&self.overlay_focus, cx);
                advance(window, cx);
                if !self.overlay_focus.contains_focused(window, cx) {
                    window.focus(&self.overlay_focus, cx);
                }
            }
        } else if key == "escape" {
            if self.language_open {
                self.language_open = false;
            } else if self.menu.take().is_none() {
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
            window.focus(&self.focus, cx);
        } else if self.model.panel != Panel::Main || self.menu.is_some() {
            return;
        } else if stroke.modifiers.control && matches!(key, "," | "l" | "s" | "o" | "r") {
            if key != "l" {
                window.focus(&self.focus, cx);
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
        if let Some(layer) = overlay {
            if !self.overlay_visible
                || !self.overlay_focus.contains_focused(window, cx)
                || self.model.picker.is_some()
            {
                window.focus(&self.overlay_focus, cx);
            }
            self.overlay_visible = true;
            surface = surface.child(
                div()
                    .absolute()
                    .inset_0()
                    .track_focus(&self.overlay_focus)
                    .tab_group()
                    .tab_index(0)
                    .tab_stop(false)
                    .child(layer),
            );
        } else if self.overlay_visible {
            self.overlay_visible = false;
            window.focus(&self.focus, cx);
        }
        surface
    }
}

#[cfg(test)]
#[path = "controls_test.rs"]
mod controls_test;
