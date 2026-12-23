//! A bounded flight recorder for long intervals between title presents.
//! Counter deltas charge work when it completes. They are wall times across
//! threads and can overlap. Formatting and output run on the report worker.
use super::*;
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const LIMIT_US: u64 = 100_000;
const SLOW_US: u64 = 50_000;
const SLOW_ROWS: usize = 4;
const BEFORE: usize = 4;
const AFTER: usize = 3;
const BUDGET: usize = 64;

// These spans can nest. Fence and lock calls may be inside prepare or settle.
// Sample on the presenting thread only, independently of relay completions.
#[derive(Clone, Copy, Default)]
pub(super) struct Local {
    pub(super) prepare: Duration,
    pub(super) settle: Duration,
    pub(super) capacity: Duration,
    pub(super) locks: Duration,
    pub(super) fence: Duration,
    pub(super) pacing: Duration,
}

pub(super) fn local(update: impl FnOnce(&mut Local)) {
    let mut t = TIMES.get();
    update(&mut t);
    TIMES.set(t);
}

thread_local! {
    static TIMES: Cell<Local> = Cell::new(Local::default());
    static ENTRY: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) fn enter_present() {
    if crate::cardzones::stage_times() {
        ENTRY.set(Some(Instant::now()));
    }
}

// Read existing cumulative totals once per present. No second update on
// submissions or draws. The window reporter has its own independent cursor.
macro_rules! track {
    ($($name:ident: $counter:ident),+ $(,)?) => {
        #[derive(Default, Clone, Copy)]
        struct Work { $($name: u64,)+ }

        impl Work {
            fn read() -> Self {
                Self { $($name: $counter.ns.load(Relaxed),)+ }
            }

            fn delta_us(self, last: Self) -> Self {
                Self { $($name: self.$name.wrapping_sub(last.$name) / 1000,)+ }
            }
        }
    };
}

track! {
    uploads: UPLOAD, textures: UPLOAD_TEXTURES, objects: UPLOAD_OBJECTS,
    batch: UPLOAD_BATCH, signal: UPLOAD_SIGNAL, tiles: UPLOAD_TILES,
    mips: TEX_MIPS, take: TEX_TAKE, drain: TEX_DRAIN, slots: TEX_SLOTS,
    mip_gather: MIPS_GATHER, mip_queue: MIPS_QUEUE, mip_record: MIPS_RECORD,
    mip_submit: MIPS_SUBMIT, mip_retire: MIPS_RETIRE, mip_slots: MIPS_SLOTS,
    drain_prepare: DRAIN_PREPARE, drain_record: DRAIN_RECORD,
    drain_submit: DRAIN_SUBMIT, drain_retire: DRAIN_RETIRE, heap_create: HEAP_CREATE,
    publish: DRAIN_PUBLISH, release: DRAIN_RELEASE, mirrors: DRAIN_MIRRORS,
    watch: WATCH, flush: FLUSH, snapshots: SNAPSHOTS, card: CARD, sync: SYNC,
    value: VALUE, stale: STALE, run: RUN, fence: FENCE, settle_lock: SETTLE_LOCK,
    synchronous: SYNC_SUBMIT, sync_fence: SYNC_FENCE,
    gather: BATCH_GATHER, send: BATCH_SEND, lists: LISTS, lock: LOCK,
    graphics: GRAPHICS, compute: COMPUTE, landing: LAND, capacity: MOST,
    read: READ, origin: ORIGIN_WAIT, display: OTHER_WAIT, xell: XELL,
    held: HELD, xess: XESS_2X, other: XESS_OTHER,
    copy_wait: COPY_WAIT, graphics_wait: GRAPHICS_WAIT, compute_wait: COMPUTE_WAIT,
}

#[derive(Default, Clone, Copy)]
struct Row {
    seq: u64,
    frame: u64,
    interval: u64,
    inside: Option<u64>,
    draws: u64,
    dispatches: u64,
    volume: [u64; 3],
    allocations: [u64; 4],
    heap_bytes: u64,
    local_heap_us: Option<u64>,
    presenter: Option<Local>,
    concurrent_calls: u64,
    pressure: Option<pressure::Sample>,
    work: Work,
    trigger_unix_us: Option<u64>,
}

// Store totals, including ordinary intervals that never reach a slow sample.
// Only the report worker formats them. No GPU queries or per-frame allocation.
#[derive(Default)]
struct Band {
    samples: u64,
    elapsed: u64,
    paired: u64,
    inside: u64,
    before: u64,
    local: Local,
    relay: u64,
    uploads: u64,
    allocations: u64,
    draws: u64,
    dispatches: u64,
}

