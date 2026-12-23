//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary, also while the card's
//! use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one
//! heap. On native Radeon, the idle sweep can release that last heap
//! under pressure once it has stood empty for two seconds. A heap's
//! number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **Locks.** Each kind has a separate lock for its heaps and free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
const MOST: u64 = 32 << 20;
const SMALL_HEAP: u64 = 64 << 20;
const _: () = assert!(SMALL_HEAP >= MOST && SMALL_HEAP.is_multiple_of(STEP));
const _: () = assert!(HEAP >= 2 * MOST && MOST.is_multiple_of(STEP));

// System commit pressure only changes new system heaps. Card growth
// uses the local budget independently, after a failed placement.
fn heap_size(kind: Kind, compact: bool) -> u64 {
    if kind != Kind::Card && compact { SMALL_HEAP } else { HEAP }
}
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

// The texture producer can cut an arena at its actual width. A gap of
// one or two placement units need not force a new 64/128 MiB heap.
pub(crate) const UPLOAD_ARENA: u64 = MOST;
pub(crate) const MIN_UPLOAD_ARENA: u64 = UPLOAD_ARENA - 2 * STEP;

/// Where a buffer's memory is and how it is reached.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
}

impl Kind {
    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self == Kind::Card { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }
}

struct Heap {
    heap: ID3D12Heap,
    generation: u64,
    capacity: u64,
    peak_used: u64,
    /// Free pieces: offset to length, none touching another.
    free: BTreeMap<u64, u64>,
    /// Their bytes.
    free_bytes: u64,
    empty_since: Option<Instant>,
}

impl Heap {
    fn empty(&self) -> bool {
        self.free_bytes == self.capacity
    }
}

#[derive(Default)]
struct Pool {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap>>,
    /// Only non-memory failures permanently close this pool to new heaps.
    refused: bool,
    retry_at: Option<Instant>,
    creating: bool,
    demand: Option<Demand>,
    upload_growth: UploadGrowth,
    card_growth: CardGrowth,
    // First probes that fit, first probes that miss, bytes from existing
    // heaps (including retries), intact slots saved, fragmented misses.
    activity: [u64; 5],
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

static POOLS: [Mutex<Pool>; 4] = [const {
    Mutex::new(Pool {
        heaps: Vec::new(), refused: false, retry_at: None, creating: false, demand: None,
        upload_growth: UploadGrowth::Observe, card_growth: CardGrowth::NEW, activity: [0; 5],
    })
}; 4];

static READY: [Condvar; 4] = [const { Condvar::new() }; 4];
static COALESCE: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(1);
const RETRY: Duration = Duration::from_millis(2);

// The once-a-second idle sweep already samples DXGI. Don't query it
// under the pool or sparse registry lock. A lost sample expires.
#[derive(Default)]
struct CardGrowth {
    pressure: Option<Instant>,
    last_full: Option<Instant>,
    tried: bool,
    remainder: Option<Instant>,
}

impl CardGrowth {
    const NEW: Self = Self { pressure: None, last_full: None, tried: false, remainder: None };

    fn sample(&mut self, now: Instant, figures: Option<crate::cardmem::Figures>) {
        if figures.is_some_and(|f| f.budget != 0 && f.used.saturating_sub(f.budget) >= HEAP) {
            self.pressure = Some(now);
        } else {
            self.pressure = None;
            self.last_full = None;
            self.tried = false;
        }
    }

    fn tight(&self, now: Instant) -> bool {
        self.pressure.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(2))
    }

    fn installed(&mut self, now: Instant, capacity: u64) {
        if capacity == HEAP && self.tight(now) {
            self.last_full = Some(now);
        }
    }

    // Let a full heap absorb the initial wave. A second small request
    // can still miss when an entire heap's worth of holes is scattered
    // across live heaps. Try at most one smaller extension per episode,
    // reserved here under the lock even while CreateHeap is in flight.
    fn plan(&mut self, now: Instant, len: u64, free: u64) -> u64 {
        // Even a concurrent follower can take the entire balance once.
        // Every request fits either part. A later burst (including the
        // first probe after OOM cooldown) starts at normal capacity.
        debug_assert!(len <= MOST);
        if self.remainder.take().is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1)) {
            return HEAP - MOST;
        }
        if !self.tried && self.tight(now) && len <= MOST / 2 && free >= HEAP
            && self.last_full.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1))
        {
            self.tried = true;
            self.remainder = Some(now);
            MOST
        } else {
            HEAP
        }
    }
}

// A short spill can return completely while another empty heap already
// stands by. Learn from its actual high water, without keeping a second
// spare. If two arenas ever prove too few, finish the other half once
// and keep full-sized growth for the rest of the session.
#[derive(Default, Debug, PartialEq, Eq)]
enum UploadGrowth {
    #[default]
    Observe,
    TryHalf,
    Half(u64),
    Full,
}

impl UploadGrowth {
    // Called only by the native Upload pool's single growth leader.
    fn plan(&mut self, len: u64, compact: bool) -> (u64, bool) {
        let trial = *self == Self::TryHalf && !compact && len == MOST;
        let second = matches!(self, Self::Half(_));
        if second {
            *self = Self::Full;
        } else if *self == Self::TryHalf {
            *self = Self::Observe;
        }
        (heap_size(Kind::Upload, compact || trial || second), trial)
    }

    fn returned(&mut self, generation: u64, peak_used: u64, surplus: bool) {
        match *self {
            Self::Full => return,
            Self::Half(id) if id != generation => return,
            _ => {}
        }
        *self = if surplus && peak_used <= SMALL_HEAP { Self::TryHalf } else { Self::Observe };
    }
}

#[test]
fn upload_growth_learns_only_from_spares_and_bounds_the_cost_of_a_burst() {
    let mut policy = UploadGrowth::default();
    assert_eq!(policy.plan(MOST, false), (HEAP, false));
    policy.returned(1, MOST, false); // a pressure trim
    assert_eq!(policy.plan(MOST, false), (HEAP, false));
    policy.returned(2, SMALL_HEAP + STEP, true);
    assert_eq!(policy.plan(MOST, false), (HEAP, false));
    policy.returned(3, SMALL_HEAP, true);
    assert_eq!(policy.plan(STEP, false), (HEAP, false));
    policy.returned(4, MOST, true);
    assert_eq!(policy.plan(MOST, true), (SMALL_HEAP, false));
    policy.returned(5, MOST, true);
    assert_eq!(policy.plan(MOST, false), (SMALL_HEAP, true));
    policy = UploadGrowth::Half(6);
    policy.returned(6, MOST, true);
    assert_eq!(policy.plan(MOST, false), (SMALL_HEAP, true));
    policy = UploadGrowth::Half(7);
    policy.returned(8, MOST, true);
    assert_eq!(policy.plan(MOST, false), (SMALL_HEAP, false));
    assert_eq!(2 * SMALL_HEAP, HEAP);
    policy.returned(7, SMALL_HEAP, true);
    assert_eq!(policy.plan(MOST, false), (HEAP, false));
    assert_eq!(policy.plan(MOST, true), (SMALL_HEAP, false));
}

