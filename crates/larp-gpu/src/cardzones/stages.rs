//! Low-detail GPU timings from fence-completed title command lists. The two
//! queues overlap, so their times are reported separately. Readback follows
//! submission completion and can fall in the reporting window after recording.

mod passes;

use super::{AFTER_UPSCALER, OnList, START, frame_pacing::FramePacing};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) fn stage_times() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("LARP_GPU_STAGE_TIMES").is_ok_and(|v| v == "1"))
}

/// Enables render-pass detail alongside the stage summary.
pub fn pass_times() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        stage_times() && std::env::var("LARP_GPU_PASS_TIMES").is_ok_and(|v| v == "1")
    })
}

/// Splits the title's lighting phase into shader-signature intervals.
pub fn lighting_times() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        pass_times() && std::env::var("LARP_GPU_LIGHTING_TIMES").is_ok_and(|v| v == "1")
    })
}

fn fsr_name() -> &'static str {
    crate::fsr::card_name(crate::ffx::Library::Amd)
}

pub(super) fn boundary(name: &str) -> bool {
    matches!(
        name,
        START | AFTER_UPSCALER | crate::dlssfg::CARD_INPUTS | crate::fsr::CARD_FAILED
    ) || name == fsr_name()
}

#[derive(Default, Clone, Copy)]
struct Ticks {
    total: u64,
    count: u64,
}

impl Ticks {
    fn add(&mut self, ticks: u64) {
        self.total += ticks;
        self.count += 1;
    }

    fn per_frame(self, hz: Option<u64>, frames: u64) -> String {
        match hz {
            Some(hz) if hz > 0 && frames > 0 && self.count > 0 => {
                format!(
                    "{:.3}",
                    self.total as f64 * 1000.0 / hz as f64 / frames as f64
                )
            }
            _ => "n/a".to_owned(),
        }
    }
}

#[derive(Default)]
struct Queue {
    passes: Option<passes::Breakdown>,
    render: Ticks,
    fsr: Ticks,
    capture: Ticks,
    measured_lists: u64,
    missing_lists: u64,
    repeated_lists: u64,
    incomplete_scopes: u64,
    merged_lighting: u64,
}

static QUEUES: [Mutex<Queue>; 2] = [const {
    Mutex::new(Queue {
        passes: None,
        render: Ticks { total: 0, count: 0 },
        fsr: Ticks { total: 0, count: 0 },
        capture: Ticks { total: 0, count: 0 },
        measured_lists: 0,
        missing_lists: 0,
        repeated_lists: 0,
        incomplete_scopes: 0,
        merged_lighting: 0,
    })
}; 2];

pub(super) fn landed(queue: usize, zones: &OnList) {
    let mut m = zones.marks();
    let mut totals = QUEUES[queue].lock().unwrap_or_else(|e| e.into_inner());
    if m.truncated
        || m.marks.first().is_none_or(|first| first.name.as_str() != START)
        || m.closed != m.marks.len() + 1
    {
        totals.missing_lists += 1;
        return;
    }
    let Some(stamps) = &m.stamps else {
        totals.missing_lists += 1;
        return;
    };
    // SAFETY: the owner verified completion of the list and keeps its
    // mapped readback allocation alive and out of reuse until we return.
    let ticks = unsafe { std::slice::from_raw_parts(stamps.at, m.closed) };
    let stamp = (queue, ticks[0], ticks[ticks.len() - 1]);
    if m.stage_landed == Some(stamp) {
        // Replaying the same recorded list before landing overwrites its
        // readback. Only the last execution can be observed.
        totals.repeated_lists += 1;
        return;
    }
    if ticks.windows(2).any(|pair| pair[1] < pair[0]) {
        totals.missing_lists += 1;
        return;
    }
    totals.measured_lists += 1;
    totals.merged_lighting += m.merged_lighting;
    for (i, mark) in m.marks.iter().enumerate() {
        let duration = ticks[i + 1] - ticks[i];
        let name = mark.name.as_str();
        if name == fsr_name() || name == crate::dlssfg::CARD_INPUTS {
            if m.marks
                .get(i + 1)
                .is_none_or(|next| next.name.as_str() != AFTER_UPSCALER)
            {
                totals.incomplete_scopes += 1;
            } else if name == fsr_name() {
                totals.fsr.add(duration);
            } else {
                totals.capture.add(duration);
            }
        } else {
            totals.render.add(duration);
            if pass_times() {
                totals
                    .passes
                    .get_or_insert_with(passes::Breakdown::configured)
                    .record(mark, duration);
            }
        }
    }
    m.stage_landed = Some(stamp);
}