impl Band {
    fn add(&mut self, r: &Row) {
        self.samples += 1;
        self.elapsed += r.interval;
        self.relay += r.work.graphics;
        self.uploads += r.work.uploads;
        self.allocations += r.allocations[3] / 1000;
        self.draws += r.draws;
        self.dispatches += r.dispatches;
        if let (Some(t), Some(inside)) = (r.presenter, r.inside) {
            self.paired += 1;
            self.inside += inside;
            self.before += r.interval.saturating_sub(inside);
            self.local.prepare += t.prepare;
            self.local.settle += t.settle;
            self.local.capacity += t.capacity;
            self.local.locks += t.locks;
            self.local.fence += t.fence;
            self.local.pacing += t.pacing;
        }
    }

    fn report(&self, window: u64, band: &'static str) {
        if self.samples == 0 { return; }
        let t = self.local;
        tracing::info!(
            window, band, samples = self.samples, total_us = self.elapsed, paired = self.paired,
            inside_us = self.inside, before_us = self.before, prepare_us = t.prepare.as_micros() as u64,
            settle_us = t.settle.as_micros() as u64, capacity_us = t.capacity.as_micros() as u64,
            locks_us = t.locks.as_micros() as u64, sync_fence_us = t.fence.as_micros() as u64,
            pacing_us = t.pacing.as_micros() as u64, relay_graphics_us = self.relay,
            all_uploads_us = self.uploads, all_allocation_us = self.allocations,
            draws = self.draws, dispatches = self.dispatches, "Frame dependency totals"
        );
    }
}

#[derive(Default)]
pub(super) struct Trace {
    bands: [Band; 3],
    rows: Vec<Row>,
    slow: Vec<Row>,
    slow_count: usize,
    slow_us: u64,
    dropped: usize,
    triggers: usize,
}

impl Trace {
    // Independent of the context ring: bursts never displace a >=100 ms
    // incident. Only the four longest samples survive, earliest wins ties.
    fn sample_slow(&mut self, row: Row) {
        self.slow_count += 1;
        self.slow_us += row.interval;
        if self.slow.len() < SLOW_ROWS {
            self.slow.push(row);
        } else if let Some(shortest) = self.slow.iter_mut()
            .min_by_key(|r| (r.interval, std::cmp::Reverse(r.seq)))
            && row.interval > shortest.interval
        {
            *shortest = row;
        }
    }

    fn push(&mut self, row: Row) {
        if self.rows.len() < BUDGET {
            self.rows.push(row);
        } else {
            self.dropped += 1;
        }
    }

