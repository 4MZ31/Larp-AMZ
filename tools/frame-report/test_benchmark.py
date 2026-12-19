"""Verify the shipped prologue without a game, a controller or a GPU."""
import argparse
from contextlib import contextmanager, nullcontext, redirect_stderr, redirect_stdout
from functools import partial
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import sys
import tempfile
import unittest
from unittest import mock

PACKAGE = Path(__file__).resolve().parents[2] / "packaging/windows-radeon"
sys.path.insert(0, str(PACKAGE / "bin"))
import benchmark as bench
import bench_session
sys.path.pop(0)

FULL_TRACE = """benchmark: replay loaded ticks=32966
benchmark: timing loaded
benchmark: started
benchmark: anchor 1 source_us=325475749
benchmark: anchor 2 source_us=680111362
benchmark: anchor 3 source_us=846690928
benchmark: end of inputs
title: constraining then suspending (benchmark)
title: ending (suspended)
benchmark: complete ticks=32966
benchmark: replay finished
"""


def write_capture(folder):
    pad = struct.pack("<I6f", 0x321, .2, .5, -1, 1, -.0, .875)
    (folder / "inputs.bin").write_bytes(b"LARPPAD1" + pad * 3)
    (folder / "frames.csv").write_text("tick,elapsed_us,frame\n0,0,400\n1,20000,400\n2,68000,402\n")
    (folder / "play.log.err").write_text("benchmark: complete ticks=3\n")


class ReplayTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = root = Path(tmp.name)
        self.base = root / "benchmarks"
        for name, value in (("game_running", lambda: False),
                            ("TITLE_SHA256", hashlib.sha256(b"fixture").hexdigest())):
            patch = mock.patch.object(bench, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        self.args = argparse.Namespace(check=False, series_s=False, stream_budget="default")
        (root / "game-dir.txt").write_text(str(root), encoding="utf-8")
        (root / "game_scarlett_master.exe").write_bytes(b"fixture")
        (root / "bin").mkdir()
        self.exe = root / "bin/larp.exe"
        self.exe.write_bytes(b"benchmark: replay loaded ticks=, benchmark: timing loaded, "
                             b"benchmark: end of inputs, benchmark: replay finished")
        self.route = root / "bin/prologue.csv"
        shutil.copyfile(PACKAGE / "bin/prologue.csv", self.route)
        shutil.copyfile(PACKAGE / "bin/prologue-us.csv", root / "bin/prologue-us.csv")
        shutil.copyfile(PACKAGE / "bin/benchmark.ini", root / "bin/benchmark.ini")
        self.data = root / "data" / bench.TITLE
        for name in ("saves", "storage"):
            (self.data / name).mkdir(parents=True)
            (self.data / name / "save").write_bytes(b"original")
        (self.data / "settings.ini").write_bytes(b"not the benchmark profile")

    def launch(self):
        bench.run(self.args, self.root)

    def simulate(self, command, cwd, folder, env, ticks, delay_us=0, delay_at=20000):
        self.assertIn("--execute", command)
        self.assertEqual(cwd, self.root)
        self.assertNotIn("LARP_TRAINER", env)
        self.assertNotIn("LARP_INPUT_SCRIPT", env)
        self.assertEqual(env["LARP_FRAME_RATE"], "60")
        self.assertEqual(env["LARP_DISPLAY_MODE"], "borderless")
        self.assertEqual(env["LARP_BORDERLESS_EXACT"], "1")
        self.assertNotIn("LARP_DUALSENSE", env)
        self.assertNotIn("LARP_PIPELINE_CACHE_DIR", env)
        self.assertEqual(Path(env["LARP_CACHE_DIR"]), self.base / "cache")
        self.assertEqual(command[command.index("--graphics-cache-from") + 1], str(self.root))
        data = Path(env["LARP_DATA_DIR"]) / bench.TITLE
        self.assertEqual(data, folder / "data" / bench.TITLE)
        self.assertEqual(bench.snapshot(data), {"settings.ini": bench.SETTINGS_SHA256})
        self.assertEqual((folder / "mode.txt").read_bytes(), b"replay")
        (data / "saves").mkdir()
        (data / "saves/new").write_bytes(b"autosave")
        self.assertEqual(ticks, 32966)
        self.assertEqual(bench.sha(folder / "replay.bin"),
                         "c5cfa20a94f39da73e83cc025754a1a07fa993265a9124dc57b7aa4a64530d23")
        self.assertEqual(bench.BOAT, 31299)
        shutil.copyfile(folder / "replay.bin", folder / "inputs.bin")
        self.assertEqual(bench.sha(folder / "timeline.bin"), bench.TIMING_SHA256)
        _, times = bench.timeline(self.root / "bin/prologue-us.csv")
        with (folder / "frames.csv").open("w") as out, (folder / "source.csv").open("w") as source:
            out.write("tick,elapsed_us,frame\n")
            source.write("source_tick\n")
            for i in range(ticks):
                elapsed = times[i] + (delay_us if i >= delay_at else 0)
                out.write(f"{i},{elapsed},{12 + i // 2}\n")
                source.write(f"{i}\n")
        (folder / "play.log.err").write_text(FULL_TRACE)
        return nullcontext()

    def test_multiple_builds_use_the_original_inputs_and_new_empty_profiles(self):
        before = bench.snapshot(self.data)
        with mock.patch.dict(os.environ, {"LARP_TRAINER": "1", "LARP_INPUT_SCRIPT": "bad",
                                          "LARP_PIPELINE_CACHE_DIR": "unrelated",
                                          "LARP_DISPLAY_MODE": "windowed", "LARP_BORDERLESS_EXACT": "0",
                                          "LARP_FRAME_RATE": "30", "LARP_DUALSENSE": "0"}), \
                mock.patch.object(bench, "execute", self.simulate), \
                mock.patch.object(bench, "progression", return_value={"failures": []}), \
                mock.patch.object(bench, "measure", return_value=dict(
                    rendered_fps=59, frames=590, seconds=10, mean_ms=16.95, max_ms=80,
                    ge50=1, ge100=0, ge500=0, coverage_pct=99, lows={},
                    resources=dict.fromkeys(["cpu_process_pct", "gpu_busy_pct",
                                             "vram_local_mib", "ram_working_set_mib"]))):
            self.launch()
            self.exe.write_bytes(self.exe.read_bytes() + b" another build")
            self.args.series_s = True
            self.launch()
        reports = [json.loads(p.read_bytes()) for p in (self.base / "runs").glob("*/result.json")]
        self.assertEqual({r["console"] for r in reports}, {"series-x", "series-s"})
        self.assertEqual(len({r["build_sha256"] for r in reports}), 2)
        self.assertEqual({r["source_sha256"] for r in reports}, {bench.INPUTS_SHA256})
        for r in reports:
            self.assertEqual((r["version"], r["scope"]), (4, "prologue_with_boat"))
            self.assertEqual(r["graphics_cache"], "installation")
            self.assertNotIn("diagnostic_metrics", r)
            self.assertEqual((r["source_ticks"], r["automated_source_ticks"], r["ticks"]),
                             (32966, 32966, 32966))
            self.assertEqual(r["timing"]["omitted"], 0)
            self.assertNotIn("manual_duration_us", r)
            self.assertTrue(r["automatic_shutdown"])
            boat = r["timing"]["phases"][2]
            self.assertEqual((boat["first"], boat["release"], boat["actual_us"]),
                             (31299, 32965, 56_680_620))
        self.assertEqual(bench.snapshot(self.data), before)
        self.assertTrue(all(r["comparable"] and r["timing"]["lt_us"] == 13641356 for r in reports))

    def test_new_take_has_idle_noise_and_a_complete_boat_segment(self):
        raw = bench.reference(self.route)
        pads = list(struct.iter_unpack("<I6f", memoryview(raw)[8:]))
        packed, times = bench.timeline(self.root / "bin/prologue-us.csv")
        self.assertEqual(hashlib.sha256(packed).hexdigest(),
                         "5ee8356d7a0067239d61b95bd6dc6ab79791371d0d2635b9773e3add79d00077")
        self.assertEqual(times[-1], 1_116_122_331)
        self.assertEqual(times[-1] - times[bench.BOAT], 56_680_620)
        self.assertEqual(bench_session.MISSION_SAVE_US, 846_690_928)
        for start, end in [(0, 12538), (17119, 20343), (22708, bench.BOAT)]:
            neutral = pads[start:end]
            self.assertTrue(all(not any(p[:3]) for p in neutral))
            self.assertTrue(0 < max(abs(x) for p in neutral for x in p[3:]) <= .03)
        self.assertGreater(pads[12538][5], .03)
        self.assertTrue(0 < pads[bench.BOAT][2] < .03)
        self.assertGreater(pads[32862][2], 0)
        self.assertEqual(pads[32863][2], 0)

    def test_bad_timing_refused_before_execution(self):
        path = self.root / "bin/prologue-us.csv"
        path.write_bytes(path.read_bytes().replace(b"9285766", b"9285765", 1))
        console = io.StringIO()
        with redirect_stdout(console), mock.patch.object(bench, "execute") as game, \
                self.assertRaisesRegex(ValueError, "timeline differs"):
            self.launch()
        game.assert_not_called()
        rejection, = self.base.glob("runs/*/rejected.json")
        self.assert_archive_marker(console, rejection)

    def assert_archive_marker(self, console, report):
        lines = console.getvalue().splitlines()
        self.assertRegex(report.parent.name, r"^\d{8}T\d{6}-\d{6}Z$")
        self.assertEqual(lines[-1], f"LARP_BENCH_ARCHIVE={report.parent.name}")
        self.assertEqual(sum(line.startswith("LARP_BENCH_ARCHIVE=") for line in lines), 1)

    def test_no_archive_marker_when_archive_cannot_be_saved(self):
        self.args.check = True
        console = io.StringIO()
        with redirect_stdout(console), mock.patch.object(bench.subprocess, "run"), \
                mock.patch.object(Path, "rename", side_effect=OSError("cannot archive")), \
                self.assertRaisesRegex(OSError, "cannot archive"):
            self.launch()
        self.assertNotIn("LARP_BENCH_ARCHIVE=", console.getvalue())

    def test_interrupted_progress_keeps_archive_marker_on_its_own_line(self):
        def interrupted(*args):
            print("Prologue 20%", end="\r")
            raise ValueError("interrupted")

        console = io.StringIO()
        with redirect_stdout(console), mock.patch.object(bench, "execute", interrupted), \
                self.assertRaisesRegex(ValueError, "interrupted"):
            self.launch()
        rejection, = self.base.glob("runs/*/rejected.json")
        self.assert_archive_marker(console, rejection)
        self.assertIn(f"\nLARP_BENCH_ARCHIVE={rejection.parent.name}\n", console.getvalue())

    def test_summary_and_json_wait_for_shutdown_after_final_input(self):
        console = io.StringIO()

        @contextmanager
        def game(command, cwd, folder, env, ticks, **kwargs):
            self.simulate(command, cwd, folder, env, ticks, **kwargs)
            yield
            self.assertNotIn("PROLOGUE RESULTS", console.getvalue())
            self.assertNotIn("LARP_BENCH_ARCHIVE=", console.getvalue())
            self.assertFalse((folder / "result.json").exists())

        counters = dict.fromkeys(["cpu_process_pct", "gpu_busy_pct", "vram_local_mib",
                                  "ram_working_set_mib"], dict(mean=41, peak=57))
        metrics = dict(rendered_fps=59, frames=590, seconds=10, mean_ms=16.95, max_ms=80,
                       ge50=1, ge100=0, ge500=0, coverage_pct=99, resources=counters,
                       lows={"0.01%": dict(fps=12.5, frames=1)})
        with redirect_stdout(console), mock.patch.object(bench, "execute", game), \
                mock.patch.object(bench, "progression", return_value={"failures": []}), \
                mock.patch.object(bench, "measure", return_value=metrics):
            self.launch()
        self.assertEqual(console.getvalue().count("PROLOGUE RESULTS"), 1)
        for label in ("Average rendered FPS", "1% low", "0.1% low", "0.01% low", "12.50 FPS  (1 frame)",
                      "VRAM", "CPU", "GPU", "Game RAM", "Coverage 99.00%", "unavailable",
                      "Frame time", "Long intervals", "controller readings verified"):
            self.assertIn(label, console.getvalue())
        report, = self.base.glob("runs/*/result.json")
        self.assert_archive_marker(console, report)
        self.assertTrue(json.loads(report.read_bytes())["automatic_shutdown"])

    def test_failed_mission_never_scores_even_with_perfect_inputs(self):
        with mock.patch.object(bench, "execute", self.simulate), \
                mock.patch.object(bench, "progression", return_value={"failures": ["mission"]}), \
                mock.patch.object(bench, "measure") as score, self.assertRaisesRegex(ValueError, "mission"):
            self.launch()
        score.assert_not_called()
        report, = self.base.glob("runs/*/result.json")
        result = json.loads(report.read_bytes())
        self.assertFalse(result["comparable"])
        self.assertIsNone(result["performance"]["rendered_fps"])
        self.assertNotIn("diagnostic_metrics", result)

    def delayed_run(self, metrics, status=3):
        console = io.StringIO()
        errors = io.StringIO()
        with redirect_stdout(console), redirect_stderr(errors), \
                mock.patch.object(bench, "arguments", return_value=self.args), \
                mock.patch.object(bench, "run", partial(bench.run, root=self.root)), \
                mock.patch.object(bench, "execute", partial(self.simulate, delay_us=160_542_371)), \
                mock.patch.object(bench, "progression", return_value={"failures": []}), \
                mock.patch.object(bench, "measure", return_value=metrics):
            self.assertEqual(bench.main(), status, errors.getvalue())
        if status == 1:
            self.assertNotIn("LARP_BENCH_ARCHIVE=", console.getvalue())
            self.assertIn("cannot archive", errors.getvalue())
            return
        self.assertEqual(errors.getvalue(), "")
        report, = self.base.glob("runs/*/result.json")
        self.assert_archive_marker(console, report)
        self.assertFalse((report.parent / "rejected.json").exists())
        result = json.loads(report.read_bytes())
        self.assertFalse(result["comparable"])
        self.assertIsNone(result["performance"]["rendered_fps"])
        self.assertEqual(result["timing"]["failures"], ["progression drift before tick 20343"])
        self.assertIn("160.54 s late", result["performance"]["reason"])
        self.assertIn("NOT COMPARABLE", console.getvalue())
        return result, console.getvalue()

    def test_prison_delay_preserves_diagnostics_without_awarding_a_score(self):
        metrics = dict(rendered_fps=30.99, frames=37398, seconds=1206.689, coverage_pct=98.79,
                       mean_ms=32.266, max_ms=1372.428, ge50=418, ge100=24, ge500=1,
                       lows={"1%": dict(fps=14.19, frames=374)},
                       resources=dict.fromkeys(["cpu_process_pct", "gpu_busy_pct",
                                                "vram_local_mib", "ram_working_set_mib"]))
        result, output = self.delayed_run(metrics)
        self.assertEqual(result["diagnostic_metrics"], metrics)
        self.assertIn("Diagnostic measurements only", output)
        self.assertIn("30.99", output)

    def test_prison_delay_with_missing_coverage_has_no_diagnostic_numbers(self):
        result, output = self.delayed_run(dict(rendered_fps=None, reason="Incomplete coverage"))
        self.assertNotIn("diagnostic_metrics", result)
        self.assertIn("Incomplete coverage", output)
        self.assertNotIn("Average rendered FPS", output)

    def test_unarchived_diagnostics_are_a_runner_failure(self):
        with mock.patch.object(Path, "rename", side_effect=OSError("cannot archive")):
            self.delayed_run(dict(rendered_fps=None, reason="Incomplete coverage"), status=1)

    def test_variable_cadence_keeps_edges_and_rejects_timing_drift(self):
        raw = bench.reference(self.route)
        _, expected = bench.timeline(self.root / "bin/prologue-us.csv")
        # Repeat one tick and omit an interior analogue sample.
        indices = list(range(bench.TICKS))
        indices[12539] = 12538
        indices.insert(100, 99)
        def replay():
            (self.root / "source.csv").write_text("source_tick\n" + "".join(f"{i}\n" for i in indices))
            (self.root / "inputs.bin").write_bytes(b"LARPPAD1" + b"".join(
                raw[8 + 28*i:36 + 28*i] for i in indices))
            return bench.replay_map(self.root, raw, expected, [expected[i] for i in indices])[0]
        self.assertEqual(replay()["failures"], [])
        # A first camera turn and the two releases must remain visible even
        # though the physical controller never settles at an exact zero.
        for edge in (12538, 17119, 22708, 31299, 31330, 32863):
            original = indices.copy()
            indices[:] = [i if i != edge else i - 1 for i in original]
            with self.subTest(edge=edge), self.assertRaisesRegex(ValueError, "controller transition"):
                replay()
            indices[:] = original
        for stop in (bench.BOAT, bench.TICKS - 1):
            original = indices.copy()
            indices[:] = [i for i in indices if i < stop]
            with self.subTest(stop=stop), self.assertRaisesRegex(ValueError, "tick mapping"):
                replay()
            indices[:] = original
        # Corrupt only the source column. The elapsed time stays in range.
        bad_indices = indices[:-1] + [bench.TICKS]
        (self.root / "source.csv").write_text("source_tick\n" + "".join(f"{i}\n" for i in bad_indices))
        with self.assertRaisesRegex(ValueError, "tick mapping"):
            bench.replay_map(self.root, raw, expected, [expected[i] for i in indices])
        indices[20344] = 20342
        with self.assertRaisesRegex(ValueError, "controller transition"):
            replay()
        indices[20344] = 20343
        replay()
        late = [expected[i] + (800000 if i >= 20718 else 0) for i in indices]
        self.assertIn("LT aim duration outside tolerance", bench.replay_map(
            self.root, raw, expected, late)[0]["failures"])
        stuck = [expected[i] + (90_000_000 if i >= 20000 else 0) for i in indices]
        self.assertIn("progression drift before tick 20343", bench.replay_map(
            self.root, raw, expected, stuck)[0]["failures"])
        late_boat = [expected[i] + (800_000 if i >= 32000 else 0) for i in indices]
        self.assertIn("timing drift starting at tick 31299", bench.replay_map(
            self.root, raw, expected, late_boat)[0]["failures"])
        gap = [expected[i] + (60_000_000 if i >= bench.BOAT else 0) for i in indices]
        self.assertEqual(bench.replay_map(self.root, raw, expected, gap)[0]["failures"],
                         ["timing drift at first boat acceleration"])

    def test_late_mission_save_keeps_diagnostics_and_identifies_the_delayed_span(self):
        delay = 143_208_440
        mission = dict(version=2, elapsed_us=bench_session.MISSION_SAVE_US + 143_154_858)
        with mock.patch.object(bench, "execute", partial(self.simulate, delay_us=delay, delay_at=29315)), \
                mock.patch.object(bench, "progression", return_value=dict(failures=[], mission=mission)), \
                mock.patch.object(bench, "measure", return_value=dict(rendered_fps=30.52)), \
                mock.patch.object(bench, "summary", return_value=""), \
                self.assertRaisesRegex(bench.NonComparable, "143.21 s longer"):
            self.launch()
        report, = self.base.glob("runs/*/result.json")
        result = json.loads(report.read_bytes())
        self.assertFalse(result["comparable"])
        self.assertIsNone(result["performance"]["rendered_fps"])
        self.assertEqual(result["diagnostic_metrics"]["rendered_fps"], 30.52)
        self.assertIn("212.86 s (expected 69.70 s)", result["performance"]["reason"])
        self.assertEqual(result["timing"]["failures"], ["progression drift before tick 31298"])
        gap = result["timing"]["neutral"][1]
        self.assertEqual(gap["mission"]["actual_us"], 212_858_828)
        self.assertEqual(gap["after_mission"]["actual_us"], 212_777_768)

    def test_last_neutral_poll_counts_even_when_the_source_tick_repeats(self):
        raw = bench.reference(self.route)
        _, expected = bench.timeline(self.root / "bin/prologue-us.csv")
        last = bench.BOAT - 1
        indices = [*range(bench.BOAT), last, *range(bench.BOAT, bench.TICKS)]
        (self.root / "source.csv").write_text("source_tick\n" + "".join(f"{i}\n" for i in indices))
        end = 8 + bench.BOAT * 28
        (self.root / "inputs.bin").write_bytes(raw[:end] + raw[end - 28:])
        limit = (expected[last] - expected[22708]) // 10
        for delay in (limit, limit + 1, 143_208_440):
            times = expected[:bench.BOAT] + [t + delay for t in expected[last:]]
            timing, markers = bench.replay_map(self.root, raw, expected, times)
            self.assertEqual(markers[last], times[bench.BOAT])
            self.assertEqual(timing["failures"], [] if delay == limit else ["progression drift before tick 31298"])

    def test_old_handoff_build_is_rejected(self):
        self.exe.write_bytes(b"benchmark: replay loaded ticks=, benchmark: timing loaded, "
                             b"benchmark: handoff, benchmark: manual finished")
        with mock.patch.object(bench, "execute") as game, self.assertRaises(ValueError):
            self.launch()
        game.assert_not_called()

    def test_confirm_trace_requires_full_route_and_normal_exit(self):
        log = self.root / "play.log.err"
        proc = mock.Mock(returncode=0)
        proc.poll.return_value = 0
        log.write_text(FULL_TRACE)
        bench_session._confirm_trace(proc, self.root, bench.TICKS)
        lines = FULL_TRACE.splitlines(keepends=True)
        for marker in lines[-5:]:
            for replacement in ("", marker * 2):
                log.write_text(FULL_TRACE.replace(marker, replacement))
                with self.subTest(marker=marker, replacement=replacement), self.assertRaises(ValueError):
                    bench_session._confirm_trace(proc, self.root, bench.TICKS)
        for bad in (FULL_TRACE.replace("end of inputs", "handoff"),
                    FULL_TRACE.replace("anchor 3", "anchor 2"),
                    FULL_TRACE.replace(lines[-2] + lines[-1], lines[-1] + lines[-2]),
                    FULL_TRACE + "benchmark: failed\n"):
            log.write_text(bad)
            with self.assertRaises(ValueError):
                bench_session._confirm_trace(proc, self.root, bench.TICKS)
        log.write_text(FULL_TRACE)
        proc.returncode = proc.poll.return_value = 1
        with self.assertRaises(ValueError):
            bench_session._confirm_trace(proc, self.root, bench.TICKS)

    def test_watch_waits_for_exit_after_last_input_without_handoff_prompts(self):
        (self.root / "play.log.err").write_text(
            "benchmark: started\nbenchmark: progress ticks=30600\n"
            "benchmark: progress ticks=32400\nbenchmark: end of inputs\n")
        proc = mock.Mock()
        proc.poll.side_effect = [None, None, 0]
        console = io.StringIO()
        with mock.patch.object(bench_session.time, "sleep"), redirect_stdout(console):
            bench_session._watch(proc, self.root, bench.TICKS)
        self.assertEqual(proc.poll.call_count, 3)
        self.assertNotIn("take over", console.getvalue().lower())
        self.assertNotIn("controller ready", console.getvalue().lower())

    def test_pre_aim_scene_detects_the_delayed_run_without_triggering_on_a_flat_prompt(self):
        values = [2008, 1970, 1669, 780, 4963, 2275, 2027, 2947, 3426, 3285, 6569, 9543]
        def match(samples):
            return bench_session.scene_time([(i * 5.1, x) for i, x in enumerate(samples)])
        self.assertEqual(match(values), 680366362)
        # Twelve consecutive reports from the newly recorded approach to aiming.
        current = [2025, 1965, 1748, 795, 4472, 2640, 1967, 2638, 3661, 3292, 5945, 9390]
        self.assertEqual(match(current), 680_111_362)
        self.assertIsNone(match([2176] + values[:-1]))
        self.assertIsNone(match([4050] * 12))

    def test_pre_aim_scene_refines_a_clipped_match_without_accepting_a_new_scene(self):
        # Two overlapping reports from the same session, 5.06 s apart.
        draws = [2132, 2033, 2041, 1313, 1755, 4940, 1589, 2098, 3811, 2792, 3888, 8231, 7553]
        samples = [(i * 5.06, x) for i, x in enumerate(draws)]
        first = bench_session.scene_time(samples[:-1])
        second = bench_session.scene_time(samples[1:])
        self.assertEqual(first, 676_541_362)
        self.assertLess(abs(second - first - 5_060_000), 50_000)
        # A match one full window early must still pass the original screen filter.
        early = [2169, 2046, 2037, 1757, 772, 4631, 2514, 1988, 2769, 3544, 3242, 6134]
        self.assertIsNone(bench_session.scene_time([(i * 5.1, x) for i, x in enumerate(early)]))

    def test_anchors_require_ordered_commit_and_acknowledgement(self):
        anchors = bench_session._Anchors(self.root)
        saves = self.root / "data/title/saves/user/game"
        player = saves / "Player~abc/v4"
        player.mkdir(parents=True)
        (player / "manifest").write_bytes(b"fixture")
        path = saves / "SARC0015~abc/v1.new"
        path.mkdir(parents=True)
        (path / "manifest").write_bytes(b"fixture")
        anchors.scan(1)
        self.assertEqual(anchors.sent, 0)
        path.rename(path.with_name("v1"))
        stamp = (path.with_name("v1") / "manifest").stat().st_mtime_ns
        with mock.patch.object(bench_session.time, "time_ns", return_value=stamp):
            anchors.scan(2)
        self.assertEqual(anchors.sent, 1)
        self.assertEqual((self.root / "anchor").read_text(), "1 325475749")
        with self.assertRaisesRegex(ValueError, "sequence"):
            anchors.observe("benchmark: anchor 2 source_us=123")
        anchors.observe("benchmark: anchor 1 source_us=325475749")
        self.assertEqual(anchors.accepted, 1)

    def test_check_does_not_execute(self):
        self.args.check = True
        console = io.StringIO()
        with redirect_stdout(console), mock.patch.object(bench.subprocess, "run") as process:
            self.launch()
            self.assertNotIn("--execute", process.call_args.args[0])
        cmd = process.call_args.args[0]
        self.assertEqual(cmd[cmd.index("--graphics-cache-from") + 1], str(self.root))
        self.assertNotIn("LARP_PIPELINE_CACHE_DIR", process.call_args.kwargs["env"])
        self.assertEqual(process.call_args.kwargs["env"]["LARP_DISPLAY_MODE"], "borderless")
        self.assertEqual(process.call_args.kwargs["env"]["LARP_BORDERLESS_EXACT"], "1")
        self.assertEqual(Path(process.call_args.kwargs["env"]["LARP_CACHE_DIR"]), self.base / "cache")
        self.assertFalse(list(self.base.rglob("result.json")))
        log, = self.base.glob("runs/*/check.log")
        self.assert_archive_marker(console, log)
        self.assertIn("Setup verified without starting the game.", console.getvalue())

    def test_interrupted_replay_archived_before_fresh_start(self):
        active = self.base / "active"
        active.mkdir(parents=True)
        (active / "mode.txt").write_bytes(b"replay")
        (active / "save").write_bytes(b"previous")
        self.args.check = True
        with mock.patch.object(bench.subprocess, "run") as process:
            self.launch()
            self.assertEqual(process.call_args.kwargs["env"]["LARP_BENCH_DIR"], str(active))
        old, = (self.base / "runs").glob("*-interrupted")
        self.assertEqual((old / "save").read_bytes(), b"previous")
        self.assertFalse(active.exists())

    def test_reject_modified_assets_unsupported_build_and_missing_route(self):
        with mock.patch.object(bench, "execute") as game:
            for path in (self.exe, self.root / "game_scarlett_master.exe",
                         self.root / "bin/benchmark.ini", self.route):
                original = path.read_bytes()
                path.write_bytes(b"bad")
                with self.subTest(path=path), self.assertRaises(ValueError):
                    self.launch()
                path.write_bytes(original)
            self.route.write_bytes(original.replace(b"12538,", b"12537,", 1))
            with self.assertRaisesRegex(ValueError, "differs"):
                self.launch()
            self.route.unlink()
            with self.assertRaises(FileNotFoundError):
                self.launch()
            game.assert_not_called()

    def test_controller_mismatch_never_produces_a_score(self):
        def mismatch(*args, **kwargs):
            session = self.simulate(*args, **kwargs)
            with (args[2] / "inputs.bin").open("r+b") as out:
                out.seek(8)
                out.write(b"\x04")
            return session
        with mock.patch.object(bench, "execute", mismatch), self.assertRaisesRegex(ValueError, "Input mismatch"):
            self.launch()
        self.assertFalse(list(self.base.rglob("result.json")))

    def test_concurrent_launch_is_rejected(self):
        with bench.capture_lock(self.base), self.assertRaisesRegex(ValueError, "already running"):
            self.launch()
        with mock.patch.object(bench, "game_running", return_value=True), self.assertRaisesRegex(ValueError, "still running"):
            self.launch()

    def test_reject_corruption_or_mismatched_timestamps(self):
        for name, value in (("inputs.bin", b"LARPPAD1"),
                            ("inputs.bin", b"LARPPAD1" + struct.pack("<I6f", 1, float("nan"), 0, 0, 0, 0, 0)*3),
                            ("frames.csv", b"tick,elapsed_us,frame\n0,0,0\n"),
                            ("play.log.err", b"benchmark: complete ticks=2")):
            write_capture(self.root)
            (self.root / name).write_bytes(value)
            with self.subTest(name=name), self.assertRaises(ValueError):
                bench.validate_inputs(self.root)

    def test_wait_for_preload_and_watch_native_progress_without_f8(self):
        log = self.root / "play.log.err"
        log.write_text("benchmark: replay loaded ticks=32966\nbenchmark: ready\n"
                       "pipelines: the title gets its input\n")
        proc = mock.Mock(pid=123)
        proc.poll.side_effect = [None, None, None, None, 0]
        events = iter([b"", b"benchmark: started\n", b"benchmark: progress ticks=600\n", b""])

        def advance(_):
            with log.open("ab") as out:
                out.write(next(events))

        with mock.patch.object(bench_session.time, "monotonic", side_effect=[0, 2, 5, 6, 800]), \
                mock.patch.object(bench_session.time, "sleep", advance):
            bench_session._watch(proc, self.root, 32966)
        self.assertTrue((self.root / "go").exists())
        self.assertFalse((self.root / "stop").exists())

    def test_missing_replay_marker_prevents_menu_auto_start(self):
        (self.root / "play.log.err").write_text("benchmark: ready\npipelines: the title gets its input\n")
        with mock.patch.object(bench_session.time, "monotonic", side_effect=[0, 2, 5]), \
                mock.patch.object(bench_session.time, "sleep"), self.assertRaisesRegex(ValueError, "loading"):
            bench_session._watch(mock.Mock(**{"poll.return_value": None}), self.root, 32966)
        self.assertFalse((self.root / "go").exists())

    def test_legal_menu_and_following_pages_are_navigated_before_tick_zero_only(self):
        log = self.root / "play.log.err"
        log.write_text("benchmark: replay loaded ticks=32966\nbenchmark: ready\n"
                       "pipelines: the title gets its input\n")
        # Host reports from the blocked run, then a different menu and gameplay.
        events = [None, 13, 23, 32, 38, 38, 38, 38, "benchmark: menu 1 confirm",
                  45, 51, 51, "benchmark: menu 2 confirm", "benchmark: started", 38, 38]
        command = self.root / "menu-next"
        seen = []
        proc = mock.Mock()
        proc.poll.side_effect = [None] * (len(events) + 1) + [0]

        def feed(_):
            if command.exists():
                seen.append(command.read_text())
            if events:
                event = events.pop(0)
                if isinstance(event, int):
                    event = f"INFO larp_gpu::host: 60.0 fps, ... {event} draws/frame; dropped per frame: 0"
                if event:
                    with log.open("a") as out:
                        out.write(event + "\n")

        with mock.patch.object(bench_session.time, "monotonic", side_effect=range(0, 100, 5)), \
                mock.patch.object(bench_session.time, "sleep", feed):
            bench_session._watch(proc, self.root, 32966)
        self.assertEqual(seen, ["1 2"] * 6 + ["2 1"] * 5)
        self.assertFalse((self.root / "menu-next.tmp").exists())

    def test_menu_filters_loading_reports_and_limits_attempts(self):
        menu = bench_session._Menu(self.root)
        command = self.root / "menu-next"

        def report(n, t):
            menu.observe(f"INFO larp_gpu::host: 60 fps, {n} draws/frame;", t)

        for i, n in enumerate([1, 1, 11, 11, 38, 2000, 2000, 38, 38]):
            report(n, i)
        self.assertFalse(command.exists())
        for i in range(1, 18):
            report(38, i * 15)
            report(38, i * 15 + 5)
            menu.observe(f"benchmark: menu {i} confirm", i * 15 + 7)
        self.assertEqual(command.read_text(), "16 1")

    def test_stable_earlier_page_cannot_consume_legal_menu_navigation(self):
        menu = bench_session._Menu(self.root)
        command = self.root / "menu-next"
        for i, n in enumerate([23, 23, 36, 37, 32, 38]):
            menu.observe(f"INFO larp_gpu::host: 60 fps, {n} draws/frame;", i * 5)
            self.assertFalse(command.exists())
        menu.observe("INFO larp_gpu::host: 60 fps, 38 draws/frame;", 30)
        self.assertEqual(command.read_text(), "1 2")
