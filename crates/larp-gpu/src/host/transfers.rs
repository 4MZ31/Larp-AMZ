//! CPU submission timings and work volumes for the asynchronous stage report.
//! Queue timings measure the driver Wait call, not idle time on the GPU.

use super::{COPY_CLASSES, COPY_COUNTS, COPY_LIST_COUNT, COPY_SIGNAL_COUNT, CopyClass, waits};
use crate::queues;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

pub(super) struct Timer(Option<Instant>);

impl Timer {
    pub(super) fn start() -> Self {
        Self(crate::cardzones::stage_times().then(Instant::now))
    }

    pub(super) fn split(&self) -> Self {
        Self(self.0)
    }

    pub(super) fn mark(&mut self, counter: &waits::Counter) {
        if let Some(start) = &mut self.0 {
            let end = Instant::now();
            counter.elapsed(end - *start);
            *start = end;
        }
    }

    pub(super) fn waited(mut self, queue: usize, source: usize, target: u64, completed: u64) {
        if self.0.is_none() {
            return;
        }
        let before = self.0;
        self.mark(match queue {
            queues::GRAPHICS => &waits::GRAPHICS_WAIT,
            queues::COMPUTE => &waits::COMPUTE_WAIT,
            _ => &waits::COPY_WAIT,
        });
        if crate::incident::enabled() && let (Some(a), Some(b)) = (before, self.0) {
            let us = b.duration_since(a).as_micros() as u64;
            // Keep the fence values even when the host Wait call returns immediately.
            crate::incident::emit("queue_wait", 0, queue as u8,
                [us, source as u64, target, completed, super::submissions().0, 0]);
        }
        WAITS[source].fetch_add(1, Relaxed);
    }
}

// Host::order uses the existing WHY_* indices. The other waits are for
// copies and for tile mappings (the latter on the copy queue itself).
pub(super) const FOR_COPIES: usize = queues::WHY_FETCH + 1;
pub(super) const FOR_TILES: usize = FOR_COPIES + 1;
pub(super) const COPY_QUEUE: usize = 2;
static WAITS: [AtomicU64; FOR_TILES + 1] = [const { AtomicU64::new(0) }; FOR_TILES + 1];

// Each consumer owns its baseline. Avoid counting every buffer twice and
// avoid resetting the frame meter from an independent report window.
pub(super) const N: usize = 2 * COPY_CLASSES + 2;
static MAX_LIST: AtomicU64 = AtomicU64::new(0);
static TEXTURES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
// Upload arena and dedicated-buffer requests, including speculative ones.
// The clock covers creation and mapping, outside the texture queue lock.
static ALLOC: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

// Only arena misses on native Radeon. These wall times can overlap across
// producers and are separate from the allocation and mapping times above.
static ARENA_RETRIES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

// Producer wall times can overlap. A racing producer can find another
// caller already making the texture, so count those lookups separately.
static PRECREATE: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

pub(crate) enum Precreation {
    Made,
    Failed,
    Raced,
    Deferred,
}

pub(crate) fn mip_precreate(elapsed: std::time::Duration, outcome: Precreation) {
    let ns = elapsed.as_nanos() as u64;
    let [made, failed, raced, deferred, total, peak] = &PRECREATE;
    let count = match outcome {
        Precreation::Made => made,
        Precreation::Failed => failed,
        Precreation::Raced => raced,
        Precreation::Deferred => deferred,
    };
    count.fetch_add(1, Relaxed);
    total.fetch_add(ns, Relaxed);
    peak.fetch_max(ns, Relaxed);
}

pub(crate) fn arena_retry(wait: std::time::Duration, reused: bool) {
    let ns = wait.as_nanos() as u64;
    if ns >= 250_000 || crate::incident::deep() {
        crate::incident::emit("arena_wait", 0, 255, [ns / 1000, reused as u64, 0, 0, 0, 0]);
    }
    let [creates, reuses, total, peak] = &ARENA_RETRIES;
    (if reused { reuses } else { creates }).fetch_add(1, Relaxed);
    total.fetch_add(ns, Relaxed);
    peak.fetch_max(ns, Relaxed);
}

