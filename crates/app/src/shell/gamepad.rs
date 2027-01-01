//! Optional XInput controls. No input is sent to Windows or to games.
use super::Command;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Input::XboxController::*;

#[derive(Default)]
pub(super) struct Gamepad {
    index: Option<u32>,
    buttons: Option<u16>,
    retry_at: Option<Instant>,
}

fn read(index: u32) -> Option<u16> {
    let mut state = XINPUT_STATE::default();
    // SAFETY: Only query a supported player index, with a writable state.
    (unsafe { XInputGetState(index, &mut state) } == 0).then_some(state.Gamepad.wButtons)
}

impl Gamepad {
    pub(super) fn poll(&mut self, focused: bool) -> Option<Command> {
        let now = Instant::now();
        if self.retry_at.is_some_and(|when| now < when) {
            return None;
        }
        let Some(buttons) = self.index.and_then(read) else {
            // An empty slot can take longer to query. Scan only on reconnect
            // and baseline buttons so a held control cannot change a limit.
            self.index = None;
            self.retry_at = Some(now + Duration::from_secs(2));
            for index in 0..XUSER_MAX_COUNT {
                if let Some(buttons) = read(index) {
                    self.index = Some(index);
                    self.buttons = Some(buttons);
                    self.retry_at = None;
                    break;
                }
            }
            return None;
        };
        let before = self.buttons.replace(buttons)?;
        command(before, buttons, focused)
    }
}

fn command(before: u16, buttons: u16, focused: bool) -> Option<Command> {
    const CHORD: u16 = XINPUT_GAMEPAD_BACK | XINPUT_GAMEPAD_START;
    if buttons & CHORD == CHORD {
        return (before & CHORD != CHORD).then_some(Command::ToggleWindow);
    }
    if !focused || buttons & CHORD != 0 {
        return None;
    }
    match buttons & !before {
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
mod tests {
    use super::*;

    #[test]
    fn only_the_window_chord_works_in_background() {
        let chord = XINPUT_GAMEPAD_BACK | XINPUT_GAMEPAD_START;
        for button in [
            XINPUT_GAMEPAD_A,
            XINPUT_GAMEPAD_DPAD_DOWN,
            XINPUT_GAMEPAD_RIGHT_SHOULDER,
        ] {
            assert_eq!(command(0, button, false), None);
            assert_eq!(command(button, button, true), None);
        }
        assert_eq!(command(0, chord, false), Some(Command::ToggleWindow));
        assert_eq!(command(chord, chord, true), None);
        assert_eq!(
            command(0, XINPUT_GAMEPAD_DPAD_UP, true),
            Some(Command::Increase)
        );
        assert_eq!(
            command(0, XINPUT_GAMEPAD_RIGHT_SHOULDER, true),
            Some(Command::Next)
        );
    }
}
