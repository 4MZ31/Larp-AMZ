//! Sample Windows memory on the feeder, never from a title presentation.
//! PageFaultCount includes both soft and hard faults for the whole process.
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ENTER: u64 = 1 << 30;
const LEAVE: u64 = 2 << 30;
static COMPACT: AtomicBool = AtomicBool::new(false);
static CREATED: AtomicU64 = AtomicU64::new(0);
static COMPACT_COUNT: AtomicU64 = AtomicU64::new(0);
static LAST: Mutex<Option<Sample>> = Mutex::new(None);

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub unix_us: u64,
    pub margin_mib: u64,
    pub limit_mib: u64,
    pub private_mib: Option<u64>,
    pub faults: Option<u32>,
    pub compact: bool,
}

fn next_mode(native_amd: bool, was_compact: bool, margin: u64) -> bool {
    native_amd && margin < if was_compact { LEAVE } else { ENTER }
}

pub(crate) fn compact_heaps() -> bool {
    COMPACT.load(Relaxed)
}

/// Keep all OS queries and logging outside the sample lock. The pressure
/// policy is independent of the PSO retention latch and of profiling.
pub(crate) fn sample_memory(margin: u64, limit: u64, native_amd: bool) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    crate::heaps::sample_demand(native_amd);
    let before = compact_heaps();
    let compact = next_mode(native_amd, before, margin);
    if compact != before {
        COMPACT.store(compact, Relaxed);
        tracing::info!(
            compact, headroom_mib = margin >> 20, limit_mib = limit >> 20,
            "memory: new system heap size policy changed"
        );
    }
    if !crate::cardzones::stage_times() {
        return;
    }
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: pseudo-handle for this process and a sized output buffer.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0;
    let sample = Sample {
        unix_us: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as u64,
        margin_mib: margin >> 20,
        limit_mib: limit >> 20,
        private_mib: ok.then_some((c.PagefileUsage as u64) >> 20),
        faults: ok.then_some(c.PageFaultCount),
        compact,
    };
    if crate::incident::enabled() {
        let [a, b, d, errors] = crate::residency::counts();
        crate::incident::emit("pressure", 0, 255, [sample.unix_us, margin, limit,
            sample.private_mib.unwrap_or(u64::MAX), sample.faults.map_or(u64::MAX, u64::from), compact as u64]);
        crate::incident::emit("priority_counts", 0, 255, [a, b, d, errors, 0, 0]);
    }
    let prev = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace(sample);
    if let Some(prev) = prev {
        let faults = sample.faults.zip(prev.faults).map(|(a, b)| a.wrapping_sub(b));
        if prev.limit_mib != sample.limit_mib || faults.is_some_and(|n| n >= 32_768) {
            tracing::info!(
                frame = crate::frame::current(), sample_unix_us = sample.unix_us,
                elapsed_us = sample.unix_us.saturating_sub(prev.unix_us),
                previous_limit_mib = prev.limit_mib, limit_mib = sample.limit_mib,
                headroom_mib = sample.margin_mib, private_mib = sample.private_mib,
                process_fault_delta = faults, "memory: commit limit change or fault burst"
            );
        }
    }
}

pub(super) fn last() -> Option<Sample> {
    LAST.try_lock().ok().and_then(|sample| *sample)
}

static IN_DRIVER: AtomicU64 = AtomicU64::new(0);
static OVERLAPS: AtomicU64 = AtomicU64::new(0);
thread_local! {
    static LOCAL: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static PREVIOUS: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(super) fn overlaps() -> u64 {
    OVERLAPS.load(Relaxed)
}

// Only charge the calling thread if it sampled both ends of this interval.
pub(super) fn presenter_heap_us(now: Instant, elapsed: Duration) -> Option<u64> {
    let local = LOCAL.take();
    let prev = PREVIOUS.replace(Some(now))?;
    (now.checked_duration_since(prev) == Some(elapsed)).then_some(local.as_micros() as u64)
}

pub(crate) fn pc_heap_call<T>(capacity: u64, compact: bool, create: impl FnOnce() -> (T, bool)) -> T {
    if IN_DRIVER.fetch_add(1, Relaxed) > 0 {
        OVERLAPS.fetch_add(1, Relaxed);
    }
    let start = Instant::now();
    let (result, success) = create();
    let duration = start.elapsed();
    IN_DRIVER.fetch_sub(1, Relaxed);
    LOCAL.set(LOCAL.get().saturating_add(duration));
    super::HEAP_CREATE.elapsed(duration);
    let bytes = if success { capacity } else { 0 };
    CREATED.fetch_add(bytes, Relaxed);
    if compact && bytes != 0 {
        COMPACT_COUNT.fetch_add(1, Relaxed);
    }
    result
}

pub(super) fn heap_bytes() -> u64 {
    CREATED.load(Relaxed)
}

pub(super) fn take() -> [u64; 2] {
    static BASE: AtomicU64 = AtomicU64::new(0);
    let bytes = heap_bytes();
    [bytes.wrapping_sub(BASE.swap(bytes, Relaxed)), COMPACT_COUNT.swap(0, Relaxed)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presenter_only_counts_same_thread_consecutive_samples() {
        let t = Instant::now();
        let step = Duration::from_millis(55);
        PREVIOUS.set(None);
        assert_eq!(presenter_heap_us(t, Duration::ZERO), None);
        LOCAL.set(Duration::from_millis(8));
        assert_eq!(presenter_heap_us(t + step, step), Some(8_000));
        LOCAL.set(Duration::from_millis(3));
        assert_eq!(presenter_heap_us(t + step * 3, step), None);
        assert_eq!(presenter_heap_us(t + step * 4, step), Some(0));
    }

    #[test]
    fn compact_mode_has_hysteresis_and_leaves_other_adapters_alone() {
        assert!(!next_mode(true, false, ENTER));
        assert!(next_mode(true, false, ENTER - 1));
        assert!(next_mode(true, true, LEAVE - 1));
        assert!(!next_mode(true, true, LEAVE));
        assert!(!next_mode(false, true, 0));
        assert!(!next_mode(false, false, 0));
    }
}
