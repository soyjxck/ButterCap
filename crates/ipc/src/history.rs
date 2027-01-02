use crate::{DriverStatus, FrameSource, base_rate};
use std::{
    collections::VecDeque,
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const CAPACITY: usize = 12_000;
const STALE: Duration = Duration::from_millis(1200);
// A second without a frame is a pause, not a slow frame. The Vulkan layer and
// the add-on start over after the same gap.
const PAUSE_US: u32 = 1_000_000;
// Exchanges in a row, about 0.3 s, before a lower multiplier counts.
const LOWER_REPORTS: u8 = 3;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Interval {
    pub duration_us: u32,
    pub wait_us: u32,
}

/// A frozen, chronological copy of the samples underlying every displayed metric.
#[derive(Debug, Default)]
pub struct FrameSnapshot {
    pub samples: Vec<Interval>,
    pub dropped: u64,
    pub fps: f64,
    pub mean_ms: f64,
    pub mean_wait_ms: f64,
    pub deviation_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
}

impl FrameSnapshot {
    pub const WINDOW_US: u64 = 10_000_000;

    fn new(samples: Vec<Interval>, dropped: u64) -> Self {
        let n = samples.len();
        if n == 0 {
            return Self {
                dropped,
                ..Self::default()
            };
        }
        let total: u64 = samples.iter().map(|s| u64::from(s.duration_us)).sum();
        let waited: u64 = samples.iter().map(|s| u64::from(s.wait_us)).sum();
        let mean = total as f64 / n as f64;
        let variance = samples
            .iter()
            .map(|s| (f64::from(s.duration_us) - mean).powi(2))
            .sum::<f64>()
            / n as f64;
        let mut times: Vec<_> = samples.iter().map(|s| s.duration_us).collect();
        let max = *times.iter().max().unwrap();
        // Nearest-rank p99. Partition a scratch buffer, never reorder the graph.
        let rank = (99 * n).div_ceil(100) - 1;
        let p99 = *times.select_nth_unstable(rank).1;
        Self {
            samples,
            dropped,
            fps: 1_000_000.0 / mean,
            mean_ms: mean / 1000.0,
            mean_wait_ms: waited as f64 / (1000.0 * n as f64),
            deviation_ms: variance.sqrt() / 1000.0,
            p99_ms: f64::from(p99) / 1000.0,
            max_ms: f64::from(max) / 1000.0,
        }
    }

    pub fn write_csv(&self, out: impl Write, requested: u32, ceiling: u32) -> io::Result<()> {
        fn rate(milli_fps: u32) -> String {
            let text = format!("{}.{:03}", milli_fps / 1000, milli_fps % 1000);
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
        let mut out = io::BufWriter::new(out);
        let request = rate(requested);
        let ceiling = rate(ceiling);
        let mut total = 0u64;
        writeln!(
            out,
            "sample,elapsed_ms,frametime_ms,wait_ms,requested_fps,local_ceiling_fps,dropped_intervals\r"
        )?;
        for (i, sample) in self.samples.iter().enumerate() {
            let Interval {
                duration_us,
                wait_us,
            } = *sample;
            total += u64::from(duration_us);
            writeln!(
                out,
                "{},{}.{:03},{}.{:03},{}.{:03},{request},{ceiling},{}\r",
                i + 1,
                total / 1000,
                total % 1000,
                duration_us / 1000,
                duration_us % 1000,
                wait_us / 1000,
                wait_us % 1000,
                self.dropped
            )?;
        }
        out.flush()
    }
}

#[derive(Debug, Default)]
pub struct Reading {
    pub applied: bool,
    pub receiving: bool,
    pub frames: Arc<FrameSnapshot>,
    /// SDK-reported multiplier for this snapshot. Zero means unknown.
    pub frame_multiplier: u32,
    /// Automatic scaling for this snapshot, captured with its samples.
    pub automatic_multiplier: Option<u32>,
    /// Captured under the same lock so the source label follows the graph.
    pub driver_status: Option<DriverStatus>,
}

/// Per-connection policy. A profile hint is valid only on its own renderer.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub enum GenerationMode {
    #[default]
    Manual,
    Auto,
    SmoothMotion(u32),
}

#[derive(Default, Debug)]
struct History {
    detached: bool,
    acknowledged: u32,
    reported_multiplier: u32,
    lower_reports: u8,
    driver: Option<DriverStatus>,
    mode: GenerationMode,
    pending_mode: bool,
    multiplier: u32,
    skip_batches: u8,
    skip_interval: bool,
    last: Option<Instant>,
    samples: VecDeque<Interval>,
    duration: u64,
    dropped: u64,
    cached: Option<Arc<FrameSnapshot>>,
}

impl History {
    fn automatic_multiplier(&self, source: FrameSource) -> Option<u32> {
        if self.mode == GenerationMode::Manual {
            return None;
        }
        // Dividing would count every generated frame twice, whatever the
        // driver or its profile says.
        if source.counts_generated_frames() {
            return Some(1);
        }
        if let Some(driver) = self.driver
            && driver.multiplier > 0
        {
            return Some(driver.multiplier);
        }
        let use_profile = matches!(self.mode, GenerationMode::SmoothMotion(api)
            if self.renderer_api(source) == Some(api));
        Some(if use_profile { 2 } else { 1 })
    }

    fn renderer_api(&self, source: FrameSource) -> Option<u32> {
        use FrameSource::*;
        match source {
            Direct3D11 | Direct3D11Dll => Some(11),
            Direct3D12 | Direct3D12Dll | GodotD3D12 => Some(12),
            Vulkan | VulkanLayer => Some(14),
            DxgiProxy | DxgiInjection => self.driver.map(|d| d.api),
            _ => None,
        }
    }

    /// A generator can skip a single frame, which reads as a lower multiplier.
    /// Wait until that lasts before raising the base limit. A higher multiplier
    /// and an unknown one (zero) apply at once.
    fn accept_multiplier(&mut self, reported: u32) -> u32 {
        if reported == 0 || reported >= self.reported_multiplier {
            self.lower_reports = 0;
        } else {
            self.lower_reports += 1;
            if self.lower_reports < LOWER_REPORTS {
                return self.reported_multiplier;
            }
            self.lower_reports = 0;
        }
        self.reported_multiplier = reported;
        reported
    }

    fn clear(&mut self) {
        self.samples.clear();
        self.skip_batches = 0;
        self.skip_interval = false;
        self.duration = 0;
        self.dropped = 0;
        self.last = None;
        self.cached = None;
    }

    fn remove_oldest(&mut self) {
        self.duration -= u64::from(self.samples.pop_front().unwrap().duration_us);
    }

    fn add(&mut self, mut samples: &[Interval], dropped: u32, now: Instant) {
        if samples.is_empty() && dropped == 0 {
            return;
        }
        self.cached = None;
        if let Some((_, rest)) = samples.split_first() {
            if self
                .last
                .is_some_and(|last| now.duration_since(last) >= STALE)
            {
                self.clear();
                // The first interval spans the gap. Skip it even if it is
                // short, because a batch that arrives late widens the gap.
                samples = rest;
            }
            self.last = Some(now);
        }
        self.dropped = self.dropped.saturating_add(u64::from(dropped));
        // A pause can also come without a stale gap. It can be a little
        // shorter, or follow a cleared history or a new connection.
        for &sample in samples.iter().filter(|s| s.duration_us < PAUSE_US) {
            self.duration += u64::from(sample.duration_us);
            // Keep the interval that spans the left edge of the graph.
            while self.samples.front().is_some_and(|oldest| {
                self.duration - u64::from(oldest.duration_us) >= FrameSnapshot::WINDOW_US
            }) {
                self.remove_oldest();
            }
            // Above 1200 FPS the graph covers less than ten seconds. These
            // samples arrived, so they don't count as dropped.
            if self.samples.len() == CAPACITY {
                self.remove_oldest();
            }
            self.samples.push_back(sample);
        }
    }

    fn snapshot(&mut self) -> Arc<FrameSnapshot> {
        self.cached
            .get_or_insert_with(|| {
                Arc::new(FrameSnapshot::new(
                    self.samples.iter().copied().collect(),
                    self.dropped,
                ))
            })
            .clone()
    }
}

/// An immutable identity and independent frame history for one connected render loop.
#[derive(Debug)]
pub struct Session {
    pub id: u64,
    pub pid: u32,
    pub image_path: PathBuf,
    pub ceiling: u32,
    pub source: FrameSource,
    history: Mutex<History>,
}

impl Session {
    pub(crate) fn new(
        id: u64,
        pid: u32,
        image_path: PathBuf,
        ceiling: u32,
        source: FrameSource,
    ) -> Self {
        Self {
            id,
            pid,
            image_path,
            ceiling,
            source,
            history: Mutex::default(),
        }
    }

    /// Release just this connection, keeping the saved profile and other
    /// connections intact. A future connection starts with its profile again.
    pub fn set_attached(&self, attached: bool) {
        let mut history = self.history.lock().unwrap();
        let detached = !attached;
        if history.detached != detached {
            history.detached = detached;
            history.clear();
            if attached {
                history.skip_batches = 2;
                history.skip_interval = true;
            }
        }
    }

    pub fn attached(&self) -> bool {
        !self.history.lock().unwrap().detached
    }

    /// Output frames per base frame reported by the SDK. Zero means unknown,
    /// one means the game explicitly disabled generation.
    pub fn frame_multiplier(&self) -> u32 {
        self.history.lock().unwrap().reported_multiplier
    }

    pub fn driver_status(&self) -> Option<DriverStatus> {
        self.history.lock().unwrap().driver
    }

    pub fn renderer_api(&self) -> Option<u32> {
        self.history.lock().unwrap().renderer_api(self.source)
    }

    pub fn set_generation_mode(&self, mode: GenerationMode) {
        let mut history = self.history.lock().unwrap();
        if history.mode != mode {
            let before = history.automatic_multiplier(self.source);
            history.mode = mode;
            if before != history.automatic_multiplier(self.source)
                && history.reported_multiplier == 0
            {
                history.pending_mode = true;
                history.clear();
            }
        }
    }

    /// Apply the connection's current state under the same lock as its samples.
    /// Return the actual request for the next exchange with the renderer.
    pub(crate) fn report(
        &self,
        acknowledged: u32,
        output: u32,
        (reported_multiplier, driver): (u32, Option<DriverStatus>),
        fallback: u32,
        samples: &[Interval],
        dropped: u32,
    ) -> u32 {
        let mut history = self.history.lock().unwrap();
        history.driver = driver;
        history.pending_mode = false;
        let multiplier = match history.accept_multiplier(reported_multiplier) {
            0 => history
                .automatic_multiplier(self.source)
                .unwrap_or(fallback),
            reported => reported,
        };
        let requested = base_rate(output, multiplier);
        let changed = history.multiplier != 0 && history.multiplier != multiplier;
        history.multiplier = multiplier;
        if history.detached {
            history.acknowledged = acknowledged;
            return 0;
        }
        if changed || acknowledged != history.acknowledged || acknowledged != requested {
            history.clear();
        }
        history.acknowledged = acknowledged;
        if !changed && acknowledged == requested {
            if history.skip_batches > 0 {
                history.skip_batches -= 1;
            } else {
                let samples = if history.skip_interval && !samples.is_empty() {
                    history.skip_interval = false;
                    &samples[1..]
                } else {
                    samples
                };
                history.add(samples, dropped, Instant::now());
            }
        }
        requested
    }

    pub fn read(&self, request: u32) -> Reading {
        let mut history = self.history.lock().unwrap();
        let automatic_multiplier = history.automatic_multiplier(self.source);
        if history.pending_mode
            || history.detached
            || history.acknowledged != base_rate(request, history.multiplier)
        {
            return Reading {
                frame_multiplier: history.reported_multiplier,
                automatic_multiplier,
                driver_status: history.driver,
                ..Reading::default()
            };
        }
        Reading {
            applied: true,
            receiving: history.last.is_some_and(|stamp| stamp.elapsed() < STALE),
            frames: history.snapshot(),
            frame_multiplier: history.reported_multiplier,
            automatic_multiplier,
            driver_status: history.driver,
        }
    }

    pub fn clear(&self) {
        let mut history = self.history.lock().unwrap();
        history.clear();
        // One report can already be on the pipe, with another batch queued
        // behind it. A paused loop's first new interval can span both batches.
        history.skip_batches = 2;
        history.skip_interval = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interval(duration_us: u32) -> Interval {
        Interval {
            duration_us,
            wait_us: 0,
        }
    }

    #[test]
    fn metrics_and_csv_share_identical_chronological_samples() {
        let mut history = History::default();
        let now = Instant::now();
        assert!(history.snapshot().samples.is_empty());
        history.add(
            &[
                Interval {
                    duration_us: 10_000,
                    wait_us: 5000,
                },
                interval(20_000),
            ],
            0,
            now,
        );
        let frames = history.snapshot();
        assert!(Arc::ptr_eq(&frames, &history.snapshot()));
        assert_eq!(frames.mean_ms, 15.0);
        assert_eq!(frames.mean_wait_ms, 2.5);
        assert_eq!(frames.deviation_ms, 5.0);
        assert!((frames.fps - 1000.0 / 15.0).abs() < 1e-9);
        assert_eq!(frames.p99_ms, 20.0);
        history.clear();
        let samples: Vec<_> = (1..=100)
            .rev()
            .map(|i| Interval {
                duration_us: 1000 * i,
                wait_us: 123,
            })
            .collect();
        history.add(&samples, 3, now);
        let snapshot = history.snapshot();
        assert_eq!(snapshot.p99_ms, 99.0);
        assert_eq!(snapshot.max_ms, 100.0);
        assert_eq!(snapshot.samples, samples);
        assert_eq!(frames.samples.len(), 2); // A frozen snapshot stays immutable.
        let mut csv = Vec::new();
        snapshot.write_csv(&mut csv, 59_940, 144_000).unwrap();
        let csv = String::from_utf8(csv).unwrap();
        assert_eq!(
            csv.lines().nth(2),
            Some("2,199.000,99.000,0.123,59.94,144,3")
        );
        assert_eq!(csv.lines().count(), 101);
        // Surface failures even when the underlying writer fails on final flush.
        assert!(snapshot.write_csv(&mut [0u8; 8][..], 0, 0).is_err());
    }

    #[test]
    fn retention_and_discontinuities() {
        let mut h = History::default();
        let now = Instant::now();
        h.add(&vec![interval(10_000); 1250], 0, now);
        assert_eq!(h.snapshot().samples.len(), 1000);
        assert_eq!(h.snapshot().dropped, 0);
        h.add(&[interval(900_000)], 0, now);
        assert_eq!(h.snapshot().samples.len(), 911);
        assert_eq!(h.snapshot().dropped, 0);
        h.clear();
        // Trimmed samples were received. Only the two lost on the way count.
        h.add(&vec![interval(1); CAPACITY + 5], 2, now);
        assert_eq!(h.snapshot().samples.len(), CAPACITY);
        assert_eq!(h.snapshot().dropped, 2);
        h.add(&[interval(1400), interval(1500)], 3, now + STALE);
        assert_eq!(h.snapshot().samples, [interval(1500)]);
        assert_eq!(h.snapshot().dropped, 3);
    }

    #[test]
    fn a_pause_never_counts_as_a_frame() {
        let start = Instant::now();
        let steady = [interval(16_667); 6];
        // The renderer reports every 100 ms, so the time between two batches
        // differs a little from the pause between their frames.
        for (pause_us, gap_ms) in [
            (1_000_000, 1000),
            (1_160_000, 1130),
            (1_160_000, 1230),
            (950_000, 1260),
            (5_000_000, 5050),
            (u32::MAX, 7_200_000),
        ] {
            let mut h = History::default();
            h.add(&steady, 0, start);
            let mut resumed = vec![interval(pause_us)];
            resumed.extend(steady);
            h.add(&resumed, 0, start + Duration::from_millis(gap_ms));
            let frames = h.snapshot();
            assert!(frames.samples.len() >= steady.len());
            assert!(
                frames.samples.iter().all(|&s| s == interval(16_667)),
                "A {pause_us} us pause counted after {gap_ms} ms: {:.1} FPS",
                frames.fps
            );
        }
        // A game can load for seconds right after its first frame.
        let mut h = History::default();
        h.add(&[interval(3_000_000), interval(16_667)], 0, start);
        assert_eq!(h.snapshot().samples, [interval(16_667)]);
        // A very slow frame is still a frame.
        h.add(&[interval(999_999)], 0, start + Duration::from_secs(1));
        assert_eq!(h.snapshot().max_ms, 999.999);
    }

    #[test]
    fn rolling_ten_seconds_at_1200_fps_does_not_lose_samples() {
        let mut history = History::default();
        let now = Instant::now();
        let trio = [interval(833), interval(833), interval(834)];
        for _ in 0..4001 {
            history.add(&trio, 0, now);
        }
        assert_eq!(history.duration, FrameSnapshot::WINDOW_US);
        assert_eq!(history.snapshot().samples.len(), CAPACITY);
        assert_eq!(history.snapshot().dropped, 0);
    }

    #[test]
    fn generation_converts_once_and_clears_across_mode_changes() {
        assert_eq!(base_rate(0, 4), 0);
        assert_eq!(base_rate(60_000, 0), 60_000);
        assert_eq!(base_rate(60_000, 9), 60_000);
        assert_eq!(base_rate(59_941, 2), 29_971);
        assert_eq!(base_rate(12_000, 8), 10_000);
        let s = Session::new(1, 42, "test.exe".into(), 144_000, FrameSource::Sdk);
        assert_eq!(
            s.report(60_000, 120_000, (0, None), 2, &[interval(16_667)], 0),
            60_000
        );
        assert!(s.read(120_000).receiving);
        assert_eq!(
            s.report(60_000, 120_000, (4, None), 2, &[interval(16_667)], 0),
            30_000
        );
        assert!(!s.read(120_000).applied);
        assert_eq!(s.frame_multiplier(), 4);
        s.report(30_000, 120_000, (4, None), 2, &[interval(33_333)], 0);
        let frozen = s.read(120_000);
        assert_eq!(frozen.frames.samples, [interval(33_333)]);
        for _ in 0..LOWER_REPORTS {
            s.report(30_000, 120_000, (2, None), 2, &[], 0);
        }
        assert_eq!(s.read(120_000).frame_multiplier, 2);
        assert_eq!(frozen.frame_multiplier, 4);
        s.set_attached(false);
        assert_eq!(s.report(30_000, 120_000, (4, None), 2, &[], 0), 0);
    }

    #[test]
    fn a_skipped_generated_frame_keeps_the_cap_and_the_graph() {
        let s = Session::new(1, 42, "test.exe".into(), 0, FrameSource::Sdk);
        let report = |acknowledged, multiplier| {
            let frame = [interval(16_667)];
            s.report(acknowledged, 120_000, (multiplier, None), 1, &frame, 0)
        };
        report(0, 2);
        // The worker samples the factor of one frame per exchange. Some of
        // these frames were presented without their generated counterpart.
        for (i, multiplier) in [2, 1, 2, 2, 1, 1, 2, 1, 2].into_iter().enumerate() {
            assert_eq!(report(60_000, multiplier), 60_000);
            let reading = s.read(120_000);
            assert_eq!(reading.frame_multiplier, 2);
            assert_eq!(reading.frames.samples.len(), i + 1);
        }
        // Generation that stays off counts from the third report.
        assert_eq!(
            [1, 1, 1].map(|n| report(60_000, n)),
            [60_000, 60_000, 120_000]
        );
        assert_eq!(s.frame_multiplier(), 1);
        assert!(!s.read(120_000).applied);
        // More generated frames and an unknown factor apply at once.
        assert_eq!(report(120_000, 4), 30_000);
        assert_eq!(report(30_000, 0), 120_000);
        assert_eq!(s.frame_multiplier(), 0);
        // Falling in steps also takes three reports.
        assert_eq!(
            [4, 3, 2, 3].map(|n| report(30_000, n)),
            [30_000, 30_000, 30_000, 40_000]
        );
    }

    #[test]
    fn auto_divides_only_for_sources_that_miss_generated_frames() {
        use {FrameSource::*, GenerationMode::*};
        let request = |source, api, multiplier, mode| {
            let s = Session::new(1, 42, "test.exe".into(), 0, source);
            let driver = (api != 0).then_some(DriverStatus {
                api,
                multiplier,
                ..Default::default()
            });
            s.set_generation_mode(mode);
            s.report(0, 120_000, (0, driver), 3, &[], 0)
        };
        for source in [DxgiProxy, DxgiInjection, VulkanLayer] {
            for (api, multiplier) in [(0, 0), (11, 0), (12, 0), (11, 2), (12, 2), (12, 4)] {
                for mode in [Auto, SmoothMotion(11), SmoothMotion(12), SmoothMotion(14)] {
                    assert_eq!(request(source, api, multiplier, mode), 120_000);
                }
                // A multiplier chosen by hand is taken at its word.
                assert_eq!(request(source, api, multiplier, Manual), 40_000);
            }
        }
        for (source, api) in [(Direct3D11Dll, 11), (Direct3D12Dll, 12)] {
            assert_eq!(request(source, api, 4, Auto), 30_000);
            assert_eq!(request(source, api, 4, SmoothMotion(api)), 30_000);
            assert_eq!(request(source, api, 1, SmoothMotion(api)), 120_000);
            assert_eq!(request(source, api, 0, SmoothMotion(api)), 60_000);
            assert_eq!(request(source, api, 0, Auto), 120_000);
            assert_eq!(request(source, api, 4, Manual), 40_000);
        }
        assert_eq!(request(GodotD3D12, 0, 0, SmoothMotion(12)), 60_000);
    }

    #[test]
    fn no_mixed_history_across_rate_changes() {
        let s = Session::new(1, 42, "test.exe".into(), 144_000, FrameSource::Sdk);
        s.report(
            60_000,
            60_000,
            (0, None),
            1,
            &[interval(16_667), interval(16_666)],
            0,
        );
        assert!(s.read(60_000).receiving);
        assert_eq!(s.read(60_000).frames.samples.len(), 2);
        s.report(60_000, 117_000, (0, None), 1, &[interval(16_666)], 0);
        assert!(!s.read(117_000).applied);
        assert!(s.read(117_000).frames.samples.is_empty());
        s.report(117_000, 117_000, (0, None), 1, &[interval(8547)], 0);
        assert!(s.read(117_000).applied);
        assert_eq!(s.read(117_000).frames.samples, [interval(8547)]);
        s.clear();
        assert!(s.read(117_000).applied);
        assert!(!s.read(117_000).receiving);
    }
}
