//! Diagnostics builds: what the storage requests are and where their time
//! goes, printed with the GPU side's report every five seconds
//! (`larp_gpu::on_report`). Requests by kind (zlib, BCPack by BC format,
//! both, plain) with their destination bytes, destination sizes, the
//! sources (file or memory), each request's time by phase (exclusive:
//! the phase a stretch is in when it ends is charged it alone), the waits
//! (in the queue before a worker takes the request; from the title's
//! Submit to the status entry it polls), the queue's depth, the staging
//! refusals and the decoded-result store's counts. Incident capture shares
//! the exclusive timers but needs no diagnostic histograms or mutexes.

use std::cell::Cell;
use std::time::Instant;

use larp_gpu::incident;

const PHASES: usize = 5;

#[derive(Clone, Copy)]
pub(crate) struct Stamp(pub(super) Option<Instant>);

impl Stamp {
    pub(super) fn now() -> Stamp {
        Stamp((cfg!(feature = "diagnostics") || incident::enabled()).then(Instant::now))
    }
}

thread_local! {
    /// The phase this worker is in and since when, and the nanoseconds
    /// charged to each phase of its request so far.
    static NOW: Cell<(Option<Phase>, Option<Instant>)> = const { Cell::new((None, None)) };
    static SPENT: Cell<[u64; PHASES]> = const { Cell::new([0; PHASES]) };
}

/// Charges the stretch since the last boundary to the phase it was in;
/// `next` is the phase from now.
fn boundary(next: Option<Phase>) -> Option<Phase> {
    let now = Instant::now();
    let (phase, since) = NOW.get();
    if let (Some(phase), Some(since)) = (phase, since) {
        let mut spent = SPENT.get();
        spent[phase as usize] += now.duration_since(since).as_nanos() as u64;
        SPENT.set(spent);
    }
    NOW.set((next, Some(now)));
    phase
}

/// Runs `f` in `phase`; a phase inside it takes its own stretch.
pub(super) fn timed<T>(phase: Phase, f: impl FnOnce() -> T) -> T {
    if !cfg!(feature = "diagnostics") && !incident::enabled() {
        return f();
    }
    let outer = boundary(Some(phase));
    let result = f();
    boundary(outer);
    result
}

/// A delayed request retains the global storage sequence, never a title address.
/// Emit at most one ordinary sample per worker and 50 ms, never suppress a
/// very long service or an error. A burst can delay thousands in the same lane.
fn sample(last: &mut Option<Instant>, now: Instant, total: u64, queued: u64, deep: bool) -> bool {
    let cutoff = if deep { 500 } else { 4_000 };
    let gap = if deep { 5 } else { 50 };
    if total < 25_000 && (total.max(queued) < cutoff
        || last.is_some_and(|t| now.duration_since(t).as_millis() < gap))
    {
        return false;
    }
    *last = Some(now);
    true
}

pub(super) fn finished(job: &super::Job, served: Served, start: Option<Instant>, landing_us: u64) {
    if !cfg!(feature = "diagnostics") && start.is_none() {
        return;
    }
    let now = Instant::now();
    boundary(None);
    let spent = SPENT.replace([0; PHASES]);
    #[cfg(feature = "diagnostics")]
    on::account(&job.request, served, spent);
    let (Some(start), Some(queued)) = (start, job.queued.0) else { return };
    let queued = start.duration_since(queued).as_micros() as u64;
    let total = now.duration_since(start).as_micros() as u64;
    thread_local! {
        static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
    }
    let mut last = LAST.get();
    if !sample(&mut last, now, total, queued, incident::deep()) && !matches!(served, Served::Failed) {
        return;
    }
    LAST.set(last);
    let kind = match served {
        Served::Plain => "storage_plain",
        Served::Decoded => "storage_decode",
        Served::Stored => "storage_cache",
        Served::Failed => "storage_fail",
    };
    let from_memory = job.request.options & super::MEMORY_SOURCE != 0;
    incident::emit(kind, 0, 255, [job.lane, job.seq, queued, total, landing_us, u64::from(from_memory)]);
    let [read, inflate, unpack, write, store] = spent.map(|ns| ns / 1_000);
    incident::emit("storage_cost", 0, 255, [job.seq, read, inflate, unpack, write, store]);
}

/// Threads can skip the completion of a batch and see the same slot
/// pending again. Never join these waits across generations.
#[derive(Clone, Copy)]
struct Poll {
    array: u32,
    index: u32,
    generation: u32,
    since: Instant,
    pending: u64,
}

