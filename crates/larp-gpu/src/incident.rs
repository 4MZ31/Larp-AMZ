//! Benchmark-only, asynchronous incident recorder. Renderers only try to enqueue
//! fixed-size values. A single owner handles storage, retention and CSV output.
use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

mod activity;

const QUEUED: usize = 8192;
const HISTORY: usize = 32768;
const BEFORE: u64 = 6_000_000;
const AFTER: u64 = 4_000_000;
const LIMIT: usize = 64 << 20;
const SUMMARY: usize = 1 << 20;
static PHASE: AtomicU64 = AtomicU64::new(0);
static REF: AtomicBool = AtomicBool::new(false);
static BASELINE_021: AtomicBool = AtomicBool::new(false);
static BASELINE_022: AtomicBool = AtomicBool::new(false);
static BASELINE_023: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static DEEP: AtomicBool = AtomicBool::new(false);
static LOST: AtomicU64 = AtomicU64::new(0);
static RECORDER: OnceLock<Recorder> = OnceLock::new();

struct Recorder {
    epoch: Instant,
    tx: mpsc::SyncSender<Event>,
    worker: Mutex<Option<std::thread::JoinHandle<io::Result<()>>>>,
}

#[derive(Clone, Copy, Default)]
struct Event {
    us: u64,
    frame: u64,
    context: u64,
    submission: u64,
    thread: u32,
    queue: u8,
    kind: &'static str,
    data: [u64; 6],
}

#[inline]
pub fn enabled() -> bool {
    LIVE.load(Relaxed)
}
#[inline]
pub fn deep() -> bool {
    DEEP.load(Relaxed) && enabled()
}
#[inline]
pub fn reference() -> bool {
    REF.load(Relaxed)
}
#[inline]
pub fn baseline_021() -> bool {
    BASELINE_021.load(Relaxed)
}
#[inline]
pub fn baseline_022() -> bool {
    BASELINE_022.load(Relaxed)
}
#[inline]
pub fn baseline_023() -> bool {
    BASELINE_023.load(Relaxed)
}
#[inline]
pub fn frame() -> u64 {
    crate::frame::current()
}

pub fn progress(source: u32, phase: u8) {
    PHASE.store(u64::from(source) | (u64::from(phase) << 32), Relaxed);
}

pub fn emit(kind: &'static str, submission: u64, queue: u8, data: [u64; 6]) {
    send(kind, submission, queue, frame(), data);
}

fn send(kind: &'static str, submission: u64, queue: u8, frame: u64, data: [u64; 6]) {
    if !enabled() {
        return;
    }
    let Some(s) = RECORDER.get() else { return };
    // SAFETY: this function takes no arguments and returns a thread identifier.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let event = Event {
        us: s.epoch.elapsed().as_micros() as u64,
        frame,
        context: PHASE.load(Relaxed),
        thread,
        submission,
        queue,
        kind,
        data,
    };
    if s.tx.try_send(event).is_err() {
        LOST.fetch_add(1, Relaxed);
    }
}

/// The producer never waits for space, even at shutdown.
pub fn start() {
    if RECORDER.get().is_some() {
        return;
    }
    let dir = std::env::var_os("LARP_BENCH_DIR").map(std::path::PathBuf::from);
    let config = dir
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(|p| p.join("runtime-024.txt"))
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| Some(p.parent()?.parent()?.join("benchmarks/runtime-024.txt")))
        });
    let option = config
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let mode = option.trim_start_matches('\u{feff}').trim();
    // The new control selects the preceding release. Keep the older switch
    // separate for isolated tests of optimizations introduced in 0.2.1.
    BASELINE_023.store(mode == "reference", Relaxed);
    let Some(dir) = dir else { return };
    if mode == "off"
        || std::fs::read_to_string(dir.join("mode.txt"))
            .unwrap_or_default()
            .trim()
            != "replay"
    {
        return;
    }
    let verbose = mode == "deep";
    let path = dir.join("incidents.csv");
    let file = match std::fs::File::create_new(&path) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(%e, "incident output unavailable");
            return;
        }
    };
    let epoch = Instant::now();
    let (tx, rx) = mpsc::sync_channel(QUEUED);
    let budget = if verbose { LIMIT * 2 } else { LIMIT };
    let worker = std::thread::Builder::new()
        .name("benchmark-incidents".into())
        .spawn(move || {
            record(
                rx,
                io::BufWriter::with_capacity(128 << 10, file),
                epoch,
                budget,
            )
        });
    let worker = match worker {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!(%e, "incident worker unavailable");
            return;
        }
    };
    if RECORDER
        .set(Recorder {
            epoch,
            tx,
            worker: Mutex::new(Some(worker)),
        })
        .is_ok()
    {
        DEEP.store(verbose, Relaxed);
        LIVE.store(true, Release);
        tracing::info!(
            verbose,
            reference = baseline_023(),
            budget,
            "benchmark incident recorder started"
        );
    }
}

