use crate::{Interval, protocol::CAPACITY};
use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{
            AtomicU32,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
};

// One non-cloneable producer for the render thread and one consumer for the
// pipe thread. The two positions publish complete slots with release/acquire.
// Atomic fields keep the whole implementation in safe Rust.
#[derive(Default)]
struct Slot {
    request: AtomicU32,
    duration_us: AtomicU32,
    wait_us: AtomicU32,
}

struct Queue {
    slots: Box<[Slot]>,
    head: AtomicU32,
    tail: AtomicU32,
    dropped: AtomicU32,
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
        dropped: AtomicU32::new(0),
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
    pub(crate) fn push(&self, request: u32, interval: Interval) {
        let tail = self.tail.get();
        if tail.wrapping_sub(self.queue.head.load(Acquire)) == CAPACITY as u32 {
            self.queue.dropped.fetch_add(1, Relaxed);
            return;
        }
        let slot = &self.queue.slots[tail as usize % CAPACITY];
        slot.request.store(request, Relaxed);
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
        let request = slot.request.load(Relaxed);
        let interval = Interval {
            duration_us: slot.duration_us.load(Relaxed),
            wait_us: slot.wait_us.load(Relaxed),
        };
        self.head = self.head.wrapping_add(1);
        self.queue.head.store(self.head, Release);
        Some((request, interval))
    }

    pub(crate) fn take_drops(&self) -> u32 {
        self.queue.dropped.swap(0, Relaxed)
    }

    pub(crate) fn discard(&mut self) {
        self.head = self.queue.tail.load(Acquire);
        self.queue.head.store(self.head, Release);
        self.take_drops();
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
        assert_eq!(reader.take_drops(), 3);
        assert_eq!(reader.take_drops(), 0);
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