fn observe(
    state: &mut Option<Poll>,
    array: u32,
    index: u32,
    generation: u32,
    done: bool,
    mut clock: impl FnMut() -> Instant,
) -> Option<(u64, u64)> {
    // Generation zero is the 0.2.1 baseline, which timed every call.
    let at = (generation == 0).then(&mut clock);
    let old = state.take().filter(|p| p.array == array && p.index == index && p.generation == generation);
    if done {
        let p = old?;
        let us = at.unwrap_or_else(clock).duration_since(p.since).as_micros() as u64;
        return Some((us, p.pending));
    }
    let mut current = old.unwrap_or_else(|| Poll {
        array, index, generation, since: at.unwrap_or_else(clock), pending: 0,
    });
    current.pending = current.pending.saturating_add(1);
    *state = Some(current);
    None
}

pub(super) fn poll(array: u32, index: u32, generation: u32, done: bool) {
    thread_local! {
        static POLL: Cell<Option<Poll>> = const { Cell::new(None) };
    }
    let mut state = POLL.get();
    if let Some((us, pending)) = observe(&mut state, array, index, generation, done, Instant::now)
        && (us >= 4_000 || incident::deep())
    {
        incident::emit("storage_poll", 0, 255, [
            u64::from(array), u64::from(index), us, pending, u64::from(generation), 0,
        ]);
    }
    POLL.set(state);
}

#[cfg(test)]
#[test]
fn storage_polls_never_mix_arrays_or_indices() {
    let now = Instant::now();
    let mut state = None;
    for (array, index) in [(1, 0), (1, 1), (2, 1), (2, 1)] {
        assert!(observe(&mut state, array, index, 1, false, || now).is_none());
    }
    assert_eq!(observe(&mut state, 2, 1, 1, true, || now), Some((0, 2)));
    assert!(observe(&mut state, 2, 1, 1, true, || now).is_none());
    assert!(observe(&mut state, 1, 1, 1, false, || now).is_none());
    assert!(observe(&mut state, 1, 0, 1, true, || now).is_none());
}

#[cfg(test)]
#[test]
fn storage_poll_reuse_discards_previous_batch_and_only_times_endpoints() {
    use std::time::Duration;
    let start = Instant::now();
    let mut state = None;
    assert!(observe(&mut state, 5, 0, 3, false, || start).is_none());
    assert!(observe(&mut state, 5, 0, 4, true, || panic!("stale poll")).is_none());
    assert!(observe(&mut state, 5, 0, 5, false, || start).is_none());
    let next = start + Duration::from_secs(2);
    assert!(observe(&mut state, 5, 0, 6, false, || next).is_none());
    for _ in 0..10_000 {
        assert!(observe(&mut state, 5, 0, 6, false, || panic!("repeated clock")).is_none());
    }
    let end = next + Duration::from_micros(7_256);
    assert_eq!(observe(&mut state, 5, 0, 6, true, || end), Some((7_256, 10_001)));
    let mut calls = 0;
    for done in [false, false, true] {
        let _ = observe(&mut state, 5, 0, 0, done, || { calls += 1; end });
    }
    assert_eq!(calls, 3);
}

#[cfg(test)]
#[test]
#[ignore = "timing of one busy polling thread, run alone with --nocapture"]
fn benchmark_storage_poll() {
    use std::hint::black_box;
    const N: u64 = 200_000;
    let mut samples = [[0u128; 31]; 2];
    for trial in 0..31 {
        for mode in [trial % 2, 1 - trial % 2] {
            let generation = black_box(mode as u32);
            let mut state = None;
            let at = Instant::now();
            for _ in 0..N {
                let _ = black_box(observe(black_box(&mut state), 5, 0, generation, false, Instant::now));
            }
            let (_, count) = observe(&mut state, 5, 0, generation, true, Instant::now).unwrap();
            samples[mode][trial] = at.elapsed().as_nanos();
            assert_eq!(count, N);
        }
    }
    for (mode, mut times) in samples.into_iter().enumerate() {
        times.sort_unstable();
        println!("storage_poll tagged={mode} pending={N} median_ns={} max_ns={}", times[15], times[30]);
    }
}

#[cfg(test)]
#[test]
fn storage_sampling_limits_backlogs_but_preserves_long_services() {
    use std::time::Duration;
    let mut last = None;
    let now = Instant::now();
    assert!(!sample(&mut last, now, 300, 500, false));
    assert!(sample(&mut last, now, 10, 100_000, false));
    assert!(!sample(&mut last, now, 10, 120_000, false));
    assert!(sample(&mut last, now, 25_000, 10, false));
    assert!(sample(&mut last, now + Duration::from_millis(50), 4_000, 0, false));
    assert!(sample(&mut last, now + Duration::from_millis(55), 500, 0, true));
}

