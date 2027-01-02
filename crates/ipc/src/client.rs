use crate::{
    DriverStatus, FrameSource, Interval, RuntimeStatus,
    protocol::{self, BUFFER, COMMAND},
    queue::{self, Receiver, Sender},
    windows::{Endpoint, Event, Pipe, wait_for_exit},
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
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

const DISCONNECTED: u64 = u64::MAX;

/// Both kinds of worker retry a failed endpoint lookup as well as a lost
/// connection. Keep the local identity once it has been read successfully.
fn reconnect(stop: &Arc<Event>, active: impl Fn() -> bool, mut connected: impl FnMut(&mut Pipe)) {
    let mut endpoint = None;
    loop {
        if !active() {
            if stop.stopped(250) {
                break;
            }
            continue;
        }
        if endpoint.is_none() {
            endpoint = Endpoint::local().ok();
        }
        let mut pause = 1000;
        if let Some(local) = &endpoint {
            match local.connect(stop.clone()) {
                Ok(mut pipe) => connected(&mut pipe),
                // Another client took the free instance. The host opens the
                // next one right away, so don't sit out a whole second.
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => pause = 50,
                Err(_) => {}
            }
        }
        if stop.stopped(pause) {
            break;
        }
    }
}

/// Temporary one-way progress channel. A renderer can publish its latest
/// status before it has a render loop, then signal completion from that loop.
/// Create and drop outside the loader lock. Only Drop waits for the worker.
pub struct RuntimeReporter {
    status: Arc<AtomicU32>,
    stop: Arc<Event>,
    worker: JoinHandle<()>,
}

impl RuntimeReporter {
    pub fn new() -> io::Result<Self> {
        let status = Arc::new(AtomicU32::new(RuntimeStatus::Starting as u32));
        let stop = Arc::new(Event::new()?);
        let latest = status.clone();
        let shutdown = stop.clone();
        let worker = thread::Builder::new()
            .name("ButterCap startup".into())
            .spawn(move || {
                reconnect(
                    &shutdown,
                    || latest.load(Relaxed) != 0,
                    |pipe| {
                        loop {
                            let status = latest.load(Relaxed);
                            if status == 0 {
                                break;
                            }
                            let header = protocol::runtime_header(status);
                            let deadline = Instant::now() + Duration::from_secs(1);
                            if pipe.write(&header, deadline).is_err() || shutdown.stopped(250) {
                                break;
                            }
                        }
                    },
                );
            })?;
        Ok(Self {
            status,
            stop,
            worker,
        })
    }

    pub fn set(&self, status: RuntimeStatus) {
        self.status.store(status as u32, Relaxed);
    }

    /// Release the startup pipe while frames arrive. A later status can wake
    /// the same worker without starting a thread on the render path.
    pub fn pause(&self) {
        if self.status.load(Relaxed) != 0 {
            self.status.store(0, Relaxed);
        }
    }

    /// Permanently close the progress stream without waiting for pipe I/O.
    pub fn finish(&self) {
        self.stop.signal();
    }
}

impl Drop for RuntimeReporter {
    fn drop(&mut self) {
        self.finish();
        wait_for_exit(&self.worker);
    }
}

/// One sender for each render loop. Only the off-thread worker opens a pipe.
/// Create and drop this outside DllMain so the worker can start and join.
pub struct Client {
    request: Arc<AtomicU64>,
    multiplier: Arc<AtomicU32>,
    writer: Sender,
    stop: Arc<Event>,
    worker: JoinHandle<()>,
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
            worker: handle,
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
        wait_for_exit(&self.worker);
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
        let stop = self.stop.clone();
        let mut generation = 0u32;
        reconnect(
            &stop,
            || true,
            |pipe| {
                generation = generation.wrapping_add(1);
                let _ = self.exchange(pipe, &mut generation);
                self.request.store(DISCONNECTED, Relaxed);
            },
        );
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{INFINITE, TerminateThread};

    #[test]
    fn a_worker_that_windows_already_ended_can_be_dropped() {
        // A DLL can drop its client while the process closes. By then Windows
        // has ended every other thread, wherever it was.
        let ready = Arc::new(Event::new().unwrap());
        let stop = Arc::new(Event::new().unwrap());
        let (started, parked) = (ready.clone(), stop.clone());
        let worker = thread::spawn(move || {
            started.signal();
            parked.stopped(INFINITE);
        });
        assert!(ready.stopped(5000));
        // SAFETY: The thread is waiting for an event and holds no lock.
        unsafe { TerminateThread(worker.as_raw_handle(), 0) };
        drop(RuntimeReporter {
            status: Arc::default(),
            stop,
            worker,
        });
    }
}
