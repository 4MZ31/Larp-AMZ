"""Compare matched Radeon routes using completed GPU reports and host summaries."""
import argparse
from bisect import bisect_left
from collections import Counter
import json
from pathlib import Path
import re
from statistics import median

from frame_report import timestamp, windows


def reports(lines):
    """Keep the original counter names except where several stages reuse samples."""
    row = None
    previous = 0
    for line in lines:
        if not any(key in line for key in (
            "GPU report window ", 'GPU stage timings queue="graphics"',
            "GPU lighting timings ", 'group="Present" stage="title_interval"',
            'group="Present" stage="confirmed_2x"', "Frame pacing: interval counts ",
            "Frame dependency totals ", "Frame pacing: rolling minute ", "GPU report completed ",
        )):
            continue
        fields = dict(re.findall(r'(\w+)=([\w./]+)', line))
        window = int(fields["window"])
        if "GPU report window " in line:
            if window <= previous:
                raise ValueError("Use one session per directory")
            previous = window
            row = dict(fields, x2=0)
        elif row is None or window != previous:
            raise ValueError("Unmatched GPU report row")
        elif "GPU report completed " in line:
            yield row
            row = None
        elif 'stage="confirmed_2x"' in line:
            row["x2"] = int(fields["samples"])
        elif 'stage="title_interval"' in line:
            row.update(duration=int(fields["total_us"]), peak=int(fields["peak_us"]),
                       intervals=int(fields["samples"]))
        elif "Frame pacing: interval counts " in line:
            if row["intervals_lost"] != "false":
                fields["intervals_lost"] = "true"
            row.update(fields)
        elif "Frame dependency totals " in line:
            band = re.search(r'\bband="?(lt50|50to100|ge100)\b', line)
            if band:
                row.setdefault("bands", {})[band[1]] = fields
        elif "Frame pacing: rolling minute " in line:
            row["rolling"] = fields
        elif 'queue="graphics"' in line:
            row.update(fields)


def dependencies(bands):
    result = {}
    local = ("inside", "before", "prepare", "settle", "capacity", "locks", "sync_fence", "pacing")
    for band, counts in bands.items():
        n, paired = counts["samples"], counts["paired"]
        result[band] = dict(samples=n, paired=paired,
                            interval_ms=round(counts["total_us"] / n / 1000, 3),
                            presenter_ms={k: round(counts[k + "_us"] / paired / 1000, 3)
                                          for k in local} if paired else None,
                            relay_graphics_ms=round(counts["relay_graphics_us"] / n / 1000, 3),
                            all_uploads_ms=round(counts["all_uploads_us"] / n / 1000, 3),
                            all_allocation_ms=round(counts["all_allocation_us"] / n / 1000, 3))
    return result


def measure(rows, host, start, end, no_fg=False):
    if start >= end:
        raise ValueError("Expected a positive time range")
    times = sorted(host)
    if not times:
        raise ValueError("No matching host summaries")
    counts = Counter()
    skipped = Counter()
    gpu = Counter()
    coverage = Counter()
    lows = []
    bands = {}
    contiguous_frames = 0
    last_window = None
    for row in rows:
        t = int(row["captured_unix_us"]) / 1e6
        if not start <= t - row["duration"] / 2e6 < end:
            continue
        n = int(row["title_presents"])
        j = bisect_left(times, t)
        near = min(times[max(0, j - 1):j + 1], key=lambda x: abs(t - x))
        summary = host[near]
        if int(row["queue_full"]) or int(row["counters_busy"]) or row["intervals_lost"] != "false":
            skipped["merged_or_lost"] += 1
        elif (abs(t - near) > 0.25 or not n or summary["frames"] != n
              or row["intervals"] != n or int(row["samples"]) != n or summary["draws"] is None):
            skipped["unmatched"] += 1
        elif (summary["draws"] < 1000 or int(row["fsr_dispatches"]) * 100 < 95 * n
              or (no_fg and (int(row["captures"]) != 0 or row["x2"] != 0))
              or (not no_fg and int(row["captures"]) * 100 < 95 * n)):
            skipped["outside_gameplay_filter"] += 1
        else:
            window = int(row["window"])
            if last_window != window - 1:
                contiguous_frames = 0
            last_window = window
            contiguous_frames += n
            rolling = row.get("rolling", {})
            if (rolling.get("complete_minute") == "true"
                    and int(rolling["samples"]) <= contiguous_frames
                    and start <= t - int(rolling["coverage_ms"]) / 1000 and t <= end):
                lows.append((float(rolling["low_1pct_fps"]), float(rolling["low_01pct_fps"])))
            counts.update(reports=1, frames=n, us=row["duration"], confirmed_2x=row["x2"],
                          ms50_lt100=int(row["ge_50ms"]) - int(row["ge_100ms"]),
                          ge100=int(row["ge_100ms"]), ge500=int(row["ge_500ms"]))
            for band, fields in row.get("bands", {}).items():
                if int(fields["samples"]) > 0:
                    bands.setdefault(band, Counter()).update(
                        {k: int(v) for k, v in fields.items() if k.endswith("_us") or k in ("samples", "paired")})
            counts["peak_us"] = max(counts["peak_us"], row["peak"])
            for key in ("render", "lighting", "pair", "night_compute", "fsr", "capture"):
                value = row.get(key + "_ms_per_present")
                if value and value != "n/a":
                    gpu[key] += float(value) * n
                    coverage[key] += n
    if not counts["us"]:
        raise ValueError(f"No usable gameplay reports. Rejections {dict(skipped)}")
    seconds = counts.pop("us") / 1e6
    return dict(**counts, dependencies=dependencies(bands), skipped=dict(skipped), seconds=round(seconds, 3),
                rolling_minutes=len(lows),
                median_low_1pct=round(median(v[0] for v in lows), 2) if lows else None,
                median_low_01pct=round(median(v[1] for v in lows), 2) if lows else None,
                rendered_fps=round(counts["frames"] / seconds, 2),
                per_minute={k: round(counts[k] * 60 / seconds, 3) for k in ("ms50_lt100", "ge100", "ge500")},
                gpu_ms={k: round(gpu[k] / coverage[k], 3) for k in coverage if coverage[k] == counts["frames"]})


def route(folder, start, end, no_fg=False):
    folder = Path(folder)
    path = folder / "play.log.err"
    if not path.exists() or not path.stat().st_size:
        path = folder / "play.log"
    with path.open(encoding="utf-8", errors="replace") as log:
        host = {timestamp(r["utc"]).timestamp(): r for r in windows(log)}
    with (folder / "gpu-timings.log").open(encoding="utf-8") as log:
        return measure(reports(log), host, timestamp(start).timestamp(), timestamp(end).timestamp(), no_fg)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs")
    parser.add_argument("start")
    parser.add_argument("end")
    parser.add_argument("--no-fg", action="store_true", help="Require zero FG captures and zero confirmed 2x frames on both routes")
    parser.add_argument("--compare", nargs=3, metavar=("LOGS", "START", "END"))
    args = parser.parse_args()
    try:
        result = {"baseline": route(args.logs, args.start, args.end, args.no_fg)}
        if args.compare:
            result["candidate"] = route(*args.compare, no_fg=args.no_fg)
        print(json.dumps(result, indent=2))
    except (OSError, KeyError, ValueError) as error:
        parser.error(str(error))