    pub(super) fn report(&self, window: u64) {
        for (band, name) in self.bands.iter().zip(["lt50", "50to100", "ge100"]) {
            band.report(window, name);
        }
        for r in self.slow.iter().chain(self.rows.iter().filter(|r| r.interval >= LIMIT_US)) {
            if let Some(t) = r.presenter {
                tracing::info!(
                    window, seq = r.seq, frame = r.frame, interval_us = r.interval,
                    prepare_us = t.prepare.as_micros() as u64, settle_us = t.settle.as_micros() as u64,
                    capacity_us = t.capacity.as_micros() as u64, locks_us = t.locks.as_micros() as u64,
                    sync_fence_us = t.fence.as_micros() as u64, pacing_us = t.pacing.as_micros() as u64,
                    "Presenter dependencies"
                );
            }
        }
        if self.slow_count != 0 {
            tracing::info!(
                window, min_us = SLOW_US, end_exclusive_us = LIMIT_US, samples = self.slow_count,
                total_us = self.slow_us, retained = self.slow.len(), "Slow frame summary"
            );
            for r in &self.slow {
                let w = r.work;
                tracing::info!(
                    window, seq = r.seq, frame = r.frame, interval_us = r.interval,
                    trigger_unix_us = r.trigger_unix_us, inside_present_us = r.inside,
                    before_present_us = r.inside.map(|us| r.interval.saturating_sub(us)),
                    draws = r.draws, dispatches = r.dispatches, xess_2x_us = w.xess,
                    xess_other_us = w.other, xell_sleep_us = w.xell, capacity_us = w.capacity,
                    graphics_fence_us = w.graphics, submit_lock_us = w.lock,
                    uploads_us = w.uploads, texture_regions = r.volume[2], mips_us = w.mips,
                    mip_record_us = w.mip_record, drain_us = w.drain, allocation_us = r.allocations[3] / 1000,
                    pc_heap_create_us = w.heap_create, presenter_heap_us = r.local_heap_us,
                    heap_overlap_starts = r.concurrent_calls,
                    commit_headroom_mib = r.pressure.map(|m| m.margin_mib), "Slow frame sample"
                );
            }
        }
        if self.rows.is_empty() {
            return;
        }
        tracing::info!(
            window, threshold_us = LIMIT_US, triggers = self.triggers, rows = self.rows.len(),
            dropped_rows = self.dropped, "Hitch history"
        );
        for r in &self.rows {
            let w = r.work;
            tracing::info!(
                window, seq = r.seq, frame = r.frame, interval_us = r.interval,
                trigger_unix_us = r.trigger_unix_us, inside_present_us = r.inside,
                before_present_us = r.inside.map(|us| r.interval.saturating_sub(us)),
                draws = r.draws, dispatches = r.dispatches, origin_wait_us = w.origin,
                display_wait_us = w.display, xell_sleep_us = w.xell,
                release_held_us = w.held, xess_2x_us = w.xess, xess_other_us = w.other,
                submit_lock_us = w.lock, lists_us = w.lists, graphics_fence_us = w.graphics,
                compute_fence_us = w.compute, landing_us = w.landing, capacity_us = w.capacity,
                read_us = w.read, uploads_us = w.uploads, "Hitch frame"
            );
            tracing::info!(
                window, seq = r.seq, frame = r.frame, textures_us = w.textures,
                objects_us = w.objects, batch_us = w.batch, signal_us = w.signal, tiles_us = w.tiles,
                mips_us = w.mips, take_us = w.take, drain_us = w.drain, slots_us = w.slots,
                gather_us = w.gather, send_us = w.send, copy_wait_call_us = w.copy_wait,
                graphics_wait_call_us = w.graphics_wait, compute_wait_call_us = w.compute_wait,
                buffer_bytes = r.volume[0], buffer_regions = r.volume[1], texture_regions = r.volume[2],
                "Hitch transfers"
            );
            tracing::info!(
                window, seq = r.seq, frame = r.frame, mip_gather_us = w.mip_gather,
                mip_queue_us = w.mip_queue, mip_record_us = w.mip_record,
                mip_submit_us = w.mip_submit, mip_retire_us = w.mip_retire,
                mip_slots_us = w.mip_slots, drain_prepare_us = w.drain_prepare,
                drain_record_us = w.drain_record, drain_submit_us = w.drain_submit,
                drain_retire_us = w.drain_retire, drain_publish_us = w.publish,
                drain_release_us = w.release, drain_mirrors_us = w.mirrors, allocation_calls = r.allocations[0],
                requested_bytes = r.allocations[1], allocation_failures = r.allocations[2],
                allocation_us = r.allocations[3] / 1000, pc_heap_create_us = w.heap_create,
                pc_heap_bytes = r.heap_bytes, presenter_heap_us = r.local_heap_us,
                heap_overlap_starts = r.concurrent_calls, "Hitch textures"
            );
            tracing::info!(
                window, seq = r.seq, frame = r.frame, write_watch_us = w.watch,
                flush_us = w.flush, snapshots_us = w.snapshots, card_before_us = w.card,
                sync_us = w.sync, value_us = w.value, stale_us = w.stale, run_us = w.run,
                fence_us = w.fence, settle_lock_us = w.settle_lock,
                synchronous_us = w.synchronous, sync_fence_us = w.sync_fence,
                sample_unix_us = r.pressure.map(|m| m.unix_us),
                commit_headroom_mib = r.pressure.map(|m| m.margin_mib),
                commit_limit_mib = r.pressure.map(|m| m.limit_mib),
                private_mib = r.pressure.and_then(|m| m.private_mib),
                process_faults = r.pressure.and_then(|m| m.faults),
                compact_heaps = r.pressure.map(|m| m.compact), "Hitch CPU and memory"
            );
        }
    }
}

struct History {
    last: Work,
    volume: [u64; 3],
    allocations: [u64; 4],
    heap_bytes: u64,
    overlaps: u64,
    draws: u64,
    dispatches: u64,
    seq: u64,
    before: VecDeque<Row>,
    remaining: usize,
    pending: Trace,
}

impl History {
    fn new() -> Self {
        Self {
            last: Work::default(), volume: [0; 3], allocations: [0; 4], heap_bytes: 0, draws: 0, dispatches: 0, seq: 0,
            overlaps: 0, before: VecDeque::with_capacity(BEFORE), remaining: 0,
            pending: Trace { rows: Vec::with_capacity(BUDGET), slow: Vec::with_capacity(SLOW_ROWS), ..Trace::default() },
        }
    }

