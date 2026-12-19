"""Private capture workflow tests, with no controller or game process."""
import json
import os
from pathlib import Path
import shutil
import struct
import tempfile
import unittest
from unittest import mock

import record_prologue as recorder

bench = recorder.bench


class RecordingTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.work = self.root / "work"
        self.work.mkdir()
        self.source = self.root / "session"
        saves = self.source / "saves/player/service"
        self.player = saves / "Player~0123456789abcdef/v4"
        self.settings = saves / "SettingsProfileSettings~0123456789abcdef/v1"
        for folder in (self.player, self.settings, saves / "SARC0015~0123456789abcdef/v2"):
            folder.mkdir(parents=True)
            for name in ("0", "1", "manifest"):
                (folder / name).write_bytes(b"fixture")
        self.files = recorder.profile_files(self.source)
        self.ini = Path(bench.__file__).with_name("benchmark.ini").read_bytes().replace(b"\r\n", b"\n")

    def test_only_allowlisted_files_are_copied_and_isolated(self):
        recorder.prepare(self.source, self.work, self.ini, self.files)
        copied = self.work / "data" / bench.TITLE
        self.assertEqual(len(bench.snapshot(copied)), 7)
        self.assertFalse(list(copied.rglob("SARC*")))
        (copied / self.player.relative_to(self.source) / "0").write_bytes(b"changed")
        self.assertEqual(recorder.profile_files(self.source), self.files)
        with self.assertRaises(FileExistsError):
            recorder.prepare(self.source, self.work, self.ini, self.files)

    def test_replay_uses_only_an_intact_local_profile(self):
        base = self.root / "benchmarks"
        base.mkdir()
        fresh = self.root / "fresh"
        fresh.mkdir()
        self.assertFalse(bench.prepare_start(fresh, base, self.ini))
        self.assertFalse((fresh / "configured").exists())
        self.assertEqual(bench.snapshot(fresh / "data" / bench.TITLE), {"settings.ini": bench.SETTINGS_SHA256})
        profile = base / "startup-profile"
        seed = profile / "data" / bench.TITLE
        for folder in (self.player, self.settings):
            shutil.copytree(folder, seed / folder.relative_to(self.source))
        bench.save(profile / "profile.sha256.json", self.files)
        self.assertTrue(bench.prepare_start(self.work, base, self.ini))
        self.assertTrue((self.work / "configured").is_file())
        copied = self.work / "data" / bench.TITLE
        self.assertEqual(bench.snapshot(copied), {**self.files, "settings.ini": bench.SETTINGS_SHA256})
        relative = self.player.relative_to(self.source) / "0"
        (copied / relative).write_bytes(b"changed by game")
        self.assertEqual(bench.snapshot(seed), self.files)
        (seed / relative).write_bytes(b"corrupted")
        invalid = self.root / "invalid"
        invalid.mkdir()
        with self.assertRaises(ValueError):
            bench.prepare_start(invalid, base, self.ini)
        self.assertFalse((invalid / "configured").exists())

    def test_incomplete_or_changed_start_is_rejected(self):
        (self.settings / "0").write_bytes(b"unexpected")
        with self.assertRaisesRegex(ValueError, "changed"):
            recorder.prepare(self.source, self.work, self.ini, self.files)
        (self.player / "manifest").unlink()
        with self.assertRaisesRegex(ValueError, "Player"):
            recorder.profile_files(self.source)
        self.assertFalse((self.work / "data").exists())

    def test_check_cannot_launch_or_arm_the_recorder(self):
        root = self.root
        bank = root / "bank"
        name = "20260101T000000-000000Z"
        shutil.copytree(self.source, bank / "sessions" / name / "data" / bench.TITLE)
        (root / "bin").mkdir()
        (root / "bin/benchmark.ini").write_bytes(self.ini)
        exe = root / "bin/larp.exe"
        exe.write_bytes(b"fixture")
        (root / "game-dir.txt").write_text(str(root), encoding="utf-8")
        (root / "game_scarlett_master.exe").write_bytes(b"fixture")
        bench.save(bank / "recording-setup.json",
                   dict(session=name, build=bench.sha(exe), profile=self.files))
        with mock.patch.object(bench, "game_running", return_value=False), \
                mock.patch.object(bench, "TITLE_SHA256", bench.sha(exe)), \
                mock.patch.object(recorder, "verify_original"), \
                mock.patch.dict(os.environ, LARP_INPUT_SCRIPT="ignored", LARP_BENCH_DIR="ignored"), \
                mock.patch.object(recorder.subprocess, "run") as run:
            recorder.run(root, bank, check=True)
        args, kwargs = run.call_args
        self.assertNotIn("--execute", args[0])
        self.assertEqual(args[0][-2:], ["--graphics-cache-from", str(root)])
        self.assertNotIn("LARP_INPUT_SCRIPT", kwargs["env"])
        self.assertNotIn("LARP_BENCH_DIR", kwargs["env"])
        self.assertFalse(list(bank.rglob("mode.txt")))
        self.assertFalse((bank / "takes").exists())

    def test_damaged_original_or_backup_blocks_setup(self):
        original = self.root / "reference"
        original.mkdir()
        for name in ("inputs.bin", "frames.csv", "route.json", "settings.ini"):
            (original / name).write_bytes(b"fixture")
        seal = bench.snapshot(original)
        bench.save(self.root / "reference.sha256.json", seal)
        shutil.copytree(original, self.root / "backup")
        self.assertNotEqual(recorder.ORIGINAL_INPUTS_SHA256, bench.INPUTS_SHA256)
        with mock.patch.object(recorder, "ORIGINAL_INPUTS_SHA256", seal["inputs.bin"]):
            recorder.verify_original(self.root)
            (self.root / "backup/inputs.bin").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "backup"):
                recorder.verify_original(self.root)

    def test_no_menu_navigation_and_stop_only_after_start(self):
        log = self.work / "play.log.err"
        log.write_text("benchmark: ready\npipelines: the title gets its input\n")
        proc = mock.Mock(pid=123)
        proc.poll.side_effect = [None, None, None, None, 0]
        events = iter(["", "2026-01-01T00:00:00Z INFO benchmark: started\n", "", ""])

        def step(_):
            with log.open("a") as out:
                out.write(next(events))

        with mock.patch.object(recorder.time, "monotonic", side_effect=[0, 5, 8, 9, 10]), \
                mock.patch.object(recorder.time, "sleep", step), \
                mock.patch.object(recorder, "first_checkpoint", return_value=321_000_123) as first, \
                mock.patch.object(recorder, "stop_pressed", return_value=True) as stop:
            self.assertEqual(recorder.watch(proc, self.work), 321_000_123)
        first.assert_called_once_with(self.work, 1767225600000000)
        stop.assert_called_once_with(123)
        self.assertTrue((self.work / "go").exists())
        self.assertTrue((self.work / "stop").exists())
        self.assertFalse((self.work / "menu-next").exists())

    def test_separate_verified_copies_and_no_overwrite(self):
        (self.work / "settings.ini").write_bytes(self.ini)
        (self.work / "inputs.bin").write_bytes(b"LARPPAD1" + struct.pack("<I6f", 0, *([0.] * 6)) * 3)
        (self.work / "frames.csv").write_text("tick,elapsed_us,frame\n0,0,1\n1,100,2\n2,200,3\n")
        (self.work / "play.log.err").write_text("benchmark: complete ticks=3\n")
        checkpoint = 100
        with self.assertRaisesRegex(ValueError, "checkpoint"):
            recorder.keep_take(self.work, "fixture", None)
        recorder.keep_take(self.work, "fixture", checkpoint)
        seal = json.loads((self.work / "recording.sha256.json").read_text())
        self.assertEqual(set(seal), {"inputs.bin", "frames.csv", "route.json", "settings.ini"})
        self.assertEqual(bench.snapshot(self.work / "recording"), seal)
        self.assertEqual(bench.snapshot(self.work / "backup"), seal)
        route = json.loads((self.work / "recording/route.json").read_text())
        self.assertEqual(route["first_mission_us"], checkpoint)
        with self.assertRaises(FileExistsError):
            recorder.keep_take(self.work, "fixture", checkpoint)
        self.assertEqual(bench.snapshot(self.work / "backup"), seal)

    def test_seed_and_initial_commit_cannot_trigger_sync_or_confirm_progress(self):
        recorder.prepare(self.source, self.work, self.ini, self.files)
        player = self.work / "data" / bench.TITLE / self.player.parent.relative_to(self.source)
        (self.work / "play.log.err").write_text(
            "2026-01-01T00:00:00Z INFO benchmark: started\n"
            "2026-01-01T00:20:00Z INFO benchmark: end of inputs\n")
        start = 1767225600
        mission = player.parent / "SARC0015~0123456789abcdef"
        anchors = recorder.session._Anchors(self.work, first_mission_us=320_123_456)
        times = {1: 1, 12538: 411_000_000, 22708: 780_000_000, 31298: 1_000_000_000}

        def commit(folder, version, stamp):
            manifest = folder / version / "manifest"
            manifest.parent.mkdir(parents=True, exist_ok=True)
            manifest.write_bytes(b"fixture")
            os.utime(manifest, (stamp, stamp))

        def progress():
            return bench.progression(self.work, bench.TITLE, times, configured=True)

        commit(player, "v4", start + 320)
        commit(player, "v5", start + 320)
        commit(mission, "v1.new", start + 320)
        with mock.patch.object(recorder.time, "time_ns", return_value=(start + 320) * 10**9 + 500_000):
            anchors.scan(1)
            self.assertEqual(anchors.sent, 0)
            self.assertIsNone(recorder.first_checkpoint(self.work, start * 10**6))
            self.assertEqual(len(progress()["failures"]), 2)
            commit(mission, "v1", start - 1)
            anchors.scan(2)
            self.assertEqual(anchors.sent, 0)
            self.assertIsNone(recorder.first_checkpoint(self.work, start * 10**6))
            commit(mission, "v1", start + 320)
            self.assertEqual(recorder.first_checkpoint(self.work, start * 10**6), 320_000_000)
            anchors.scan(3)
            self.assertEqual((self.work / "anchor").read_text(), "1 320123956")
            self.assertNotIn("first_mission", progress())
            anchors.observe("benchmark: anchor 1 source_us=320123956")
            (mission / "v1").rename(mission / "v2")
            commit(mission, "v2", start + 840)
            self.assertEqual(progress()["first_mission"], {"version": 1, "elapsed_us": 320_000_000})
            self.assertEqual(progress()["failures"], [])
