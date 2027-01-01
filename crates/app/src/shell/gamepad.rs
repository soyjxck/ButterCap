//! Optional controller input. No input is sent to Windows or to games.
mod native;
use super::Command;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Input::XboxController::*;

const CHORD: u16 = XINPUT_GAMEPAD_BACK | XINPUT_GAMEPAD_START;
const DIRECTIONS: u16 = XINPUT_GAMEPAD_DPAD_UP | XINPUT_GAMEPAD_DPAD_DOWN;
const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_INTERVAL: Duration = Duration::from_millis(80);
type Slots = [Option<u16>; XUSER_MAX_COUNT as usize];

#[derive(Default)]
pub(super) struct Gamepad {
    buttons: Slots,
    native: Option<native::Feed>,
    native_generation: Option<u64>,
    scan_at: Option<Instant>,
    focused: bool,
    repeat: Option<Repeat>,
}

struct Repeat {
    index: usize,
    button: u16,
    at: Instant,
}

fn read(index: u32) -> Option<u16> {
    let mut state = XINPUT_STATE::default();
    // SAFETY: Only query a supported player index, with a writable state.
    (unsafe { XInputGetState(index, &mut state) } == 0).then_some(state.Gamepad.wButtons)
}

impl Gamepad {
    pub(super) fn poll(&mut self, focused: impl FnOnce() -> bool) -> Option<Command> {
        self.poll_at(Instant::now(), read, native::read, focused)
    }

    pub(super) fn suspend(&mut self) {
        self.focused = false;
        self.repeat = None;
    }

    fn poll_at(
        &mut self,
        now: Instant,
        mut sample: impl FnMut(u32) -> Option<u16>,
        fallback: impl FnOnce(&mut Option<native::Feed>) -> native::Snapshot,
        focused: impl FnOnce() -> bool,
    ) -> Option<Command> {
        let mut before = self.buttons;
        // Empty slots can be expensive to query. Keep polling every live
        // controller even when an earlier player slot is occupied but idle.
        let scan = self.scan_at.is_none_or(|at| now >= at);
        if scan {
            self.scan_at = Some(now + SCAN_INTERVAL);
        }
        for (index, buttons) in self.buttons.iter_mut().enumerate() {
            *buttons = if scan || (self.native_generation.is_none() && buttons.is_some()) {
                sample(index as u32)
            } else {
                None
            };
        }
        // A gamepad or remapper can appear in both APIs. Never mix their
        // button streams. A switch of source or device list starts fresh.
        let generation = if self.buttons.iter().any(Option::is_some) {
            self.native = None;
            None
        } else {
            let snapshot = fallback(&mut self.native);
            self.buttons = snapshot.buttons;
            Some(snapshot.generation)
        };
        if generation != self.native_generation {
            self.native_generation = generation;
            before.fill(None);
            self.repeat = None;
        }

        // Check focus after the device reads. Baseline the first dashboard
        // sample so a press made in a game cannot start a repeat here.
        let was_focused = self.focused;
        self.focused = focused();
        let dashboard = self.focused && was_focused;
        let mut pressed = None;
        for (index, (old, new)) in before.into_iter().zip(self.buttons).enumerate() {
            // The first sample on connect or reconnect is only a baseline.
            let (Some(old), Some(new)) = (old, new) else {
                continue;
            };
            if new & CHORD == CHORD && old & CHORD != CHORD {
                self.repeat = None;
                return Some(Command::ToggleWindow);
            }
            if dashboard
                && new & CHORD == 0
                && new & DIRECTIONS != DIRECTIONS
                && pressed.is_none()
                && let Some(command) = binding(new & !old)
            {
                pressed = Some((index, new, command));
            }
        }

        // One action per tick. A fresh press on any pad takes precedence
        // over a hold, so switching targets cannot carry over an adjustment.
        if let Some((index, button, command)) = pressed {
            self.repeat = matches!(button, XINPUT_GAMEPAD_DPAD_UP | XINPUT_GAMEPAD_DPAD_DOWN)
                .then_some(Repeat {
                    index,
                    button,
                    at: now + REPEAT_DELAY,
                });
            return Some(command);
        }
        let repeat = self.repeat.as_mut()?;
        if !dashboard || self.buttons[repeat.index] != Some(repeat.button) {
            self.repeat = None;
            return None;
        }
        if now < repeat.at {
            return None;
        }
        // Never replay missed steps after a slow frame or a suspended timer.
        repeat.at = now + REPEAT_INTERVAL;
        binding(repeat.button)
    }
}

fn binding(button: u16) -> Option<Command> {
    match button {
        XINPUT_GAMEPAD_DPAD_UP => Some(Command::Increase),
        XINPUT_GAMEPAD_DPAD_DOWN => Some(Command::Decrease),
        XINPUT_GAMEPAD_LEFT_SHOULDER => Some(Command::Previous),
        XINPUT_GAMEPAD_RIGHT_SHOULDER => Some(Command::Next),
        XINPUT_GAMEPAD_A => Some(Command::ToggleLimit),
        XINPUT_GAMEPAD_B => Some(Command::ToggleWindow),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
