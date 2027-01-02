//! Deadline arithmetic without OS calls. One monotonic tick domain per loop.

pub(super) fn valid(rate: u32) -> bool {
    rate == 0 || (10_000..=1_000_000).contains(&rate)
}

pub(super) fn effective(request: u32, ceiling: u32) -> u32 {
    match (request, ceiling) {
        (0, limit) | (limit, 0) => limit,
        _ => request.min(ceiling),
    }
}

pub(super) struct Schedule {
    hz: i64,
    target: u32,
    due: i64,
    whole: i64,
    remainder: u32,
    fraction: u32,
}

impl Schedule {
    pub(super) fn new(hz: i64) -> Self {
        Self {
            hz,
            target: 0,
            due: 0,
            whole: 0,
            remainder: 0,
            fraction: 0,
        }
    }

    pub(super) fn reset(&mut self) {
        self.target = 0;
        self.fraction = 0;
        self.due = 0;
    }

    pub(super) fn deadline(&mut self, now: i64, target: u32) -> i64 {
        if target == 0 || !valid(target) {
            self.reset();
            return now;
        }
        if target != self.target {
            self.target = target;
            self.whole = self.hz * 1000 / i64::from(target);
            self.remainder = (self.hz * 1000 % i64::from(target)) as u32;
            self.fraction = 0;
            self.due = now;
        }
        self.due
    }

    /// Whole ticks per frame at the current target.
    pub(super) fn period(&self) -> i64 {
        self.whole
    }

    pub(super) fn released(&mut self, actual: i64) {
        if self.target == 0 {
            return;
        }
        // Keep the original phase through small wake-up errors. After a stall
        // start a new period so the next frame doesn't rush to catch up.
        // The Windows timer alone is often half a millisecond late. Above
        // 240 FPS that exceeds an eighth of a period and would lower the rate.
        let share = if self.target > 240_000 { 2 } else { 8 };
        let slack = (self.whole / share).min(self.hz / 1000);
        if actual.saturating_sub(self.due) > slack {
            self.due = actual;
            self.fraction = 0;
        }
        // Carry the sub-tick remainder. With no stalls, the nth deadline is
        // origin + floor(n * hz * 1000 / target), including fractional FPS.
        self.fraction += self.remainder;
        self.due = self.due.saturating_add(self.whole);
        if self.fraction >= self.target {
            self.due = self.due.saturating_add(1);
            self.fraction -= self.target;
        }
    }

    /// The driver owns the phase while its limiter is active. Anchor the
    /// fallback timer to the most recent release instead of accumulating a
    /// difference between QPC ticks and the vendor's rounded interval.
    pub(super) fn vendor_released(&mut self, actual: i64) {
        self.due = actual;
        self.fraction = 0;
        self.released(actual);
    }
}

pub(super) fn microseconds(elapsed: i64, hz: i64) -> u32 {
    if elapsed <= 0 {
        return 0;
    }
    // Long pauses must not wrap the wire interval. Splitting off the seconds
    // keeps all products in i64 over the timer's accepted frequency range.
    let seconds = elapsed / hz;
    if seconds > 4294 {
        return u32::MAX;
    }
    let us = seconds * 1_000_000 + (elapsed % hz * 1_000_000 + hz / 2) / hz;
    us.clamp(1, i64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ceiling_is_independent() {
        for rate in [0, 10_000, 59_940, 1_000_000] {
            assert!(valid(rate));
            assert_eq!(effective(rate, 0), rate);
            assert_eq!(effective(0, rate), rate);
        }
        for rate in [1, 9_999, 1_000_001, u32::MAX] {
            assert!(!valid(rate));
        }
        assert_eq!(effective(117_000, 144_000), 117_000);
        assert_eq!(effective(240_000, 144_000), 144_000);
    }

    #[test]
    fn exact_phase_for_integer_and_fractional_rates() {
        for hz in [10_000_000_i64, 3_579_545] {
            for rate in [10_000, 23_976, 59_940, 117_000, 120_000, 1_000_000] {
                let mut schedule = Schedule::new(hz);
                let origin = 3_000_000_000_001;
                let mut now = origin;
                for n in 0..=10_000 {
                    now = schedule.deadline(now, rate);
                    assert_eq!(now, origin + n * hz * 1000 / i64::from(rate));
                    schedule.released(now);
                }
            }
        }
    }

    #[test]
    fn small_oversleeps_keep_phase_large_ones_rebase() {
        let mut s = Schedule::new(1_000_000);
        assert_eq!(s.deadline(100, 100_000), 100);
        s.released(100);
        assert_eq!(s.deadline(150, 100_000), 10_100);
        s.released(10_330);
        assert_eq!(s.deadline(11_000, 100_000), 20_100);
        s.released(21_101);
        assert_eq!(s.deadline(21_101, 100_000), 31_101);
        s.released(500_000);
        assert_eq!(s.deadline(500_000, 100_000), 510_000);
        assert_eq!(s.deadline(500_050, 60_000), 500_050);
        s.released(500_050);
        assert_eq!(s.deadline(500_070, 0), 500_070);
        assert_eq!(s.deadline(500_075, 0), 500_075);
        assert_eq!(s.deadline(500_080, 60_000), 500_080);
        s.released(500_080);
        s.reset();
        assert_eq!(s.deadline(500_081, 60_000), 500_081);
        assert_eq!(s.deadline(500_090, 1_000_000), 500_090);
    }

    #[test]
    fn short_periods_tolerate_the_timer_error() {
        // At 6 MHz these periods are whole and a millisecond is 6000 ticks.
        let mut s = Schedule::new(6_000_000);
        for (fps, period, slack) in [
            (100, 60_000, 6000),
            (200, 30_000, 3750),
            (240, 25_000, 3125),
            (250, 24_000, 6000),
            (500, 12_000, 6000),
            (1000, 6000, 3000),
        ] {
            s.reset();
            assert_eq!(s.deadline(0, fps * 1000), 0);
            s.released(0);
            s.released(period + slack);
            assert_eq!(s.deadline(0, fps * 1000), 2 * period, "{fps} FPS");
            let late = 2 * period + slack + 1;
            s.released(late);
            assert_eq!(s.deadline(0, fps * 1000), late + period, "{fps} FPS");
        }
    }

    #[test]
    fn vendor_hand_off_never_accumulates_early_deadlines() {
        let mut s = Schedule::new(1_000_000);
        assert_eq!(s.deadline(0, 30_000), 0);
        for i in 1..=10_000 {
            s.vendor_released(i * 33_300);
        }
        let last = 10_000 * 33_300;
        assert_eq!(s.deadline(last + 100, 30_000), last + 33_333);
    }

    #[test]
    fn interval_conversion_rounds_and_saturates() {
        assert_eq!(microseconds(-1, 10_000_000), 0);
        assert_eq!(microseconds(0, 10_000_000), 0);
        assert_eq!(microseconds(1, 10_000_000), 1);
        assert_eq!(microseconds(85_475, 10_000_000), 8548);
        assert_eq!(microseconds(42_949_672_960, 10_000_000), u32::MAX);
        assert_eq!(microseconds(i64::MAX, 10_000_000), u32::MAX);
    }
}
