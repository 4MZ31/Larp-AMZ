import json
import os
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "packaging/windows-radeon/bin"))
from bench_report import _lows, cache_reuse, measure, progression
from benchmark import summary
sys.path.pop(0)


LOG = """\x1b[2m1970-01-01T00:00:10.000000Z\x1b[0m INFO benchmark: started
1970-01-01T00:00:20.000000Z INFO benchmark: end of inputs
1970-01-01T00:00:20.100000Z INFO title: constraining then suspending (benchmark)
1970-01-01T00:00:21.000000Z INFO title: ending (suspended)
1970-01-01T00:00:22.000000Z INFO benchmark: complete ticks=998
1970-01-01T00:00:22.100000Z INFO benchmark: replay finished
"""


def report(window, end, seconds, frames):
    stamp = end * 1_000_000
    return f"""GPU report window window={window} captured_unix_us={stamp} title_presents={frames} queue_full=0 counters_busy=0 intervals_lost=false
Host execution timings window={window} group="Present" stage="title_interval" samples={frames} total_us={seconds * 1_000_000} peak_us=550000
Host execution timings window={window} group="Present" stage="confirmed_2x" samples={frames}
Frame pacing: interval counts window={window} captured_unix_us={stamp} intervals_lost=false samples={frames} ge_50ms=5 ge_100ms=2 ge_500ms=1
GPU report completed window={window}
"""