    // A snapshot taken by the writer may hide a meter sample. The next
    // successful sample only rebases totals spanning multiple frames.
    fn consecutive(&mut self, seq: u64) -> bool {
        std::mem::replace(&mut self.seq, seq).wrapping_add(1) == seq
    }

    fn observe(&mut self, mut row: Row) {
        let band = usize::from(row.interval >= SLOW_US) + usize::from(row.interval >= LIMIT_US);
        self.pending.bands[band].add(&row);
        if (SLOW_US..LIMIT_US).contains(&row.interval) {
            self.pending.sample_slow(row);
            // The original history reserves timestamps for >=100 ms triggers.
            row.trigger_unix_us = None;
        }
        if row.interval >= LIMIT_US {
            self.pending.triggers += 1;
            for older in self.before.drain(..) {
                self.pending.push(older);
            }
            self.pending.push(row);
            self.remaining = AFTER;
        } else if self.remaining > 0 {
            self.pending.push(row);
            self.remaining -= 1;
        } else {
            if self.before.len() == BEFORE {
                self.before.pop_front();
            }
            self.before.push_back(row);
        }
    }

    fn take(&mut self) -> Trace {
        if self.pending.rows.is_empty() && self.pending.slow.is_empty() {
            return Trace { bands: std::mem::take(&mut self.pending.bands), ..Trace::default() };
        }
        // Keep both the lead-in and trailing countdown across report windows.
        std::mem::replace(&mut self.pending, Trace {
            rows: Vec::with_capacity(BUDGET), slow: Vec::with_capacity(SLOW_ROWS), ..Trace::default()
        })
    }
}

static HISTORY: OnceLock<Mutex<History>> = OnceLock::new();

pub(crate) fn presented(now: Instant, elapsed: Duration) {
    if !crate::cardzones::stage_times() {
        return;
    }
    // Anchor both parts of the interval to the same meter sample. If a
    // present overlaps the previous sample, count only the part after it.
    let inside = ENTRY.take().map(|start| {
        now.saturating_duration_since(start).min(elapsed).as_micros() as u64
    });
    // Keep the ordinal aligned with Meter::frame_at even while the worker
    // owns the history. MAX denotes unknown per-frame work on that interval.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let interval_only = || {
        if crate::incident::enabled() && !elapsed.is_zero() {
            let (started, done) = crate::host::submissions();
            crate::incident::emit("frame", 0, 255, [elapsed.as_micros() as u64, seq, u64::MAX, u64::MAX, started, done]);
        }
    };
    // Both calls normally run on the serialized presenter. Never wait for
    // profiling state if another presenter is active.
    let Ok(mut h) = HISTORY.get_or_init(|| Mutex::new(History::new())).try_lock() else {
        TIMES.take();
        interval_only();
        return;
    };
    let work = Work::read();
    let delta = work.delta_us(std::mem::replace(&mut h.last, work));
    let totals = crate::host::transfers::totals();
    let previous = std::mem::replace(&mut h.volume, totals);
    let volume = std::array::from_fn(|i| totals[i].wrapping_sub(previous[i]));
    let made = crate::host::transfers::texture_allocations();
    let previous = std::mem::replace(&mut h.allocations, made);
    let allocations = std::array::from_fn(|i| made[i].wrapping_sub(previous[i]));
    let bytes = pressure::heap_bytes();
    let heap_bytes = bytes.wrapping_sub(std::mem::replace(&mut h.heap_bytes, bytes));
    let overlaps = pressure::overlaps();
    let concurrent_calls = overlaps.wrapping_sub(std::mem::replace(&mut h.overlaps, overlaps));
    // Reuse the heap meter's same-thread and consecutive-endpoint check.
    let local_heap_us = pressure::presenter_heap_us(now, elapsed);
    let local = TIMES.take();
    let presenter = local_heap_us.map(|_| local);
    let draws = crate::draw::drawn();
    let dispatches = crate::draw::dispatched();
    let draws = draws.wrapping_sub(std::mem::replace(&mut h.draws, draws));
    let dispatches = dispatches.wrapping_sub(std::mem::replace(&mut h.dispatches, dispatches));
    if !h.consecutive(seq) || elapsed.is_zero() {
        interval_only();
        h.before.clear();
        h.remaining = 0;
        return;
    }
    let interval = elapsed.as_micros() as u64;
    let trigger_unix_us = (interval >= SLOW_US).then(|| {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as u64
    });
    if crate::incident::enabled() {
        let (started, done) = crate::host::submissions();
        crate::incident::emit("frame", 0, 255, [interval, seq, draws, dispatches, started, done]);
        crate::incident::emit("frame_work", 0, 255, [inside.unwrap_or(u64::MAX),
            presenter.map_or(u64::MAX, |p| p.prepare.as_micros() as u64),
            delta.uploads, delta.mip_record, delta.capacity, delta.graphics]);
        crate::incident::emit("frame_transfer", 0, 255,
            [volume[0], volume[1], volume[2], allocations[0], allocations[1], heap_bytes]);
    }
    h.observe(Row {
        seq, frame: crate::frame::current(), interval, inside, draws, dispatches,
        work: delta, presenter, volume, trigger_unix_us, allocations, heap_bytes, local_heap_us, concurrent_calls,
        pressure: pressure::last(),
    });
}

