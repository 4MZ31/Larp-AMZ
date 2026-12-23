//! Low-rate samples on the incident writer only. Cumulative values allow
//! comparing the producer, the process and GPU progress even without a submit.
use super::{Event, PHASE, frame};
use std::sync::atomic::Ordering::Relaxed;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetProcessIdOfThread, GetProcessIoCounters,
    GetProcessTimes, GetThreadTimes, IO_COUNTERS, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};

pub(super) const GAP_US: u64 = 70_000;

#[derive(Default)]
pub(super) struct Sampler {
    last: u64,
    presented: u64,
    thread: u32,
}

impl Sampler {
    pub(super) fn observe(&mut self, e: Event) {
        if e.kind == "frame" && e.us >= self.presented {
            self.presented = e.us;
            self.thread = e.thread;
        }
    }

    pub(super) fn poll(&mut self, now: u64) -> Option<[Event; 2]> {
        let age = now.saturating_sub(self.presented);
        let interval = if age >= GAP_US { 40_000 } else { 200_000 };
        if self.thread == 0 || now.saturating_sub(self.last) < interval {
            return None;
        }
        self.last = now;
        let (started, done) = crate::host::submissions();
        let (cpu, io) = counters(self.thread);
        let activity = Event {
            us: now,
            frame: frame(),
            context: PHASE.load(Relaxed),
            queue: 255,
            thread: self.thread,
            kind: "activity",
            data: [age, started, done, cpu[0], cpu[1], cpu[2]],
            ..Default::default()
        };
        Some([
            activity,
            Event {
                kind: "process_io",
                data: io,
                ..activity
            },
        ])
    }
}

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

// Never suspend the presenting thread. It may have exited or its id may
// have changed owners. Include creation time to disambiguate recycled ids.
fn counters(tid: u32) -> ([u64; 3], [u64; 6]) {
    let mut cpu = [u64::MAX; 3];
    let mut io = [u64::MAX; 6];
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut birth, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
    let mut bytes = IO_COUNTERS::default();
    let mut mem = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: all output buffers are sized for the queries. The process
    // pseudo-handle is borrowed. The sole opened handle is closed once here.
    unsafe {
        let process = GetCurrentProcess();
        if GetProcessTimes(process, &mut birth, &mut end, &mut kernel, &mut user) != 0 {
            cpu[0] = (ticks(kernel) + ticks(user)) / 10;
        }
        let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if !thread.is_null() {
            if GetProcessIdOfThread(thread) == GetCurrentProcessId()
                && GetThreadTimes(thread, &mut birth, &mut end, &mut kernel, &mut user) != 0
            {
                cpu[1] = (ticks(kernel) + ticks(user)) / 10;
                cpu[2] = ticks(birth);
            }
            CloseHandle(thread);
        }
        if GetProcessIoCounters(process, &mut bytes) != 0 {
            io[0] = bytes.ReadTransferCount;
            io[1] = bytes.WriteTransferCount;
            io[2] = bytes.ReadOperationCount;
            io[3] = bytes.WriteOperationCount;
        }
        if K32GetProcessMemoryInfo(process, &mut mem, mem.cb) != 0 {
            io[4] = u64::from(mem.PageFaultCount);
            io[5] = mem.WorkingSetSize as u64;
        }
    }
    (cpu, io)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_gap_in_presentation_accelerates_sampling() {
        let mut s = Sampler::default();
        assert!(s.poll(1_000_000).is_none());
        // SAFETY: plain query of this test thread's identifier.
        let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        let presented = Event {
            kind: "frame",
            us: 1_000_000,
            thread,
            ..Default::default()
        };
        s.observe(presented);
        let [a, io] = s.poll(1_001_000).unwrap();
        assert_eq!((a.thread, a.data[0]), (thread, 1000));
        assert!(a.data[3..].iter().all(|&x| x != u64::MAX));
        assert!(io.data.iter().all(|&x| x != u64::MAX));
        s.observe(Event {
            us: 1,
            thread: 0,
            ..presented
        });
        assert!(s.poll(1_069_999).is_none());
        let next = s.poll(1_070_000).unwrap();
        assert_eq!(next[0].data[5], a.data[5]);
        assert!(s.poll(1_109_999).is_none());
        assert!(s.poll(1_110_000).is_some());
        s.observe(Event {
            us: 1_150_000,
            ..presented
        });
        assert!(s.poll(1_160_000).is_none());
    }
}
