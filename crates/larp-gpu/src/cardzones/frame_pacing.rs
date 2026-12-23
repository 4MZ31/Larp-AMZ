//! Rolling presentation statistics, owned by the GPU report worker.
use std::collections::VecDeque;

const MINUTE_US: u64 = 60_000_000;

// Sample only on the report worker. The end-of-run calculation needs a
// cumulative CPU counter, not CPU time spent preparing GPU submissions.
#[cfg(windows)]
fn benchmark_process(window: u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut start, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
    let mut memory = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: pseudo-handle for this process and valid, sized outputs.
    let (times_ok, memory_ok) = unsafe {
        let process = GetCurrentProcess();
        (
            GetProcessTimes(process, &mut start, &mut end, &mut kernel, &mut user) != 0,
            K32GetProcessMemoryInfo(process, &mut memory, memory.cb) != 0,
        )
    };
    let micros =
        |t: FILETIME| ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) / 10;
    let cpu_us = times_ok.then(|| micros(kernel) + micros(user));
    let threads = std::thread::available_parallelism().ok().map(|n| n.get());
    let ram_mib = memory_ok.then_some(memory.WorkingSetSize >> 20);
    tracing::info!(window, cpu_us, threads, ram_mib, "Benchmark process");
}

fn log_intervals(window: u64, intervals_us: &[u32], benchmark: bool) {
    // Disjoint samples allow exact tails across gameplay windows too.
    // Keep the benchmark format and its extra process counters separate.
    if !benchmark {
        tracing::info!(window, values_us = ?intervals_us, "Gameplay frame intervals");
        return;
    }
    tracing::info!(window, values_us = ?intervals_us, "Benchmark frame intervals");
    #[cfg(windows)]
    benchmark_process(window);
}

#[derive(Default)]
pub(super) struct FramePacing {
    minute: VecDeque<u32>,
    minute_us: u64,
}

// Disjoint report windows so counts can be summed across a session.
fn interval_counts(intervals: &[u32]) -> [usize; 5] {
    [1, 50_000, 100_000, 250_000, 500_000].map(|threshold| {
        intervals.iter().filter(|&&us| us >= threshold).count()
    })
}

impl FramePacing {
    fn add(&mut self, intervals_us: &[u32], intervals_lost: bool) {
        if intervals_lost {
            self.minute.clear();
            self.minute_us = 0;
        }
        for &us in intervals_us.iter().filter(|&&us| us != 0) {
            self.minute.push_back(us);
            self.minute_us += u64::from(us);
        }
        while let Some(&first) = self.minute.front() {
            let remaining = self.minute_us - u64::from(first);
            if remaining < MINUTE_US {
                break;
            }
            self.minute.pop_front();
            self.minute_us = remaining;
        }
    }

    pub(super) fn report(
        &mut self,
        window: u64,
        captured_unix_us: u64,
        intervals_us: &[u32],
        intervals_lost: bool,
    ) {
        let [samples, ge_50ms, ge_100ms, ge_250ms, ge_500ms] = interval_counts(intervals_us);
        tracing::info!(
            window, captured_unix_us, intervals_lost, samples, ge_50ms, ge_100ms, ge_250ms,
            ge_500ms, "Frame pacing: interval counts"
        );
        log_intervals(window, intervals_us, std::env::var_os("LARP_BENCH_DIR").is_some());
        self.add(intervals_us, intervals_lost);
        let Some([low, low_tenth, longest]) =
            crate::overlay::perf::frame_lows(self.minute.iter().map(|&us| us as f32 / 1_000.0))
        else {
            return;
        };
        let fps = self.minute.len() as f64 * 1_000_000.0 / self.minute_us as f64;
        tracing::info!(
            window, captured_unix_us, samples = self.minute.len(),
            coverage_ms = self.minute_us / 1_000, complete_minute = self.minute_us >= MINUTE_US,
            rendered_fps = %format_args!("{fps:.2}"),
            low_1pct_fps = %format_args!("{:.2}", 1_000.0 / low),
            low_01pct_fps = %format_args!("{:.2}", 1_000.0 / low_tenth),
            longest_present_interval_ms = %format_args!("{longest:.2}"),
            "Frame pacing: rolling minute"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_intervals_survive_both_modes_without_mixing_process_counters() {
        let name = format!("larp-bench-{}.log", std::process::id());
        let path = std::env::temp_dir().join(name);
        let file = std::fs::File::create_new(&path).unwrap();
        let dispatch = larp_core::logging::file_dispatch(file);
        let mut intervals = [16_667; 300];
        intervals[299] = 123_456;
        tracing::dispatcher::with_default(&dispatch, || {
            log_intervals(7, &intervals, true);
            log_intervals(8, &[20_003, 0, 264_029], false);
        });
        drop(dispatch);
        let log = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(log.contains("Gameplay frame intervals window=8 values_us=[20003, 0, 264029]"));
        assert!(!log.contains("Benchmark frame intervals window=8"));
        assert!(!log.contains("Benchmark process window=8"));
        assert!(log.contains(&format!(
            "Benchmark frame intervals window=7 values_us={intervals:?}"
        )));
        #[cfg(windows)]
        for field in [
            "Benchmark process window=7",
            "cpu_us=",
            "threads=",
            "ram_mib=",
        ] {
            assert!(log.contains(field), "Missing {field}");
        }
    }

    #[test]
    fn thresholds_are_inclusive_and_ignore_missing_intervals() {
        assert_eq!(
            interval_counts(&[0, 49_999, 50_000, 99_999, 100_000, 250_000, 500_000]),
            [6, 5, 3, 2, 1]
        );
    }

    #[test]
    fn window_keeps_the_interval_crossing_its_boundary_and_resets_after_loss() {
        let mut pacing = FramePacing::default();
        pacing.add(&[20_000_000; 3], false);
        pacing.add(&[500_000], false);
        assert_eq!(pacing.minute.len(), 4);
        assert_eq!(pacing.minute_us, 60_500_000);
        pacing.add(&[20_000_000], false);
        assert_eq!(pacing.minute.len(), 4);
        assert_eq!(pacing.minute_us, 60_500_000);
        pacing.add(&[25_000, 30_000], true);
        assert_eq!(pacing.minute_us, 55_000);
        assert_eq!(pacing.minute.len(), 2);
    }
}
