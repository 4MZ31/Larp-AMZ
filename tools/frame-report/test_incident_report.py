from io import BytesIO
import json
from pathlib import Path
import subprocess
import sys
import unittest

import incident_report as report

THREADS = 32 | (1 << 16) | (1 << 32)


def event(name, *values, trigger="", submission=10, queue=0, frame=999, tid=9, us=1):
    fields = (us, frame, 21, 2, submission, queue, tid, name, *values, *([0] * (6-len(values))), trigger)
    return (",".join(map(str, fields)) + "\n").encode("ascii")


def capture(body, losses=(0, 0, 0), budget=report.LIMIT, reference=0):
    data = report.HEADER + body
    return data + event("totals", *losses, len(data), budget, reference)


def run(body, **options):
    return report.summarize(BytesIO(capture(body, **options)))


def parts(key, frame, ticks=2000, hz=2_000_000, shader=report.ACTIVATE, groups=(3, 4, 5), threads=THREADS):
    submission, queue, cmd, ordinal = key

    def emit(name, *data):
        return event(name, cmd, ordinal, *data, submission=submission, queue=queue)

    return (emit("probe_gpu", shader, 100, 100 + ticks, hz),
            emit("probe_bind", frame, 90, report.MAX64, 12 | (report.MAX32 << 32)),
            emit("probe_groups", *groups, threads))


