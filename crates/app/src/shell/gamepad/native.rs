//! Windows.Gaming.Input supports native HID pads without an XInput slot.
//! Read on a separate MTA so WinRT initialization and device discovery
//! cannot block or re-enter the window procedure.
use super::{SCAN_INTERVAL, Slots};
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Gaming::Input::{
        GameControllerSwitchPosition as Hat, OptionalUINavigationButtons as Optional,
        RawGameController, RequiredUINavigationButtons as Required, UINavigationController,
        UINavigationReading,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
use windows_sys::Win32::UI::Input::XboxController::*;

const MAX_SAMPLE_AGE: Duration = Duration::from_millis(160);

#[derive(Clone, Copy, Default)]
pub(super) struct Snapshot {
    pub(super) buttons: Slots,
    pub(super) generation: u64,
}

pub(super) struct Feed {
    current: Arc<Mutex<Option<(Instant, Snapshot)>>>,
    // Disabling gamepad input or connecting XInput drops the only sender.
    _stop: mpsc::Sender<()>,
}

pub(super) fn read(feed: &mut Option<Feed>) -> Snapshot {
    let feed = feed.get_or_insert_with(Feed::new);
    // A stalled provider or disconnected worker cannot keep a repeat alive.
    feed.current
        .lock()
        .ok()
        .and_then(|value| *value)
        .filter(|(at, _)| at.elapsed() <= MAX_SAMPLE_AGE)
        .map(|(_, value)| value)
        .unwrap_or_default()
}

impl Feed {
    fn new() -> Self {
        let current = Arc::new(Mutex::new(None));
        let output = current.clone();
        let (stop, wake) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("Gamepad input".into())
            .spawn(move || {
                // SAFETY: This new thread exclusively owns this apartment. Release
                // its controller references before balancing initialization.
                if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                    return;
                }
                {
                    let mut devices = Devices::default();
                    loop {
                        // A blocked device read must not refresh the age of a
                        // button sample taken before the provider stalled.
                        let started = Instant::now();
                        let snapshot = devices.poll();
                        *output.lock().unwrap() = Some((started, snapshot));
                        let delay = if devices.readers.is_empty() {
                            SCAN_INTERVAL
                        } else {
                            Duration::from_millis(20)
                        };
                        if !matches!(
                            wake.recv_timeout(delay),
                            Err(mpsc::RecvTimeoutError::Timeout)
                        ) {
                            break;
                        }
                    }
                }
                unsafe { RoUninitialize() };
            });
        Self {
            current,
            _stop: stop,
        }
    }
}

#[derive(Default)]
struct Devices {
    raw: Vec<RawGameController>,
    readers: Vec<Reader>,
    generation: u64,
}

impl Devices {
    fn poll(&mut self) -> Snapshot {
        // Reading a removed device can return its last button state. Check
        // membership first. Refresh only when identities or order change.
        let current = controllers().unwrap_or_default();
        if current != self.raw {
            self.readers = current
                .iter()
                .filter_map(Reader::new)
                .take(XUSER_MAX_COUNT as usize)
                .collect();
            self.raw = current;
            self.generation = self.generation.wrapping_add(1);
        }
        let mut buttons = Slots::default();
        for (slot, reader) in buttons.iter_mut().zip(&mut self.readers) {
            *slot = reader.read();
        }
        Snapshot {
            buttons,
            generation: self.generation,
        }
    }
}

fn controllers() -> windows::core::Result<Vec<RawGameController>> {
    let controllers = RawGameController::RawGameControllers()?;
    (0..controllers.Size()?.min(32))
        .map(|i| controllers.GetAt(i))
        .collect()
}

enum Reader {
    Navigation(UINavigationController),
    Sony {
        controller: RawGameController,
        buttons: Vec<bool>,
        hat: [Hat; 1],
        axes: Vec<f64>,
    },
}

impl Reader {
    fn new(raw: &RawGameController) -> Option<Self> {
        // Prefer Windows' per-device mapping. It assigns Accept, Cancel,
        // View, Menu and page buttons even on non-Xbox controllers.
        if let Ok(pad) = UINavigationController::FromGameController(raw) {
            return Some(Self::Navigation(pad));
        }
        // WGI raw arrays have no common button order. Accept only known
        // native PlayStation layouts. Do not guess for other HID devices.
        let buttons = raw.ButtonCount().ok()?;
        let axes = raw.AxisCount().ok()?;
        if !sony_layout(
            raw.HardwareVendorId().ok()?,
            raw.HardwareProductId().ok()?,
            buttons,
            raw.SwitchCount().ok()?,
            axes,
        ) {
            return None;
        }
        Some(Self::Sony {
            controller: raw.clone(),
            buttons: vec![false; buttons as usize],
            hat: [Hat::Center],
            axes: vec![0.; axes as usize],
        })
    }

    fn read(&mut self) -> Option<u16> {
        match self {
            Self::Navigation(pad) => Some(navigation(pad.GetCurrentReading().ok()?)),
            Self::Sony {
                controller,
                buttons,
                hat,
                axes,
            } => {
                controller.GetCurrentReading(buttons, hat, axes).ok()?;
                Some(sony(buttons, hat[0]))
            }
        }
    }
}