pub(crate) fn texture_allocations() -> [u64; 4] {
    ALLOC.each_ref().map(|n| n.load(Relaxed))
}

pub(crate) fn texture_allocation(start: Instant, bytes: u64, failed: bool) {
    let ns = start.elapsed().as_nanos() as u64;
    for (counter, value) in ALLOC.iter().zip([1, bytes, u64::from(failed), ns]) {
        counter.fetch_add(value, Relaxed);
    }
}

fn delta<const K: usize>(counts: &[AtomicU64; K], baseline: &[AtomicU64; K]) -> [u64; K] {
    std::array::from_fn(|i| {
        let n = counts[i].load(Relaxed);
        n.wrapping_sub(baseline[i].swap(n, Relaxed))
    })
}

pub(super) fn frame_line() -> [u64; N] {
    static BASE: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    delta(&COPY_COUNTS, &BASE)
}

/// Monotonic totals for the per-present trace, in bytes and regions.
pub(crate) fn totals() -> [u64; 3] {
    let mut bytes = 0;
    let mut regions = 0;
    for pair in COPY_COUNTS[..COPY_LIST_COUNT].chunks_exact(2) {
        regions += pair[0].load(Relaxed);
        bytes += pair[1].load(Relaxed);
    }
    [bytes, regions, TEXTURES.iter().map(|n| n.load(Relaxed)).sum()]
}

pub(super) fn buffers(local: &[u64; 2 * COPY_CLASSES]) {
    if crate::cardzones::stage_times() {
        MAX_LIST.fetch_max(local.iter().skip(1).step_by(2).sum(), Relaxed);
    }
    for (count, &val) in COPY_COUNTS.iter().zip(local) {
        if val != 0 {
            count.fetch_add(val, Relaxed);
        }
    }
    COPY_COUNTS[COPY_LIST_COUNT].fetch_add(1, Relaxed);
}

pub(super) fn textures(events: usize, mip_uploads: usize, mip_copies: usize) {
    if crate::cardzones::stage_times() {
        for (sum, n) in TEXTURES.iter().zip([events, mip_uploads, mip_copies]) {
            if n != 0 {
                sum.fetch_add(n as u64, Relaxed);
            }
        }
    }
}

/// One tuple for the slowest recording in a window. Neither the submission
/// nor the report producer waits for the other. Resolution covers textures
/// not yet available at first touch, including a wait for another creator.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct MipBatch {
    frame: u64,
    record_us: u64,
    create_ns: u64,
    producer_ns: u64,
    max_create_ns: u64,
    max_producer_ns: u64,
    creates: usize,
    loaded_creates: usize,
    failed: usize,
    cold_lookups: usize,
    cold_bytes: u64,
    ops: usize,
    textures: usize,
    uploads: usize,
    copies: usize,
}

static MIP_PEAK: std::sync::Mutex<Option<MipBatch>> = std::sync::Mutex::new(None);
static MIP_SKIPPED: AtomicU64 = AtomicU64::new(0);