static XESS_PRESENT: Mutex<(f64, u64)> = Mutex::new((0.0, 0));

/// GPU queue timestamps bracketing a sampled proxy Present confirmed in 2×.
pub(crate) fn xess_present_sample(ms: f64) {
    if ms.is_finite() && ms >= 0.0 {
        let mut sample = XESS_PRESENT.lock().unwrap_or_else(|e| e.into_inner());
        sample.0 += ms;
        sample.1 += 1;
    }
}

// Bound the number of unreported snapshots, including the one being written.
const QUEUE_LIMIT: usize = 4;
const INTERVAL_LIMIT: usize = 8_000;

struct Window {
    number: u64,
    frames: u64,
    queues: [Queue; 2],
    xess: (f64, u64),
    host: crate::host::waits::Snapshot,
    intervals: Vec<u32>,
    intervals_lost: bool,
    queue_full: u64,
    counters_busy: u64,
    captured_unix_us: u64,
    captured_at: Instant,
    snapshot_us: u64,
}

struct Reporter {
    send: SyncSender<Window>,
    finished: Receiver<()>,
    pending: Arc<AtomicUsize>,
    number: u64,
    frames: u64,
    intervals: Vec<u32>,
    intervals_lost: bool,
    queue_full: u64,
    counters_busy: u64,
}

static REPORTER: OnceLock<Mutex<Option<Reporter>>> = OnceLock::new();

pub fn start_gpu_reports() {
    if !stage_times() {
        return;
    }
    REPORTER.get_or_init(|| Mutex::new(start_reporter()));
}

fn start_reporter() -> Option<Reporter> {
    let dispatch = match std::env::var_os("LARP_GPU_REPORT_PATH") {
        Some(path) => match std::fs::File::create(&path) {
            Ok(file) => {
                tracing::info!(path = %std::path::Path::new(&path).display(), "GPU reports: separate worker log");
                larp_core::logging::file_dispatch(file)
            }
            Err(error) => {
                tracing::warn!(%error, "GPU reports: log file unavailable, report worker disabled");
                return None;
            }
        },
        None => tracing::dispatcher::get_default(Clone::clone),
    };
    let (send, receive) = mpsc::sync_channel(QUEUE_LIMIT);
    let (finish, finished) = mpsc::channel();
    let pending = Arc::new(AtomicUsize::new(0));
    let worker_pending = Arc::clone(&pending);
    if let Err(error) = std::thread::Builder::new()
        .name("larp-gpu-reports".into())
        .spawn(move || {
            tracing::dispatcher::with_default(&dispatch, || write_reports(receive, &worker_pending));
            drop(dispatch);
            let _ = finish.send(());
        })
    {
        tracing::warn!(%error, "GPU reports: worker could not start");
        return None;
    }
    Some(Reporter {
        send,
        finished,
        pending,
        number: 0,
        frames: 0,
        intervals: Vec::new(),
        intervals_lost: false,
        queue_full: 0,
        counters_busy: 0,
    })
}

/// Give already queued reports a bounded drain after the title exits or
/// restarts. Completed reports are written without a user-space buffer.
pub fn finish_gpu_reports() {
    let Some(reporter) = REPORTER
        .get()
        .and_then(|reporter| reporter.lock().unwrap_or_else(|e| e.into_inner()).take())
    else {
        return;
    };
    let Reporter { send, finished, queue_full, counters_busy, pending, .. } = reporter;
    drop(send);
    if finished.recv_timeout(Duration::from_millis(250)).is_err() {
        tracing::warn!(
            pending = pending.load(Ordering::Acquire),
            "GPU reports: worker did not finish draining at shutdown"
        );
    }
    if queue_full != 0 || counters_busy != 0 {
        tracing::info!(queue_full, counters_busy, "GPU reports: windows still deferred at shutdown");
    }
}

