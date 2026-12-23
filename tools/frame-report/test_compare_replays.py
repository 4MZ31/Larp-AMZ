from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

import compare_replays as replay


def result():
    startup = dict(shaders=dict(total=100, reused=100), pipelines=dict(total=20, reused=20))
    return dict.fromkeys(replay.PROFILE, "same") | dict(
        comparable=True, cache_reuse=dict(startup=startup, replay=dict(shaders=dict(total=0))),
        build_sha256="build", performance=dict(rendered_fps=30.0), progression={})


class Comparisons(unittest.TestCase):
    def test_hash_or_profile_mismatch_blocks_score_comparison(self):
        for key in replay.PROFILE:
            with self.subTest(key=key):
                self.assertIn(key, replay.blockers(result(), result() | {key: "changed"}))
        self.assertEqual(replay.blockers(result(), result() | {"build_sha256": "new"}), [])

    def test_incomplete_or_different_cache_blocks_comparison(self):
        for field in ("replay", "startup"):
            candidate = result()
            candidate["cache_reuse"][field]["shaders"]["total"] += 1
            self.assertEqual(replay.blockers(result(), candidate), ["cache_b"])

    def test_camera_distinguishes_rotation_and_translation(self):
        self.assertEqual(replay.angle((1, 0, 0), (1, 0, 0)), 0)
        self.assertEqual(replay.angle((0, 0, 1), (0, 0, -1)), 180)
        row = dict(max_gap_ms=40, missing=0, frames=10, draws_per_frame=50, dispatches_per_frame=100)
        self.assertEqual(replay.classify(row, row, .90, 0, 0), [])
        for distance, angle in ((0, 150), (37, 0)):
            self.assertEqual(replay.classify(row, row, .90, distance, angle), ["camera_divergence"])
        self.assertEqual(replay.classify(row, row, 0, None, None), ["sparse_views"])
        self.assertEqual(replay.classify(row, row | {"max_gap_ms": 7101}, .9, 0, 0), ["sparse_views"])
        self.assertEqual(replay.classify(row, row | {"missing": 1}, 1, 0, 0), ["frame_gap"])
        self.assertEqual(replay.classify(row, row | {"draws_per_frame": 100}, 1, 0, 0),
                         ["draws_per_frame"])

    def test_repeated_commands_keep_first_view_and_do_not_fill_holes(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "views.csv"
            self.assertEqual(replay.views(path.parent, [], []), {})
            header = "tick,age_us,x,y,z,forward_x,forward_y,forward_z\n"
            path.write_text(header + "0,0,1,2,3,0,0,2\n1,0,4,0,0,1,0,0\n2,10,5,0,0,1,0,0\n")
            poses = replay.views(path.parent, [11, 11, 13], [0, 12, 24])
            self.assertEqual(poses, {11: (0, (1, 2, 3), (0, 0, 1)), 13: (14, (5, 0, 0), (1, 0, 0))})
            for bad in ("0,0,0,0,0,0,0,0", "0,0,nan,0,0,1,0,0", "0,150001,1,0,0,0,0,1"):
                path.write_text(header + bad + "\n")
                with self.assertRaises(ValueError):
                    replay.views(path.parent, [0], [1])

    def test_load_requires_paired_frames(self):
        r = dict(bands=dict(lt50=dict(paired=4, samples=4, draws=20, dispatches=4)))
        self.assertEqual(replay.workload(r, 4), (5, 1))
        self.assertIsNone(replay.workload(r, 5))
        r["bands"]["lt50"]["paired"] = 3
        self.assertIsNone(replay.workload(r, 4))

    def test_optional_incidents_separate_preplay_loss_and_truncation(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "incidents.csv"
            self.assertEqual(replay.incidents(path.parent), ({}, {"status": "absent", "required": False}))
            data = ("us,frame,source,phase,submission,queue,tid,event,a,b,c,d,e,f,trigger\n"
                    "10,0,0,0,0,255,1,frame,510000,0,0,0,0,0,frame500\n"
                    "12,7,9,1,0,255,1,frame,110000,0,0,0,0,0,frame100\n"
                    "13,7,9,1,0,255,1,activation,11000,0,0,0,0,0,turn_gpu\n")
            path.write_text(data)
            triggers, status = replay.incidents(path.parent)
            self.assertEqual(status["status"], "incomplete")
            self.assertEqual(triggers, {9: {"frame100": 1, "turn_gpu": 1}})
            path.write_text(data + "22,8,0,0,0,255,0,totals,2,0,1,100,67108864,0,\n")
            _, status = replay.incidents(path.parent)
            self.assertEqual(status, dict(status="loss", dropped=2, evicted=0, limited=1,
                                          mode="light", required=False))
            self.assertEqual(replay.trace_blockers(status, "a"), [])

    def test_alert_coverage_uses_interval_sequence_and_distinguishes_preplay(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "incidents.csv"
            path.write_text("us,frame,source,phase,submission,queue,tid,event,a,b,c,d,e,f,trigger\n"
                            "1,8,0,0,0,255,1,frame,650000,7,0,0,0,0,frame500\n"
                            "2,9,5,1,0,255,1,frame,500000,8,0,0,0,0,frame250\n"
                            "3,9,5,1,0,255,1,frame,500000,8,0,0,0,0,frame250\n"
                            "4,10,6,1,0,255,1,frame,100000,9,0,0,0,0,\n"
                            "5,11,7,1,0,255,1,frame,100001,10,0,0,0,0,frame100\n"
                            "6,12,8,1,0,255,1,frame,500001,11,0,0,0,0,frame250\n"
                            "7,12,0,0,0,255,0,totals,0,0,0,500,67108864,0,\n")
            data = {8: (500000,), 9: (100000,), 10: (100002,), 11: (500001,), 12: (500002,)}
            _, trace = replay.incidents(path.parent, data)
            self.assertEqual(trace["interval_coverage"],
                             dict(exact=3, mismatches=1, duplicates=1, total=5,
                                  alerts_matched=1, alerts_expected=4, alerts_outside=1))

    def test_build_stamp_controls_required_trace_and_investigation_modes(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "incidents.csv"
            log = path.parent / "play.log.err"
            def blockers():
                return replay.trace_blockers(replay.incidents(path.parent)[1], "b")

            log.write_text("dir=0.2.1\nlarp build v0.2.0-test+3e30e09\n")
            self.assertEqual(blockers(), [])
            log.write_text("larp build v0.2.1-test+abc1234\n")
            self.assertEqual(blockers(), ["trace_absent_b"])
            header = "us,frame,source,phase,submission,queue,tid,event,a,b,c,d,e,f,trigger\n"
            path.write_text(header)
            self.assertEqual(blockers(), ["trace_incomplete_b"])
            footer = "22,8,0,0,0,255,0,totals,0,0,0,100,"
            for mode, expected in (("67108864,0", []), ("67108864,1", ["mode_reference_b"]),
                                   ("134217728,0", ["mode_deep_b"]), ("999,0", ["trace_incomplete_b"])):
                with self.subTest(mode=mode):
                    path.write_text(header + footer + mode + ",\n")
                    self.assertEqual(blockers(), expected)
            path.write_text(header + footer + "67108864,0,\n" + footer)
            self.assertEqual(blockers(), ["trace_incomplete_b"])

    def test_rejected_run_cannot_gain_a_score_from_matching_views(self):
        sources = list(range(replay.TICKS))
        run = SimpleNamespace(report=result(), sources=sources, frames=sources,
                              triggers={150: {"turn_gpu": 2}}, trace={"status": "ok"},
                              times=[i*30_000 for i in sources],
                              views={i: (i*30_000, (1, 2, 3), (0, 1, 0)) for i in sources},
                              data={i: (30_000, 1, (20, 10)) for i in sources})
        other = SimpleNamespace(**vars(run))
        other.report = result() | dict(comparable=False, performance=dict(rendered_fps=None))
        report, sections = replay.compare(run, other)
        self.assertTrue(report["local_matches"])
        self.assertEqual(report["comparable_sections"], 0)
        self.assertEqual(report["a"]["matched"], {})
        self.assertEqual(report["a"]["matched_by_phase"], {})
        self.assertIsNone(report["b"]["official_fps"])
        self.assertEqual(sections[-1]["leg"], "boat")
        self.assertEqual(sections[0]["a_triggers"], "")
        self.assertEqual(sections[1]["a_triggers"], "turn_gpu=2")
        self.assertEqual([x["stop"] for x in sections], [x["first"] for x in sections[1:]] + [replay.TICKS])
        report, _ = replay.compare(run, run)
        self.assertEqual(report["a"]["matched"]["frames"], replay.TICKS - 1)
        self.assertEqual(report["a"]["matched"], report["b"]["matched"])
        self.assertEqual(report["a"]["raw_intervals"]["frames"], replay.TICKS)
        legs = report["a"]["matched_by_phase"]
        self.assertEqual(sum(v["frames"] for v in legs.values()), report["a"]["matched"]["frames"])
        self.assertEqual(legs["boat"]["frames"], replay.TICKS - replay.BOAT - 1)
        other.report = result()
        other.trace = {"status": "ok", "mode": "deep"}
        report, sections = replay.compare(run, other)
        self.assertEqual(report["blockers"], ["mode_deep_b"])
        self.assertFalse(any(row["comparable"] for row in sections))
        self.assertEqual(report["b"]["official_fps"], 30.0)

    def test_timing_uses_raw_intervals_and_strict_peaks(self):
        stats = replay.summary([16_667, 100_000, 100_001, 500_000, 500_001])
        self.assertEqual(stats["p99_ms"], 500.001)
        self.assertEqual((stats["gt100"], stats["gt500"]), (3, 1))


if __name__ == "__main__":
    unittest.main()