#[derive(Default)]
struct Demand {
    starts: u64,
    reused: u64,
    fallback: u64,
    fallback_bytes: u64,
    wait_us: u64,
    peak: u64,
    source: Option<crate::hostmem::Pool>,
    frame: u64,
}

// The host feeder knows the adapter without probing the device under a pool
// lock. Never log inside the pool or block the feeder.
pub(crate) fn sample_demand(native_amd: bool) {
    COALESCE.store(native_amd, Ordering::Relaxed);
    if crate::incident::enabled() {
        crate::texevents::sample_mips();
        if native_amd {
            crate::hostmem::sample_card();
        }
        for (i, pool) in POOLS.iter().enumerate() {
            let Ok(mut pool) = pool.try_lock() else { continue };
            let [hits, misses, reused, saved, fragmented] = std::mem::take(&mut pool.activity);
            let mut held = 0;
            let mut free = 0;
            let mut empty = 0;
            for h in pool.heaps.iter().flatten() {
                held += h.capacity;
                free += h.free_bytes;
                if h.empty() {
                    empty += h.capacity;
                }
            }
            drop(pool);
            let kind = i as u64;
            crate::incident::emit("pool_use", 0, 255, [kind, hits, misses, reused, saved, fragmented]);
            crate::incident::emit("pool_bytes", 0, 255, [kind, held, free, empty, 0, 0]);
        }
    }
    if !native_amd || !crate::cardzones::stage_times() {
        return;
    }
    for (i, kind) in [(Kind::Upload, "upload"), (Kind::ReadBack, "readback"), (Kind::Shared, "shared")] {
        if let Some(d) = POOLS[i as usize].try_lock().ok().and_then(|mut p| p.demand.take()) {
            tracing::info!(
                kind, starts = d.starts, reused_after_wait = d.reused, fallback = d.fallback,
                fallback_bytes = d.fallback_bytes, wait_us = d.wait_us, peak_request_bytes = d.peak,
                peak_pool = ?d.source, peak_frame = d.frame, "Host system heap demand"
            );
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Miss {
    Create,
    Retry,
    Commit,
}

impl Pool {
    /// Keep looking for returned space during a shortage. At most one
    /// caller probes recovery, even for kinds that normally grow in parallel.
    fn retry_growth(&mut self, now: Instant) -> bool {
        if self.refused || self.creating || self.retry_at.is_none_or(|at| now < at) {
            return false;
        }
        self.creating = true;
        true
    }

    fn failed(&mut self, code: Option<HRESULT>, now: Instant) {
        if code == Some(windows::Win32::Foundation::E_OUTOFMEMORY) {
            self.retry_at = Some(now + Duration::from_secs(1));
        } else {
            self.refused = true;
        }
    }

    fn recovered(&mut self, leader: bool) -> bool {
        leader && !self.refused && self.retry_at.take().is_some()
    }

    fn miss(&mut self, waited: bool) -> Miss {
        if !self.creating {
            self.creating = true;
            Miss::Create
        } else if waited {
            Miss::Commit
        } else {
            Miss::Retry
        }
    }

    fn finish(&mut self, kind: Kind, leader: bool) {
        if leader {
            self.creating = false;
            READY[kind as usize].notify_all();
        }
    }
}

#[test]
fn only_oom_reopens_growth_with_one_nonblocking_probe() {
    use windows::Win32::Foundation::E_OUTOFMEMORY;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED;
    let mut pool = Pool::default();
    let t = Instant::now();
    let later = t + Duration::from_secs(1);
    pool.failed(Some(E_OUTOFMEMORY), t);
    assert!(!pool.retry_growth(t));
    assert!(pool.retry_growth(later));
    assert!(!pool.retry_growth(later));
    assert!(!pool.recovered(false)); // Late success of an unrelated creation.
    pool.finish(Kind::Card, true);
    assert!(pool.recovered(true));
    assert!(pool.retry_at.is_none());

    pool.failed(Some(E_OUTOFMEMORY), t);
    assert!(pool.retry_growth(later));
    pool.failed(Some(DXGI_ERROR_DEVICE_REMOVED), later);
    pool.finish(Kind::Card, true);
    assert!(!pool.recovered(true));
    assert!(!pool.retry_growth(later));
}

#[test]
fn concurrent_system_requests_retry_only_once_and_leave_the_creator_in_charge() {
    let mut pool = Pool::default();
    assert_eq!(pool.miss(false), Miss::Create);
    pool.finish(Kind::Upload, false); // A pre-policy creation finishes.
    for _ in 1..12 {
        assert_eq!(pool.miss(false), Miss::Retry);
        assert_eq!(pool.miss(true), Miss::Commit);
    }
    pool.finish(Kind::Upload, true);
    assert_eq!(pool.miss(true), Miss::Create); // New heap already full.
}

/// Buffers placed, buffers given back, buffers discarded (a buffer that took no
/// private data), heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn lock_pool(kind: usize) -> std::sync::MutexGuard<'static, Pool> {
    POOLS[kind].lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn pressure_only_shrinks_new_system_heaps() {
    for kind in [Kind::Upload, Kind::Shared, Kind::ReadBack] {
        assert_eq!(heap_size(kind, false), HEAP);
        assert_eq!(heap_size(kind, true), SMALL_HEAP);
    }
    assert_eq!(heap_size(Kind::Card, true), HEAP);
}

// Texture upload arenas are exactly MOST bytes. Streamed geometry maps
// chunks of 4 MiB (pieces::CHUNK). Avoid wasting a whole such slot on a
// smaller request. Inspect at most three neighbours in the same heap.
// Never change heap selection or take a range that hasn't been returned.
const GEOMETRY_CHUNK: u64 = 4 << 20;

#[cfg(test)]
mod geometry_test;

fn piece_hole(free: &BTreeMap<u64, u64>, len: u64, pack: Option<Kind>) -> Option<(u64, u64, bool)> {
    let mut holes = free.iter();
    let (&at, &n) = holes.find(|&(_, &n)| n >= len)?;
    let unit = match pack {
        Some(Kind::Upload) => MOST,
        Some(Kind::Card) => GEOMETRY_CHUNK,
        _ => return Some((at, n, false)),
    };
    let mask = unit - 1;
    if len < unit && (n & mask) < len {
        for (&other, &size) in holes.take(3) {
            // For Card also preserve every larger contiguous request.
            if (size & mask) >= len && (unit == MOST || size < unit) {
                return Some((other, size, true));
            }
        }
    }
    Some((at, n, false))
}

// Only after a full-width miss. Prefer the largest usable remainder,
// then the fullest heap. Reserve it under the same lock as the first probe.
fn arena_tail(free: &BTreeMap<u64, u64>) -> Option<(u64, u64)> {
    free.iter()
        .filter_map(|(&at, &n)| (MIN_UPLOAD_ARENA..UPLOAD_ARENA).contains(&n).then_some((at, n)))
        .max_by_key(|&(_, n)| n)
}

#[test]
fn arena_tail_only_accepts_the_last_two_placement_units() {
    let mut holes = BTreeMap::from([(0, MIN_UPLOAD_ARENA - STEP), (MOST, MOST)]);
    assert_eq!(arena_tail(&holes), None);
    holes.insert(2 * MOST, MIN_UPLOAD_ARENA);
    assert_eq!(arena_tail(&holes), Some((2 * MOST, MIN_UPLOAD_ARENA)));
    holes.insert(3 * MOST, MOST - STEP);
    assert_eq!(arena_tail(&holes), Some((3 * MOST, MOST - STEP)));
    assert_eq!(piece_hole(&holes, MOST, Some(Kind::Upload)), Some((MOST, MOST, false)));
}

#[test]
#[ignore = "requires a fresh native Radeon process with D3D12 debug layer and normal system commit"]
fn radeon_concurrent_texture_arena_uses_real_width_and_rolls_over() {
    use crate::hostmem::Pool as Source;
    use crate::texevents::upload_memory;
    assert!(crate::host::d3d12_debug_on());
    assert!(crate::host::host_if_initialized().is_none());
    let reference = std::env::var("LARP_TEST_REFERENCE").as_deref() == Ok("1");
    crate::incident::set_test_baseline_022(reference);
    larp_core::logging::init();
    let host = crate::host::host().unwrap();
    assert!(host.is_amd() && !crate::host::on_wine());
    let messages: ID3D12InfoQueue = host.device.cast().unwrap();
    sample_demand(true);
    let held = || lock_pool(Kind::Upload as usize).heaps.iter().flatten().map(|h| h.capacity).sum::<u64>();
    let width = |b: &ID3D12Resource| {
        // SAFETY: b is live throughout this query.
        unsafe { b.GetDesc().Width }
    };
    // Three 32 MiB buffers and 128 KiB leave the observed 31.875 MiB gap.
    let [a, b, c, d] = [MOST, MOST, MOST, 2 * STEP].map(|n| host.upload_buffer(Source::Upload, n).unwrap().0);
    assert_eq!(held(), HEAP);
    const SIZE: u64 = 2 << 20;
    let ready = std::sync::Barrier::new(12);
    let mut cuts = std::thread::scope(|s| {
        let jobs: Vec<_> = (0..12).map(|_| s.spawn(|| {
            ready.wait();
            let start = Instant::now();
            let (buffer, at, ptr) = upload_memory(SIZE).unwrap();
            (buffer, at, ptr as usize, start.elapsed().as_micros())
        })).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect::<Vec<_>>()
    });
    cuts.sort_by_key(|(_, at, ..)| *at);
    let arena = &cuts[0].0;
    let capacity = width(arena);
    let longest = cuts.iter().map(|c| c.3).max().unwrap();
    eprintln!("arena reference={reference} held={} capacity={capacity} slowest_us={longest}", held());
    assert_eq!(capacity, if reference { MOST } else { MIN_UPLOAD_ARENA });
    assert_eq!(held(), if reference { 2 * HEAP } else { HEAP });
    for (i, (buf, at, ptr, _)) in cuts.iter().enumerate() {
        assert_eq!(buf, arena);
        assert_eq!(*at, i as u64 * SIZE);
        assert_eq!(*ptr, cuts[0].2 + *at as usize);
    }
    // Round up the last cut exactly to the end of the actual buffer.
    let tail = capacity - 12 * SIZE;
    let (last, at, ptr) = upload_memory(tail - 1).unwrap();
    assert_eq!((&last, at), (arena, 12 * SIZE));
    assert_eq!(ptr as usize, cuts[0].2 + at as usize);
    // SAFETY: distinct, validated offsets inside one mapped upload buffer.
    // Fill each cut with a different value and omit the final padding byte.
    unsafe {
        for (i, (_, _, data, _)) in cuts.iter().enumerate() {
            (*data as *mut u8).write_bytes(i as u8, SIZE as usize);
        }
        ptr.write_bytes(12, (tail - 1) as usize);
    }
    drop(a); // a whole slot becomes available for the next arena
    let (next, offset, _) = upload_memory(1).unwrap();
    assert_ne!(&next, arena);
    assert_eq!((offset, width(&next)), (0, MOST));
    let back = host.read_back_buffer(Source::ReadBack, capacity - 1).unwrap();
    let list = host.new_list().unwrap();
    // SAFETY: the old buffer is retained by the cuts through synchronous
    // execute. Both copy ranges are within the queried resource widths.
    unsafe { list.list.CopyBufferRegion(&back, 0, arena, 0, capacity - 1) };
    list.close();
    host.execute(&[&list]);
    let mut data = std::ptr::null_mut();
    // SAFETY: execute waited for this copy. The read ends before Unmap.
    unsafe {
        back.Map(0, None, Some(&mut data)).unwrap();
        assert!(!data.is_null());
        let bytes = std::slice::from_raw_parts(data.cast::<u8>(), (capacity - 1) as usize);
        assert!(bytes[..at as usize].chunks_exact(SIZE as usize).enumerate().all(|(i, part)| part.iter().all(|&b| b == i as u8)));
        assert!(bytes[at as usize..].iter().all(|&b| b == 12));
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        assert_eq!(messages.GetNumMessagesDiscardedByMessageCountLimit(), 0);
        host.device.GetDeviceRemovedReason().unwrap();
    }
    list.release();
    drop((b, c, d, last, cuts));
    assert_eq!(host.log_messages(), None);
}

#[test]
fn card_holes_keep_a_geometry_chunk_without_touching_larger_ranges() {
    let chunk = GEOMETRY_CHUNK;
    for len in (1..chunk / STEP).map(|i| i * STEP) {
        let holes = BTreeMap::from([(0, chunk), (2 * chunk, chunk + len), (4 * chunk, len)]);
        assert_eq!(piece_hole(&holes, len, None), Some((0, chunk, false)));
        assert_eq!(piece_hole(&holes, len, Some(Kind::Card)), Some((4 * chunk, len, true)));
        assert_eq!(piece_hole(&holes, chunk, Some(Kind::Card)), Some((0, chunk, false)));
    }
}

#[test]
fn upload_holes_avoid_splitting_an_arena_when_a_smaller_range_fits() {
    let upload_hole = |holes: &BTreeMap<u64, u64>, len, pack: bool| piece_hole(holes, len, pack.then_some(Kind::Upload));
    let holes = BTreeMap::from([(0, MOST), (2 * MOST, MOST / 2)]);
    assert_eq!(upload_hole(&holes, MOST / 2, false), Some((0, MOST, false)));
    assert_eq!(upload_hole(&holes, MOST / 2, true), Some((2 * MOST, MOST / 2, true)));
    assert_eq!(upload_hole(&holes, MOST, true), Some((0, MOST, false)));
    for chunks in 1..=MOST / STEP {
        let len = chunks * STEP;
        for size in [STEP, MOST / 2, MOST, MOST + STEP, HEAP] {
            let map = BTreeMap::from([(0, size), (2 * HEAP, MOST + MOST / 2)]);
            let (_, before, _) = upload_hole(&map, len, false).unwrap();
            let (at, after, changed) = upload_hole(&map, len, true).unwrap();
            assert_eq!(map[&at], after);
            assert!(after >= len);
            assert_eq!(before / MOST - (before - len) / MOST, u64::from(changed) + after / MOST - (after - len) / MOST);
        }
    }
}

// Fresh process per policy. Leave disjoint 32 and 16 MiB holes. A 16 MiB
// request followed by a full texture arena can fit without a second heap.
#[test]
#[ignore = "requires a fresh native Radeon process with D3D12 debug layer"]
fn radeon_upload_holes_retain_arena_capacity() {
    assert!(crate::host::d3d12_debug_on());
    crate::incident::set_test_reference(std::env::var("LARP_TEST_REFERENCE").as_deref() == Ok("1"));
    larp_core::logging::init();
    let host = crate::host::host().unwrap();
    assert!(host.is_amd() && !crate::host::on_wine());
    let messages: ID3D12InfoQueue = host.device.cast().unwrap();
    sample_demand(true);
    let held = || lock_pool(Kind::Upload as usize).heaps.iter().flatten().map(|h| h.capacity).sum::<u64>();
    assert_eq!(held(), 0, "fresh upload pool required");
    let get = |size| buffer(
        &host.device, Kind::Upload, crate::hostmem::Pool::Upload, size,
        D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_FLAG_NONE,
    ).expect("placed upload");
    let [a, b, c, d, e] = [MOST, MOST / 2, MOST / 2, MOST, MOST].map(get);
    assert_eq!(held(), HEAP);
    let last = a.clone();
    drop((a, c));
    // The clone still protects the first block.
    assert_eq!(lock_pool(Kind::Upload as usize).heaps[0].as_ref().unwrap().free_bytes, MOST / 2);
    drop(last);
    let start = Instant::now();
    let small = get(MOST / 2);
    let arena = get(MOST);
    let elapsed = start.elapsed();
    let reference = crate::incident::reference();
    eprintln!("upload holes reference={reference} held={} elapsed_us={}", held(), elapsed.as_micros());
    assert_eq!(held(), if reference { 2 * HEAP } else { HEAP });
    drop((small, arena, b, d, e));
    assert_eq!(held(), HEAP);
    // SAFETY: the live device owns this test's D3D12 debug queue.
    unsafe {
        assert_eq!(messages.GetNumMessagesDiscardedByMessageCountLimit(), 0);
        host.device.GetDeviceRemovedReason().unwrap();
    }
    assert_eq!(host.log_messages(), None);
}

#[test]
#[ignore = "requires a fresh native Radeon process with D3D12 debug layer and normal system commit"]
fn radeon_card_fragmentation_and_upload_bursts() {
    use crate::hostmem::Pool as Source;
    assert!(crate::host::d3d12_debug_on());
    assert!(crate::host::host_if_initialized().is_none());
    crate::incident::set_test_reference(std::env::var("LARP_TEST_REFERENCE").as_deref() == Ok("1"));
    larp_core::logging::init();
    let host = crate::host::host().unwrap();
    assert!(host.is_amd() && !crate::host::on_wine());
    let messages: ID3D12InfoQueue = host.device.cast().unwrap();
    sample_demand(true);
    let reference = crate::incident::reference();
    let held = |kind: Kind| lock_pool(kind as usize).heaps.iter().flatten().map(|h| h.capacity).sum::<u64>();
    let card = |n| buffer(
        &host.device, Kind::Card, Source::RayTracing, n, D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    ).expect("placed Card buffer");
    let chunk = GEOMETRY_CHUNK;
    let [a, b, c, d, e, f, g] = [chunk, chunk / 2, chunk / 2, MOST - 2 * chunk, MOST, MOST, MOST].map(card);
    assert_eq!(held(Kind::Card), HEAP);
    drop((a, c));
    let start = Instant::now();
    let small = card(chunk / 2);
    // Same allocation as one geometry chunk. No tile mapping or GPU work.
    let geometry = tiles(&host.device, Kind::Card, Source::Geometry, chunk).unwrap();
    eprintln!("card holes reference={reference} held={} elapsed_us={}", held(Kind::Card), start.elapsed().as_micros());
    assert_eq!(held(Kind::Card), if reference { 2 * HEAP } else { HEAP });
    drop((small, geometry, b, d, e, f, g));
    assert_eq!(held(Kind::Card), HEAP);

    let upload = |n| buffer(
        &host.device, Kind::Upload, Source::Upload, n, D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_RESOURCE_FLAG_NONE,
    ).expect("placed upload");
    let first = [MOST; 4].map(upload);
    let spill = upload(MOST);
    assert_eq!(held(Kind::Upload), 2 * HEAP);
    drop(first);
    drop(spill);
    assert_eq!(held(Kind::Upload), HEAP);
    let live = [MOST; 4].map(upload);
    let start = Instant::now();
    let pair = [MOST; 2].map(upload);
    let first_us = start.elapsed().as_micros();
    let first_bytes = held(Kind::Upload);
    let rest = [MOST; 2].map(upload);
    let all_us = start.elapsed().as_micros();
    eprintln!("spill reference={reference} first_bytes={first_bytes} first_us={first_us} all_bytes={} all_us={all_us}", held(Kind::Upload));
    assert_eq!(first_bytes, HEAP + if reference { HEAP } else { SMALL_HEAP });
    assert_eq!(held(Kind::Upload), 2 * HEAP);
    drop((rest, pair, live));
    assert!(held(Kind::Upload) <= HEAP);
    // SAFETY: the live device owns this test's D3D12 debug queue.
    unsafe {
        assert_eq!(messages.GetNumMessagesDiscardedByMessageCountLimit(), 0);
        host.device.GetDeviceRemovedReason().unwrap();
    }
    assert_eq!(host.log_messages(), None);
}

// A placed buffer is always linear. Only a reserved resource can present
// several disjoint physical ranges as one contiguous virtual chunk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    Buffer,
    Arena,
    Tiles,
}

enum Ranges {
    One((u64, u64)),
    Split(Box<[(u64, u64)]>),
}

impl Ranges {
    fn pieces(&self) -> &[(u64, u64)] {
        match self {
            Self::One(range) => std::slice::from_ref(range),
            Self::Split(parts) => parts,
        }
    }
}

// After a contiguous miss only. Same heap, one batched UpdateTileMappings,
// at most 64 physical runs. No new resource, fence or copy. The pool lock
// covers the complete reservation. All offsets and lengths are tile aligned.
fn scatter_geometry(free: &mut BTreeMap<u64, u64>) -> Ranges {
    let mut left = GEOMETRY_CHUNK;
    let mut parts = Vec::new();
    while left != 0 {
        let (at, size) = free.pop_first().expect("heap has enough total free tiles");
        let used = size.min(left);
        parts.push((at, used));
        if used < size {
            free.insert(at + used, size - used);
        }
        left -= used;
    }
    Ranges::Split(parts.into_boxed_slice())
}

#[test]
fn scattered_geometry_conserves_tiles_and_never_uses_pinned_gaps() {
    for width in 1..GEOMETRY_CHUNK / STEP {
        let stride = (width + 1) * STEP;
        let count = (GEOMETRY_CHUNK / STEP).div_ceil(width);
        let mut holes: BTreeMap<_, _> = (0..count).map(|i| (stride * i, width * STEP)).collect();
        let original: std::collections::BTreeSet<_> = holes.iter().flat_map(|(&a, &n)| {
            (a..a+n).step_by(STEP as usize)
        }).collect();
        let ranges = scatter_geometry(&mut holes);
        assert!((2..=64).contains(&ranges.pieces().len()));
        assert_eq!(ranges.pieces().iter().map(|p| p.1).sum::<u64>(), GEOMETRY_CHUNK);
        let mut remaining = original;
        for &(at, len) in ranges.pieces() {
            assert!(len > 0 && len.is_multiple_of(STEP));
            for tile in (at..at+len).step_by(STEP as usize) {
                assert!(remaining.remove(&tile));
            }
        }
        assert_eq!(remaining, holes.iter().flat_map(|(&a, &n)| (a..a+n).step_by(STEP as usize)).collect());
    }
}

/// A piece of `len` bytes of a heap of `kind`: the heap, its number and the
/// physical ranges. Taken from the fullest heap with a free piece that long (module
/// comment, "Heaps go back"), first fit with bounded Card/Upload lookahead on
/// native Radeon; a heap is made when none
/// has room.
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call of up to 128 MiB) never holds up the buffers the
/// host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. On native Radeon, give a concurrent system allocation
/// one chance to share a new heap or reuse returned space. If the driver is
/// still busy, fall back to the caller's exact-size buffer (at most MOST)
/// rather than queueing another 64 or 128 MiB allocation.
#[track_caller]
fn take(
    device: &ID3D12Device, kind: Kind, source: crate::hostmem::Pool, len: u64, request: Request,
) -> Option<(ID3D12Heap, usize, Ranges)> {
    let native = COALESCE.load(Ordering::Relaxed) && !crate::incident::reference();
    let adaptive = native && !crate::incident::baseline_021();
    let flexible = request == Request::Arena && adaptive && !crate::incident::baseline_022();
    let pack = match kind {
        Kind::Card if adaptive => Some(kind),
        Kind::Upload if native => Some(kind),
        _ => None,
    };
    let measure = crate::incident::enabled();
    let mut pool = lock_pool(kind as usize);
    let mut waited = false;
    let leader = loop {
        let fullest = pool
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                if h.free_bytes < len {
                    return None;
                }
                let (at, n, saved) = piece_hole(&h.free, len, pack)?;
                Some((h.free_bytes, i, at, n, saved))
            })
            .min_by_key(|&(free, ..)| free)
            .or_else(|| {
                if !flexible {
                    return None;
                }
                pool.heaps.iter().enumerate().filter_map(|(i, h)| {
                    let h = h.as_ref()?;
                    if h.free_bytes < MIN_UPLOAD_ARENA {
                        return None;
                    }
                    let (at, n) = arena_tail(&h.free)?;
                    Some((h.free_bytes, i, at, n, false))
                }).min_by_key(|&(free, _, _, n, _)| (MOST - n, free))
            });
        if let Some((_, i, at, n, saved)) = fullest
            && let Some(h) = pool.heaps[i].as_mut()
        {
            debug_assert!(n >= len || (flexible && n >= MIN_UPLOAD_ARENA));
            let len = len.min(n);
            h.free.remove(&at);
            if n > len {
                h.free.insert(at + len, n - len);
            }
            h.free_bytes -= len;
            h.peak_used = h.peak_used.max(h.capacity - h.free_bytes);
            h.empty_since = None;
            let heap = h.heap.clone();
            if measure {
                pool.activity[0] += u64::from(!waited);
                pool.activity[2] += len;
                pool.activity[3] += u64::from(saved);
            }
            if waited && crate::cardzones::stage_times() {
                pool.demand.get_or_insert_default().reused += 1;
            }
            return Some((heap, i, Ranges::One((at, len))));
        }
        // Never split a placed buffer, an acceleration structure or a
        // position span. Only geometry can take this fallback on Radeon.
        if request == Request::Tiles && kind == Kind::Card && source == crate::hostmem::Pool::Geometry
            && len == GEOMETRY_CHUNK && adaptive && !crate::incident::baseline_023()
            && let Some((i, h)) = pool.heaps.iter_mut().enumerate()
                .filter_map(|(i, h)| Some((i, h.as_mut()?)))
                .filter(|(_, h)| h.free_bytes >= len)
                .min_by_key(|(_, h)| h.free_bytes)
        {
            let ranges = scatter_geometry(&mut h.free);
            h.free_bytes -= len;
            h.peak_used = h.peak_used.max(h.capacity - h.free_bytes);
            h.empty_since = None;
            let (heap, generation, left) = (h.heap.clone(), h.generation, h.free_bytes);
            if measure {
                pool.activity[0] += 1;
                pool.activity[2] += len;
                drop(pool);
                crate::incident::emit("geometry_tiles", 0, 255, [
                    generation, len, ranges.pieces().len() as u64, left, 0, 0,
                ]);
            }
            return Some((heap, i, ranges));
        }
        if measure && !waited {
            pool.activity[1] += 1;
            let fragmented = pool.heaps.iter().flatten().any(|h| h.free_bytes >= len);
            pool.activity[4] += u64::from(fragmented);
        }
        if pool.refused || pool.retry_at.is_some() {
            if pool.retry_growth(Instant::now()) {
                break true;
            }
            return None;
        }
        if kind == Kind::Card || !COALESCE.load(Ordering::Relaxed) {
            break false;
        }
        let action = pool.miss(waited);
        if crate::cardzones::stage_times() {
            let demand = pool.demand.get_or_insert_default();
            if len > demand.peak {
                demand.peak = len;
                demand.source = Some(source);
                demand.frame = crate::frame::current();
            }
            match action {
                Miss::Create => demand.starts += 1,
                Miss::Commit => {
                    demand.fallback += 1;
                    demand.fallback_bytes += len;
                }
                Miss::Retry => {}
            }
        }
        match action {
            Miss::Create => break true,
            Miss::Commit => return None,
            Miss::Retry => {
                let t = Instant::now();
                (pool, _) = READY[kind as usize].wait_timeout(pool, RETRY).unwrap_or_else(|e| e.into_inner());
                if measure {
                    crate::incident::emit("pool_wait", 0, 255, [kind as u64, t.elapsed().as_micros() as u64, len, 0, 0, 0]);
                }
                if crate::cardzones::stage_times() {
                    pool.demand.get_or_insert_default().wait_us += t.elapsed().as_micros() as u64;
                }
                waited = true;
            }
        }
    };
    // Only the creator inspects all ranges. Refusals, OOM cooldown and
    // followers falling back to committed buffers skip this traversal.
    let miss = measure.then(|| {
        let mut free = 0;
        let mut largest = 0;
        let mut fragmented = 0;
        for h in pool.heaps.iter().flatten() {
            free += h.free_bytes;
            largest = largest.max(h.free.values().copied().max().unwrap_or(0));
            fragmented += u64::from(h.free_bytes >= len);
        }
        [kind as u64, source as u64, len, free, largest, fragmented]
    });
    let compact = crate::host::waits::compact_heaps();
    let card = kind == Kind::Card && adaptive && !crate::incident::baseline_022()
        && !crate::incident::baseline_023();
    let (capacity, trial) = if adaptive && kind == Kind::Upload && leader {
        pool.upload_growth.plan(len, compact)
    } else if card {
        let free = miss.map_or_else(|| pool.heaps.iter().flatten().map(|h| h.free_bytes).sum(), |m| m[3]);
        (pool.card_growth.plan(Instant::now(), len, free), false)
    } else {
        (heap_size(kind, compact), false)
    };
    drop(pool);
    if let Some(data) = miss {
        crate::incident::emit("pool_miss", 0, 255, data);
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: capacity,
        Properties: match kind {
            Kind::Card => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    let started = measure.then(Instant::now);
    let made = if kind != Kind::Card && crate::cardzones::stage_times() {
        crate::host::waits::pc_heap_call(capacity, compact, || {
            // SAFETY: plain creation, with no pool lock held.
            let result = unsafe { device.CreateHeap(&desc, &mut heap) };
            let success = result.is_ok() && heap.is_some();
            (result, success)
        })
    } else {
        // SAFETY: plain creation.
        unsafe { device.CreateHeap(&desc, &mut heap) }
    };
    let elapsed = started.map(|t| t.elapsed().as_micros() as u64);
    let Some(heap) = made.as_ref().ok().and(heap) else {
        let error = made.err().map(|e| e.code());
        let mut pool = lock_pool(kind as usize);
        pool.finish(kind, leader);
        pool.failed(error, Instant::now());
        let permanent = pool.refused;
        drop(pool);
        tracing::warn!(kind = kind as usize, capacity, ?error, permanent, "CreateHeap failed for placed buffers");
        if let Some(us) = elapsed {
            crate::incident::emit("pool_failed", 0, 255, [kind as u64, 0, capacity, len, us, u64::from(permanent)]);
        }
        return None;
    };
    crate::made::at("heap of placed buffers", capacity);
    crate::hostmem::heap_of_pieces(kind.place(), capacity);
    crate::residency::set_heap(
        device,
        &heap,
        if kind == Kind::Card { crate::residency::Priority::Critical } else { crate::residency::Priority::Low },
    );
    crate::host::name(&heap, || "a heap of placed buffers".into());
    let mut free = BTreeMap::new();
    if capacity > len {
        free.insert(len, capacity - len);
    }
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    let made = Heap {
        heap: heap.clone(), generation, capacity, peak_used: len, free, free_bytes: capacity - len, empty_since: None,
    };
    let mut pool = lock_pool(kind as usize);
    if trial {
        pool.upload_growth = UploadGrowth::Half(generation);
    }
    if card {
        pool.card_growth.installed(Instant::now(), capacity);
    }
    let number = match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    };
    pool.finish(kind, leader);
    let recovered = pool.recovered(leader);
    drop(pool);
    if let Some(us) = elapsed {
        crate::incident::emit("pool_create", 0, 255, [kind as u64, generation, capacity, len, us, number as u64]);
        if kind == Kind::Upload && capacity == SMALL_HEAP {
            crate::incident::emit("upload_growth", 0, 255, [
                generation, capacity, len, u64::from(compact), u64::from(trial), us,
            ]);
        }
    }
    if recovered {
        tracing::info!(kind = kind as usize, capacity, "placed buffer heap growth recovered");
    }
    Some((heap, number, Ranges::One((0, len))))
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: usize, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is its kind's spare (module comment,
/// "Heaps go back").
fn put_back(kind: usize, heap: usize, mut at: u64, mut len: u64) {
    let released = {
        let mut pool = lock_pool(kind);
        let Some(Some(h)) = pool.heaps.get_mut(heap) else { return };
        h.free_bytes += len;
        if let Some((&before, &n)) = h.free.range(..at).next_back()
            && before + n == at
        {
            h.free.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = h.free.get(&(at + len)) {
            h.free.remove(&(at + len));
            len += n;
        }
        h.free.insert(at, len);
        if h.empty() {
            h.empty_since = Some(Instant::now());
        }
        if pool.creating {
            READY[kind].notify_one();
        }
        let other_empty = || pool.heaps.iter().enumerate().any(|(i, h)| i != heap && h.as_ref().is_some_and(Heap::empty));
        if pool.heaps[heap].as_ref().is_some_and(Heap::empty) && other_empty() {
            let Some(released) = pool.heaps[heap].take() else { return };
            if kind == Kind::Upload as usize {
                pool.upload_growth.returned(released.generation, released.peak_used, true);
            }
            Some(released)
        } else {
            None
        }
    };
    if let Some(h) = released {
        release_heap(kind, h);
    }
}

// Always called outside the pool lock.
fn release_heap(kind: usize, h: Heap) {
    if crate::incident::enabled() {
        crate::incident::emit("pool_release", 0, 255, [kind as u64, h.generation, h.capacity, h.peak_used, 0, 0]);
    }
    let place = if kind == Kind::Card as usize { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc };
    crate::hostmem::heap_of_pieces_gone(place, h.capacity);
    COUNT[3].fetch_add(1, Ordering::Relaxed);
    drop(h);
}

fn idle_spare(empty: bool, since: Option<Instant>, now: Instant) -> bool {
    empty && since.is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(2))
}

/// Sweep only dormant spares, and only under pressure in their own memory
/// class. Never wait for a busy pool or touch outstanding buffers or tiles.
pub(crate) fn trim_idle() {
    if !COALESCE.load(Ordering::Relaxed) {
        return;
    }
    let figures = crate::cardmem::figures();
    let card = figures.is_some_and(|f| f.used > f.target());
    let system = crate::host::waits::compact_heaps();
    let now = Instant::now();
    for (i, pool) in POOLS.iter().enumerate() {
        let pressured = if i == Kind::Card as usize { card } else { system };
        if !pressured && i != Kind::Card as usize {
            continue;
        }
        let spare = pool.try_lock().ok().and_then(|mut p| {
            if i == Kind::Card as usize {
                p.card_growth.sample(now, figures);
                if !pressured {
                    return None;
                }
            }
            let spare = p.heaps.iter_mut().find_map(|slot| {
                let h = slot.as_ref()?;
                idle_spare(h.empty(), h.empty_since, now).then(|| slot.take()).flatten()
            })?;
            if i == Kind::Upload as usize {
                p.upload_growth.returned(spare.generation, spare.peak_used, false);
            }
            Some(spare)
        });
        if let Some(h) = spare {
            let bytes = h.capacity;
            release_heap(i, h);
            tracing::info!(kind = i, bytes, "released an idle buffer heap under memory pressure");
        }
    }
}

#[test]
fn pressure_trim_never_takes_an_active_or_recently_reused_heap() {
    let t = Instant::now();
    let later = t + Duration::from_secs(2);
    assert!(!idle_spare(false, Some(t), later));
    assert!(!idle_spare(true, None, later));
    assert!(!idle_spare(true, Some(later), later));
    assert!(idle_spare(true, Some(t), later));
}

#[test]
fn card_growth_bounds_a_fragmented_spill_and_preserves_a_burst() {
    let t = Instant::now();
    let mut policy = CardGrowth::default();
    let f = crate::cardmem::Figures { budget: 8 * HEAP, system: 8 * HEAP, used: 9 * HEAP };
    let small = 84 * STEP; // 5.25 MiB
    for figures in [None, Some(crate::cardmem::Figures { used: f.used - 1, ..f })] {
        policy.sample(t, figures);
        policy.installed(t, HEAP);
        assert_eq!(policy.plan(t, small, HEAP), HEAP);
    }
    policy.sample(t, Some(f));
    assert_eq!(policy.plan(t, small, HEAP), HEAP);
    // Two concurrent misses before the first installation still have
    // no evidence that a full heap has been consumed.
    assert_eq!(policy.plan(t, small, HEAP), HEAP);
    policy.installed(t, HEAP);
    assert_eq!(policy.plan(t, small, HEAP - STEP), HEAP);
    assert_eq!(policy.plan(t, MOST / 2 + STEP, HEAP), HEAP);
    assert_eq!(policy.plan(t, MOST, HEAP), HEAP);
    assert_eq!(policy.plan(t, small, HEAP), MOST);
    assert_eq!(policy.plan(t, MOST, 0), HEAP - MOST);
    assert_eq!(policy.plan(t, small, HEAP), HEAP);
    policy.installed(t, HEAP);
    policy.sample(t, Some(f));
    assert_eq!(policy.plan(t, small, HEAP), HEAP);
    policy.sample(t, None);
    policy.sample(t, Some(f));
    policy.installed(t, HEAP);
    assert_eq!(policy.plan(t + Duration::from_secs(1), small, HEAP), HEAP);
    policy.installed(t + Duration::from_millis(1900), HEAP);
    assert_eq!(policy.plan(t + Duration::from_secs(2), small, HEAP), HEAP);
}

#[test]
fn card_spill_failure_observes_cooldown_and_restores_full_growth() {
    let t = Instant::now();
    let mut pool = Pool::default();
    pool.card_growth.sample(t, Some(crate::cardmem::Figures { budget: HEAP, system: HEAP, used: 2 * HEAP }));
    pool.card_growth.installed(t, HEAP);
    assert_eq!(pool.card_growth.plan(t, STEP, HEAP), MOST);
    pool.failed(Some(windows::Win32::Foundation::E_OUTOFMEMORY), t);
    assert!(!pool.retry_growth(t));
    let retry = t + Duration::from_secs(1);
    assert!(pool.retry_growth(retry));
    assert!(!pool.retry_growth(retry));
    assert_eq!(pool.card_growth.plan(retry, MOST, HEAP), HEAP);
    pool.finish(Kind::Card, true);
    assert!(pool.recovered(true));
}

#[test]
#[ignore = "requires a fresh native Radeon process with D3D12 debug layer"]
fn radeon_fragmented_card_spill_keeps_width_and_returns_to_full_growth() {
    use crate::hostmem::Pool as Source;
    assert!(crate::host::d3d12_debug_on());
    assert!(crate::host::host_if_initialized().is_none());
    let reference = std::env::var("LARP_TEST_REFERENCE").as_deref() == Ok("1");
    crate::incident::set_test_baseline_023(reference);
    larp_core::logging::init();
    let host = crate::host::host().unwrap();
    assert!(host.is_amd() && !crate::host::on_wine());
    let messages: ID3D12InfoQueue = host.device.cast().unwrap();
    sample_demand(true);
    let held = || lock_pool(Kind::Card as usize).heaps.iter().flatten().map(|h| h.capacity).sum::<u64>();
    let get = |size| buffer(
        &host.device, Kind::Card, Source::RayTracing, size, D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    ).expect("placed Card buffer");
    // Synthetic budget sample only. No change to DXGI or the OS.
    let (holes, pins): (Vec<_>, Vec<_>) = (0..64).map(|_| (get(3 << 20), get(1 << 20))).unzip();
    drop(holes);
    assert_eq!(held(), 2 * HEAP);
    lock_pool(Kind::Card as usize).card_growth.sample(Instant::now(), Some(crate::cardmem::Figures {
        budget: 8 * HEAP, system: 8 * HEAP, used: 10 * HEAP,
    }));
    let first = get(93 * STEP);
    let fill = [MOST, MOST, MOST, MOST - 93 * STEP].map(get);
    assert_eq!(held(), 3 * HEAP);
    let start = Instant::now();
    let spill = get(84 * STEP);
    let elapsed = start.elapsed().as_micros();
    let peak = held();
    assert_eq!(peak, 3 * HEAP + if reference { HEAP } else { MOST });
    // SAFETY: spill stays live for this query.
    assert_eq!(unsafe { spill.GetDesc().Width }, 84 * STEP);
    let more = [MOST; 3].map(get);
    assert_eq!(held(), 4 * HEAP);
    let burst = start.elapsed().as_micros();
    eprintln!("card spill reference={reference} held={peak} create_us={elapsed} extended={} burst_us={burst}", held());
    let full = get(MOST);
    assert_eq!(held(), 5 * HEAP);
    drop((full, more, spill, first, fill, pins));
    assert!(held() <= HEAP);
    // SAFETY: plain queries on this test's live debug queue and device.
    unsafe {
        assert_eq!(messages.GetNumMessagesDiscardedByMessageCountLimit(), 0);
        host.device.GetDeviceRemovedReason().unwrap();
    }
    assert_eq!(host.log_messages(), None);
}

// Run alone with LARP_D3D12_DEBUG=1. The tiny budget is an application
// target for this process only. No device or system budget is modified.
#[test]
#[ignore = "requires a fresh native Radeon process with D3D12 debug layer"]
fn radeon_pressure_releases_only_dormant_card_heaps() {
    use crate::hostmem::{Place, Pool};
    assert!(crate::host::d3d12_debug_on());
    assert!(crate::host::host_if_initialized().is_none());
    larp_core::logging::init();
    crate::cardmem::ask(Some(1));
    let host = crate::host::host().expect("native D3D12 device");
    assert!(host.is_amd() && !crate::host::on_wine());
    let messages: ID3D12InfoQueue = host.device.cast().expect("D3D12 debug layer");
    sample_demand(true);
    let held = || crate::hostmem::now().total(Place::Card);
    let usage = || host.video_memory().expect("DXGI budget")[1];
    let (base, before) = (held(), usage());
    let first = buffer(
        &host.device,
        Kind::Card,
        Pool::RayTracing,
        STEP,
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    ).expect("placed UAV buffer");
    let last = first.clone();
    drop(first);
    assert_eq!(held(), base + HEAP);
    let f = crate::cardmem::figures().unwrap();
    assert!(f.used > f.target());
    trim_idle();
    assert_eq!(held(), base + HEAP);
    drop(last);
    trim_idle();
    assert_eq!(held(), base + HEAP);
    std::thread::sleep(Duration::from_millis(2050));
    let spare = usage();
    let started = Instant::now();
    trim_idle();
    let elapsed = started.elapsed();
    let after = usage();
    eprintln!(
        "heap test bytes: base={base} spare={} final={} dxgi={before}/{spare}/{after} trim_us={}",
        base + HEAP, held(), elapsed.as_micros()
    );
    assert_eq!(held(), base);
    // SAFETY: plain queries on this test's live debug queue and device.
    unsafe {
        assert_eq!(messages.GetNumMessagesDiscardedByMessageCountLimit(), 0);
        host.device.GetDeviceRemovedReason().unwrap();
    }
    assert_eq!(host.log_messages(), None);
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind as usize, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// On success the resource retains a reference to its piece. Otherwise
/// destroy the unpublished resource before returning the range to the pool.
fn publish_placed<B, P>(
    buffer: B,
    piece: P,
    attach: impl FnOnce(&B, &P) -> windows::core::Result<()>,
) -> windows::core::Result<B> {
    if let Err(error) = attach(&buffer, &piece) {
        drop(buffer);
        drop(piece);
        return Err(error);
    }
    Ok(buffer)
}

#[test]
fn failed_attachment_discards_the_buffer_before_reusing_its_range() {
    use std::cell::RefCell;
    struct Probe<'a>(&'a RefCell<Vec<&'static str>>, &'static str);
    impl Drop for Probe<'_> {
        fn drop(&mut self) {
            self.0.borrow_mut().push(self.1);
        }
    }
    let order = RefCell::new(Vec::new());
    let result = publish_placed(Probe(&order, "buffer"), Probe(&order, "range"), |_, _| {
        Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_OUTOFMEMORY))
    });
    assert!(result.is_err());
    assert_eq!(order.borrow().as_slice(), ["buffer", "range"]);
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    placed_buffer(device, kind, pool, size, state, flags, false).map(|(buffer, _)| buffer)
}

