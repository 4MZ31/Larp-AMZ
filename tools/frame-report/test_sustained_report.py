from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import sustained_report as report


def series(values, first=1):
    return {i: (duration, (i-1)//8, None) for i, duration in enumerate(values, first)}


class Sustained(unittest.TestCase):
    def test_isolated_loads_short_bursts_and_exact_threshold_are_not_sustained(self):
        for values in ([2_500_000], [500_000]*9, [110_000]*10, [100_000]*100,
                       [200_000, 10_000]*100, [220_000]*7 + [80_000]*2 + [220_000]*7):
            self.assertEqual(list(report.episodes(values)), [])

    def test_single_recovery_bridges_two_runs_only_and_context_is_clipped(self):
        # Historical pattern: 34 slow intervals, one short interval inside,
        # then recovery. The 36-frame measurement is independent of detection.
        values = [20_000, 240_000, 240_000, 61_264] + [210_000]*32 + [81_600, 20_000]
        result, rows = report.analyze(series(values))
        self.assertEqual((result["slowest_36"]["first"], result["slowest_36"]["last"]), (2, 37))
        episode, = result["episodes"]
        self.assertEqual((episode["during"]["gt100"], episode["during"]["frames"]), (34, 35))
        self.assertEqual((episode["before"]["frames"], episode["after"]["frames"]), (1, 2))
        self.assertEqual((rows[0]["offset_us"], rows[1]["offset_us"]), (-20000, 0))

    def test_holes_break_episodes_windows_and_context(self):
        data = series([300000]*8) | series([300000]*8, 10)
        result, rows = report.analyze(data)
        self.assertEqual(rows, [])
        self.assertIsNone(result["slowest_36"])
        self.assertIsNone(result["slowest_30s"])
        result, rows = report.analyze(data | series([200000]*10, 20))
        self.assertEqual(len(rows), 10)
        self.assertIsNone(result["episodes"][0]["before"])
        self.assertIsNone(result["episodes"][0]["after"])

    def test_full_thirty_seconds_and_two_distinct_episodes(self):
        data = series([250_000]*120 + [50_000]*500 + [200_000]*80)
        result, rows = report.analyze(data)
        self.assertEqual(result["slowest_30s"], dict(first_interval=1, frames=120, fps=4.0))
        self.assertEqual(len(result["episodes"]), 2)
        self.assertEqual(result["episodes"][0]["after"]["seconds"], 10)
        self.assertEqual(result["episodes"][1]["before"]["seconds"], 10)
        self.assertEqual(rows[-1]["episode"], 2)

    def test_invalid_run_stays_diagnostic_and_archive_is_read_only(self):
        run = SimpleNamespace(report=dict(build_sha256="hash", comparable=False,
                              performance=dict(rendered_fps=None)), trace={}, data=series([200_000]*10),
                              frames=[1, 4], sources=[12, 14])
        with TemporaryDirectory() as tmp, patch.object(report.replay, "read", return_value=run):
            archive, output = Path(tmp) / "run", Path(tmp) / "out"
            archive.mkdir()
            with self.assertRaises(ValueError):
                report.export(archive, archive / "new")
            result = report.export(archive, output)
            self.assertFalse(result["comparable"])
            self.assertIsNone(result["official_fps"])
            self.assertEqual(result["episodes"][0]["during"]["rendered_fps"], 5.0)
            rows = list(report.replay.rows(output / "timeline.csv"))
            self.assertEqual([x["source_at_token"] for x in rows[:4]], ["12", "12", "12", "14"])
            with self.assertRaises(FileExistsError):
                report.export(archive, output)
            self.assertFalse(list(archive.iterdir()))


if __name__ == "__main__":
    unittest.main()
