use super::*;
use Command::*;
use XINPUT_GAMEPAD_DPAD_DOWN as DOWN;
use XINPUT_GAMEPAD_DPAD_UP as UP;

// Drive the real polling loop without wall-clock waits or XInput devices.
struct Simulation {
    pad: Gamepad,
    start: Instant,
    slots: [Option<u16>; 4],
    fallback: native::Snapshot,
    fallback_reads: usize,
    reads: [usize; 4],
    focused: bool,
}

impl Simulation {
    fn new(slots: [Option<u16>; 4]) -> Self {
        let mut sim = Self {
            pad: Gamepad::default(),
            start: Instant::now(),
            slots,
            fallback: native::Snapshot::default(),
            fallback_reads: 0,
            reads: [0; 4],
            focused: true,
        };
        assert_eq!(sim.tick(0), None);
        sim
    }

    fn tick(&mut self, ms: u64) -> Option<Command> {
        self.pad.poll_at(
            self.start + Duration::from_millis(ms),
            |i| {
                self.reads[i as usize] += 1;
                self.slots[i as usize]
            },
            |_| {
                self.fallback_reads += 1;
                self.fallback
            },
            || self.focused,
        )
    }

    fn press(&mut self, ms: u64, buttons: u16) -> Option<Command> {
        self.slots[0] = Some(buttons);
        self.tick(ms)
    }
}

#[test]
fn dashboard_bindings_are_edge_triggered_and_only_the_chord_works_in_background() {
    for (button, action) in [
        (XINPUT_GAMEPAD_A, ToggleLimit),
        (XINPUT_GAMEPAD_B, ToggleWindow),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, Previous),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, Next),
        (UP, Increase),
        (DOWN, Decrease),
    ] {
        let mut sim = Simulation::new([Some(0), None, None, None]);
        sim.focused = false;
        assert_eq!(sim.press(40, button), None);
        assert_eq!(sim.press(80, button | XINPUT_GAMEPAD_BACK), None);
        assert_eq!(sim.press(120, button | CHORD), Some(ToggleWindow));
        sim.focused = true;
        assert_eq!(sim.tick(160), None);
        assert_eq!(sim.press(200, button), None);
        assert_eq!(sim.tick(800), None);
        assert_eq!(sim.press(840, 0), None);
        assert_eq!(sim.press(880, button), Some(action));
        assert_eq!(sim.tick(920), None);
        if !matches!(button, UP | DOWN) {
            assert_eq!(sim.tick(1_880), None);
        }
    }
}

#[test]
fn dpad_repeats_without_catch_up_and_restarts_delay_on_reversal() {
    let mut sim = Simulation::new([Some(0), None, None, None]);
    assert_eq!(sim.press(40, UP), Some(Increase));
    assert_eq!(sim.tick(439), None);
    assert_eq!(sim.tick(440), Some(Increase));
    assert_eq!(sim.tick(519), None);
    assert_eq!(sim.tick(520), Some(Increase));
    assert_eq!(sim.tick(3_000), Some(Increase));
    assert_eq!(sim.tick(3_040), None);
    assert_eq!(sim.press(3_080, DOWN), Some(Decrease));
    assert_eq!(sim.tick(3_479), None);
    assert_eq!(sim.tick(3_480), Some(Decrease));
    assert_eq!(sim.press(3_560, 0), None);
    assert_eq!(sim.tick(4_000), None);
}

#[test]
fn held_buttons_do_not_leak_across_focus_changes_or_dashboard_edits() {
    let mut sim = Simulation::new([Some(0), None, None, None]);
    assert_eq!(sim.press(40, UP), Some(Increase));
    sim.focused = false;
    assert_eq!(sim.tick(440), None);
    sim.focused = true;
    assert_eq!(sim.press(480, DOWN), None);
    assert_eq!(sim.tick(960), None);
    assert_eq!(sim.press(1_000, 0), None);
    assert_eq!(sim.press(1_040, DOWN), Some(Decrease));
    // Losing focus and returning between timer ticks still cancels a hold.
    sim.pad.suspend();
    assert_eq!(sim.tick(1_440), None);
    assert_eq!(sim.tick(1_920), None);
    assert_eq!(sim.press(1_960, 0), None);
    assert_eq!(sim.press(2_000, DOWN), Some(Decrease));
}

#[test]
fn opposing_directions_and_partial_chords_cancel_a_hold() {
    for other in [DOWN, XINPUT_GAMEPAD_BACK, XINPUT_GAMEPAD_START] {
        let mut sim = Simulation::new([Some(0), None, None, None]);
        assert_eq!(sim.press(40, UP), Some(Increase));
        assert_eq!(sim.press(440, UP | other), None);
        assert_eq!(sim.press(480, UP), None);
        assert_eq!(sim.tick(960), None);
    }
}

