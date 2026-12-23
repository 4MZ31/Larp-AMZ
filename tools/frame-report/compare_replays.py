"""Compare completed v4 replay folders at shared source ticks, offline."""
import argparse
from bisect import bisect_left
from collections import Counter
import csv
from itertools import accumulate
import json
import math
from pathlib import Path
import re
import struct
import sys
from types import SimpleNamespace

from frame_report import timestamp, windows
from route_report import reports

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "packaging/windows-radeon/bin"))
import benchmark as bench
import bench_report
from bench_session import AIM, BOAT, FIRST_MOVE, FIRST_RELEASE, LAST_RELEASE, TICKS
sys.path.pop(0)

# Diagnostic tolerances only. Never feed these back into validation or gameplay.
DISTANCE, DEGREES, COVERAGE, GAP_US, WORK = 5, 10, .70, 250_000, .10
PHASES = ((0, "opening"), (FIRST_MOVE, "movement"), (FIRST_RELEASE + 1, "neutral_1"),
          (AIM, "aim"), (LAST_RELEASE + 1, "neutral_2"), (BOAT, "boat"))
PROFILE = ("title_sha256", "settings_sha256", "console", "cap", "display_mode",
           "stream_budget", "mip_precreate", "graphics_cache", "fresh")


def checked_report(folder):
    result = json.loads((folder / "result.json").read_text(encoding="utf-8"))
    if (result["version"] != 4 or result["scope"] != bench.SCOPE
            or bench.sha(folder / "replay.bin") != bench.INPUTS_SHA256
            or bench.sha(folder / "timeline.bin") != bench.TIMING_SHA256):
        raise ValueError("Expected the complete original v4 prologue and timeline")
    timeline = struct.unpack(f"<{TICKS}I", (folder / "timeline.bin").read_bytes())
    # Use the launcher's own checks on the archived pad states, mapping, progression
    # and frame intervals. Respect the distinction between diagnostic and official FPS.
    rebuilt = bench.report(folder, SimpleNamespace(stream_budget=result["stream_budget"]),
                           result["console"], result["build_sha256"],
                           (folder / "replay.bin").read_bytes(), list(accumulate(timeline)),
                           {"LARP_MIPS_PRECREATE": result["mip_precreate"]})
    if rebuilt != result:
        raise ValueError(f"{folder.name}: result does not match replay files")
    return result


