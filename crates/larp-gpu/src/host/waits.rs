//! Host wall times for the asynchronous GPU report. Only "Prepare" stages
//! add up to the timed preparation in the frame-rate line. The relay can
//! run during a settle, and fence waits are part of their enclosing work.
//! No job, allocation, or lock per sample. As with the other host meters,
//! a sample straddling a snapshot can move a count or sum one window.
//! Keep the peak and its observation frame indivisible even at that edge.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

mod hitches;
mod pressure;
pub(crate) use pressure::{compact_heaps, pc_heap_call, sample_memory};
pub(crate) use hitches::{enter_present, presented};

pub(super) struct Counter {
    group: &'static str,
    stage: &'static str,
    event: &'static str,
    samples: AtomicU64,
    // Monotonic totals also feed the per-present trace. Only the report
    // producer advances the window baseline, even across deferred reports.
    ns: AtomicU64,
    baseline: AtomicU64,
    peak: AtomicU64,
}

impl Counter {
    const fn new(group: &'static str, stage: &'static str, event: &'static str) -> Self {
        Self {
            group, stage, event,
            samples: AtomicU64::new(0),
            ns: AtomicU64::new(0),
            baseline: AtomicU64::new(0),
            peak: AtomicU64::new(0),
        }
    }

    fn record(&self, frame: u64, elapsed: Duration) {
        let us = elapsed.as_micros().min(u32::MAX as u128) as u64;
        if us >= 250 && !matches!(self.group, "CapacityDetail" | "Relay" | "Present")
            && !matches!(self.stage, "capacity" | "synchronous_fence") {
            crate::incident::stage(self.event, elapsed);
        }
        self.samples.fetch_add(1, Relaxed);
        self.ns.fetch_add(elapsed.as_nanos() as u64, Relaxed);
        self.peak.fetch_max((us << 32) | (frame & u32::MAX as u64), Relaxed);
    }

    pub(super) fn elapsed(&self, elapsed: Duration) {
        if crate::cardzones::stage_times() {
            self.record(crate::frame::current(), elapsed);
            if std::ptr::eq(self, &SYNC_FENCE) {
                hitches::local(|t| t.fence += elapsed);
            } else if std::ptr::eq(self, &LOCK) || std::ptr::eq(self, &SETTLE_LOCK) {
                hitches::local(|t| t.locks += elapsed);
            }
        }
    }

    fn take(&self) -> Sample {
        let ns = self.ns.load(Relaxed);
        Sample {
            samples: self.samples.swap(0, Relaxed),
            ns: ns.wrapping_sub(self.baseline.swap(ns, Relaxed)),
            peak: self.peak.swap(0, Relaxed),
        }
    }
}

macro_rules! counters {
    ($($counter:ident: $group:literal, $stage:literal;)*) => {
        $(pub(super) static $counter: Counter = Counter::new($group, $stage, concat!($group, ".", $stage));)*
        const ALL: &[&Counter] = &[$(&$counter),*];
    }
}

