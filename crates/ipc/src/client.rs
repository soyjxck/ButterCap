use crate::{
    DriverStatus, FrameSource, Interval,
    protocol::{self, BUFFER, COMMAND},
    queue::{self, Receiver, Sender},
    windows::{Endpoint, Event, Pipe},
};
use std::{
    io::{self, ErrorKind},
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const DISCONNECTED: u64 = u64::MAX;

/// One sender for each render loop. Only the off-thread worker opens a pipe.
/// Create and drop this outside DllMain so the worker can start and join.
pub struct Client {
    request: Arc<AtomicU64>,
    multiplier: Arc<AtomicU32>,
    writer: Sender,
    stop: Arc<Event>,
    worker: Option<JoinHandle<()>>,
}

impl Client {
    pub fn new(ceiling: u32, source: FrameSource) -> io::Result<Self> {
        if !protocol::valid(ceiling)
            || (source != FrameSource::Sdk && source.graphics_api().is_none() && ceiling != 0)
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let (writer, reader) = queue::channel();
        let stop = Arc::new(Event::new()?);
        let request = Arc::new(AtomicU64::new(DISCONNECTED));
        let multiplier = Arc::new(AtomicU32::new(0));
        let mut worker = Worker {
            request: request.clone(),
            multiplier: multiplier.clone(),
            stop: stop.clone(),
            reader,
            ceiling,
            source,
        };
        let handle = thread::Builder::new()
            .name("ButterCap client".into())
            .spawn(move || worker.run())?;
        Ok(Self {
            request,
            multiplier,
            writer,
            stop,
            worker: Some(handle),
        })
    }

    /// None releases the controller's cap, distinct from a connected zero request.
    #[inline]
    pub fn request(&self) -> Option<u32> {
        self.command().map(|(rate, _)| rate)
    }

    /// SDK only. Publish total output frames per base frame. Zero means
    /// unknown (allow a manual fallback), one means generation is off.
    pub fn set_frame_multiplier(&self, multiplier: u32) {
        self.multiplier
            .store(if multiplier <= 8 { multiplier } else { 0 }, Relaxed);
    }

    /// Graphics clients publish the API and flags together, even if only
    /// the API is known. Clear the observation when a renderer goes away.
    pub fn set_driver_status(&self, status: Option<DriverStatus>) {
        self.multiplier
            .store(status.map_or(0, DriverStatus::pack), Relaxed);
    }

    /// Sample the rate and local connection generation in one atomic read.
    /// A render thread can sleep through a complete controller restart.
    #[inline]
    pub fn command(&self) -> Option<(u32, u32)> {
        let value = self.request.load(Relaxed);
        (value != DISCONNECTED).then_some((value as u32, (value >> 32) as u32))
    }

    /// Single-producer render path. Queue saturation only loses measurements.
    #[inline]
    pub fn report(&self, request: u32, duration_us: u32, wait_us: u32) {
        if let Some((rate, generation)) = self.command()
            && rate == request
        {
            self.report_generation(generation, duration_us, wait_us);
        }
    }

    /// Tag a completed interval with the generation observed by the render loop.
    /// A reconnect can supersede this interval even at the same requested rate.
    #[inline]
    pub fn report_generation(&self, generation: u32, duration_us: u32, wait_us: u32) {
        self.writer.push(
            generation,
            Interval {
                duration_us,
                wait_us,
            },
        );
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop.signal();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Worker {
    request: Arc<AtomicU64>,
    multiplier: Arc<AtomicU32>,
    stop: Arc<Event>,
    reader: Receiver,
    ceiling: u32,
    source: FrameSource,
}

impl Worker {
    fn run(&mut self) {
        let Ok(endpoint) = Endpoint::local() else {
            return;
        };
        let mut generation = 0u32;
        loop {
            if let Ok(mut pipe) = endpoint.connect(self.stop.clone()) {
                generation = generation.wrapping_add(1);
                let _ = self.exchange(&mut pipe, &mut generation);
                self.request.store(DISCONNECTED, Relaxed);
            }
            if self.stop.stopped(1000) {
                break;
            }
        }
    }

    fn exchange(&mut self, pipe: &mut Pipe, generation: &mut u32) -> io::Result<()> {
        self.reader.discard();
        let mut packet = [0; BUFFER];
        let mut reply = [0; COMMAND];
        let mut acknowledged = 0;
        loop {
            let n = protocol::prepare(
                &mut packet,
                &mut self.reader,
                self.source,
                self.ceiling,
                self.multiplier.load(Relaxed),
                (acknowledged, *generation),
            );
            let deadline = Instant::now() + Duration::from_secs(1);
            pipe.write(&packet[..n], deadline)?;
            pipe.read(&mut reply, deadline)?;
            let next = protocol::parse_command(&reply)?;
            if next != acknowledged {
                *generation = generation.wrapping_add(1);
            }
            acknowledged = next;
            self.request.store(
                (u64::from(*generation) << 32) | u64::from(acknowledged),
                Relaxed,
            );
            if self.stop.stopped(100) {
                return Ok(());
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.request.store(DISCONNECTED, Relaxed);
    }
}
