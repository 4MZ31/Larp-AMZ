//! Low-detail GPU timings from fence-completed title command lists. The two
//! queues overlap, so their times are reported separately. Readback follows
//! submission completion and can fall in the reporting window after recording.

mod passes;

use super::{AFTER_UPSCALER, OnList, START};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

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
    })
}; 2];

pub(super) fn landed(queue: usize, zones: &OnList) {
    let mut m = zones.marks();
    let mut totals = QUEUES[queue].lock().unwrap_or_else(|e| e.into_inner());
    if m.truncated
        || m.marks.first().is_none_or(|first| first.name != START)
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
    for (i, mark) in m.marks.iter().enumerate() {
        let duration = ticks[i + 1] - ticks[i];
        let name = mark.name.as_ref();
        if name == fsr_name() || name == crate::dlssfg::CARD_INPUTS {
            if m.marks
                .get(i + 1)
                .is_none_or(|next| next.name != AFTER_UPSCALER)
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

pub(super) fn report(frames: u64) {
    static WINDOW: AtomicU64 = AtomicU64::new(0);
    let window = WINDOW.fetch_add(1, Ordering::Relaxed) + 1;
    for (queue, counters) in QUEUES.iter().enumerate() {
        let totals = std::mem::take(&mut *counters.lock().unwrap_or_else(|e| e.into_inner()));
        let hz = crate::host::host_if_initialized().and_then(|host| host.stage_clock_hz(queue));
        let queue_name = ["graphics", "compute"][queue];
        tracing::info!(
            queue = queue_name, title_presents = frames,
            render_ms_per_present = %totals.render.per_frame(hz, frames),
            fsr_ms_per_present = %totals.fsr.per_frame(hz, frames), fsr_dispatches = totals.fsr.count,
            capture_ms_per_present = %totals.capture.per_frame(hz, frames), captures = totals.capture.count,
            measured_lists = totals.measured_lists, missing_lists = totals.missing_lists,
            repeated_lists = totals.repeated_lists, incomplete_scopes = totals.incomplete_scopes, window,
            "GPU stage timings"
        );
        if pass_times() {
            totals
                .passes
                .unwrap_or_else(passes::Breakdown::configured)
                .report(window, queue_name, hz, frames, totals.render);
        }
    }
    let (sum, samples) =
        std::mem::take(&mut *XESS_PRESENT.lock().unwrap_or_else(|e| e.into_inner()));
    let mean = if samples > 0 {
        format!("{:.3}", sum / samples as f64)
    } else {
        "n/a".to_owned()
    };
    tracing::info!(xess_present_queue_ms = %mean, confirmed_2x_samples = samples, window, "GPU stage timings");
}
