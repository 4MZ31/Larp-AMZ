from pathlib import Path
from unittest.mock import patch
import unittest

import incident_overlaps as report


def frame(seq=5, stop=160000, duration=120000):
    return dict(event="frame", a=str(duration), b=str(seq), us=str(stop), source="720", phase="1")


def event(kind, start, stop):
    # The producer's frame token can differ from the title sequence.
    return dict(event=kind, us=str(stop), frame="99", a=str(stop-start), e="0")


DATA = {4: (40000, 1, None), 5: (120000, 1, None), 6: (100000, 1, None)}


class Overlaps(unittest.TestCase):
    def test_strict_threshold_and_out_of_order_cross_frame_clipping(self):
        rows = [frame(), frame(4, 40003, 40000), event("queue_idle", 130000, 180000),
                event("queue_idle", 10000, 70000), event("queue_idle", 60000, 80000),
                event("queue_idle", 60000, 61000), event("queue_idle", 160000, 170000),
                event("relay_wait", 0, 40000), event("capacity_lists", 50000, 97000),
                event("capacity_results", 62000, 140000)]
        result, = report.overlaps(DATA, rows)
        self.assertEqual((result["start_us"], result["stop_us"], result["previous_end_delta_us"]),
                         (40000, 160000, -3))
        self.assertEqual(result["queue_idle_us"], 70000)
        self.assertEqual(result["capacity_us"], 90000)
        self.assertEqual(result["relay_wait_us"], 0)
        self.assertEqual(tuple(result), report.FIELDS)

    def test_nested_stages_and_pool_duration_use_their_own_fields(self):
        spans = [frame(), event("Texture.mips", 40000, 100000), event("Mips.record", 41000, 92000),
                 event("Mips.slots", 90000, 110000), event("mip_budget", 1, 150000),
                 dict(event="pool_create", us="145000", a="2", e="32000"),
                 event("Allocation.create_pc_heap", 119000, 143000)]
        row, = report.overlaps(DATA, spans)
        self.assertIsNone(row["previous_end_delta_us"])
        self.assertEqual((row["mips_us"], row["mip_record_us"]), (70000, 51000))
        self.assertEqual((row["pool_create_us"], row["pc_heap_create_us"]), (32000, 24000))

    def test_multiple_peaks_and_unrelated_frames(self):
        data = DATA | {7: (130000, 2, None)}
        rows = [frame(7, 390000, 130000), frame(), event("queue_idle", 90000, 285000)]
        results = report.overlaps(data, rows)
        self.assertEqual([(r["sequence"], r["queue_idle_us"]) for r in results], [(5, 70000), (7, 25000)])
        self.assertEqual(report.overlaps({}, []), [])

    def test_invalid_missing_duplicate_or_excessive_samples_fail_closed(self):
        for rows in ([], [frame(duration=120001)], [frame(), frame()], [frame(stop=1)],
                     [frame(), event("relay_wait", 2, 1)]):
            with self.assertRaises(ValueError):
                report.overlaps(DATA, rows)
        with patch.object(report, "MAX_SPANS", 0), self.assertRaises(ValueError):
            report.overlaps(DATA, [event("relay_wait", 1, 2)])
        with patch.object(report, "MAX_PEAKS", 0), self.assertRaises(ValueError):
            report.overlaps(DATA, [])
        with self.assertRaises(ValueError):
            report.export(Path("run"), Path("run/overlaps.csv"))


if __name__ == "__main__":
    unittest.main()
