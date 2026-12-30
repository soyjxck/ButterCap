use crate::{
    FrameSource, Interval,
    protocol::{self, BUFFER, COMMAND},
    queue::{self, Receiver, Sender},
    windows::{Endpoint, Event, Pipe},
};
use std::{
    io::{self, ErrorKind},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const DISCONNECTED: u32 = u32::MAX;

/// One sender for each render loop. Only the off-thread worker opens a pipe.
/// Create and drop this outside DllMain so the worker can start and join.
pub struct Client {
    request: Arc<AtomicU32>,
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
        let request = Arc::new(AtomicU32::new(DISCONNECTED));
        let mut worker = Worker {
            request: request.clone(),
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
            writer,
            stop,
            worker: Some(handle),
        })
    }

    /// None releases the controller's cap, distinct from a connected zero request.
    #[inline]
    pub fn request(&self) -> Option<u32> {
        let rate = self.request.load(Relaxed);
        (rate != DISCONNECTED).then_some(rate)
    }

    /// Single-producer render path. Queue saturation only loses measurements.
    #[inline]
    pub fn report(&self, request: u32, duration_us: u32, wait_us: u32) {
        self.writer.push(
            request,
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
    request: Arc<AtomicU32>,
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
        loop {
            if let Ok(mut pipe) = endpoint.connect(self.stop.clone()) {
                let _ = self.exchange(&mut pipe);
                self.request.store(DISCONNECTED, Relaxed);
            }
            if self.stop.stopped(1000) {
                break;
            }
        }
    }

    fn exchange(&mut self, pipe: &mut Pipe) -> io::Result<()> {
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
                acknowledged,
            );
            let deadline = Instant::now() + Duration::from_secs(1);
            pipe.write(&packet[..n], deadline)?;
            pipe.read(&mut reply, deadline)?;
            acknowledged = protocol::parse_command(&reply)?;
            self.request.store(acknowledged, Relaxed);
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
