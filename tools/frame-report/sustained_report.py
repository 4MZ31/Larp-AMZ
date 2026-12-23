"""Find sustained slowdowns in the retained raw v4 title intervals, without changing scoring."""
import argparse
from bisect import bisect_left, bisect_right
import csv
from itertools import accumulate, groupby
import json
from pathlib import Path
import statistics

import compare_replays as replay

SLOW_US = 100_000
MIN_SLOW = 10
MIN_US = 2_000_000
MARGIN_US = 10_000_000
SPAN_US = 30_000_000
FIELDS = ("episode", "part", "sequence", "window", "source_at_token", "offset_us", "interval_us")


def episodes(values):
    """Half-open runs. Bridge at most one recovery between two runs of >=2 slow frames."""
    runs = []
    for slow, items in groupby(range(len(values)), key=lambda i: values[i] > SLOW_US):
        if not slow:
            continue
        first = next(items)
        end = first + 1
        for i in items:
            end = i + 1
        if end == first + 1:
            continue
        if runs and runs[-1][1] == first - 1:
            first = runs.pop()[0]
        runs.append((first, end))
    for first, end in runs:
        section = values[first:end]
        if sum(v > SLOW_US for v in section) >= MIN_SLOW and sum(section) >= MIN_US:
            yield first, end


def analyze(data):
    """Never cross missing sequences. Raw times are truncated to integer microseconds."""
    episodes_found, timeline = [], []
    worst, slowest_30s = None, None
    for _, block in groupby(enumerate(sorted(data)), key=lambda t: t[1]-t[0]):
        ids = [seq for _, seq in block]
        values = [data[i][0] for i in ids]
        if min(values) <= 0:
            raise ValueError("Nonpositive interval")
        times = list(accumulate(values, initial=0))

        def summary(i, j):
            if i == j:
                return None
            section = values[i:j]
            return dict(first=ids[i], last=ids[j-1], median_us=statistics.median(section),
                        max_us=max(section), **replay.summary(section))

        # Fixed 36-interval diagnostic matches the historical 0.2.0 report.
        if len(ids) >= 36:
            i = max(range(len(ids)-35), key=lambda k: times[k+36]-times[k])
            duration = times[i+36]-times[i]
            if not worst or duration > worst[0]:
                worst = duration, summary(i, i+36)

        # Count all interval ends in (start, start+30s]. A minimum can be
        # attained just after an interval ends. Do not round to whole frames.
        for i, t in enumerate(times):
            if t + SPAN_US > times[-1]:
                break
            count = bisect_right(times, t+SPAN_US) - i - 1
            if slowest_30s is None or count < slowest_30s["frames"]:
                slowest_30s = dict(first_interval=ids[i], frames=count, fps=round(count*1_000_000/SPAN_US, 3))

        for first, end in episodes(values):
            head = max(0, bisect_right(times, times[first]-MARGIN_US)-1)
            tail = min(len(ids), bisect_left(times, times[end]+MARGIN_US))
            episodes_found.append(dict(before=summary(head, first), during=summary(first, end),
                                       after=summary(end, tail)))
            for i in range(head, tail):
                part = "before" if i < first else "during" if i < end else "after"
                timeline.append(dict(episode=len(episodes_found), part=part, sequence=ids[i],
                                     window=data[ids[i]][1], offset_us=times[i]-times[first],
                                     interval_us=values[i]))
    return dict(episodes=episodes_found, slowest_36=worst and worst[1], slowest_30s=slowest_30s), timeline


def export(folder, destination):
    if folder.resolve() in destination.resolve().parents:
        raise ValueError("Choose a new directory outside the archive")
    run = replay.read(folder)
    report, timeline = analyze(run.data)
    report.update(build_sha256=run.report["build_sha256"], comparable=run.report["comparable"],
                  official_fps=run.report["performance"]["rendered_fps"], trace=run.trace,
                  diagnostic=replay.summary([v[0] for v in run.data.values()]))
    for row in timeline:
        # The latest simulation poll at a frame token is contextual. No
        # assumption of an execution timestamp or identical scene is made.
        i = bisect_right(run.frames, row["sequence"]) - 1
        row["source_at_token"] = run.sources[i] if i >= 0 else None
    destination.mkdir()
    with (destination / "timeline.csv").open("x", encoding="utf-8", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=FIELDS)
        writer.writeheader()
        writer.writerows(timeline)
    with (destination / "episodes.json").open("x", encoding="utf-8") as stream:
        json.dump(report, stream, indent=2)
        stream.write("\n")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run_folder", type=Path)
    parser.add_argument("new_directory", type=Path)
    args = parser.parse_args()
    print(json.dumps(export(args.run_folder, args.new_directory), indent=2))
