"""Verify the shipped prologue without a game, a controller or a GPU."""
import argparse
from contextlib import contextmanager, nullcontext, redirect_stdout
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
                             b"benchmark: handoff, benchmark: manual finished")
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

    def simulate(self, command, cwd, folder, env, ticks):
        self.assertIn("--execute", command)
        self.assertEqual(cwd, self.root)
        self.assertNotIn("LARP_TRAINER", env)
        self.assertNotIn("LARP_INPUT_SCRIPT", env)
        self.assertEqual(env["LARP_FRAME_RATE"], "60")
        self.assertNotIn("LARP_DUALSENSE", env)
        self.assertEqual(Path(env["LARP_PIPELINE_CACHE_DIR"]), self.base / "cache/pipelines")
        data = Path(env["LARP_DATA_DIR"]) / bench.TITLE
        self.assertEqual(data, folder / "data" / bench.TITLE)
        self.assertEqual(bench.snapshot(data), {"settings.ini": bench.SETTINGS_SHA256})
        self.assertEqual((folder / "mode.txt").read_bytes(), b"replay")
        (data / "saves").mkdir()
        (data / "saves/new").write_bytes(b"autosave")
        self.assertEqual(ticks, 36842)
        self.assertEqual(bench.sha(folder / "replay.bin"),
                         "989c69996b7ebdd6c759edab8dcb8e4f7f61e7739bc12d3881345100d8df846d")
        self.assertEqual(bench.HANDOFF, 31305)
        ticks = bench.HANDOFF
        (folder / "inputs.bin").write_bytes((folder / "replay.bin").read_bytes()[:8 + ticks * 28])
        self.assertEqual(bench.sha(folder / "timeline.bin"), bench.TIMING_SHA256)
        _, times = bench.timeline(self.root / "bin/prologue-us.csv")
        with (folder / "frames.csv").open("w") as out, (folder / "source.csv").open("w") as source:
            out.write("tick,elapsed_us,frame\n")
            source.write("source_tick\n")
            for i in range(ticks):
                out.write(f"{i},{times[i]},{12 + i // 2}\n")
                source.write(f"{i}\n")
        (folder / "play.log.err").write_text(f"benchmark: complete ticks={ticks}\n")
        return nullcontext()

    def test_multiple_builds_use_the_original_inputs_and_new_empty_profiles(self):
        before = bench.snapshot(self.data)
        with mock.patch.dict(os.environ, {"LARP_TRAINER": "1", "LARP_INPUT_SCRIPT": "bad",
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
            self.assertEqual((r["version"], r["scope"]), (3, "prologue_before_boat"))
            self.assertEqual((r["source_ticks"], r["automated_source_ticks"], r["ticks"]),
                             (36842, 31305, 31305))
            self.assertEqual(r["timing"]["omitted"], 0)
            self.assertEqual(r["manual_duration_us"], 184879948)
            self.assertEqual(len(r["timing"]["phases"]), 2)
        self.assertEqual(bench.snapshot(self.data), before)
        self.assertTrue(all(r["comparable"] and r["timing"]["lt_us"] == 10515794 for r in reports))

    def test_bad_timing_refused_before_execution(self):
        path = self.root / "bin/prologue-us.csv"
        path.write_bytes(path.read_bytes().replace(b"8969038", b"8969037", 1))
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

    def test_summary_and_json_wait_for_shutdown_after_handoff(self):
        console = io.StringIO()

        @contextmanager
        def game(command, cwd, folder, env, ticks):
            self.simulate(command, cwd, folder, env, ticks)
            yield
            self.assertNotIn("PROLOGUE RESULTS", console.getvalue())
            self.assertNotIn("LARP_BENCH_ARCHIVE=", console.getvalue())
            self.assertFalse((folder / "result.json").exists())
            with (folder / "play.log.err").open("a") as log:
                log.write("benchmark: manual finished\ntitle: ending (suspended)\n")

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
        self.assertFalse(json.loads(report.read_bytes())["comparable"])

    def test_variable_cadence_keeps_edges_and_rejects_timing_drift(self):
        raw = bench.reference(self.route)
        _, expected = bench.timeline(self.root / "bin/prologue-us.csv")
        # Repeat one tick and omit an interior analogue sample.
        indices = list(range(bench.HANDOFF))
        indices[12588] = 12587
        indices.insert(100, 99)
        def replay():
            (self.root / "source.csv").write_text("source_tick\n" + "".join(f"{i}\n" for i in indices))
            (self.root / "inputs.bin").write_bytes(b"LARPPAD1" + b"".join(
                raw[8 + 28*i:36 + 28*i] for i in indices))
            return bench.replay_map(self.root, raw, expected, [expected[i] for i in indices])[0]
        self.assertEqual(replay()["failures"], [])
        indices.append(bench.HANDOFF)
        with self.assertRaisesRegex(ValueError, "tick mapping"):
            replay()
        indices.pop()
        indices[20316] = 20314
        with self.assertRaisesRegex(ValueError, "controller transition"):
            replay()
        indices[20316] = 20315
        replay()
        late = [expected[i] + (800000 if i >= 20589 else 0) for i in indices]
        self.assertIn("LT aim duration outside tolerance", bench.replay_map(
            self.root, raw, expected, late)[0]["failures"])
        stuck = [expected[i] + (90_000_000 if i >= 20000 else 0) for i in indices]
        self.assertIn("progression drift before tick 20315", bench.replay_map(
            self.root, raw, expected, stuck)[0]["failures"])

    def test_old_automatic_shutdown_build_is_rejected(self):
        self.exe.write_bytes(b"benchmark: replay loaded ticks=, benchmark: timing loaded")
        with mock.patch.object(bench, "execute") as game, self.assertRaisesRegex(ValueError, "boat"):
            self.launch()
        game.assert_not_called()

    def test_live_handoff_leaves_shutdown_to_game_even_on_scoring_error(self):
        log = self.root / "play.log.err"
        proc = mock.Mock()
        proc.poll.return_value = None
        trace = ("benchmark: replay loaded ticks=36842\nbenchmark: timing loaded\n"
                 "benchmark: started\nbenchmark: anchor 1 source_us=1\n"
                 "benchmark: anchor 2 source_us=2\nbenchmark: anchor 3 source_us=3\n"
                 "benchmark: handoff\n")

        def watch(*_):
            log.write_text(trace)
            return True

        def flush(_):
            log.write_text(trace + "benchmark: complete ticks=31000\n")

        with mock.patch.object(bench_session.subprocess, "Popen", return_value=proc), \
                mock.patch.object(bench_session, "_watch", watch), \
                mock.patch.object(bench_session.time, "sleep", flush), \
                mock.patch.object(bench_session, "close_game") as close:
            with self.assertRaisesRegex(ValueError, "scoring"):
                with bench_session.execute([], self.root, self.root, {}, 36842):
                    proc.wait.assert_not_called()
                    raise ValueError("scoring")
        proc.wait.assert_called_once_with()
        proc.kill.assert_not_called()
        close.assert_not_called()

    def test_watch_returns_at_handoff_without_waiting_for_exit(self):
        (self.root / "play.log.err").write_text("benchmark: started\nbenchmark: handoff\n")
        proc = mock.Mock()
        proc.poll.side_effect = [None, 0]
        self.assertTrue(bench_session._watch(proc, self.root, bench.TICKS))
        proc.poll.assert_called_once()

    def test_pre_aim_scene_detects_the_delayed_run_without_triggering_on_a_flat_prompt(self):
        values = [2008, 1970, 1669, 780, 4963, 2275, 2027, 2947, 3426, 3285, 6569, 9543]
        def match(samples):
            return bench_session.scene_time([(i * 5.1, x) for i, x in enumerate(samples)])
        self.assertEqual(match(values), 676114755)
        self.assertIsNone(match([2176] + values[:-1]))
        self.assertIsNone(match([4050] * 12))

    def test_anchors_require_ordered_commit_and_acknowledgement(self):
        anchors = bench_session._Anchors(self.root)
        path = self.root / "data/title/saves/user/game/Player~abc/v4.new"
        path.mkdir(parents=True)
        (path / "manifest").write_bytes(b"fixture")
        anchors.scan(1)
        self.assertEqual(anchors.sent, 0)
        path.rename(path.with_name("v4"))
        anchors.scan(2)
        self.assertEqual(anchors.sent, 1)
        with self.assertRaisesRegex(ValueError, "sequence"):
            anchors.observe("benchmark: anchor 2 source_us=123")
        anchors.observe("benchmark: anchor 1 source_us=324229536")
        self.assertEqual(anchors.accepted, 1)

    def test_check_does_not_execute(self):
        self.args.check = True
        console = io.StringIO()
        with redirect_stdout(console), mock.patch.object(bench.subprocess, "run") as process:
            self.launch()
            self.assertNotIn("--execute", process.call_args.args[0])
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
            self.route.write_bytes(original.replace(b"12587,", b"12586,", 1))
            with self.assertRaisesRegex(ValueError, "differs"):
                self.launch()
            self.route.unlink()
            with self.assertRaises(FileNotFoundError):
                self.launch()
            game.assert_not_called()

    def test_controller_mismatch_never_produces_a_score(self):
        def mismatch(*args):
            session = self.simulate(*args)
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
        log.write_text("benchmark: replay loaded ticks=36842\nbenchmark: ready\n"
                       "pipelines: the title gets its input\n")
        proc = mock.Mock(pid=123)
        proc.poll.side_effect = [None, None, None, None, 0]
        events = iter([b"", b"benchmark: started\n", b"benchmark: progress ticks=600\n", b""])

        def advance(_):
            with log.open("ab") as out:
                out.write(next(events))

        with mock.patch.object(bench_session.time, "monotonic", side_effect=[0, 2, 5, 6, 800]), \
                mock.patch.object(bench_session.time, "sleep", advance):
            bench_session._watch(proc, self.root, 36842)
        self.assertTrue((self.root / "go").exists())
        self.assertFalse((self.root / "stop").exists())

    def test_missing_replay_marker_prevents_menu_auto_start(self):
        (self.root / "play.log.err").write_text("benchmark: ready\npipelines: the title gets its input\n")
        with mock.patch.object(bench_session.time, "monotonic", side_effect=[0, 2, 5]), \
                mock.patch.object(bench_session.time, "sleep"), self.assertRaisesRegex(ValueError, "loading"):
            bench_session._watch(mock.Mock(**{"poll.return_value": None}), self.root, 36842)
        self.assertFalse((self.root / "go").exists())

    def test_legal_menu_and_following_pages_are_navigated_before_tick_zero_only(self):
        log = self.root / "play.log.err"
        log.write_text("benchmark: replay loaded ticks=36842\nbenchmark: ready\n"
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
            bench_session._watch(proc, self.root, 36842)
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