#[track_caller]
pub(crate) fn upload_arena(device: &ID3D12Device) -> Option<(ID3D12Resource, u64)> {
    placed_buffer(
        device, Kind::Upload, crate::hostmem::Pool::Upload, UPLOAD_ARENA,
        D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_FLAG_NONE, true,
    )
}

#[track_caller]
fn placed_buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
    arena: bool,
) -> Option<(ID3D12Resource, u64)> {
    let len = size.max(1).next_multiple_of(STEP);
    if len > MOST {
        return None;
    }
    let request = if arena { Request::Arena } else { Request::Buffer };
    let (heap, number, ranges) = take(device, kind, pool, len, request)?;
    let Ranges::One((at, len)) = ranges else { unreachable!("placed buffers are contiguous") };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: if arena { len } else { size.max(1) },
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind as usize, number, at, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // Both paths release the piece through its COM callback.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    match publish_placed(buffer, unknown, |buffer, piece| {
        // SAFETY: on success the host retains the piece until the live buffer is destroyed.
        unsafe { buffer.SetPrivateDataInterface(&KEY, piece) }
    }) {
        Ok(buffer) => Some((buffer, desc.Width)),
        Err(error) => {
            if COUNT[2].fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::warn!(?error, size, "placed buffer refused private data, discarded (said once)");
            }
            None
        }
    }
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    ranges: Ranges,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Disjoint byte ranges in mapping order, each aligned to whole tiles.
    pub(crate) fn ranges(&self) -> &[(u64, u64)] {
        self.ranges.pieces()
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        let bytes = self.ranges().iter().map(|p| p.1).sum();
        crate::hostmem::piece_back(self.pool, self.kind.place(), bytes);
        for &(at, len) in self.ranges() {
            put_back(self.kind as usize, self.number, at, len);
        }
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    let (heap, number, ranges) = take(device, kind, pool, len, Request::Tiles)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, ranges, kind, pool })
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, untagged buffers discarded, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = (0..POOLS.len()).map(|i| lock_pool(i).heaps.iter().flatten().count() as u64).sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}