pub fn finish() {
    let Some(s) = RECORDER.get() else { return };
    let mut worker = s.worker.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(thread) = worker.take() {
        LIVE.store(false, Release);
        STOP.store(true, Release);
        // Never hold game shutdown hostage to a driver calibration or disk write.
        // On timeout there is deliberately no promise of a complete trace.
        let start = Instant::now();
        while !thread.is_finished() {
            if start.elapsed() >= Duration::from_millis(750) {
                tracing::warn!("incident writer timeout, trace may be incomplete");
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        match thread.join() {
            Ok(Ok(())) => tracing::info!(
                dropped = LOST.load(Relaxed),
                "benchmark incident recorder stopped"
            ),
            Ok(Err(e)) => tracing::warn!(%e, "incident trace incomplete"),
            Err(_) => tracing::warn!("incident worker failed"),
        }
    }
}

pub fn camera(frame: u64, origin: [f64; 3], forward: [f64; 3]) {
    if !enabled() || !origin.into_iter().chain(forward).all(f64::is_finite) {
        return;
    }
    let v = [
        origin[0], origin[1], origin[2], forward[0], forward[1], forward[2],
    ];
    send("camera", 0, 255, frame, v.map(f64::to_bits));
}

pub fn activation(submission: u64, queue: u8, frame: u64, duration_us: u64) {
    send(
        "activation",
        submission,
        queue,
        frame,
        [duration_us, 0, 0, 0, 0, 0],
    );
}

// Keep only neighboring title barriers, never a per-barrier stream. A change
// of recording thread or intervening list may leave one side unobserved.
#[derive(Clone, Copy, Default)]
struct Neighbors {
    last: Option<(u64, u64, u64)>,
    pending: Option<(u64, u64)>,
}
thread_local! {
    static BARRIERS: std::cell::Cell<Neighbors> = const {
        std::cell::Cell::new(Neighbors { last: None, pending: None })
    };
}

impl Neighbors {
    fn following(&mut self, list: u64) -> Option<u64> {
        self.pending
            .take()
            .filter(|(id, _)| *id == list)
            .map(|(_, probe)| probe)
    }
}

pub(crate) fn barrier(list: u64, groups: bool, count: u32) {
    if !enabled() {
        return;
    }
    let mut n = BARRIERS.take();
    if let Some(probe) = n.following(list) {
        emit(
            "barrier_after",
            0,
            255,
            [list, probe, groups as u64, count as u64, 0, 0],
        );
    }
    n.last = Some((list, groups as u64, count as u64));
    BARRIERS.set(n);
}

pub(crate) fn around_probe(list: u64, probe: u64) {
    let mut n = BARRIERS.take();
    if let Some((id, groups, count)) = n.last
        && id == list
    {
        emit("barrier_before", 0, 255, [list, probe, groups, count, 0, 0]);
    }
    n.pending = Some((list, probe));
    BARRIERS.set(n);
}

/// Timed host stages. A queue Wait call is not a GPU idle duration.
pub(crate) fn stage(name: &'static str, elapsed: Duration) {
    if enabled() && elapsed.as_micros() >= if deep() { 250 } else { 2_000 } {
        emit(name, 0, 255, [elapsed.as_micros() as u64, 0, 0, 0, 0, 0]);
    }
}

#[derive(Default)]
struct Detector {
    over: bool,
    ema: u64,
    previous: Option<(u64, [f64; 6])>,
    turned: Option<u64>,
}

impl Detector {
    fn motion(&mut self, e: Event) -> Option<Event> {
        let v = e.data.map(f64::from_bits);
        let (last, p) = self.previous.replace((e.frame, v))?;
        let dot = |a: [f64; 6], b: [f64; 6]| (3..6).map(|i| a[i] * b[i]).sum::<f64>();
        let norm = (dot(p, p) * dot(v, v)).sqrt();
        if norm <= 0.0 || !norm.is_finite() {
            return None;
        }
        let angle = ((dot(p, v) / norm).clamp(-1., 1.).acos().to_degrees() * 1000.).round() as u64;
        let dist =
            ((0..3).map(|i| (p[i] - v[i]).powi(2)).sum::<f64>().sqrt() * 1000.).round() as u64;
        if angle >= 10_000 && e.frame.abs_diff(last) <= 3 {
            self.turned = Some(e.frame);
        }
        Some(Event {
            kind: "motion",
            data: [angle, dist, last, 0, 0, 0],
            ..e
        })
    }

    fn reason(&mut self, e: Event) -> &'static str {
        let x = e.data[0];
        match e.kind {
            "frame" if x > 500_000 => "frame500",
            "frame" if x > 250_000 => "frame250",
            "frame" if x > 100_000 => "frame100",
            "budget" => {
                let over = e.data[1] > x && x != 0;
                let was = std::mem::replace(&mut self.over, over);
                if over && !was { "over_budget" } else { "" }
            }
            "activation" => {
                // Outliers must not poison the reference for the next incident.
                let base = self.ema.max(500);
                let spike = x > 8_000 || x > 4_000.max(3 * base);
                if !spike {
                    self.ema = (base * 15 + x) / 16;
                }
                if x > 2_000.max(base * 2) && self.turned.is_some_and(|f| f.abs_diff(e.frame) <= 3)
                {
                    "turn_gpu"
                } else if spike {
                    "activation_spike"
                } else {
                    ""
                }
            }
            "relay_wait" | "synchronous_fence" | "capacity_lists" | "capacity_results"
                if x > 50_000 =>
            {
                "long_wait"
            }
            "rt_gpu" if e.data[5] > 0 && e.data[4].saturating_sub(e.data[3]) > e.data[5] / 100 => {
                "rt_spike"
            }
            _ => "",
        }
    }
}

struct History {
    ring: VecDeque<Event>,
    detector: Detector,
    until: u64,
    evicted: u64,
    limited: u64,
    bytes: usize,
    limit: usize,
    line: String,
}

impl History {
    fn new(limit: usize) -> Self {
        Self {
            ring: VecDeque::with_capacity(HISTORY),
            detector: Detector::default(),
            until: 0,
            evicted: 0,
            limited: 0,
            bytes: 0,
            limit,
            line: String::with_capacity(320),
        }
    }
    fn row(&mut self, out: &mut impl Write, e: Event, why: &str) -> io::Result<()> {
        use std::fmt::Write as _;
        self.line.clear();
        let [a, b, c, d, f, g] = e.data;
        let _ = writeln!(
            self.line,
            "{},{},{},{},{},{},{},{},{a},{b},{c},{d},{f},{g},{why}",
            e.us,
            e.frame,
            e.context as u32,
            e.context >> 32,
            e.submission,
            e.queue,
            e.thread,
            e.kind
        );
        let max = if why.is_empty() {
            self.limit.saturating_sub(SUMMARY)
        } else {
            self.limit.saturating_sub(512)
        };
        if self.bytes + self.line.len() > max {
            self.limited += 1;
        } else {
            out.write_all(self.line.as_bytes())?;
            self.bytes += self.line.len();
        }
        Ok(())
    }
    fn observe(&mut self, out: &mut impl Write, e: Event) -> io::Result<()> {
        let why = self.detector.reason(e);
        if !why.is_empty() {
            self.until = self.until.max(e.us.saturating_add(AFTER));
            while let Some(p) = self.ring.pop_front() {
                if p.us.saturating_add(BEFORE) >= e.us {
                    self.row(out, p, "")?;
                }
            }
        }
        if e.us <= self.until && self.until != 0 {
            self.row(out, e, why)?;
        } else {
            while self
                .ring
                .front()
                .is_some_and(|p| p.us.saturating_add(BEFORE) < e.us)
            {
                self.ring.pop_front();
            }
            if self.ring.len() == HISTORY {
                self.ring.pop_front();
                self.evicted += 1;
            }
            self.ring.push_back(e);
        }
        Ok(())
    }
}
fn record(
    rx: mpsc::Receiver<Event>,
    mut out: impl Write,
    epoch: Instant,
    limit: usize,
) -> io::Result<()> {
    let mut h = History::new(limit);
    const HEADER: &str = "us,frame,source,phase,submission,queue,tid,event,a,b,c,d,e,f,trigger\n";
    out.write_all(HEADER.as_bytes())?;
    h.bytes = HEADER.len();
    let mut next_clock = 0;
    let mut sampler = activity::Sampler::default();
    'session: loop {
        // Poll in batches so every producer needn't wake a sleeping consumer.
        let finishing = STOP.load(Acquire);
        for _ in 0..QUEUED {
            let e = match rx.try_recv() {
                Ok(e) => e,
                Err(mpsc::TryRecvError::Disconnected) => break 'session,
                Err(mpsc::TryRecvError::Empty) => break,
            };
            sampler.observe(e);
            h.observe(&mut out, e)?;
            if e.kind == "camera"
                && let Some(m) = h.detector.motion(e)
            {
                h.observe(&mut out, m)?;
            }
        }
        if finishing {
            break;
        }
        if STOP.load(Acquire) {
            continue;
        }
        let now = epoch.elapsed().as_micros() as u64;
        if let Some(samples) = sampler.poll(now) {
            for event in samples {
                h.observe(&mut out, event)?;
            }
            if samples[0].data[0] >= activity::GAP_US && !baseline_022()
                && let Some(host) = crate::host::host_if_initialized()
            {
                h.observe(&mut out, Event {
                    kind: "fence_sample",
                    data: host.fence_sample(),
                    ..samples[0]
                })?;
            }
        }
        if now >= next_clock {
            if let Some(host) = crate::host::host_if_initialized() {
                for q in 0..2 {
                    let before = epoch.elapsed().as_micros() as u64;
                    if let Some((tick, hz)) = host.queue_clock(q) {
                        let after = epoch.elapsed().as_micros() as u64;
                        let e = Event {
                            us: after,
                            frame: frame(),
                            context: PHASE.load(Relaxed),
                            queue: q as u8,
                            kind: "clock",
                            data: [tick, hz, before, after, 0, 0],
                            ..Default::default()
                        };
                        h.observe(&mut out, e)?;
                    }
                }
            }
            next_clock = now + 3_000_000;
            out.flush()?;
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    writeln!(
        out,
        "{},{},0,0,0,255,0,totals,{},{},{},{},{},{},",
        epoch.elapsed().as_micros(),
        frame(),
        LOST.load(Relaxed),
        h.evicted,
        h.limited,
        h.bytes,
        limit,
        baseline_023() as u8
    )?;
    out.flush()
}

#[cfg(test)]
pub(crate) fn set_test_baseline_022(value: bool) {
    BASELINE_022.store(value, Relaxed);
}

#[cfg(test)]
pub(crate) fn set_test_baseline_023(value: bool) {
    BASELINE_023.store(value, Relaxed);
}

#[cfg(test)]
pub(crate) fn set_test_reference(value: bool) {
    REF.store(value, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(us: u64, kind: &'static str, value: u64) -> Event {
        Event {
            us,
            kind,
            frame: us / 33000,
            data: [value, 0, 0, 0, 0, 0],
            ..Default::default()
        }
    }

    #[test]
    fn only_the_first_neighbor_can_follow_a_probe() {
        let mut n = Neighbors {
            last: None,
            pending: Some((8, 2)),
        };
        assert_eq!(n.following(8), Some(2));
        assert_eq!(n.following(8), None);
        n.pending = Some((9, 0));
        assert_eq!(n.following(10), None);
        assert_eq!(n.following(9), None);
    }

    #[test]
    fn incidents_cover_both_sides_without_repeating_the_overlap() {
        let mut h = History::new(LIMIT);
        let mut buf = Vec::new();
        for (t, v) in [
            (1, 1),
            (2, 1),
            (6_000_002, 100001),
            (6_100_000, 250001),
            (10_100_000, 2),
            (10_100_001, 3),
        ] {
            h.observe(&mut buf, event(t, "frame", v)).unwrap();
        }
        let text = String::from_utf8(buf).unwrap();
        let stamps: Vec<_> = text.lines().map(|s| s.split_once(',').unwrap().0).collect();
        assert_eq!(stamps, ["2", "6000002", "6100000", "10100000"]);
        assert!(text.contains("frame100") && text.contains("frame250"));
        assert_eq!(h.ring.len(), 1);
    }

    #[test]
    fn alarms_separate_stalls_budget_crossings_and_rotation() {
        let mut d = Detector::default();
        for (us, reason) in [
            (100000, ""),
            (250000, "frame100"),
            (500000, "frame250"),
            (500001, "frame500"),
        ] {
            assert_eq!(d.reason(event(1, "frame", us)), reason);
        }
        let mut mem = event(2, "budget", 10);
        mem.data[1] = 11;
        assert_eq!(d.reason(mem), "over_budget");
        assert_eq!(d.reason(mem), "");
        mem.data[0] = 11;
        assert_eq!(d.reason(mem), "");
        mem.data[0] = 9;
        assert_eq!(d.reason(mem), "over_budget");
        assert_eq!(d.reason(event(1, "relay_wait", 60000)), "long_wait");
        assert_eq!(d.reason(event(1, "activation", 72000)), "activation_spike");
        let mut c = event(1, "camera", 0);
        c.data[3] = 1f64.to_bits();
        assert!(d.motion(c).is_none());
        c.data.swap(3, 4);
        c.frame = 1;
        assert_eq!(d.motion(c).unwrap().data[0], 90000);
        assert_eq!(d.reason(event(34000, "activation", 3500)), "turn_gpu");
    }

    #[test]
    fn bounded_recorder_counts_bursts_and_reserves_late_alerts() {
        let mut h = History::new(SUMMARY + 2048);
        let mut buf = Vec::new();
        for i in 0..HISTORY + 20 {
            h.observe(&mut buf, event(i as u64, "noise", 0)).unwrap();
        }
        assert_eq!(h.ring.len(), HISTORY);
        assert_eq!(h.evicted, 20);
        for i in 0..200_000 {
            h.observe(
                &mut buf,
                event(100000 + i, "frame", if i % 100 == 0 { 700000 } else { 0 }),
            )
            .unwrap();
        }
        assert!(h.limited > 0 && buf.len() <= h.limit);
        assert_eq!(
            String::from_utf8(buf).unwrap().matches("frame500").count(),
            2000
        );
    }

    #[test]
    #[ignore = "isolated light or reference replay fixture, no title or controller"]
    fn capture_present_gap() {
        let dir = std::path::PathBuf::from(std::env::var_os("LARP_BENCH_DIR").unwrap());
        let mode = std::fs::read_to_string(dir.parent().unwrap().join("runtime-024.txt")).unwrap();
        assert!(matches!(mode.trim(), "reference" | "light"));
        start();
        assert!(enabled() && !deep() && !reference());
        assert!(!baseline_021());
        assert!(!baseline_022());
        assert_eq!(baseline_023(), mode.trim() == "reference");
        progress(123, 1);
        emit("frame", 0, 255, [30_000, 1, 0, 0, 0, 0]);
        let start = Instant::now();
        std::thread::sleep(Duration::from_millis(450));
        let elapsed = start.elapsed().as_micros() as u64;
        emit("frame", 0, 255, [elapsed, 2, 0, 0, 0, 0]);
        finish();
        let data = std::fs::read_to_string(dir.join("incidents.csv")).unwrap();
        assert!(data.matches(",activity,").count() >= 2);
        assert!(data.matches(",process_io,").count() >= 2);
        assert!(data.contains(",totals,0,0,0,"));
    }

    #[test]
    #[ignore = "isolated release test, starts a process-wide benchmark worker"]
    fn measure_incident_producer() {
        let epoch = Instant::now();
        let (tx, rx) = mpsc::sync_channel(QUEUED);
        let worker = std::thread::spawn(move || record(rx, io::sink(), epoch, LIMIT));
        assert!(
            RECORDER
                .set(Recorder {
                    epoch,
                    tx,
                    worker: Mutex::new(Some(worker))
                })
                .is_ok()
        );
        let mut measurements = [Vec::new(), Vec::new()];
        for i in 0..42 {
            let slot = (i + i / 2) % 2;
            LIVE.store(slot == 1, Release);
            let start = Instant::now();
            for f in 0..32 {
                for j in 0..60 {
                    emit("synthetic", f, 0, std::hint::black_box([j; 6]));
                }
                emit(
                    "frame",
                    f,
                    0,
                    [if f == 17 { 150000 } else { 33000 }, 0, 0, 0, 0, 0],
                );
            }
            let us = start.elapsed().as_nanos() / 32;
            if i >= 2 {
                measurements[slot].push(us);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        finish();
        for m in &mut measurements {
            m.sort_unstable();
        }
        println!(
            "producer ns/61 events off p50={} p95={}, on p50={} p95={}, event_bytes={} allocated_slots={} drops={}",
            measurements[0][10],
            measurements[0][18],
            measurements[1][10],
            measurements[1][18],
            std::mem::size_of::<Event>(),
            QUEUED + HISTORY,
            LOST.load(Relaxed)
        );
        assert_eq!(LOST.load(Relaxed), 0);
    }
}