class Incidents(unittest.TestCase):
    def test_owner_samples_distinguish_accepted_hints_from_gpu_work(self):
        def sample(*data):
            return event("probe_owner", *data, submission=0, queue=255)

        result = run(sample(50, 7, 513, 8192, 4096, 4096) + sample(28, 0)
                     + sample(50, 8, 515, 8192, 0, 1) + sample(50, 8, 2, 128, 120, 9)
                     + sample(114, 0, 2) + sample(117, 0)
                     + event("card_live", 1, 2, 3, 4, 5, 6)
                     + event("card_space", 1, 2, 3, 4, 5, 60))
        self.assertEqual(result["status"], "ok")
        self.assertEqual(result["probes"]["invalid_owner"], 4)
        self.assertEqual(result["probes"]["binding_50_fed_heap_accepted"], 1)
        self.assertEqual(result["probes"]["binding_28_unresolved_none"], 1)
        self.assertEqual(result["top_owner_samples"][1]["offset_bytes"], 4096)
        self.assertEqual(result["top_card_live"][0]["ray_tracing"], 6)
        self.assertEqual(result["top_card_space"][0]["total"], 60)
        self.assertEqual(result["top_activate_rays"], [])

    def test_interleaved_delayed_probes_use_all_four_keys_and_bind_frame(self):
        keys = [(7, 0, 11, 0), (8, 0, 11, 0), (7, 1, 11, 0), (7, 0, 12, 0), (7, 0, 11, 47)]
        rows = [parts(key, frame=40+i, ticks=2000+i*2) for i, key in enumerate(keys)]
        body = b"".join(row[j] for j in (2, 0, 1) for row in rows)
        result = run(body)
        self.assertEqual(result["status"], "ok")
        self.assertEqual(result["probes"]["activate_rays"], 5)
        for i, row in enumerate(reversed(result["top_activate_rays"])):
            self.assertEqual((row["submission"], row["queue"], row["list_id"], row["probe_id"]), keys[i])
            self.assertEqual((row["gpu_us"], row["prep_us"]), (1000+i, 5))
            self.assertEqual((row["frame"], row["observed_frame"]), (40+i, 999))
            self.assertEqual(row["threads"], [32, 1, 1])
            self.assertEqual(row["theoretical_threads_max"], 1920)
            self.assertEqual((row["tables"], row["srv"], row["uav"]), ([None, None], 12, None))

    def test_unknown_groups_zero_threads_wrong_shader_and_bad_clocks(self):
        cases = [dict(groups=(report.MAX64,)*3), dict(threads=0), dict(threads=64 | 1 << 16 | 1 << 32),
                 dict(shader=7), dict(hz=0), dict(ticks=-1), dict(groups=(1 << 33, 2, 3))]
        body = b"".join(b"".join(parts((1, 0, i, 0), i, **opts)) for i, opts in enumerate(cases))
        result = run(body)
        self.assertEqual(result["probes"]["invalid_timings_or_groups"], 3)
        rows = {r["frame"]: r for r in result["top_activate_rays"]}
        self.assertEqual(set(rows), {0, 1, 2})
        self.assertIsNone(rows[0]["groups"])
        self.assertIsNone(rows[1]["threads"])
        self.assertTrue(all(r["theoretical_threads_max"] is None for r in rows.values()))

    def test_thresholds_budget_edges_wait_types_and_loss(self):
        body = (event("frame", 100000) + event("frame", 500001, trigger="frame500")
                + event("relay_wait", 50000) + event("capacity_lists", 50001, trigger="long_wait", queue=255)
                + event("budget", 0, 1) + event("budget", 50, 50)
                + event("budget", 50, 75, trigger="over_budget") + event("budget", 50, 100))
        result = run(body, losses=(2, 3, 4), budget=2*report.LIMIT)
        self.assertEqual((result["status"], result["mode"]), ("loss", "deep"))
        self.assertEqual(result["losses"], dict(dropped=2, evicted=3, limited=4))
        self.assertEqual(result["alerts"], dict(frame500=1, long_wait=1, over_budget=1))
        self.assertEqual([x["interval_us"] for x in result["top_frames"]], [500001])
        self.assertEqual([x["wait_us"] for x in result["top_waits"]], [50001])
        self.assertIsNone(result["top_waits"][0]["queue"])
        self.assertEqual([x["excess_bytes"] for x in result["top_budgets"]], [50, 25])

    def test_bounded_top_and_unmatched_probes(self):
        body = b"".join(event("frame", 500000+i) for i in range(report.TOP*2))
        body += b"".join(event("probe_gpu", i, 0) for i in range(report.PENDING+1))
        body += event("probe_replay", 9) + event("probe_full", 8, 5)
        for key in ((0, 0, 9, 0), (1, 2, 9, 0), (1, 255, 9, 0), (1, 0, 9, 48)):
            body += b"".join(parts(key, 1))
        result = run(body, reference=1)
        self.assertEqual(result["mode"], "reference")
        self.assertEqual(result["probes"], dict(unmatched_joins=report.PENDING, evicted_joins=1,
                                                probe_full=5, probe_replay=1, invalid_parts=12))
        self.assertEqual(result["top_activate_rays"], [])
        self.assertEqual(len(result["top_frames"]), report.TOP)
        self.assertEqual(result["top_frames"][0]["interval_us"], 500000+report.TOP*2-1)

    def test_activity_is_limited_to_the_last_contiguous_sample_pair(self):
        def segment(tid=9, birth=800, age=120000, seq=6, end=170000, pair_us=130000):
            body = (event("frame", 8000, 5, us=10000)
                    + event("activity", 80000, 20, 19, 5000, 3000, 800, us=90000)
                    + event("process_io", 500, 300, 9, 8, 41, 100000, us=90000)
                    + event("activity", age, 23, 21, 66000, 4000, birth, us=130000, tid=tid)
                    + event("process_io", 900, 200, 15, 9, report.MAX64, 110000, us=pair_us, tid=tid)
                    + event("frame", end-10000, seq, us=end))
            return run(body)["top_frames"][0].get("tail_activity")

        self.assertEqual(segment(), dict(segment_us=40000, before_end_us=40000,
                                         process_cpu_us=61000, presenter_cpu_us=1000,
                                         submitted=3, completed=2, read_bytes=400, write_bytes=None,
                                         read_bytes_per_s=10000, write_bytes_per_s=None, page_faults=None))
        for change in (dict(tid=10), dict(birth=801), dict(age=119999), dict(seq=7),
                       dict(end=250000), dict(pair_us=130001), dict(birth=report.MAX64)):
            with self.subTest(change=change):
                self.assertIsNone(segment(**change))

    def test_slow_mirror_batches_require_matching_adjacent_timings(self):
        def batch(i):
            return event("mirrors", 5000+i, 20, 3, 10, 8, 2, submission=i, us=10000)

        timing = event("mirror_time", 100, 200, 300, 400, 101, 1, us=10001, submission=20)
        result = run(b"".join(batch(i) for i in range(1, 21)) + timing)
        self.assertEqual(len(result["top_mirrors"]), report.TOP)
        row = result["top_mirrors"][0]
        self.assertEqual((row["duration_us"], row["handles"], row["kept"]), (5020, 20, 2))
        self.assertEqual(row["timing"], dict(stripe_and_preamble_us=100, decode_us=200, registry_us=300,
                                             write_us=400, max_handle_us=101, grouped=True))
        for body in (batch(19) + timing, batch(20) + event("mirror_time", tid=2, submission=20, us=10001),
                     batch(20) + event("camera") + timing, batch(20)):
            self.assertIsNone(run(body)["top_mirrors"][0]["timing"])
        historical = run(event("frame", 150000, 1))
        self.assertNotIn("top_mirrors", historical)
        self.assertNotIn("tail_activity", historical["top_frames"][0])

    def test_mirror_lock_requires_both_adjacent_records_and_matching_context(self):
        batch = event("mirrors", 2001, 42, 0, 40, 35, 10, us=3000)
        timing = event("mirror_time", 101, 200, 300, 400, 900, 1, us=3001)
        lock = event("mirror_lock", 3, 7800, 5600, us=3002)
        row = run(batch + timing + lock)["top_mirrors"][0]
        self.assertEqual(row["lock"], dict(contentions=3, wait_ns=7800, max_wait_ns=5600))
        self.assertEqual(row["timing"]["stripe_and_preamble_us"], 101)
        for suffix in (lock, lock + timing, timing, timing + event("camera") + lock,
                       timing + timing + lock, timing + event("mirror_lock", 1, 10, 20, us=3002),
                       timing + event("mirror_lock", 1, 10, 10, us=3000),
                       timing + event("mirror_lock", 1, 10, 10, us=3002, frame=1000),
                       timing + event("mirror_lock", 1, 10, 10, us=3002, tid=2),
                       timing + event("mirror_lock", 1, 10, 10, us=3002, submission=11)):
            self.assertNotIn("lock", run(batch + suffix)["top_mirrors"][0])

    def test_long_spans_validate_queue_clock_phase_and_duration(self):
        body = (event("gpu_span", 9, 0, 14, 0, 100, 10000)
                + event("gpu_span", 9, 1, 65541, 101, 301, 10000, queue=1))
        for opts in (dict(submission=0), dict(queue=255)):
            body += event("gpu_span", 9, 2, 14, 0, 999, 10000, **opts)
        for begin, end, hz, code in ((20, 10, 1, 14), (0, 100, 0, 14), (0, 100, 10001, 14),
                                     (0, report.MAX64, 10, 14), (0, 100, 10000, 65545)):
            body += event("gpu_span", 9, 3, code, begin, end, hz)
        rows = run(body)["top_gpu_spans"]
        self.assertEqual([(r["scope"], r["phase_code"], r["gpu_us"]) for r in rows],
                         [("rt_builds", 65541, 20000), ("title", 14, 10000)])
        self.assertEqual(rows[0]["observed_frame"], 999)
        self.assertNotIn("frame", rows[0])

    def test_storage_hits_misses_and_independent_fence_samples_are_bounded(self):
        body = (event("storage_lookup_miss", 42, 0, 4567, 0, 0, 0)
                + event("storage_lookup", 42, 131172, 80, 20, 3800, 100)
                + event("storage_lookup", 43, 1024, report.MAX64))
        body += b"".join(event("fence_sample", i, i+1, 0, 0, 2, 1, us=i) for i in range(20))
        body += event("fence_sample", 30, report.MAX64, 4, 3, 5, report.MAX64, us=21)
        result = run(body)
        miss, hit = result["top_storage_lookups"]
        self.assertEqual((miss["hit"], miss["measured_us"], miss["requested_bytes"]), (False, 4567, 0))
        self.assertEqual((hit["hit"], hit["storage_sequence"], hit["measured_us"]), (True, 42, 4000))
        samples = result["top_fence_samples"]
        self.assertEqual(len(samples), report.TOP)
        self.assertEqual(samples[0]["graphics"], dict(sent=30, completed=None, removed=True))
        self.assertEqual(samples[0]["compute"], dict(sent=4, completed=3, removed=False))
        self.assertEqual(samples[1]["graphics"], dict(sent=19, completed=20, removed=False))
        self.assertEqual(result["fence_removed_samples"], {"graphics": 1, "copy": 1})
        self.assertFalse(any(k in run(b"") for k in
                             ("top_gpu_spans", "top_storage_lookups", "top_fence_samples")))

    def test_contention_preserves_sequence_but_work_is_unknown_until_rebased(self):
        body = (event("frame", 140000, 20, report.MAX64, report.MAX64)
                + event("frame", 130000, 21, report.MAX64, report.MAX64)
                + event("frame", 120000, 22, 0, 7))
        rows = run(body)["top_frames"]
        self.assertEqual([(r["sequence"], r["draws"], r["dispatches"]) for r in rows],
                         [(20, None, None), (21, None, None), (22, 0, 7)])

    def test_truncation_or_malformed_footer_keeps_only_valid_prefix(self):
        body = event("frame", 200000, trigger="frame100")
        valid = capture(body)
        for data in (report.HEADER + body, valid[:-3], valid + b"\n", capture(body, budget=1024),
                     report.HEADER + body + b"x"*600, valid.replace(b"200000", b"2000000")):
            result = report.summarize(BytesIO(data))
            self.assertEqual(result["status"], "incomplete")
            self.assertIsNone(result["losses"])
            self.assertEqual(result["alerts"], {"frame100": 1})
        self.assertEqual(report.summarize(BytesIO(b""))["status"], "incomplete")

    def test_unreadable_cli_does_not_disclose_path(self):
        cmd = [sys.executable, "-B", report.__file__, str(Path(__file__) / "private.csv")]
        result = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(json.loads(result.stdout), {"status": "unreadable"})
        self.assertEqual(result.stderr, "")


if __name__ == "__main__":
    unittest.main()