impl MipBatch {
    pub(super) fn resolve<'a>(&mut self, hosted: &'a crate::texevents::Hosted) -> Option<&'a super::ID3D12Resource> {
        if let Some(texture) = hosted.made() {
            return Some(texture);
        }
        if hosted.unmade() {
            return None; // A cached failure cannot trigger another creation.
        }
        let start = crate::cardzones::stage_times().then(Instant::now);
        let (texture, creator) = hosted.texture_request(crate::texevents::Maker::Drain);
        if let Some(start) = start {
            self.cold(start.elapsed().as_nanos() as u64, creator, hosted.bytes());
            self.loaded_creates += usize::from(creator && hosted.is_loaded_handle());
        }
        texture
    }

    fn cold(&mut self, ns: u64, creator: bool, bytes: Option<u64>) {
        self.cold_lookups += 1;
        self.cold_bytes += bytes.unwrap_or(0);
        self.failed += usize::from(bytes.is_none());
        if creator {
            self.creates += 1;
            self.create_ns += ns;
            self.max_create_ns = self.max_create_ns.max(ns);
        } else {
            // Includes an already completed race. These are wall times at
            // the consumer, not a measure of how long the producer worked.
            self.producer_ns += ns;
            self.max_producer_ns = self.max_producer_ns.max(ns);
        }
    }

    fn keep(self, peak: &mut Option<Self>) {
        if peak.is_none_or(|p| self.record_us > p.record_us) {
            *peak = Some(self);
        }
    }

    pub(super) fn finish(self, timer: &mut Timer, ops: usize, textures: usize, uploads: usize, copies: usize) {
        let Some(start) = timer.0 else { return };
        timer.mark(&waits::MIPS_RECORD);
        let record_us = timer.0.unwrap().duration_since(start).as_micros() as u64;
        if record_us < 1000 {
            return;
        }
        let frame = crate::frame::current();
        let sample = Self { frame, record_us, ops, textures, uploads, copies, ..self };
        if let Ok(mut peak) = MIP_PEAK.try_lock() {
            sample.keep(&mut peak);
        } else {
            MIP_SKIPPED.fetch_add(1, Relaxed);
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Snapshot {
    mip_peak: Option<MipBatch>,
    mip_skipped: u64,
    buffers: [u64; N],
    max_list: u64,
    textures: [u64; 3],
    alloc: [u64; 4],
    arena_retries: [u64; 4],
    precreate: [u64; 6],
    waits: [u64; FOR_TILES + 1],
}

pub(crate) fn take() -> Snapshot {
    static BASE: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    static ALLOC_BASE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    static TEX_BASE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    Snapshot {
        mip_peak: MIP_PEAK.try_lock().ok().and_then(|mut peak| peak.take()),
        mip_skipped: MIP_SKIPPED.swap(0, Relaxed),
        buffers: delta(&COPY_COUNTS, &BASE),
        max_list: MAX_LIST.swap(0, Relaxed),
        textures: delta(&TEXTURES, &TEX_BASE),
        alloc: delta(&ALLOC, &ALLOC_BASE),
        arena_retries: ARENA_RETRIES.each_ref().map(|n| n.swap(0, Relaxed)),
        precreate: PRECREATE.each_ref().map(|n| n.swap(0, Relaxed)),
        waits: WAITS.each_ref().map(|n| n.swap(0, Relaxed)),
    }
}

impl Snapshot {
    pub(crate) fn report(&self, window: u64, frames: u64) {
        if let Some(p) = self.mip_peak {
            tracing::info!(
                window, frame = p.frame, record_us = p.record_us,
                resolve_us = (p.create_ns + p.producer_ns) / 1_000,
                creates = p.creates, create_us = p.create_ns / 1_000, max_create_us = p.max_create_ns / 1_000,
                producer_lookups = p.cold_lookups - p.creates, producer_us = p.producer_ns / 1_000,
                max_producer_us = p.max_producer_ns / 1_000, failed = p.failed,
                cold_lookups = p.cold_lookups, cold_bytes = p.cold_bytes, ops = p.ops,
                textures = p.textures, uploads = p.uploads, copies = p.copies,
                loaded_creates = p.loaded_creates,
                "Mip recording peak"
            );
        }
        if self.mip_skipped != 0 {
            tracing::info!(window, samples = self.mip_skipped, "Mip recording samples skipped");
        }
        let [attempts, reused, total, peak] = self.arena_retries;
        if self.arena_retries != [0; 4] {
            tracing::info!(
                window, attempts, reused, wait_us = total / 1_000, max_wait_us = peak / 1_000,
                "Texture upload arena demand"
            );
        }
        if self.precreate != [0; 6] {
            let [made, failed, raced, deferred, total, peak] = self.precreate;
            tracing::info!(
                window, made, failed, raced, deferred, worker_us = total / 1_000, max_worker_us = peak / 1_000,
                "Mip precreation"
            );
        }
        let bytes = |k: CopyClass| self.buffers[2 * k as usize + 1];
        tracing::info!(
            window, frames,
            buffer_regions = self.buffers[..COPY_LIST_COUNT].iter().step_by(2).sum::<u64>(),
            lists = self.buffers[COPY_LIST_COUNT], signals = self.buffers[COPY_SIGNAL_COUNT],
            heap_bytes = bytes(CopyClass::Heap), object_bytes = bytes(CopyClass::Object),
            taken_bytes = bytes(CopyClass::Taken), pieces_bytes = bytes(CopyClass::Pieces),
            max_list_bytes = self.max_list,
            event_regions = self.textures[0], mip_upload_regions = self.textures[1],
            mip_copy_regions = self.textures[2],
            texture_alloc_calls = self.alloc[0], texture_alloc_bytes = self.alloc[1],
            texture_alloc_failures = self.alloc[2], texture_alloc_us = self.alloc[3] / 1_000,
            wait_title = self.waits[queues::WHY_TITLE], wait_shared = self.waits[queues::WHY_SHARED],
            wait_send = self.waits[queues::WHY_SEND], wait_untold = self.waits[queues::WHY_UNTOLD],
            wait_setup = self.waits[queues::WHY_SETUP], wait_fetch = self.waits[queues::WHY_FETCH],
            wait_copies = self.waits[FOR_COPIES], wait_tiles = self.waits[FOR_TILES],
            "Host transfer volumes"
        );
    }
}

/// A mip list uses first-touch order for its final transitions. A small
/// list needs no extra allocation. Beyond that, use the same pointer
/// identity as the scan and never let hash order determine barrier order.
pub(super) fn texture_index<T>(
    seen: &mut Vec<T>,
    index: &mut super::FastMap<usize, usize>,
    key: usize,
    identity: impl Fn(&T) -> usize,
    make: impl FnOnce() -> Option<T>,
) -> Option<usize> {
    let next = seen.len();
    if next < 8 {
        if let Some(i) = seen.iter().position(|v| identity(v) == key) {
            return Some(i);
        }
        seen.push(make()?);
    } else {
        if index.is_empty() {
            index.extend(seen.iter().enumerate().map(|(i, v)| (identity(v), i)));
        }
        let entry = match index.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => return Some(*e.get()),
            std::collections::hash_map::Entry::Vacant(e) => e,
        };
        seen.push(make()?);
        entry.insert(next);
    }
    Some(next)
}

/// One hold covers consecutive cuts of the same arena within one
/// submission. Keep separate holds across submissions, even if they
/// happen to use the same arena.
fn runs<T, K: Eq>(items: impl Iterator<Item = T>, key: impl Fn(&T) -> K) -> impl Iterator<Item = T> {
    let mut previous = None;
    items.filter(move |item| {
        let k = key(item);
        let fresh = previous.as_ref() != Some(&k);
        previous = Some(k);
        fresh
    })
}

pub(super) fn retire_uploads(buffers: impl Iterator<Item = super::ID3D12Resource>) {
    use windows::core::Interface;
    // Keep the first owned reference in each run alive while dropping its
    // duplicates. This saves an AddRef/Release pair per retained buffer.
    let mut holds = runs(buffers, |b| b.as_raw());
    let Some(first) = holds.next() else { return };
    let Some(second) = holds.next() else { return super::retire(first) };
    // One retirement entry and lock acquisition for this list.
    let mut batch = vec![first, second];
    batch.extend(holds);
    super::retire(batch);
}

/// Preserve both submission orders. Upload-only batches retain their
/// original allocation and the empty readback vector needs no storage.
pub(super) fn separate<T>(mut uploads: Vec<T>, readback: impl FnMut(&mut T) -> bool) -> (Vec<T>, Vec<T>) {
    let owned = uploads.extract_if(.., readback).collect();
    (owned, uploads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_resolution_separates_own_attempts_from_another_producer() {
        let mut p = MipBatch::default();
        p.cold(1_000, true, Some(4_096));
        p.cold(5_000, false, Some(8_192));
        p.cold(9_000, true, None);
        p.cold(1, false, None);
        assert_eq!((p.cold_lookups, p.cold_bytes, p.creates, p.failed), (4, 12_288, 2, 2));
        assert_eq!((p.create_ns, p.max_create_ns), (10_000, 9_000));
        assert_eq!((p.producer_ns, p.max_producer_ns), (5_001, 5_000));
    }

    #[test]
    fn owned_holds_survive_duplicate_releases_until_the_batch_drops() {
        use std::sync::Arc;
        let a = Arc::new(1);
        let watch = Arc::downgrade(&a);
        let inputs = [a.clone(), a.clone(), Arc::new(2), a];
        let holds: Vec<_> = runs(inputs.into_iter(), Arc::as_ptr).collect();
        assert_eq!(holds.len(), 3);
        assert_eq!(watch.strong_count(), 2);
        drop(holds);
        assert!(watch.upgrade().is_none());
    }

    #[test]
    fn mip_peak_keeps_the_entire_slowest_batch() {
        let mut peak = None;
        for (frame, record_us, uploads) in [(7, 1200, 123), (8, 3200, 40), (9, 1700, 987)] {
            MipBatch { frame, record_us, uploads, ..Default::default() }.keep(&mut peak);
        }
        let p = peak.unwrap();
        assert_eq!((p.frame, p.record_us, p.uploads), (8, 3200, 40));
    }

    #[test]
    fn texture_order_survives_promotion_and_failed_creation() {
        let mut seen = Vec::new();
        let mut index = super::super::FastMap::default();
        for key in [5, 6, 5, 2, 4, 8, 3, 0, 7, 9, 6, 1, 0, 3, 9, 11] {
            let i = texture_index(&mut seen, &mut index, key, |v| *v, || (key != 9).then_some(key));
            assert_eq!(i, seen.iter().position(|&v| v == key));
        }
        assert_eq!(seen, [5, 6, 2, 4, 8, 3, 0, 7, 1, 11]);
        assert_eq!(index.len(), seen.len());
        assert_eq!(texture_index(&mut seen, &mut index, 7, |v| *v, || panic!()), Some(7));
    }

    #[test]
    fn consecutive_holds_are_coalesced_only_within_the_list() {
        let holds = |v: &[usize]| runs(v.iter().copied(), |i| *i).collect::<Vec<_>>();
        assert_eq!(holds(&[3, 3, 3, 9, 9, 3]), [3, 9, 3]);
        assert_eq!(holds(&[3, 3]), [3]);
        assert!(holds(&[]).is_empty());
    }

    #[test]
    fn report_and_frame_line_have_independent_windows() {
        let counts = [AtomicU64::new(3), AtomicU64::new(128)];
        let meter = [const { AtomicU64::new(0) }; 2];
        let report = [const { AtomicU64::new(0) }; 2];
        assert_eq!(delta(&counts, &meter), [3, 128]);
        counts[0].fetch_add(1, Relaxed);
        counts[1].fetch_add(16, Relaxed);
        assert_eq!(delta(&counts, &report), [4, 144]);
        assert_eq!(delta(&counts, &meter), [1, 16]);
        assert_eq!(delta(&counts, &report), [0, 0]);
    }

    #[test]
    fn upload_only_keeps_the_input_storage() {
        let sends = vec![3, 5, 1, 7];
        let storage = sends.as_ptr();
        let (owned, up) = separate(sends, |_| false);
        assert_eq!(owned.capacity(), 0);
        assert_eq!(up.as_ptr(), storage);
        assert_eq!(up, [3, 5, 1, 7]);
    }

    #[test]
    fn mixed_sends_keep_both_orders() {
        for mask in 0u32..256 {
            let selected = |i: &u32| mask & (1 << *i) != 0;
            let reference: (Vec<_>, Vec<_>) = (0..8).partition(selected);
            assert_eq!(separate((0..8).collect(), |i| selected(i)), reference);
        }
    }
}