def rows(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        yield from csv.DictReader(stream)


def views(folder, sources, times):
    """First fresh camera per source. Never interpolate a missing position."""
    result = {}
    path = folder / "views.csv"
    if not path.exists():
        return result
    last = -1
    for row in rows(path):
        i, age = int(row["tick"]), int(row["age_us"])
        if not last < i < len(sources) or not 0 <= age <= 150_000:
            raise ValueError("Invalid camera timeline")
        last = i
        pos = tuple(float(row[k]) for k in ("x", "y", "z"))
        vec = tuple(float(row["forward_" + k]) for k in ("x", "y", "z"))
        length = math.hypot(*vec)
        if not (length > 0 and math.isfinite(length) and all(map(math.isfinite, pos))):
            raise ValueError("Invalid camera pose")
        result.setdefault(sources[i], (times[i] - age, pos, tuple(x / length for x in vec)))
    return result


def angle(a, b):
    # For normalized inputs this is stable at both identical and opposite views.
    return math.degrees(2 * math.atan2(math.dist(a, b), math.hypot(*(x + y for x, y in zip(a, b)))))


def workload(report, n):
    bands = report.get("bands", {})
    if (sum(int(b["paired"]) for b in bands.values()) != n
            or sum(int(b["samples"]) for b in bands.values()) != n):
        return None
    return tuple(sum(int(b[key]) for b in bands.values()) / n for key in ("draws", "dispatches"))


def intervals(folder, metrics):
    """Attach the surrounding window's load to its raw intervals, without per-frame attribution."""
    start, stop = bench_report._bounds(folder)
    with (folder / "play.log.err").open(encoding="utf-8", errors="replace") as stream:
        host = {round(timestamp(w["utc"]).timestamp() * 1e6): w["frames"] for w in windows(stream)}
    stamps = sorted(host)
    with (folder / "gpu-timings.log").open(encoding="utf-8") as stream:
        batches = {int(r["window"]): r for r in reports(stream)}
    data, end_frame, previous = {}, 0, start
    with (folder / "gpu-timings.log").open(encoding="utf-8") as stream:
        for end, header, timing, pacing in bench_report._reports(stream):
            n, window = int(header["title_presents"]), int(header["window"])
            end_frame += n
            if not (start < end <= stop and timing and pacing):
                continue
            begin = end - int(timing["total_us"])
            if begin < start or begin < previous - 5000:
                continue
            previous = end
            if (int(header["queue_full"]) or int(header["counters_busy"])
                    or header["intervals_lost"] != "false" or pacing["intervals_lost"] != "false"):
                continue
            if len(header.get("raw_us", [])) != n:
                raise ValueError("Missing raw intervals")
            j = bisect_left(stamps, end)
            matched = any(abs(t-end) <= 5000 and host[t] == n for t in stamps[max(0, j-1):j+1])
            load = workload(batches[window], n) if matched else None
            for token, us in enumerate(header["raw_us"], end_frame - n + 1):
                data[token] = (us, window, load)
    if len(data) != metrics["frames"] or not metrics.get("lows"):
        raise ValueError("Incomplete v4 frame coverage or missing raw timings")
    return data


def trace_required(folder):
    """Use the host's build stamp, never a path that happens to contain a version."""
    path = folder / "play.log.err"
    if path.exists():
        with path.open(encoding="utf-8", errors="replace") as stream:
            for line in stream:
                stamp = re.search(r"\blarp build v?(\d+)\.(\d+)\.(\d+)\b", line)
                if stamp:
                    return tuple(map(int, stamp.groups())) >= (0, 2, 1)
                if "benchmark incident recorder started" in line:
                    return True
    return False


def incidents(folder, data=None):
    """Trigger context is the latest poll at collection, possibly after GPU execution."""
    path = folder / "incidents.csv"
    triggers, trace = {}, dict(status="absent", required=trace_required(folder))
    if not path.exists():
        return triggers, trace
    trace["status"] = "incomplete"
    seen = set()
    coverage = dict(exact=0, mismatches=0, duplicates=0, alerts_matched=0, alerts_outside=0)
    try:
        for row in rows(path):
            if trace["status"] != "incomplete" or None in row or row["trigger"] is None:
                raise ValueError("Malformed trace or unexpected data after totals")
            if data is not None and row["event"] == "frame":
                # The title interval sequence (b) is independent of the frame
                # token at collection. Include pre-replay alerts in the audit.
                seq, us = int(row["b"]), int(row["a"])
                if seq not in data:
                    coverage["alerts_outside"] += bool(row["trigger"])
                elif seq in seen:
                    coverage["duplicates"] += 1
                else:
                    seen.add(seq)
                    if us == data[seq][0]:
                        coverage["exact"] += 1
                        expected = ("frame500" if us > 500_000 else "frame250" if us > 250_000
                                    else "frame100" if us > 100_000 else None)
                        coverage["alerts_matched"] += row["trigger"] == expected
                    else:
                        coverage["mismatches"] += 1
            if row["event"] == "totals":
                # The recorder doubles its 64 MiB limit only in deep mode.
                dropped, evicted, limited, size, budget, reference = (int(row[k]) for k in "abcdef")
                if (min(dropped, evicted, limited, size) < 0 or size > budget
                        or budget not in (64 << 20, 128 << 20) or reference not in (0, 1)
                        or (reference and budget == 128 << 20)):
                    raise ValueError("Invalid trace totals")
                trace.update(dropped=dropped, evicted=evicted, limited=limited,
                             mode="reference" if reference else "deep" if budget == 128 << 20 else "light")
                trace["status"] = "loss" if dropped or evicted or limited else "ok"
            elif row["trigger"] and int(row["phase"]) > 0:
                source, trigger = int(row["source"]), row["trigger"]
                if not 0 <= source < TICKS or not trigger.isidentifier():
                    raise ValueError("Invalid trigger")
                triggers.setdefault(source, Counter())[trigger] += 1
    except (OSError, UnicodeError, csv.Error, KeyError, TypeError, ValueError):
        trace["status"] = "incomplete"
    if data is not None:
        trace["interval_coverage"] = dict(coverage, total=len(data),
                                          alerts_expected=sum(x[0] > 100_000 for x in data.values()))
    return triggers, trace


def trace_blockers(trace, side):
    # Loss affects attribution of incidents, not the independent v4 interval series.
    if trace["status"] == "incomplete" or (trace["status"] == "absent" and trace["required"]):
        return [f"trace_{trace['status']}_{side}"]
    if trace.get("mode") in ("deep", "reference"):
        return [f"mode_{trace['mode']}_{side}"]
    return []


def read(folder):
    result = checked_report(folder)
    sources = [int(x["source_tick"]) for x in rows(folder / "source.csv")]
    times, frames = zip(*[(int(x["elapsed_us"]), int(x["frame"])) for x in rows(folder / "frames.csv")])
    metrics = result.get("diagnostic_metrics", result["performance"])
    if not metrics.get("lows"):
        raise ValueError(f"{folder.name}: no complete v4 interval series")
    data = intervals(folder, metrics)
    triggers, trace = incidents(folder, data)
    return SimpleNamespace(report=result, sources=sources, frames=frames, times=times, data=data,
                           views=views(folder, sources, times), triggers=triggers, trace=trace)


def summary(us):
    if not us:
        return {}
    ordered = sorted(us)
    return dict(frames=len(us), seconds=sum(us) / 1e6, rendered_fps=round(len(us)*1e6 / sum(us), 3),
                p99_ms=ordered[math.ceil(.99*len(us))-1] / 1000,
                p999_ms=ordered[math.ceil(.999*len(us))-1] / 1000,
                gt100=sum(x > 100_000 for x in us), gt500=sum(x > 500_000 for x in us),
                **{f"low_{k}": v["fps"] for k, v in bench_report._lows(us).items()})


def section(run, first, stop, common):
    a, b = (bisect_left(run.sources, k) for k in (first, stop))
    # Do not extend the final sample beyond the last poll.
    last = min(b, len(run.frames)-1)
    tokens = range(run.frames[a], run.frames[last])
    samples = [run.data[t] for t in tokens if t in run.data]
    us = [x[0] for x in samples]
    loads = [x[2] for x in samples if x[2] is not None]
    load = (tuple(sum(v) / len(v) for v in zip(*loads))
            if loads and len(loads) == len(tokens) else None)
    poses = [run.views[k] for k in common]
    times = [run.times[a], *(p[0] for p in poses), run.times[last]]
    gap = max(abs(y-x) for x, y in zip(times, times[1:]))
    turn = max((angle(x[2], y[2]) for x, y in zip(poses, poses[1:])
                if 0 < y[0]-x[0] <= GAP_US), default=None)
    events = Counter()
    for k in range(first, stop):
        if k in run.triggers:
            events.update(run.triggers[k])
    row = dict(first_frame=tokens.start, stop_frame=tokens.stop, missing=len(tokens)-len(us),
               triggers=" ".join(f"{key}={n}" for key, n in sorted(events.items())),
               windows=" ".join(str(w) for w in dict.fromkeys(x[1] for x in samples)),
               max_gap_ms=gap/1000, max_turn_deg=turn,
               draws_per_frame=load and load[0], dispatches_per_frame=load and load[1],
               frames=len(us), fps=summary(us).get("rendered_fps"))
    return row, us


def blockers(left, right):
    reasons = [k for k in PROFILE if left[k] != right[k]]
    for key, result in (("a", left), ("b", right)):
        if not result["comparable"]:
            reasons.append(f"invalid_{key}")
        reuse = result.get("cache_reuse")
        if not reuse or any(not v["total"] or v["reused"] != v["total"]
                            for v in reuse["startup"].values()) or any(
                                v["total"] for v in reuse["replay"].values()):
            reasons.append(f"cache_{key}")
    return reasons


def classify(a, b, coverage, distance, degrees):
    reasons = []
    if coverage < COVERAGE or max(a["max_gap_ms"], b["max_gap_ms"]) > GAP_US / 1000:
        reasons.append("sparse_views")
    if distance is not None and (distance > DISTANCE or degrees > DEGREES):
        reasons.append("camera_divergence")
    if any(w["missing"] or not w["frames"] for w in (a, b)):
        reasons.append("frame_gap")
    for key in ("draws_per_frame", "dispatches_per_frame"):
        x, y = a[key], b[key]
        if x is None or y is None:
            reasons.append("load_unknown")
            break
        if abs(x-y) > WORK * max(x, y):
            reasons.append(key)
    return reasons


def compare(left, right):
    reject = blockers(left.report, right.report)
    reject += trace_blockers(left.trace, "a") + trace_blockers(right.trace, "b")
    out, matched, reasons = [], ({}, {}), Counter()
    bounds = [x[0] for x in PHASES] + [TICKS]
    for phase, (begin, name) in enumerate(PHASES, 1):
        end = bounds[phase]
        for first in range(begin, end, 150):
            stop = min(end, first + 150)
            common = [k for k in range(first, stop) if k in left.views and k in right.views]
            coverage = len(common) / (stop-first)
            distances = {k: math.dist(left.views[k][1], right.views[k][1]) for k in common}
            angles = {k: angle(left.views[k][2], right.views[k][2]) for k in common}
            distance, degrees = max(distances.values(), default=None), max(angles.values(), default=None)
            a, at = section(left, first, stop, common)
            b, bt = section(right, first, stop, common)
            local = classify(a, b, coverage, distance, degrees)
            ok = not (local or reject)
            reasons.update(local)
            if ok:
                matched[0].setdefault(name, []).extend(at)
                matched[1].setdefault(name, []).extend(bt)
            row = dict(phase=phase, leg=name, first=first, stop=stop, pairs=len(common),
                       coverage=coverage, max_distance=distance, max_angle_deg=degrees,
                       angle_source=max(angles, key=angles.get, default=None),
                       comparable=int(ok), local_match=int(not local), reasons=" ".join(reject+local))
            for prefix, section_row in (("a", a), ("b", b)):
                row.update({f"{prefix}_{k}": v for k, v in section_row.items()})
            out.append(row)
    report = dict(blockers=reject, local_rejections=reasons, sections=len(out),
                  limits=dict(distance=DISTANCE, degrees=DEGREES, coverage=COVERAGE,
                              gap_us=GAP_US, relative_work=WORK),
                  local_matches=sum(w["local_match"] for w in out),
                  comparable_sections=sum(w["comparable"] for w in out))
    for label, run, legs in zip(("a", "b"), (left, right), matched):
        result = run.report
        report[label] = dict(build_sha256=result["build_sha256"], console=result["console"],
                             official_fps=result["performance"]["rendered_fps"],
                             progression=result["progression"], trace=run.trace,
                             raw_intervals=summary([x[0] for x in run.data.values()]),
                             matched=summary([us for leg in legs.values() for us in leg]),
                             matched_by_phase={name: summary(us) for name, us in legs.items()})
    return report, out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("reference", "candidate", "new_directory"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    for folder in (args.reference, args.candidate):
        if folder.resolve() in args.new_directory.resolve().parents:
            parser.error("Choose an output directory outside both replay folders")
    summary_data, sections = compare(read(args.reference), read(args.candidate))
    args.new_directory.mkdir()
    with (args.new_directory / "windows.csv").open("x", encoding="utf-8", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(sections[0]))
        writer.writeheader()
        writer.writerows(sections)
    bench.save(args.new_directory / "comparison.json", summary_data)
    print(json.dumps(summary_data, indent=2))


if __name__ == "__main__":
    main()
