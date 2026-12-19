"""Use complete title Present windows through the recorded end of the boat run."""
from datetime import datetime
from pathlib import Path
import re

from bench_session import BOAT, FIRST_MOVE, LAST_RELEASE


def cache_reuse(folder: Path):
    """Split cumulative process counters at tick zero. No lookups means no rate."""
    log = (folder / "play.log.err").read_text(encoding="utf-8", errors="replace")
    readings = re.findall(r"benchmark: cache (start|end) shaders=(\d{1,16})/(\d{1,16}) "
                          r"pipelines=(\d{1,16})/(\d{1,16})\b", log)
    if [r[0] for r in readings] != ["start", "end"]:
        return None
    before, after = ([int(x) for x in r[1:]] for r in readings)
    replay = [b - a for a, b in zip(before, after)]
    if min(replay) < 0:
        return None

    def rate(reused, compiled):
        total = reused + compiled
        return dict(reused=reused, total=total,
                    percent=round(100 * reused / total, 2) if total else None)

    return {name: dict(shaders=rate(*values[:2]), pipelines=rate(*values[2:]))
            for name, values in (("startup", before), ("replay", replay))}


def _bounds(folder):
    log = (folder / "play.log.err").read_text(encoding="utf-8", errors="replace")
    lines = re.sub(r"\x1b\[[0-9;]*m", "", log).splitlines()

    def stamp(marker):
        line, = [line for line in lines if marker in line]
        t = datetime.fromisoformat(line.split(" ", 1)[0].replace("Z", "+00:00"))
        if t.tzinfo is None:
            raise ValueError("Missing timezone")
        return round(t.timestamp() * 1_000_000)

    start = stamp("benchmark: started")
    stop = stamp("benchmark: end of inputs")
    if start >= stop or "benchmark: failed" in log:
        raise ValueError("Invalid benchmark")
    return start, stop


def progression(folder: Path, title: str, times: dict, *, configured=False) -> dict:
    """Check independent signs of progress. Never read or copy save payloads."""
    start, _ = _bounds(folder)
    saves = folder / "data" / title / "saves"

    def committed(prefix, minimum, first, last):
        # XGameSave publishes vN by rename. Ignore vN.new and old profiles.
        for manifest in saves.glob(f"*/*/{prefix}~*/v*/manifest"):
            version = re.fullmatch(r"v([1-9][0-9]*)", manifest.parent.name)
            if not version or int(version[1]) < minimum or not manifest.is_file():
                continue
            stat = manifest.stat()
            us = stat.st_mtime_ns // 1000 - start
            if stat.st_size and times[first] <= us < times[last]:
                return dict(version=int(version[1]), elapsed_us=us)
        return None

    # Both checkpoints fall inside neutral spans. Compare with this run's times.
    player = None if configured else committed("Player", 4, 1, FIRST_MOVE)
    mission = committed("SARC0015", 2, LAST_RELEASE, BOAT - 1)
    if mission is None:
        try:
            elapsed = int((folder / "second-mission-us.txt").read_text(encoding="ascii")) - start
        except (FileNotFoundError, ValueError):
            elapsed = -1
        if times[LAST_RELEASE] <= elapsed < times[BOAT - 1]:
            mission = dict(version=2, elapsed_us=elapsed)
    failures = []
    result = dict(player=player, mission=mission, failures=failures)
    # The second save replaces the first. Only the monitor that saw v1
    # and received the engine acknowledgement writes this timestamp.
    try:
        elapsed = int((folder / "first-mission-us.txt").read_text(encoding="ascii")) - start
    except (FileNotFoundError, ValueError):
        elapsed = -1
    if times[1] <= elapsed < times[FIRST_MOVE]:
        result["first_mission"] = dict(version=1, elapsed_us=elapsed)
    else:
        failures.append("first mission save missing or out of sequence")
    if not configured and not player:
        failures.append("initial player profile not confirmed")
    if not mission:
        failures.append("second mission save missing or out of sequence")
    return result


def _reports(lines):
    """Join the worker's header, Present counters and footer by window number."""
    header = timing = pacing = None
    last = captured = 0
    for line in lines:
        if not line.endswith("\n"):
            break  # The GPU worker may still be writing the next window.
        if "GPU report window " in line:
            kind = "header"
        elif 'group="Present" stage="title_interval"' in line:
            kind = "timing"
        elif "Frame pacing: interval counts " in line:
            kind = "pacing"
        elif "Benchmark frame intervals " in line:
            kind = "raw"
        elif "GPU report completed " in line:
            kind = "footer"
        else:
            continue
        fields = dict(re.findall(r"(\w+)=(\S+)", line))
        window = int(fields["window"])
        if kind == "header":
            end = int(fields["captured_unix_us"])
            if header or window <= last or end <= captured:
                raise ValueError("Repeated or incomplete GPU report")
            last, captured, header = window, end, fields
        elif not header or window != last:
            raise ValueError("Unmatched GPU report")
        elif kind == "timing" and timing is None:
            timing = fields
        elif kind == "pacing" and pacing is None:
            pacing = fields
        elif kind == "raw" and "raw_us" not in header:
            raw = re.search(r"values_us=\[([0-9, ]*)\]", line)
            header["raw_us"] = [int(x) for x in raw[1].split(",")] if raw and raw[1] else []
        elif kind == "footer":
            yield captured, header, timing, pacing
            header = timing = pacing = None
        else:
            raise ValueError("Duplicate counters")