class BenchReportTest(unittest.TestCase):
    def setUp(self):
        run = tempfile.TemporaryDirectory()
        self.addCleanup(run.cleanup)
        self.root = Path(run.name)
        self.log = self.root / "play.log.err"
        self.log.write_text(LOG)
        self.gpu = self.root / "gpu-timings.log"

    def test_cache_counts_exclude_startup_from_replay_and_handle_empty_samples(self):
        start = "benchmark: cache start shaders=97/3 pipelines=0/0\n"
        end = "benchmark: cache end shaders=97/5 pipelines=2/1\n"
        self.log.write_text(start + end)
        c = cache_reuse(self.root)
        self.assertEqual(c["startup"]["shaders"], dict(reused=97, total=100, percent=97))
        self.assertIsNone(c["startup"]["pipelines"]["percent"])
        self.assertEqual(c["replay"]["shaders"]["percent"], 0)
        self.assertEqual(c["replay"]["pipelines"], dict(reused=2, total=3, percent=66.67))
        diagnostic = summary(dict(console="series-x", comparable=False, cache_reuse=c,
                                  performance=dict(reason="Insufficient timing coverage")))
        self.assertIn("66.67% (2/3)", diagnostic)
        for log in ("", start, end + start, start + start + end,
                    start + end.replace("97/5", "96/5")):
            self.log.write_text(log)
            self.assertIsNone(cache_reuse(self.root))

    def test_progress_requires_committed_saves_but_no_player_actions(self):
        times = {1: 1, 12538: 3_000_000, 22708: 4_000_000, 31298: 6_000_000}

        def commit(name, version, stamp):
            manifest = self.root / "data/title/saves/user/game" / (name + "~abc") / version / "manifest"
            manifest.parent.mkdir(parents=True)
            manifest.write_bytes(b"fixture")
            os.utime(manifest, (stamp, stamp))
            return manifest

        def check():
            return progression(self.root, "title", times)["failures"]

        commit("Player", "v4", 12)
        commit("SARC0015", "v1", 15)
        commit("SARC0015", "v2.new", 15)
        self.assertEqual(len(check()), 2)
        (self.root / "first-mission-us.txt").write_text("11700000")
        self.assertEqual(len(check()), 1)
        mission = commit("SARC0015", "v2", 9)
        self.assertEqual(len(check()), 1)
        os.utime(mission, (15, 15))
        self.assertEqual(check(), [])
        os.utime(mission, (22, 22))
        self.assertEqual(len(check()), 1)

    def test_second_save_remains_verifiable_after_boat_replaces_it(self):
        times = {1: 1, 12538: 3_000_000, 22708: 4_000_000, 31298: 6_000_000}
        (self.root / "first-mission-us.txt").write_text("11700000")
        marker = self.root / "second-mission-us.txt"
        marker.write_text("15000000")
        checks = progression(self.root, "title", times, configured=True)
        self.assertEqual(checks["failures"], [])
        self.assertEqual(checks["mission"], dict(version=2, elapsed_us=5_000_000))
        for value in ("invalid", "13999999", "16000000"):
            marker.write_text(value)
            self.assertTrue(progression(self.root, "title", times, configured=True)["failures"])

    def test_window_crossing_end_of_inputs_and_shutdown_do_not_change_score(self):
        auto = report(1, 19, 9, 270)
        self.gpu.write_text(auto)
        score = measure(self.root)
        self.assertEqual(score["rendered_fps"], 30)
        self.gpu.write_text(auto + report(2, 22, 3, 180) + report(3, 52, 30, 1800)
                            + "GPU report window window=4 captured_unix_us=")
        self.assertEqual(measure(self.root), score)
        self.log.write_text(LOG.replace("benchmark: end of inputs", "benchmark: handoff"))
        self.assertIsNone(measure(self.root)["rendered_fps"])

    def test_title_intervals_exclude_loading_generated_frames_and_ticks(self):
        self.gpu.write_text(report(1, 10, 5, 800) + report(2, 14, 4, 200)
                            + report(3, 20, 6, 180) + report(4, 22, 2, 130))
        r = measure(self.root)
        json.dumps(r, allow_nan=False)
        self.assertEqual((r["frames"], r["seconds"], r["rendered_fps"]), (380, 10, 38))
        self.assertEqual((r["max_ms"], r["ge50"], r["ge100"], r["ge500"]), (550, 10, 4, 2))
        self.assertEqual((r["windows"], r["skipped"], r["coverage_pct"]), (2, 0, 100))

    def test_lows_use_global_slowest_intervals_with_ceiling(self):
        lows = _lows([10000] * 9999 + [20000, 80000])
        self.assertEqual(lows["1%"], dict(frames=101, fps=92.66))
        self.assertEqual(lows["0.1%"], dict(frames=11, fps=57.89))
        self.assertEqual(lows["0.01%"], dict(frames=2, fps=20.0))

    def test_worker_samples_and_resource_counters_exclude_shutdown(self):
        raw = [49000] * 98 + [98000, 100000]
        def window(i, end, cpu, memory):
            data = report(i, end, 5, 100).replace("peak_us=550000", "peak_us=100000")
            data = data.replace("ge_50ms=5 ge_100ms=2 ge_500ms=1", "ge_50ms=2 ge_100ms=1 ge_500ms=0")
            extra = (f"Benchmark frame intervals window={i} values_us={raw}\n"
                     f"1970-01-01T00:00:{end}Z INFO Benchmark process window={i} "
                     f"cpu_us={cpu} threads=4 ram_mib={memory}\n")
            return data.replace("GPU report completed", extra + "GPU report completed")

        self.gpu.write_text(window(1, 15, 1000000, 4000) + window(2, 20, 6000000, 5000)
                            + window(3, 25, 21000000, 20000))
        self.log.write_text(LOG + "1970-01-01T00:00:15Z INFO the card's own in use 13000 MB\n"
                           "1970-01-01T00:00:16Z INFO the card about 94% busy\n"
                           "1970-01-01T00:00:21Z INFO the card's own in use 15000 MB\n")
        p = measure(self.root)
        self.assertEqual(p["lows"]["1%"], dict(frames=2, fps=10))
        self.assertEqual(p["rendered_fps"], 20)
        self.assertEqual(p["resources"]["cpu_process_pct"]["mean"], 25)
        self.assertEqual(p["resources"]["ram_working_set_mib"]["mean"], 4500)
        self.assertEqual(p["resources"]["vram_local_mib"]["peak"], 13000)
        self.assertEqual(p["resources"]["gpu_busy_pct"]["mean"], 94)
        self.gpu.write_text(self.gpu.read_text().replace("49000,", "39000,", 1))
        self.assertEqual(measure(self.root)["lows"], {})

    def test_exclude_boundary_and_truncated_reports(self):
        self.gpu.write_text(report(1, 11, 5, 500) + report(2, 20, 9, 300))
        r = measure(self.root)
        self.assertEqual((r["frames"], r["coverage_pct"]), (300, 90))
        self.gpu.write_text(report(1, 20, 10, 300).split("GPU report completed")[0])
        self.assertIsNone(measure(self.root)["rendered_fps"])

    def test_single_delayed_snapshot_does_not_invalidate_long_run(self):
        self.log.write_text(LOG.replace("00:00:20", "00:01:50").replace("00:00:22", "00:01:52"))
        windows = [report(i, 10 + i * 5, 5, 150) for i in range(1, 21)]
        windows[8] = windows[8].replace("total_us=5000000", "total_us=5005433")
        self.gpu.write_text("".join(windows))
        r = measure(self.root)
        self.assertEqual((r["windows"], r["skipped"], r["coverage_pct"]), (19, 1, 95))
        self.assertEqual((r["frames"], r["seconds"], r["rendered_fps"]), (2850, 95, 30))

    def test_reject_inconsistent_windows_and_mixed_sessions(self):
        data = report(1, 20, 10, 300)
        for bad in (data * 2, data.replace("samples=300", "samples=301", 1),
                    report(1, 16, 5, 200) + report(2, 20, 5, 200),
                    data.replace("intervals_lost=false", "intervals_lost=true"),
                    data.replace("counters_busy=0", "counters_busy=1"),
                    data.replace("ge_100ms=2", "ge_100ms=8"), data.replace("total_us=", "absent=")):
            self.gpu.write_text(bad)
            self.assertIsNone(measure(self.root)["rendered_fps"])

    def test_missing_or_duplicate_markers_no_gpu_or_insufficient_coverage(self):
        self.assertIsNone(measure(self.root)["rendered_fps"])
        self.gpu.write_text(report(1, 15, 5, 300))
        self.assertIsNone(measure(self.root)["rendered_fps"])
        self.gpu.write_text(report(1, 20, 10, 300))
        for bad in ("", LOG * 2, LOG + "benchmark: failed"):
            self.log.write_text(bad)
            self.assertIsNone(measure(self.root)["rendered_fps"])
