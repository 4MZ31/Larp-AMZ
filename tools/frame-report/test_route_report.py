import unittest

from route_report import measure, reports


LOG = """GPU report window window=1 captured_unix_us=5000000 title_presents=100 queue_full=0 counters_busy=0 intervals_lost=false
GPU stage timings queue="graphics" fsr_dispatches=95 captures=95 window=1
GPU lighting timings window=1 queue="graphics" night_compute_ms_per_present=0.25
GPU lighting timings window=1 queue="compute" night_compute_ms_per_present=0.99
Host execution timings window=1 group="Present" stage="title_interval" samples=100 total_us=4000000 peak_us=600000
Host execution timings window=1 group="Present" stage="confirmed_2x" samples=91
Frame pacing: interval counts window=1 intervals_lost=false samples=100 ge_50ms=4 ge_100ms=2 ge_500ms=1
GPU report completed window=1"""


class RouteTest(unittest.TestCase):
    def setUp(self):
        self.row = next(reports(LOG.splitlines()))
        self.host = {5: dict(frames=100, draws=1000)}

    def test_midpoint_bounds_and_cumulative_counts(self):
        output = measure([self.row], self.host, 3, 5)
        self.assertEqual(output["confirmed_2x"], 91)
        self.assertEqual(output["ms50_lt100"], 2)
        self.assertEqual(output["ge100"], 2)
        self.assertEqual(output["per_minute"]["ge500"], 15)
        self.assertEqual(output["gpu_ms"], {"night_compute": 0.25})
        with self.assertRaises(ValueError):
            measure([self.row], self.host, 1, 3)

    def test_fps_uses_total_time_and_metrics_require_coverage(self):
        other = dict(self.row, captured_unix_us=10000000, duration=6000000,
                     night_compute_ms_per_present="n/a")
        self.host[10] = self.host[5]
        result = measure([self.row, other], self.host, 0, 10)
        self.assertEqual(result["rendered_fps"], 20)
        self.assertEqual(result["gpu_ms"], {})

    def test_native_filter_requires_no_captures_or_confirmations_and_fsr(self):
        off = dict(self.row, captures=0, x2=0)
        self.assertEqual(measure([off], self.host, 0, 5, no_fg=True)["frames"], 100)
        for change in (dict(x2=1), dict(captures=1), dict(fsr_dispatches=94)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                measure([dict(off, **change)], self.host, 0, 5, no_fg=True)
        with self.assertRaises(ValueError):
            measure([off], self.host, 0, 5)

    def test_dependencies_use_paired_presenter_and_all_relay_samples(self):
        line = ('Frame dependency totals window=1 band="50to100" samples=2 total_us=110000 '
                'paired=1 before_us=50000 relay_graphics_us=16000')
        log = LOG.replace("GPU report completed", line + "\nGPU report completed")
        result = measure(reports(log.splitlines()), self.host, 0, 5)
        band = result["dependencies"]["50to100"]
        self.assertEqual(band["interval_ms"], 55)
        self.assertEqual(band["presenter_ms"]["before"], 50)
        self.assertEqual(band["relay_graphics_ms"], 8)

    def test_invalid_or_unmatched_reports(self):
        for change in (dict(counters_busy=1), dict(intervals_lost="true"), dict(captures=94),
                       dict(samples=99), dict(captured_unix_us=6000000)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                measure([dict(self.row, **change)], self.host, 0, 10)
        self.assertEqual(list(reports(LOG.splitlines()[:-1])), [])
        with self.assertRaises(ValueError):
            list(reports(LOG.splitlines() * 2))

    def test_rolling_lows_exclude_gaps_and_partial_minutes(self):
        rolling = dict(complete_minute="true", samples=1200, coverage_ms=60000,
                       low_1pct_fps="20.5", low_01pct_fps="15.0")
        rows = [dict(self.row, window=i, captured_unix_us=i*5000000,
                     duration=5000000, rolling=rolling) for i in range(1, 14)]
        host = {i*5: self.host[5] for i in range(1, 14)}
        result = measure(rows, host, 0, 65)
        self.assertEqual((result["rolling_minutes"], result["median_low_1pct"]), (2, 20.5))
        self.assertEqual(measure(rows, host, 6, 65)["rolling_minutes"], 0)
        rows[6]["captures"] = 0
        self.assertIsNone(measure(rows, host, 0, 65)["median_low_01pct"])
