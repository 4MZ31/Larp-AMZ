"""Clip CPU event spans to scored v4 hitches. Columns overlap and must not be added."""
import argparse
from bisect import bisect_right
from collections import defaultdict
import csv
import json
from pathlib import Path

import compare_replays as replay
import incident_report as incident

# The light writer has thresholds. Zero means no retained span, not no work.
CATEGORIES = {
    "queue_idle": "queue_idle", "relay_wait": "relay_wait",
    "capacity_lists": "capacity", "capacity_results": "capacity",
    "DrainRetire.mirrors": "mirrors", "Mips.record": "mip_record",
    "Allocation.create_pc_heap": "pc_heap_create", "pool_create": "pool_create",
    "upload_create": "upload_create", "Prepare.uploads": "prepare_uploads",
    "Texture.drain": "texture_drain", "Upload.textures": "upload_textures",
    "CopyBatch.gather": "copy_gather", "Pacing.display_event": "display_event",
}
NAMES = tuple(dict.fromkeys((*CATEGORIES.values(), "mips")))
FIELDS = ("sequence", "source_at_collection", "phase_at_collection", "window",
          "start_us", "stop_us", "interval_us", "previous_end_delta_us", *(k + "_us" for k in NAMES))
MAX_SPANS = 250_000
MAX_PEAKS = 4096


def merged(spans):
    """Sort once per category. Counter updates can arrive across threads out of order."""
    result = []
    for start, stop in sorted(spans):
        if result and result[-1][1] >= start:
            result[-1] = (result[-1][0], max(result[-1][1], stop))
        else:
            result.append((start, stop))
    return result


def overlaps(data, rows):
    """Match sequence and duration exactly, then intersect on the recorder's monotonic clock."""
    peaks = sorted(k for k, v in data.items() if v[0] > 100_000)
    if len(peaks) > MAX_PEAKS:
        raise ValueError("Too many scored peaks")
    wanted = set(peaks) | {k-1 for k in peaks}
    marks, spans = {}, defaultdict(list)
    count = 0
    for row in rows:
        event = row["event"]
        if event == "frame":
            seq = int(row["b"])
            if seq in wanted:
                if seq in marks:
                    raise ValueError("Duplicate frame sequence")
                marks[seq] = row
            continue
        mip = event == "Texture.mips" or event.startswith("Mips.")
        if event not in CATEGORIES and not mip:
            continue
        count += 1
        if count > MAX_SPANS:
            raise ValueError("Too many timed events")
        end = int(row["us"])
        # pool_create is reported after publishing the heap. This is an estimate.
        duration = int(row["e"] if event == "pool_create" else row["a"])
        if not (0 <= duration < incident.MAX64 and 0 <= end < incident.MAX64):
            raise ValueError("Invalid timed event")
        span = (max(0, end-duration), end)
        if event in CATEGORIES:
            spans[CATEGORIES[event]].append(span)
        if mip:
            spans["mips"].append(span)

    result = []
    for seq in peaks:
        elapsed, window, _ = data[seq]
        mark = marks.get(seq)
        if mark is None or int(mark["a"]) != elapsed:
            raise ValueError(f"Missing or mismatched scored interval {seq}")
        end = int(mark["us"])
        start = end - elapsed
        if not 0 <= start < end < incident.MAX64:
            raise ValueError("Invalid frame clock")
        delta = start - int(marks[seq-1]["us"]) if seq-1 in marks else None
        result.append(dict(sequence=seq, source_at_collection=int(mark["source"]),
                           phase_at_collection=int(mark["phase"]), window=window, start_us=start,
                           stop_us=end, interval_us=elapsed, previous_end_delta_us=delta))
    for name in NAMES:
        intervals = merged(spans.pop(name, []))
        ends = [y for _, y in intervals]
        for row in result:
            start, end = row["start_us"], row["stop_us"]
            total = 0
            for i in range(bisect_right(ends, start), len(intervals)):
                a, b = intervals[i]
                if a >= end:
                    break
                total += min(end, b) - max(start, a)
            row[name + "_us"] = total
    return result


def export(folder, output):
    if folder.resolve() in output.resolve().parents:
        raise ValueError("Choose a new CSV outside the run folder")
    path = folder / "incidents.csv"
    # Check the writer's exact byte count and footer before re-reading the v4 series.
    with path.open("rb") as stream:
        status = incident.summarize(stream)["status"]
    if status not in ("ok", "loss"):
        raise ValueError("Incomplete trace")
    run = replay.read(folder)
    if not run.report["comparable"]:
        raise ValueError("Expected a valid v4 result")
    rows = overlaps(run.data, replay.rows(path))
    with output.open("x", encoding="utf-8", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=FIELDS)
        writer.writeheader()
        writer.writerows(rows)
    return dict(trace_status=status, peaks=len(rows), interval_us=sum(r["interval_us"] for r in rows),
                overlap_us={name: sum(r[name + "_us"] for r in rows) for name in NAMES})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run_folder", type=Path)
    parser.add_argument("new_csv", type=Path)
    args = parser.parse_args()
    print(json.dumps(export(args.run_folder, args.new_csv), indent=2))
