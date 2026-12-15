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

    pub(super) fn mark(&mut self, counter: &waits::Counter) {
        if let Some(start) = &mut self.0 {
            let end = Instant::now();
            counter.elapsed(end - *start);
            *start = end;
        }
    }

    pub(super) fn waited(mut self, queue: usize, source: usize) {
        if self.0.is_none() {
            return;
        }
        self.mark(match queue {
            queues::GRAPHICS => &waits::GRAPHICS_WAIT,
            queues::COMPUTE => &waits::COMPUTE_WAIT,
            _ => &waits::COPY_WAIT,
        });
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

#[derive(Debug, Default)]
pub(crate) struct Snapshot {
    buffers: [u64; N],
    max_list: u64,
    textures: [u64; 3],
    alloc: [u64; 4],
    waits: [u64; FOR_TILES + 1],
}

pub(crate) fn take() -> Snapshot {
    static BASE: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    static ALLOC_BASE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    static TEX_BASE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    Snapshot {
        buffers: delta(&COPY_COUNTS, &BASE),
        max_list: MAX_LIST.swap(0, Relaxed),
        textures: delta(&TEXTURES, &TEX_BASE),
        alloc: delta(&ALLOC, &ALLOC_BASE),
        waits: WAITS.each_ref().map(|n| n.swap(0, Relaxed)),
    }
}

impl Snapshot {
    pub(crate) fn report(&self, window: u64, frames: u64) {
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

pub(super) fn retire_uploads<'a>(buffers: impl Iterator<Item = &'a super::ID3D12Resource>) {
    use windows::core::Interface;
    let mut holds = runs(buffers, |b| b.as_raw()).cloned();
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
