//! Rolling presentation statistics, owned by the GPU report worker.
use std::collections::VecDeque;

const MINUTE_US: u64 = 60_000_000;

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