/// Where a worker's time goes while it runs a request.
#[derive(Clone, Copy)]
pub(super) enum Phase {
    /// Reading the source file (or a memory source into a buffer).
    Read,
    Inflate,
    /// BCPack.
    Unpack,
    /// Writing the destination: everything in `into_destination` outside
    /// the decode it runs (page arrays, views, a buffer's copy).
    Write,
    /// Looking up and reading the decoded-result store, and copying a
    /// decoded result for it.
    Store,
}

/// How a request was served.
#[derive(Clone, Copy)]
pub(super) enum Served {
    /// No decoding: read (or copied) into the destination.
    Plain,
    /// Inflated and/or unpacked.
    Decoded,
    /// Its decoded bytes came from the store.
    Stored,
    Failed,
}

#[cfg(feature = "diagnostics")]
pub(super) use on::*;

#[cfg(not(feature = "diagnostics"))]
pub(super) use off::*;

#[cfg(not(feature = "diagnostics"))]
mod off {
    use super::Stamp;

    pub(crate) fn started(_: Stamp) {}
    pub(crate) fn status_written(_: Stamp) {}
    pub(crate) fn depth(_: usize) {}
    pub(crate) fn refused() {}
}

#[cfg(feature = "diagnostics")]
mod on {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    use super::super::{BCPACK, MEMORY_SOURCE, Request, ZLIB, store};
    use super::{PHASES, Served, Stamp};

    /// Plain, decoded, stored (failed requests are counted, not timed).
    const SERVED: usize = 3;
    /// Kinds: plain, zlib, BCPack by BC format (2 + format), zlib then
    /// BCPack (18 + format).
    const KINDS: usize = 34;
    /// Destination sizes: up to 4 KiB, 16, 64, 256 KiB, 1, 4, 16 MiB, more.
    const SIZES: usize = 8;

    static REQUESTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static BYTES: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static BY_SIZE: [AtomicU64; SIZES] = [const { AtomicU64::new(0) }; SIZES];
    /// File and memory sources.
    static SOURCES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    static FAILED: AtomicU64 = AtomicU64::new(0);
    static SERVED_N: [AtomicU64; SERVED] = [const { AtomicU64::new(0) }; SERVED];
    static SERVED_BYTES: [AtomicU64; SERVED] = [const { AtomicU64::new(0) }; SERVED];
    static PHASE_NS: [[AtomicU64; PHASES]; SERVED] =
        [const { [const { AtomicU64::new(0) }; PHASES] }; SERVED];
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    static DEPTH: AtomicU64 = AtomicU64::new(0);
    /// Microseconds: each request's wait in the queue, each status entry's
    /// from its Submit.
    static QUEUE_US: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static STATUS_US: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