fn navigation(state: UINavigationReading) -> u16 {
    let mut mask = 0;
    for (flag, button) in [
        (Required::Menu, XINPUT_GAMEPAD_START),
        (Required::View, XINPUT_GAMEPAD_BACK),
        (Required::Accept, XINPUT_GAMEPAD_A),
        (Required::Cancel, XINPUT_GAMEPAD_B),
        (Required::Up, XINPUT_GAMEPAD_DPAD_UP),
        (Required::Down, XINPUT_GAMEPAD_DPAD_DOWN),
    ] {
        if state.RequiredButtons.contains(flag) {
            mask |= button;
        }
    }
    if state.OptionalButtons.contains(Optional::PageLeft) {
        mask |= XINPUT_GAMEPAD_LEFT_SHOULDER;
    }
    if state.OptionalButtons.contains(Optional::PageRight) {
        mask |= XINPUT_GAMEPAD_RIGHT_SHOULDER;
    }
    mask
}

// DualShock 4 (both revisions and USB wireless adapter), DualSense and Edge.
// Device identifiers and HID locations are documented in SDL's usb_ids.h
// and the Windows entries of https://github.com/mdqinc/SDL_GameControllerDB.
fn sony_layout(vendor: u16, product: u16, buttons: i32, switches: i32, axes: i32) -> bool {
    vendor == 0x054c
        && matches!(product, 0x05c4 | 0x09cc | 0x0ba0 | 0x0ce6 | 0x0df2)
        && (14..=32).contains(&buttons)
        && switches == 1
        && (4..=16).contains(&axes)
}

fn sony(buttons: &[bool], hat: Hat) -> u16 {
    let mut mask = match hat {
        Hat::Up | Hat::UpLeft | Hat::UpRight => XINPUT_GAMEPAD_DPAD_UP,
        Hat::Down | Hat::DownLeft | Hat::DownRight => XINPUT_GAMEPAD_DPAD_DOWN,
        _ => 0,
    };
    for (index, button) in [
        (1, XINPUT_GAMEPAD_A), // Cross
        (2, XINPUT_GAMEPAD_B), // Circle
        (4, XINPUT_GAMEPAD_LEFT_SHOULDER),
        (5, XINPUT_GAMEPAD_RIGHT_SHOULDER),
        (8, XINPUT_GAMEPAD_BACK),  // Share or Create
        (9, XINPUT_GAMEPAD_START), // Options
    ] {
        if buttons[index] {
            mask |= button;
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::super::CHORD;
    use super::*;

    #[test]
    fn stale_or_missing_worker_samples_release_all_buttons() {
        let (_stop, _wake) = mpsc::channel();
        let current = Arc::new(Mutex::new(None));
        let mut feed = Some(Feed {
            current: current.clone(),
            _stop,
        });
        assert_eq!(read(&mut feed).buttons, Slots::default());
        let pressed = Snapshot {
            buttons: [Some(XINPUT_GAMEPAD_DPAD_UP); 4],
            generation: 1,
        };
        *current.lock().unwrap() = Some((Instant::now() - MAX_SAMPLE_AGE * 2, pressed));
        assert_eq!(read(&mut feed).buttons, Slots::default());
    }

    #[test]
    fn windows_navigation_maps_standard_actions_and_ignores_other_controls() {
        for (required, optional, mask) in [
            (Required::Accept, Optional::None, XINPUT_GAMEPAD_A),
            (Required::Cancel, Optional::None, XINPUT_GAMEPAD_B),
            (Required::View | Required::Menu, Optional::None, CHORD),
            (Required::Up, Optional::None, XINPUT_GAMEPAD_DPAD_UP),
            (Required::Down, Optional::None, XINPUT_GAMEPAD_DPAD_DOWN),
            (
                Required::None,
                Optional::PageLeft,
                XINPUT_GAMEPAD_LEFT_SHOULDER,
            ),
            (
                Required::None,
                Optional::PageRight,
                XINPUT_GAMEPAD_RIGHT_SHOULDER,
            ),
            (Required::Left, Optional::Context1, 0),
        ] {
            assert_eq!(
                navigation(UINavigationReading {
                    RequiredButtons: required,
                    OptionalButtons: optional,
                    ..Default::default()
                }),
                mask
            );
        }
    }

    #[test]
    fn playstation_fallback_checks_the_layout_and_decodes_options_with_share_or_create() {
        for product in [0x05c4, 0x09cc, 0x0ba0, 0x0ce6, 0x0df2] {
            assert!(sony_layout(0x054c, product, 14, 1, 6));
            assert!(!sony_layout(0x054c, product, 9, 1, 6));
            assert!(!sony_layout(0x054c, product, 14, 0, 6));
            assert!(!sony_layout(0x045e, product, 14, 1, 6));
        }
        assert!(!sony_layout(0x054c, 0x0268, 14, 1, 6));
        let mut buttons = [false; 14];
        for (index, expected) in [
            (0, 0),
            (1, XINPUT_GAMEPAD_A),
            (2, XINPUT_GAMEPAD_B),
            (4, XINPUT_GAMEPAD_LEFT_SHOULDER),
            (5, XINPUT_GAMEPAD_RIGHT_SHOULDER),
        ] {
            buttons[index] = true;
            assert_eq!(sony(&buttons, Hat::Center), expected);
            buttons[index] = false;
        }
        assert_eq!(sony(&buttons, Hat::UpLeft), XINPUT_GAMEPAD_DPAD_UP);
        assert_eq!(sony(&buttons, Hat::Down), XINPUT_GAMEPAD_DPAD_DOWN);
        assert_eq!(sony(&buttons, Hat::Left), 0);
        buttons[8] = true;
        buttons[9] = true;
        assert_eq!(sony(&buttons, Hat::Center), CHORD);
    }
}
