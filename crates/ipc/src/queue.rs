use crate::{Interval, protocol::CAPACITY};
use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{
            AtomicU32, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
};

// One non-cloneable producer for the render thread and one consumer for the
// pipe thread. The two positions publish complete slots with release/acquire.
// Atomic fields keep the whole implementation in safe Rust.
#[derive(Default)]
struct Slot {
    generation: AtomicU32,
    duration_us: AtomicU32,
    wait_us: AtomicU32,
}

struct Queue {
    slots: Box<[Slot]>,
    head: AtomicU32,
    tail: AtomicU32,
    // High word is the command generation, low word is its overflow count.
    dropped: AtomicU64,
}

pub(crate) struct Sender {
    queue: Arc<Queue>,
    tail: Cell<u32>, // Send, but not Sync. Only this publisher owns the tail.
}

pub(crate) struct Receiver {
    queue: Arc<Queue>,
    head: u32,
}

pub(crate) fn channel() -> (Sender, Receiver) {
    let queue = Arc::new(Queue {
        slots: (0..CAPACITY).map(|_| Slot::default()).collect(),
        head: AtomicU32::new(0),
        tail: AtomicU32::new(0),
        dropped: AtomicU64::new(0),
    });
    (
        Sender {
            queue: queue.clone(),
            tail: Cell::new(0),
        },
        Receiver { queue, head: 0 },
    )
}

impl Sender {
    pub(crate) fn push(&self, generation: u32, interval: Interval) {
        let tail = self.tail.get();
        if tail.wrapping_sub(self.queue.head.load(Acquire)) == CAPACITY as u32 {
            // A delayed reply can leave a full queue across a cap change.
            // Publish the count and its generation together even if the
            // receiver takes the previous count at the same time.
            self.queue.dropped.update(Relaxed, Relaxed, |old| {
                let count = if (old >> 32) as u32 == generation {
                    (old as u32).saturating_add(1)
                } else {
                    1
                };
                (u64::from(generation) << 32) | u64::from(count)
            });
            return;
        }
        let slot = &self.queue.slots[tail as usize % CAPACITY];
        slot.generation.store(generation, Relaxed);
        slot.duration_us.store(interval.duration_us, Relaxed);
        slot.wait_us.store(interval.wait_us, Relaxed);
        self.tail.set(tail.wrapping_add(1));
        self.queue.tail.store(self.tail.get(), Release);
    }
}

impl Receiver {
    pub(crate) fn pop(&mut self) -> Option<(u32, Interval)> {
        if self.head == self.queue.tail.load(Acquire) {
            return None;
        }
        let slot = &self.queue.slots[self.head as usize % CAPACITY];
        let generation = slot.generation.load(Relaxed);
        let interval = Interval {
            duration_us: slot.duration_us.load(Relaxed),
            wait_us: slot.wait_us.load(Relaxed),
        };
        self.head = self.head.wrapping_add(1);
        self.queue.head.store(self.head, Release);
        Some((generation, interval))
    }

    pub(crate) fn take_drops(&self, generation: u32) -> u32 {
        let dropped = self.queue.dropped.swap(0, Relaxed);
        if (dropped >> 32) as u32 == generation {
            dropped as u32
        } else {
            0
        }
    }

    pub(crate) fn discard(&mut self) {
        self.head = self.queue.tail.load(Acquire);
        self.queue.head.store(self.head, Release);
        self.queue.dropped.store(0, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_wrap_and_reconnect() {
        let (writer, mut reader) = channel();
        // Begin just before counter rollover, without issuing billions of reports.
        let start = u32::MAX - 1;
        writer.tail.set(start);
        reader.head = start;
        reader.queue.head.store(start, Release);
        reader.queue.tail.store(start, Release);
        for i in 0..CAPACITY as u32 + 3 {
            writer.push(
                60_000,
                Interval {
                    duration_us: i + 1,
                    wait_us: i,
                },
            );
        }
        assert_eq!(reader.take_drops(60_000), 3);
        assert_eq!(reader.take_drops(60_000), 0);
        for i in 0..CAPACITY as u32 {
            assert_eq!(
                reader.pop(),
                Some((
                    60_000,
                    Interval {
                        duration_us: i + 1,
                        wait_us: i
                    }
                ))
            );
        }
        assert_eq!(reader.pop(), None);
        writer.push(
            0,
            Interval {
                duration_us: 5,
                wait_us: 0,
            },
        );
        reader.discard();
        assert_eq!(reader.pop(), None);
    }
}