counters! {
    SYNC: "Settle", "sync";
    VALUE: "Settle", "value";
    STALE: "Settle", "stale";
    READ: "Settle", "read";
    RUN: "Settle", "run";
    MOST: "Settle", "capacity";
    DEPTH: "CapacityDetail", "lists_in_flight";
    RESULTS: "CapacityDetail", "comparison_results";
    FENCE: "Settle", "fence";
    GRAPHICS: "Relay", "graphics_fence";
    COMPUTE: "Relay", "compute_fence";
    LAND: "Relay", "landing_including_fetch";
    FETCH: "Relay", "fetch";
    SYNC_SUBMIT: "Submit", "synchronous_including_fence";
    SYNC_FENCE: "Submit", "synchronous_fence";
    SYNC_FETCH: "Submit", "synchronous_fetch";
    LOCK: "Submit", "lock";
    SETTLE_LOCK: "Submit", "settle_lock";
    WATCH: "Prepare", "write_watch";
    LISTS: "Prepare", "lists_and_preludes";
    FLUSH: "Prepare", "flush";
    SNAPSHOTS: "Prepare", "snapshots";
    UPLOAD: "Prepare", "uploads";
    CARD: "Prepare", "card_before";
    UPLOAD_PIECES: "Upload", "pieces";
    UPLOAD_TEXTURES: "Upload", "textures";
    UPLOAD_OBJECTS: "Upload", "objects";
    UPLOAD_BATCH: "Upload", "batch";
    UPLOAD_SIGNAL: "Upload", "signal";
    UPLOAD_TILES: "Upload", "tiles";
    TEX_MIPS: "Texture", "mips";
    MIPS_GATHER: "Mips", "gather";
    MIPS_QUEUE: "Mips", "queue";
    MIPS_RECORD: "Mips", "record";
    MIPS_SUBMIT: "Mips", "submit";
    MIPS_RETIRE: "Mips", "retire";
    MIPS_SLOTS: "Mips", "slots";
    DRAIN_PREPARE: "Drain", "prepare";
    DRAIN_RECORD: "Drain", "record";
    DRAIN_SUBMIT: "Drain", "submit";
    DRAIN_RETIRE: "Drain", "retire";
    DRAIN_PUBLISH: "DrainRetire", "publish";
    DRAIN_RELEASE: "DrainRetire", "release";
    DRAIN_MIRRORS: "DrainRetire", "mirrors";
    HEAP_CREATE: "Allocation", "create_pc_heap";
    TEX_TAKE: "Texture", "take";
    TEX_DRAIN: "Texture", "drain";
    TEX_SLOTS: "Texture", "slots";
    BATCH_GATHER: "CopyBatch", "gather";
    BATCH_SEND: "CopyBatch", "send";
    COPY_WAIT: "Queue", "copy_wait_call";
    GRAPHICS_WAIT: "Queue", "graphics_wait_call";
    COMPUTE_WAIT: "Queue", "compute_wait_call";
    ORIGIN_WAIT: "Pacing", "origin_event";
    OTHER_WAIT: "Pacing", "display_event";
    XELL: "Pacing", "xell_sleep";
    HELD: "Present", "release_held";
    INTERVAL: "Present", "title_interval";
    XESS_2X: "Present", "confirmed_2x";
    XESS_OTHER: "Present", "other";
}

pub(crate) fn event_wait(origin: bool, elapsed: Duration) {
    let counter = if origin { &ORIGIN_WAIT } else { &OTHER_WAIT };
    counter.elapsed(elapsed);
    if crate::cardzones::stage_times() {
        hitches::local(|t| t.pacing += elapsed);
    }
}

pub(crate) fn xell_sleep(elapsed: Duration) {
    XELL.elapsed(elapsed);
}

pub(crate) fn released(elapsed: Duration) {
    HELD.elapsed(elapsed);
}

pub(crate) fn xess_present(frame: u64, us: u64, confirmed: bool) {
    if crate::cardzones::stage_times() {
        let counter = if confirmed { &XESS_2X } else { &XESS_OTHER };
        counter.record(frame, Duration::from_micros(us));
    }
}

fn capacity_detail(why: usize) -> Option<&'static Counter> {
    match why {
        super::WHY_MOST => Some(&DEPTH),
        super::WHY_RESULTS => Some(&RESULTS),
        _ => None,
    }
}

pub(super) fn settle(why: usize, elapsed: Duration) {
    let counter = match why {
        super::WHY_SYNC => &SYNC,
        super::WHY_VALUE => &VALUE,
        super::WHY_STALE => &STALE,
        super::WHY_READ => &READ,
        super::WHY_RUN => &RUN,
        super::WHY_MOST | super::WHY_RESULTS => &MOST,
        super::WHY_FENCE => &FENCE,
        _ => return,
    };
    counter.elapsed(elapsed);
    if crate::cardzones::stage_times() {
        let detail = capacity_detail(why);
        if let Some(c) = detail {
            c.record(crate::frame::current(), elapsed);
        }
        hitches::local(|t| {
            t.settle += elapsed;
            if detail.is_some() {
                t.capacity += elapsed;
            }
        });
    }
}

/// A few checkpoints per submission, never per draw. Charge only time
/// outside the waits subtracted in Host::submit, including rechecks.
pub(super) struct Preparation {
    start: Instant,
    excluded: Duration,
    frame: u64,
    enabled: bool,
}

impl Preparation {
    pub(super) fn new(start: Instant) -> Self {
        Self {
            start,
            excluded: Duration::ZERO,
            frame: crate::frame::current(),
            enabled: crate::cardzones::stage_times(),
        }
    }

    pub(super) fn mark(&mut self, stage: &Counter, settled: Duration) {
        if self.enabled {
            self.finish(stage, settled, Instant::now());
        }
    }

