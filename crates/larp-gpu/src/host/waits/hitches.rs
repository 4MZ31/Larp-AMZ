//! A bounded flight recorder for long intervals between title presents.
//! Counter deltas charge work when it completes. They are wall times across
//! threads and can overlap. Formatting and output run on the report worker.
use super::*;
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const LIMIT_US: u64 = 100_000;
const BEFORE: usize = 4;
const AFTER: usize = 3;
const BUDGET: usize = 64;

thread_local! {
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
    pressure: Option<pressure::Sample>,
    work: Work,
    trigger_unix_us: Option<u64>,
}

#[derive(Default)]
pub(super) struct Trace {
    rows: Vec<Row>,
    dropped: usize,
    triggers: usize,
}

impl Trace {
    fn push(&mut self, row: Row) {
        if self.rows.len() < BUDGET {
            self.rows.push(row);
        } else {
            self.dropped += 1;
        }
    }

    pub(super) fn report(&self, window: u64) {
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
                drain_retire_us = w.drain_retire, allocation_calls = r.allocations[0],
                requested_bytes = r.allocations[1], allocation_failures = r.allocations[2],
                allocation_us = r.allocations[3] / 1000, pc_heap_create_us = w.heap_create,
                pc_heap_bytes = r.heap_bytes, "Hitch textures"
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
            before: VecDeque::with_capacity(BEFORE), remaining: 0,
            pending: Trace { rows: Vec::with_capacity(BUDGET), ..Trace::default() },
        }
    }

    fn observe(&mut self, row: Row) {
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
        if self.pending.rows.is_empty() {
            return Trace::default();
        }
        // Keep both the lead-in and trailing countdown across report windows.
        std::mem::replace(&mut self.pending, Trace {
            rows: Vec::with_capacity(BUDGET), ..Trace::default()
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
    // Both calls normally run on the serialized presenter. Never wait for
    // profiling state if another presenter is active.
    let Ok(mut h) = HISTORY.get_or_init(|| Mutex::new(History::new())).try_lock() else { return };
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
    let draws = crate::draw::drawn();
    let dispatches = crate::draw::dispatched();
    let draws = draws.wrapping_sub(std::mem::replace(&mut h.draws, draws));
    let dispatches = dispatches.wrapping_sub(std::mem::replace(&mut h.dispatches, dispatches));
    h.seq += 1;
    if elapsed.is_zero() {
        h.before.clear();
        h.remaining = 0;
        return;
    }
    let seq = h.seq;
    let interval = elapsed.as_micros() as u64;
    let trigger_unix_us = (interval >= LIMIT_US).then(|| {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as u64
    });
    h.observe(Row {
        seq, frame: crate::frame::current(), interval, inside, draws, dispatches,
        work: delta, volume, trigger_unix_us, allocations, heap_bytes,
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