#[test]
fn unplug_and_reconnect_with_buttons_held_requires_a_fresh_press() {
    let mut sim = Simulation::new([Some(UP), None, None, None]);
    assert_eq!(sim.tick(500), None);
    assert_eq!(sim.press(540, 0), None);
    assert_eq!(sim.press(580, UP), Some(Increase));
    sim.slots[0] = None;
    assert_eq!(sim.tick(620), None);
    sim.slots = [Some(UP), Some(CHORD), None, None];
    assert_eq!(sim.tick(1_999), None);
    assert_eq!(sim.reads, [5, 1, 1, 1]);
    assert_eq!(sim.tick(2_000), None);
    assert_eq!(sim.tick(2_480), None);
    assert_eq!(sim.reads, [7, 3, 2, 2]);
    assert_eq!(sim.press(2_520, 0), None);
    assert_eq!(sim.press(2_560, UP), Some(Increase));
}

#[test]
fn hotplug_while_another_pad_is_live_and_fresh_input_preempts_repeats() {
    let mut sim = Simulation::new([Some(0), None, None, None]);
    sim.slots[3] = Some(0);
    assert_eq!(sim.tick(1_960), None);
    assert_eq!(sim.reads, [2, 1, 1, 1]);
    assert_eq!(sim.tick(2_000), None);
    sim.slots[3] = Some(XINPUT_GAMEPAD_A);
    assert_eq!(sim.tick(2_040), Some(ToggleLimit));
    assert_eq!(sim.press(2_080, DOWN), Some(Decrease));
    sim.slots[3] = Some(XINPUT_GAMEPAD_RIGHT_SHOULDER);
    assert_eq!(sim.tick(2_480), Some(Next));
    assert_eq!(sim.tick(2_960), None);
    sim.slots[0] = None;
    sim.slots[3] = Some(UP);
    assert_eq!(sim.tick(3_000), Some(Increase));
}

#[test]
fn simultaneous_edges_are_consumed_once_and_window_chord_takes_priority() {
    let mut sim = Simulation::new([Some(0); 4]);
    sim.slots = [Some(XINPUT_GAMEPAD_A); 4];
    assert_eq!(sim.tick(40), Some(ToggleLimit));
    assert_eq!(sim.tick(80), None);
    sim.slots = [Some(UP), Some(DOWN), Some(CHORD), Some(CHORD)];
    assert_eq!(sim.tick(120), Some(ToggleWindow));
    assert_eq!(sim.tick(600), None);
}

#[test]
fn fallback_never_duplicates_xinput_or_carries_a_hold_across_providers() {
    let mut sim = Simulation::new([None; 4]);
    sim.fallback.buttons[0] = Some(0);
    assert_eq!(sim.tick(40), None);
    sim.fallback.buttons[0] = Some(UP);
    assert_eq!(sim.tick(80), Some(Increase));
    assert_eq!(sim.tick(480), Some(Increase));
    let reads = sim.fallback_reads;
    sim.slots[2] = Some(UP);
    // A mapped pad just appeared in XInput. Its held button becomes the
    // new baseline. Neither an old repeat nor a second press can fire.
    assert_eq!(sim.tick(2_000), None);
    assert_eq!(sim.tick(2_500), None);
    sim.fallback.buttons[0] = Some(CHORD);
    assert_eq!(sim.tick(2_540), None);
    assert_eq!(sim.fallback_reads, reads);
    sim.slots[2] = None;
    assert_eq!(sim.tick(2_580), None);
    assert_eq!(sim.fallback_reads, reads + 1);
    sim.focused = false;
    sim.fallback.buttons[0] = Some(XINPUT_GAMEPAD_A);
    assert_eq!(sim.tick(2_620), None);
    sim.fallback.buttons[0] = Some(CHORD);
    assert_eq!(sim.tick(2_660), Some(ToggleWindow));
}

#[test]
fn replacing_a_native_controller_without_an_empty_tick_resets_buttons() {
    let mut sim = Simulation::new([None; 4]);
    sim.fallback.buttons[1] = Some(0);
    assert_eq!(sim.tick(40), None);
    sim.fallback.buttons[1] = Some(DOWN);
    assert_eq!(sim.tick(80), Some(Decrease));
    sim.fallback.generation += 1;
    assert_eq!(sim.tick(500), None);
    assert_eq!(sim.tick(900), None);
    sim.fallback.generation += 1;
    sim.fallback.buttons[1] = Some(CHORD);
    assert_eq!(sim.tick(940), None);
}