fn try_lock<T>(value: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match value.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

fn take_counters() -> Option<([Queue; 2], (f64, u64))> {
    let mut graphics = try_lock(&QUEUES[0])?;
    let mut compute = try_lock(&QUEUES[1])?;
    let mut xess = try_lock(&XESS_PRESENT)?;
    Some((
        [std::mem::take(&mut *graphics), std::mem::take(&mut *compute)],
        std::mem::take(&mut *xess),
    ))
}

impl Reporter {
    fn append_intervals(&mut self, mut incoming: Vec<u32>) {
        if self.intervals.is_empty() {
            self.intervals = incoming;
        } else {
            self.intervals.append(&mut incoming);
        }
        let excess = self.intervals.len().saturating_sub(INTERVAL_LIMIT);
        if excess != 0 {
            self.intervals.drain(..excess);
            self.intervals_lost = true;
        }
    }
}

pub(super) fn report(frames: u64, intervals: Vec<u32>) {
    let Some(mut slot) = REPORTER.get().and_then(try_lock) else { return };
    let Some(reporter) = slot.as_mut() else { return };
    let started = Instant::now();
    reporter.number += 1;
    reporter.frames += frames;
    reporter.append_intervals(intervals);

    // One producer under the reporter guard. When all slots are in use,
    // leave the live counters intact and merge this window into the next.
    if reporter.pending.load(Ordering::Acquire) >= QUEUE_LIMIT {
        reporter.queue_full += 1;
        return;
    }
    let Some((queues, xess)) = take_counters() else {
        reporter.counters_busy += 1;
        return;
    };

    let captured_unix_us = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_micros() as u64);
    let window = Window {
        number: reporter.number,
        frames: std::mem::take(&mut reporter.frames),
        queues,
        xess,
        host: crate::host::waits::take(),
        intervals: std::mem::take(&mut reporter.intervals),
        intervals_lost: std::mem::take(&mut reporter.intervals_lost),
        queue_full: std::mem::take(&mut reporter.queue_full),
        counters_busy: std::mem::take(&mut reporter.counters_busy),
        captured_unix_us,
        captured_at: Instant::now(),
        snapshot_us: started.elapsed().as_micros() as u64,
    };
    reporter.pending.fetch_add(1, Ordering::AcqRel);
    match reporter.send.try_send(window) {
        Ok(()) => {}
        Err(TrySendError::Disconnected(_)) => {
            reporter.pending.fetch_sub(1, Ordering::AcqRel);
            tracing::warn!("GPU reports: worker disconnected");
            *slot = None;
        }
        // The outstanding count includes the in-flight window, so reserving
        // a slot above leaves queue storage available for this sole producer.
        Err(TrySendError::Full(_)) => unreachable!("reserved GPU report queue slot"),
    }
}

fn write_reports(receive: Receiver<Window>, pending: &AtomicUsize) {
    let mut pacing = FramePacing::default();
    while let Ok(report) = receive.recv() {
        let began = Instant::now();
        let Window {
            number: window,
            frames,
            queues,
            xess: (sum, samples),
            host,
            intervals,
            intervals_lost,
            queue_full,
            counters_busy,
            captured_unix_us,
            captured_at,
            snapshot_us,
        } = report;
        tracing::info!(
            window, captured_unix_us,
            title_presents = frames,
            snapshot_us, queued_us = began.duration_since(captured_at).as_micros() as u64,
            queue_full, counters_busy, intervals_lost, "GPU report window"
        );
        for (queue, totals) in queues.into_iter().enumerate() {
            let hz = crate::host::host_if_initialized().and_then(|host| host.stage_clock_hz(queue));
            let queue_name = ["graphics", "compute"][queue];
            tracing::info!(
                queue = queue_name, title_presents = frames,
                render_ms_per_present = %totals.render.per_frame(hz, frames),
                fsr_ms_per_present = %totals.fsr.per_frame(hz, frames), fsr_dispatches = totals.fsr.count,
                capture_ms_per_present = %totals.capture.per_frame(hz, frames), captures = totals.capture.count,
                measured_lists = totals.measured_lists, missing_lists = totals.missing_lists,
                repeated_lists = totals.repeated_lists, incomplete_scopes = totals.incomplete_scopes, window,
                lighting_markers_saved = totals.merged_lighting,
                "GPU stage timings"
            );
            if pass_times() {
                totals
                    .passes
                    .unwrap_or_else(passes::Breakdown::configured)
                    .report(window, queue_name, hz, frames, totals.render);
            }
        }
        let mean = if samples > 0 {
            format!("{:.3}", sum / samples as f64)
        } else {
            "n/a".to_owned()
        };
        tracing::info!(xess_present_queue_ms = %mean, confirmed_2x_samples = samples, window, "GPU stage timings");
        host.report(window, frames);
        pacing.report(window, captured_unix_us, &intervals, intervals_lost);
        tracing::info!(window, worker_us = began.elapsed().as_micros() as u64, "GPU report completed");
        pending.fetch_sub(1, Ordering::Release);
    }
}
