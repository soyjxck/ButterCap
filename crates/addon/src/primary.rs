//! Only consume one frame budget per game frame. Use the identity of a swap
//! chain or its window as a key, never retaining a borrow of a graphics object.

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Ignore,
    Start,
    Pace,
}

#[derive(Default)]
pub(super) struct Primary {
    chain: usize,
    area: u64,
    last_ms: u64,
}

impl Primary {
    pub(super) fn present(&mut self, chain: usize, area: u64, now_ms: u64) -> Action {
        if chain == 0 {
            return Action::Ignore;
        }
        // A minimized window can report no area. It keeps the cap while it is
        // the only one presenting and gives way to any other window.
        let area = area.max(1);
        // Prefer a larger window. Ignore equally sized secondary windows
        // unless the current chain has stopped presenting.
        let stale = now_ms.wrapping_sub(self.last_ms) >= 1000;
        let changed = self.chain != chain;
        if changed && self.chain != 0 && !stale && area <= self.area {
            return Action::Ignore;
        }
        self.chain = chain;
        self.area = area;
        self.last_ms = now_ms;
        if changed || stale {
            Action::Start
        } else {
            Action::Pace
        }
    }

    pub(super) fn release(&mut self, chain: usize) {
        if self.chain == chain {
            self.chain = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Primary};

    #[test]
    fn one_budget_for_multiple_windows() {
        let mut p = Primary::default();
        let (menu, game, other) = (1, 2, 3);
        assert_eq!(p.present(0, 900, 1), Ignore);
        assert_eq!(p.present(menu, 100, 2), Start);
        assert_eq!(p.present(menu, 100, 3), Pace);
        assert_eq!(p.present(game, 500, 4), Start);
        assert_eq!(p.present(menu, 100, 5), Ignore);
        assert_eq!(p.present(other, 500, 6), Ignore);
        p.release(menu);
        assert_eq!(p.present(game, 500, 7), Pace);
        assert_eq!(p.present(game, 0, 8), Pace);
        assert_eq!(p.present(other, 500, 9), Start);
        assert_eq!(p.present(game, 500, 1008), Ignore);
        assert_eq!(p.present(game, 500, 1009), Start);
        assert_eq!(p.present(game, 500, 2010), Start);
        p.release(game);
        assert_eq!(p.present(game, 500, 2011), Start);
    }

    #[test]
    fn resized_and_minimized_windows_give_way_to_a_larger_one() {
        let mut p = Primary::default();
        assert_eq!(p.present(1, 1000, 0), Start);
        assert_eq!(p.present(1, 100, 1), Pace);
        assert_eq!(p.present(2, 500, 2), Start);
        assert_eq!(p.present(2, 0, 3), Pace);
        assert_eq!(p.present(1, 100, 4), Start);
        assert_eq!(p.present(2, 0, 5), Ignore);
        assert_eq!(p.present(2, 500, 6), Start);
    }

    #[test]
    fn a_single_window_without_any_area_is_always_paced() {
        let mut p = Primary::default();
        assert_eq!(p.present(1, 0, 0), Start);
        for ms in 1..500 {
            assert_eq!(p.present(1, 0, ms), Pace);
        }
        assert_eq!(p.present(2, 0, 500), Ignore);
    }
}