    pub(super) fn finish(&mut self, stage: &Counter, settled: Duration, end: Instant) {
        if self.enabled {
            let span = end.duration_since(self.start);
            let work = span.saturating_sub(settled.saturating_sub(self.excluded));
            stage.record(self.frame, work);
            hitches::local(|t| t.prepare += work);
            self.start = end;
            self.excluded = settled;
        }
    }
}

#[derive(Debug, Default)]
struct Sample {
    samples: u64,
    ns: u64,
    peak: u64,
}

pub(crate) struct Snapshot {
    samples: [Sample; ALL.len()],
    transfers: super::transfers::Snapshot,
    rt: [u64; 3],
    rt_recorded: crate::rt::Window,
    heaps: [u64; 2],
    trace: hitches::Trace,
}

pub(crate) fn take() -> Snapshot {
    Snapshot {
        samples: std::array::from_fn(|i| ALL[i].take()),
        transfers: super::transfers::take(),
        rt: crate::rt::take_batch_stats(),
        rt_recorded: crate::rt::Window::take(),
        heaps: pressure::take(),
        trace: hitches::take(),
    }
}

impl Snapshot {
    pub(crate) fn report(&self, window: u64, frames: u64) {
        self.trace.report(window);
        let [pc_heap_bytes, compact_heaps] = self.heaps;
        if pc_heap_bytes != 0 || compact_heaps != 0 {
            tracing::info!(window, pc_heap_bytes, compact_heaps, "Host system heap creations");
        }
        self.transfers.report(window, frames);
        self.rt_recorded.report(window);
        let [batches, descriptions, unordered] = self.rt;
        if batches != 0 || descriptions != 0 || unordered != 0 {
            tracing::info!(window, batches, descriptions, unordered, "RT batch timings context");
        }
        for (counter, sample) in ALL.iter().zip(&self.samples) {
            if sample.samples == 0 && sample.ns == 0 && sample.peak == 0 {
                continue;
            }
            tracing::info!(
                window, group = counter.group, stage = counter.stage, samples = sample.samples,
                total_us = sample.ns / 1000,
                ms_per_present = %format_args!("{:.4}", sample.ns as f64 / 1e6 / frames.max(1) as f64),
                peak_us = sample.peak >> 32, peak_frame = sample.peak & u32::MAX as u64,
                "Host execution timings"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_keeps_its_frame_and_resets_with_the_window() {
        let counter = Counter::new("Submit", "test", "Submit.test");
        counter.record(123, Duration::from_micros(1_467_100));
        counter.record(456, Duration::from_micros(15));
        let sample = counter.take();
        assert_eq!((sample.samples, sample.ns), (2, 1_467_115_000));
        assert_eq!((sample.peak >> 32, sample.peak as u32), (1_467_100, 123));
        assert_eq!(counter.ns.load(Relaxed), 1_467_115_000);
        counter.record(457, Duration::from_micros(4));
        assert_eq!(counter.take().ns, 4_000);
        let empty = counter.take();
        assert_eq!((empty.samples, empty.ns, empty.peak), (0, 0, 0));
    }

    #[test]
    fn distinct_origins_survive_in_incident_rows() {
        for (i, counter) in ALL.iter().enumerate() {
            assert!(ALL[..i].iter().all(|other| other.event != counter.event));
        }
    }

    #[test]
    fn capacity_detail_preserves_two_distinct_causes() {
        assert!(std::ptr::eq(capacity_detail(super::super::WHY_MOST).unwrap(), &DEPTH));
        assert!(std::ptr::eq(capacity_detail(super::super::WHY_RESULTS).unwrap(), &RESULTS));
        assert!(capacity_detail(super::super::WHY_SYNC).is_none());
    }

    #[test]
    fn stage_excludes_only_its_own_settles() {
        let stage = Counter::new("Prepare", "test", "Prepare.test");
        let start = Instant::now();
        let mut prep = Preparation { start, excluded: Duration::ZERO, frame: 17, enabled: true };
        prep.finish(&stage, Duration::from_millis(3), start + Duration::from_millis(5));
        prep.finish(&stage, Duration::from_millis(4), start + Duration::from_millis(10));
        let sample = stage.take();
        assert_eq!(sample.ns, 6_000_000);
        assert_eq!(sample.peak >> 32, 4_000);
    }
}