def _lows(intervals):
    """Same slowest-frame convention as the F9 overlay, across the entire sample."""
    ordered = sorted(intervals, reverse=True)
    lows = {}
    for label, divisor in (("1%", 100), ("0.1%", 1000), ("0.01%", 10000)):
        count = (len(ordered) + divisor - 1) // divisor
        if count:
            lows[label] = dict(frames=count, fps=round(count * 1e6 / sum(ordered[:count]), 2))
    return lows


def _resources(folder, start, stop):
    """Sampled process usage and the GPU meter. Missing counters stay unavailable."""
    vram, gpu, ram, cpu = [], [], [], []
    for name in ("play.log.err", "gpu-timings.log"):
        with (folder / name).open(encoding="utf-8", errors="replace") as stream:
            for line in stream:
                if not any(s in line for s in ("Benchmark process ", "the card's own in use ",
                                                "the card about ")):
                    continue
                line = re.sub(r"\x1b\[[0-9;]*m", "", line)
                try:
                    dt = datetime.fromisoformat(line.split(" ", 1)[0].replace("Z", "+00:00"))
                except ValueError:
                    continue
                if dt.tzinfo is None or not start < (us := round(dt.timestamp() * 1e6)) <= stop:
                    continue
                if "Benchmark process " in line:
                    fields = dict(re.findall(r"(\w+)=(\d+)\b", line))
                    if "ram_mib" in fields:
                        ram.append(int(fields["ram_mib"]))
                    if "cpu_us" in fields and int(fields.get("threads", 0)) > 0:
                        cpu.append((us, int(fields["cpu_us"]), int(fields["threads"])))
                elif m := re.search(r"the card's own in use (\d+) MB", line):
                    vram.append(int(m[1]))
                elif m := re.search(r"the card about (\d+)% busy", line):
                    gpu.append(int(m[1]))

    def stats(values):
        if not values:
            return None
        return dict(mean=round(sum(values) / len(values), 2), peak=round(max(values), 2),
                    samples=len(values))

    usage, duration = [], []
    for (a, first, n), (b, last, threads) in zip(cpu, cpu[1:]):
        if threads == n and b > a and last >= first:
            usage.append(100 * (last - first) / ((b - a) * n))
            duration.append(b - a)
    process = stats(usage)
    if process:
        process["mean"] = round(sum(v * t for v, t in zip(usage, duration)) / sum(duration), 2)
    return dict(cpu_process_pct=process, gpu_busy_pct=stats(gpu),
                vram_local_mib=stats(vram), ram_working_set_mib=stats(ram))


def measure(folder: Path) -> dict:
    """Total title intervals / covered time, with >=90% coverage and inclusive thresholds."""
    result = dict(method="complete_title_interval_windows", rendered_fps=None, frames=0,
                  seconds=0, max_ms=None, ge50=None, ge100=None, ge500=None,
                  windows=0, skipped=0, coverage_pct=0, reason=None)
    frames = elapsed = peak = 0
    intervals = []
    counts = [0, 0, 0]
    try:
        start, stop = _bounds(folder)
        previous = start
        with (folder / "gpu-timings.log").open(encoding="utf-8", errors="replace") as stream:
            for end, header, timing, pacing in _reports(stream):
                if not start < end <= stop:
                    continue
                if not timing or not pacing:
                    result["skipped"] += 1
                    continue
                us = int(timing["total_us"])
                if end - us < start:  # Never include the launch or a partial window.
                    continue
                # The worker snapshots UTC just after measuring the last interval.
                if end - us < previous - 5_000:
                    result["skipped"] += 1
                    continue
                previous = end
                n = int(timing["samples"])
                worst = int(timing["peak_us"])
                slow = [int(pacing[f"ge_{ms}ms"]) for ms in (50, 100, 500)]
                if (header["queue_full"] != "0" or header["counters_busy"] != "0"
                        or header["intervals_lost"] != "false" or pacing["intervals_lost"] != "false"
                        or int(pacing["captured_unix_us"]) != end
                        or not (0 < n == int(header["title_presents"]) == int(pacing["samples"]))
                        or not (0 < worst <= us <= worst * n)
                        or not (n >= slow[0] >= slow[1] >= slow[2] >= 0)):
                    result["skipped"] += 1
                    continue
                result["windows"] += 1
                frames += n
                elapsed += us
                peak = max(peak, worst)
                counts = [a + b for a, b in zip(counts, slow)]
                raw = header.get("raw_us", [])
                # Individual intervals truncate to microseconds. The worker's
                # total is rounded down only after summing the nanoseconds.
                if (len(raw) == n and min(raw) > 0 and max(raw) == worst
                        and 0 <= us - sum(raw) < n
                        and [sum(v >= ms * 1000 for v in raw) for ms in (50, 100, 500)] == slow):
                    intervals.extend(raw)
    except (OSError, KeyError, ValueError, OverflowError):
        return dict(result, reason="Missing or inconsistent benchmark logs")
    result.update(seconds=elapsed / 1e6, frames=frames, coverage_pct=round(100 * elapsed / (stop - start), 2))
    if not elapsed or not 0.9 <= elapsed / (stop - start) <= 1.001:
        return dict(result, reason="Incomplete or overlapping timing coverage")
    return dict(result, rendered_fps=round(frames * 1e6 / elapsed, 2), max_ms=peak / 1000,
                mean_ms=round(elapsed / frames / 1000, 3), resources=_resources(folder, start, stop),
                lows=_lows(intervals) if len(intervals) == frames else {},
                ge50=counts[0], ge100=counts[1], ge500=counts[2])