    /// A worker takes a request submitted at `queued`.
    pub(crate) fn started(queued: Stamp) {
        if let Some(start) = queued.0 { push(&QUEUE_US, start.elapsed().as_micros()); }
        SINCE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Instant::now);
    }

    fn push(list: &Mutex<Vec<u32>>, us: u128) {
        list.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(us.min(u128::from(u32::MAX)) as u32);
    }

    /// A worker has run `request`.
    pub(super) fn account(request: &Request, served: Served, spent: [u64; PHASES]) {
        let options = request.options;
        let bc = ((options & BCPACK) >> 1) as usize;
        let kind = match (options & ZLIB != 0, bc) {
            (false, 0) => 0,
            (true, 0) => 1,
            (false, bc) => 2 + bc,
            (true, bc) => 18 + bc,
        };
        let bytes = u64::from(request.destination_size);
        REQUESTS[kind].fetch_add(1, Relaxed);
        BYTES[kind].fetch_add(bytes, Relaxed);
        let size = (bytes.saturating_sub(1).max(1).ilog2().saturating_sub(10) as usize / 2).min(SIZES - 1);
        BY_SIZE[size].fetch_add(1, Relaxed);
        SOURCES[usize::from(options & MEMORY_SOURCE != 0)].fetch_add(1, Relaxed);
        let served = match served {
            Served::Plain => 0,
            Served::Decoded => 1,
            Served::Stored => 2,
            Served::Failed => {
                FAILED.fetch_add(1, Relaxed);
                return;
            }
        };
        SERVED_N[served].fetch_add(1, Relaxed);
        SERVED_BYTES[served].fetch_add(bytes, Relaxed);
        for (sum, ns) in PHASE_NS[served].iter().zip(spent) {
            sum.fetch_add(ns, Relaxed);
        }
    }

    pub(crate) fn status_written(submitted: Stamp) {
        if let Some(start) = submitted.0 { push(&STATUS_US, start.elapsed().as_micros()); }
    }

    /// Requests waiting for a worker after a submission.
    pub(crate) fn depth(waiting: usize) {
        DEPTH.fetch_max(waiting as u64, Relaxed);
    }

    /// A start waited for staging space.
    pub(crate) fn refused() {
        REFUSED.fetch_add(1, Relaxed);
    }

    fn take(a: &AtomicU64) -> u64 {
        a.swap(0, Relaxed)
    }

    fn mb(bytes: u64) -> f64 {
        bytes as f64 / 1e6
    }

    /// Median, 99th percentile and worst, in ms, and how many.
    fn spread(list: &Mutex<Vec<u32>>) -> String {
        let mut us = std::mem::take(&mut *list.lock().unwrap_or_else(|e| e.into_inner()));
        if us.is_empty() {
            return "none".into();
        }
        us.sort_unstable();
        let at = |q: f64| f64::from(us[((us.len() - 1) as f64 * q) as usize]) / 1e3;
        format!(
            "median {:.2} ms, 99% {:.1}, worst {:.1} ({})",
            at(0.5),
            at(0.99),
            at(1.0),
            us.len()
        )
    }

    /// The lines, every five seconds while requests run. An interval
    /// starts at the first request after an idle one, else at the last
    /// report.
    pub(crate) fn report() {
        let mut interval = SINCE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(since) = interval.take() else {
            return;
        };
        let requests: [u64; KINDS] = std::array::from_fn(|k| take(&REQUESTS[k]));
        if requests.iter().sum::<u64>() > 0 {
            *interval = Some(Instant::now());
        }
        drop(interval);
        let seconds = since.elapsed().as_secs_f64();
        let bytes: [u64; KINDS] = std::array::from_fn(|k| take(&BYTES[k]));
        let name = |k: usize| match k {
            0 => "plain".to_string(),
            1 => "zlib".to_string(),
            2..18 => format!("BC{}", k - 2),
            _ => format!("zlib+BC{}", k - 18),
        };
        let kinds: Vec<String> = (0..KINDS)
            .filter(|&k| requests[k] > 0)
            .map(|k| format!("{} {} ({:.1} MB)", name(k), requests[k], mb(bytes[k])))
            .collect();
        let sources = SOURCES.each_ref().map(take);
        tracing::debug!(
            "dstorage requests, last {seconds:.1} s: {} ({:.1} MB of destination; file sources {}, memory {}), \
             failed {}; by kind: {}",
            requests.iter().sum::<u64>(),
            mb(bytes.iter().sum()),
            sources[0],
            sources[1],
            take(&FAILED),
            kinds.join(", ")
        );
        let sizes = BY_SIZE.each_ref().map(take);
        tracing::debug!(
            "dstorage destination sizes: to 4 KiB {}, 4-16 KiB {}, 16-64 KiB {}, 64-256 KiB {}, 256 KiB-1 MiB {}, \
             1-4 MiB {}, 4-16 MiB {}, over 16 MiB {}",
            sizes[0], sizes[1], sizes[2], sizes[3], sizes[4], sizes[5], sizes[6], sizes[7]
        );
        let mut busy = 0;
        let served: Vec<String> = ["plain", "decoded", "from the store"]
            .iter()
            .enumerate()
            .map(|(s, what)| {
                let n = take(&SERVED_N[s]);
                let b = take(&SERVED_BYTES[s]);
                let ns = PHASE_NS[s].each_ref().map(take);
                busy += ns.iter().sum::<u64>();
                let per = |p: usize| ns[p] as f64 / 1e6 / n.max(1) as f64;
                format!(
                    "{what} {n} ({:.1} MB): read {:.2}, inflate {:.2}, unpack {:.2}, write {:.2}, store {:.2} \
                     ({:.1} s in all)",
                    mb(b),
                    per(0),
                    per(1),
                    per(2),
                    per(3),
                    per(4),
                    ns.iter().sum::<u64>() as f64 / 1e9
                )
            })
            .collect();
        tracing::debug!(
            "dstorage time per request, ms by phase (workers busy on average {:.2}): {}",
            busy as f64 / 1e9 / seconds,
            served.join("; ")
        );
        let (waiting, running) = super::super::depth_now();
        tracing::debug!(
            "dstorage waits: in the queue {}; Submit to status entry {}; queue now {waiting} waiting, {running} \
             running, most waiting after a Submit {}; staging refusals {}",
            spread(&QUEUE_US),
            spread(&STATUS_US),
            take(&DEPTH),
            take(&REFUSED)
        );
        store::report();
    }
}
