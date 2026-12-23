//! Low-detail GPU timings from fence-completed title command lists. The two
//! queues overlap, so their times are reported separately. Readback follows
//! submission completion and can fall in the reporting window after recording.

mod passes;

use super::{AFTER_UPSCALER, HostList, START, frame_pacing::FramePacing};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) fn stage_times() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("LARP_GPU_STAGE_TIMES").is_ok_and(|v| v == "1"))
}

/// Collect the presentation intervals independently of command-list probes.
/// The dedicated benchmark launcher still requests the full timings.
pub(crate) fn report_frames() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        stage_times() || std::env::var("LARP_GPU_STAGE_TIMES").is_ok_and(|v| v == "pacing")
    })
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

// Preserve the title's numeric phase when passes::Breakdown would
// attribute this interval to a title scope. Layer work, boundaries and
// overflow markers take precedence over a surrounding title scope.
fn span_phase(mark: &super::Mark) -> u64 {
    match mark.name.as_str() {
        START => 65_536,
        AFTER_UPSCALER => 65_537,
        name if name == fsr_name() => 65_538,
        crate::dlssfg::CARD_INPUTS => 65_539,
        super::PASS_OVERFLOW => 65_540,
        "layer: ray-tracing structure builds" => 65_541,
        name if name.starts_with("layer:") => 65_542,
        _ => match mark.scope {
            None => 65_543,
            Some(scope) => scope.strip_prefix("phase ")
                .and_then(|s| s.split(':').next()?.parse::<u16>().ok())
                .map_or(65_544, u64::from),
        },
    }
}

// Input has already passed the length, monotonicity and ownership
// checks. Only scan a second time if the whole list took at least 10 ms.
fn long_spans(
    marks: &[super::Mark],
    ticks: &[u64],
    list: u64,
    hz: u64,
    mut emit: impl FnMut([u64; 6]),
) {
    let threshold = hz.div_ceil(100);
    if hz == 0 || ticks[ticks.len() - 1] - ticks[0] < threshold {
        return;
    }
    for (i, mark) in marks.iter().enumerate() {
        let (start, end) = (ticks[i], ticks[i + 1]);
        if end - start >= threshold {
            emit([list, i as u64, span_phase(mark), start, end, hz]);
        }
    }
}

#[test]
fn long_spans_keep_exact_ticks_and_title_or_layer_identity() {
    use super::{Mark, MarkName};
    let mark = |scope, name| Mark { scope, name: MarkName::Text(std::borrow::Cow::Borrowed(name)) };
    let marks = [
        mark(None, START),
        mark(Some("phase 14"), super::PHASE_WORK),
        mark(Some(super::LIGHTING_PHASE), super::LIGHTING_OVERFLOW),
        mark(Some("phase 14"), "layer: ray-tracing structure builds"),
        mark(Some("phase 14"), super::PASS_OVERFLOW),
    ];
    let ticks = [1, 101, 202, 303, 504, 605];
    let mut events = Vec::new();
    long_spans(&marks, &ticks, 7, 10_001, |e| events.push(e));
    assert_eq!(events, vec![
        [7, 1, 14, 101, 202, 10_001],
        [7, 2, 1, 202, 303, 10_001],
        [7, 3, 65_541, 303, 504, 10_001],
        [7, 4, 65_540, 504, 605, 10_001],
    ]);
    long_spans(&marks, &ticks, 7, 0, |_| panic!("missing frequency"));
    long_spans(&marks, &ticks, 7, 100_000, |_| panic!("short list"));
    long_spans(&marks[..1], &ticks[..2], 7, 10_000, |e| events.push(e));
    assert_eq!(events.last(), Some(&[7, 0, 65_536, 1, 101, 10_000]));
    assert_eq!(span_phase(&mark(Some("phase 65536"), super::PHASE_WORK)), 65_544);
}

pub(super) fn landed(queue: usize, list: &HostList, number: u64) {
    let mut m = list.zones.marks();
    // A replay can overwrite this list's readback. The submitter marks
    // ownership under this lock for all timed lists during capture.
    if !m.probes.valid(number, queue) {
        crate::incident::emit("probe_replay", number, queue as u8, [list.id(), 0, 0, 0, 0, 0]);
        QUEUES[queue].lock().unwrap_or_else(|e| e.into_inner()).repeated_lists += 1;
        return;
    }
    let mut totals = QUEUES[queue].lock().unwrap_or_else(|e| e.into_inner());
    if m.truncated
        || m.marks.first().is_none_or(|first| first.name.as_str() != START)
        || m.closed != m.marks.len() + 1
    {
        if m.probes.used != 0 {
            crate::incident::emit("probe_missing", number, queue as u8, [list.id(), 0, m.probes.used.into(), 0, 0, 0]);
        }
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
    let detail = pass_times();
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
            if detail {
                totals
                    .passes
                    .get_or_insert_with(passes::Breakdown::configured)
                    .record(mark, duration);
            }
        }
    }
    drop(totals);
    // Keep the list lock through attribution, including on lists with
    // no command probes. Never assign a submission to an untracked list.
    if m.probes.owns(number, queue) && crate::incident::enabled()
        && let Some(hz) = crate::host::host_if_initialized().and_then(|h| h.stage_clock_hz(queue))
    {
        long_spans(&m.marks, ticks, list.id(), hz, |data| {
            crate::incident::emit("gpu_span", number, queue as u8, data);
        });
    }
    if m.probes.used != 0 {
        m.probes.landed(list.id(), number, queue, stamps, (stamp.1, stamp.2));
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

struct Timings {
    queues: [Queue; 2],
    xess: (f64, u64),
    host: crate::host::waits::Snapshot,
}

struct Window {
    number: u64,
    frames: u64,
    timings: Option<Timings>,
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
    if !report_frames() {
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
    let timings = if stage_times() {
        let Some((queues, xess)) = take_counters() else {
            reporter.counters_busy += 1;
            return;
        };
        Some(Timings { queues, xess, host: crate::host::waits::take() })
    } else {
        None
    };

    let captured_unix_us = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_micros() as u64);
    let window = Window {
        number: reporter.number,
        frames: std::mem::take(&mut reporter.frames),
        timings,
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
            timings,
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
        if let Some(timings) = timings {
            timings.report(window, frames);
        }
        pacing.report(window, captured_unix_us, &intervals, intervals_lost);
        tracing::info!(window, worker_us = began.elapsed().as_micros() as u64, "GPU report completed");
        pending.fetch_sub(1, Ordering::Release);
    }
}

impl Timings {
    fn report(self, window: u64, frames: u64) {
        let Self { queues, xess: (sum, samples), host } = self;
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
    }
}