pub(super) fn take() -> Trace {
    HISTORY.get().and_then(|h| h.try_lock().ok()).map(|mut h| h.take()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_missing_snapshot_only_invalidates_the_next_delta() {
        let mut h = History::new();
        assert!(h.consecutive(1));
        assert!(h.consecutive(2));
        // The worker had the lock at 3. Frame 4 must not include frame 3.
        assert!(!h.consecutive(4));
        assert!(h.consecutive(5));
        assert_eq!(h.seq, 5);
    }

    #[test]
    fn ordinary_intervals_survive_reports_and_context_does_not_double_count() {
        let mut h = History::new();
        let local = Local { settle: Duration::from_millis(8), ..Local::default() };
        h.observe(Row { interval: 49_999, inside: Some(999), presenter: Some(local), ..Row::default() });
        let normal = h.take();
        assert_eq!((normal.bands[0].before, normal.bands[0].paired), (49_000, 1));
        assert_eq!(normal.bands[0].local.settle, local.settle);
        for interval in [50_000, 99_999, 100_000] {
            h.observe(Row { interval, inside: Some(1), ..Row::default() });
        }
        let next = h.take();
        assert_eq!(next.bands.each_ref().map(|b| b.samples), [0, 2, 1]);
        assert_eq!(next.bands[1].paired, 0);
        assert_eq!(next.bands[1].elapsed, 149_999);
    }

    #[test]
    fn slow_samples_keep_longest_without_spending_hitch_budget() {
        let mut h = History::new();
        for (i, interval) in [49_999, 50_000, 55_000, 55_000, 70_000, 99_999, 90_000].into_iter().enumerate() {
            h.observe(Row { seq: i as u64, interval, trigger_unix_us: Some(5), ..Row::default() });
        }
        let trace = h.take();
        assert_eq!((trace.slow_count, trace.slow_us), (6, 419_999));
        assert!(trace.slow.iter().all(|r| r.trigger_unix_us == Some(5)));
        let mut kept = trace.slow.iter().map(|r| r.seq).collect::<Vec<_>>();
        kept.sort_unstable();
        assert_eq!(kept, [2, 4, 5, 6]);
        assert!(trace.rows.is_empty());
        h.observe(Row { seq: 7, interval: LIMIT_US, ..Row::default() });
        let trace = h.take();
        assert_eq!((trace.slow_count, trace.triggers, trace.rows.len()), (0, 1, 5));
        assert!(trace.rows[..4].iter().all(|r| r.trigger_unix_us.is_none()));
    }

    #[test]
    fn captures_overlapping_incidents_once_across_reports() {
        let mut h = History::new();
        let row = |seq, interval| Row { seq, interval, ..Row::default() };
        for seq in 1..=6 { h.observe(row(seq, LIMIT_US - 1)); }
        assert!(h.take().rows.is_empty());
        h.observe(row(7, LIMIT_US));
        let first = h.take();
        assert_eq!(first.rows.iter().map(|r| r.seq).collect::<Vec<_>>(), [3, 4, 5, 6, 7]);
        for seq in 8..=13 { h.observe(row(seq, if seq == 9 { 494_400 } else { 20_000 })); }
        let next = h.take();
        assert_eq!(next.rows.iter().map(|r| r.seq).collect::<Vec<_>>(), [8, 9, 10, 11, 12]);
        assert_eq!(next.triggers, 1);
    }

    #[test]
    fn dropped_context_is_visible_when_the_trace_fills() {
        let mut h = History::new();
        for _ in 0..BUDGET + 5 { h.observe(Row { interval: LIMIT_US, ..Row::default() }); }
        let trace = h.take();
        assert_eq!((trace.rows.len(), trace.dropped, trace.triggers), (BUDGET, 5, BUDGET + 5));
        assert_eq!(h.take().dropped, 0);
    }
}
