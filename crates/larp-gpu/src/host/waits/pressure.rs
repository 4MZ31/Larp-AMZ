//! Sample Windows memory on the feeder, never from a title presentation.
//! PageFaultCount includes both soft and hard faults for the whole process.
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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

pub(crate) fn pc_heap_call(start: Instant, bytes: u64, compact: bool) {
    super::HEAP_CREATE.elapsed(start.elapsed());
    CREATED.fetch_add(bytes, Relaxed);
    if compact && bytes != 0 {
        COMPACT_COUNT.fetch_add(1, Relaxed);
    }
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
    fn compact_mode_has_hysteresis_and_leaves_other_adapters_alone() {
        assert!(!next_mode(true, false, ENTER));
        assert!(next_mode(true, false, ENTER - 1));
        assert!(next_mode(true, true, LEAVE - 1));
        assert!(!next_mode(true, true, LEAVE));
        assert!(!next_mode(false, true, 0));
        assert!(!next_mode(false, false, 0));
    }
}
