//! One budget for all queues presenting the same application. A call that
//! presents several surfaces waits at most once. Releasing or replacing the
//! primary surface resets the deadline before another surface takes over.

use buttercap_ipc::FrameSource;
use buttercap_limiter::Limiter;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

type Chain = (usize, u64); // A device dispatch key and a non-dispatchable swapchain.

#[derive(Default)]
struct Surfaces {
    areas: HashMap<Chain, u64>,
    active: Option<(Chain, Instant)>,
}

#[derive(PartialEq, Eq, Debug)]
enum Step {
    Ignore,
    Reset,
    Wait,
}

impl Surfaces {
    fn forget(&mut self, chain: Chain) {
        self.areas.remove(&chain);
        if self.active.is_some_and(|(key, _)| key == chain) {
            self.active = None;
        }
    }

    fn select(&mut self, device: usize, chains: impl Iterator<Item = u64>, now: Instant) -> Step {
        let current = self
            .active
            .filter(|(_, last)| now.saturating_duration_since(*last) < Duration::from_secs(1))
            .map(|(key, _)| key);
        let area = |key: &Chain| self.areas.get(key).copied().unwrap_or(1);
        let best = chains
            .filter(|&id| id != 0)
            .map(|id| (device, id))
            .max_by_key(|key| (area(key), Some(*key) == current));
        let Some(key) = best else {
            return Step::Ignore;
        };
        if current.is_some_and(|old| old != key && area(&old) >= area(&key)) {
            return Step::Ignore;
        }
        self.active = Some((key, now));
        if current == Some(key) {
            Step::Wait
        } else {
            Step::Reset
        }
    }
}

#[derive(Default)]
struct Pacing {
    surfaces: Surfaces,
    limiter: Option<Limiter>,
    last_failure: Option<Instant>,
}

static PACING: LazyLock<Mutex<Pacing>> = LazyLock::new(Mutex::default);

fn lock() -> MutexGuard<'static, Pacing> {
    PACING.lock().unwrap_or_else(|error| error.into_inner())
}

pub(super) fn created(device: usize, chain: u64, old: u64, area: u64) {
    let mut state = lock();
    if old != 0 {
        state.surfaces.forget((device, old));
    }
    state.surfaces.areas.insert((device, chain), area.max(1));
}

pub(super) fn destroyed(device: usize, chain: u64) {
    lock().surfaces.forget((device, chain));
}

pub(super) fn release_device(device: usize, last: bool) {
    let mut state = lock();
    state.surfaces.areas.retain(|(key, _), _| *key != device);
    if state
        .surfaces
        .active
        .is_some_and(|((key, _), _)| key == device)
    {
        state.surfaces.active = None;
    }
    if last {
        // Stop the IPC worker before the loader can unload this layer.
        let previous = std::mem::take(&mut *state);
        drop(state);
        drop(previous);
    }
}

pub(super) fn present(device: usize, chains: impl Iterator<Item = u64>) {
    // A secondary render thread never waits for the primary window's timer.
    let Ok(mut state) = PACING.try_lock() else {
        return;
    };
    let now = Instant::now();
    let step = state.surfaces.select(device, chains, now);
    if step == Step::Ignore {
        return;
    }
    if state.limiter.is_none() {
        if state
            .last_failure
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(1))
        {
            return;
        }
        match Limiter::for_addon(FrameSource::VulkanLayer) {
            Ok(limiter) => state.limiter = Some(limiter),
            Err(_) => {
                state.last_failure = Some(now);
                return;
            }
        }
    }
    if let Some(limiter) = &mut state.limiter {
        if step == Step::Reset {
            limiter.reset();
        }
        limiter.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::{Step::*, *};

    #[test]
    fn one_budget_per_present_and_switch_on_resize_or_stall() {
        let mut surfaces = Surfaces::default();
        let now = Instant::now();
        surfaces.areas.insert((3, 1), 100);
        surfaces.areas.insert((3, 2), 500);
        surfaces.areas.insert((3, 3), 500);
        assert_eq!(surfaces.select(3, [0].into_iter(), now), Ignore);
        assert_eq!(surfaces.select(3, [1].into_iter(), now), Reset);
        assert_eq!(surfaces.select(3, [2, 1].into_iter(), now), Reset);
        assert_eq!(surfaces.select(3, [2, 3].into_iter(), now), Wait);
        assert_eq!(surfaces.select(3, [1, 3].into_iter(), now), Ignore);
        assert_eq!(surfaces.select(4, [2].into_iter(), now), Ignore);
        surfaces.forget((3, 2));
        assert_eq!(surfaces.select(3, [3].into_iter(), now), Reset);
        assert_eq!(
            surfaces.select(4, [2].into_iter(), now + Duration::from_secs(1)),
            Reset
        );
        assert_eq!(
            surfaces.select(4, [2].into_iter(), now + Duration::from_secs(3)),
            Reset
        );
    }
}
