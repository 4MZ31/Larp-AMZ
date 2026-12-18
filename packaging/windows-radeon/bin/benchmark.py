"""Replay the same prologue on a fresh profile in every Radeon package."""
import argparse
from bisect import bisect_left
from contextlib import contextmanager
import csv
from datetime import datetime, timezone
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import sys

from bench_session import HANDOFF, execute
from bench_report import measure, progression

TITLE = "7952987A"
ROOT = Path(__file__).resolve().parents[1]
TICKS = 36_842
SCOPE = "prologue_before_boat"
INPUTS_SHA256 = "989c69996b7ebdd6c759edab8dcb8e4f7f61e7739bc12d3881345100d8df846d"
TIMING_SHA256 = "1c4dccf0dc173b026b4e90ceb8e8e1cd3eeddb873da9b6a78891dbc4f9c9a061"
TITLE_SHA256 = "e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993"
SETTINGS_SHA256 = "54b2a23d7b3a10363b7613672ea909a9feda9492a9dcc3abb34967c94745e198"


def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def snapshot(path):
    return {f.relative_to(path).as_posix(): sha(f)
            for f in sorted(path.rglob("*")) if f.is_file()}


def save(path, values):
    with path.open("x", encoding="utf-8") as file:
        json.dump(values, file, indent=2)
        file.write("\n")


def reference(path):
    """Expand absolute change ticks without interpolation, including initial/final idle."""
    data = bytearray(b"LARPPAD1")
    previous = None
    last = -1
    with path.open(encoding="ascii", newline="") as stream:
        rows = csv.reader(stream)
        if next(rows, []) != "tick,buttons,lt,rt,lx,ly,rx,ry".split(","):
            raise ValueError("Format du prologue incorrect.")
        for row in rows:
            tick, buttons, *axes = row
            i = int(tick)
            if not last < i < TICKS or (last == -1 and i != 0) or len(axes) != 6:
                raise ValueError("Chronologie du prologue incorrecte.")
            if previous is not None:
                data.extend(previous * (i - last))
            previous = struct.pack("<I6f", int(buttons), *map(float, axes))
            last = i
    if previous is not None:
        data.extend(previous * (TICKS - last))
    if hashlib.sha256(data).hexdigest() != INPUTS_SHA256:
        raise ValueError("Le prologue differe de la prise originale.")
    return data


def timeline(path):
    """Unpack the original per-tick intervals, independent of CSV line endings."""
    intervals = [int(us) for line in path.read_text(encoding="ascii").splitlines()
                 for us in line.split(",")]
    if len(intervals) != TICKS:
        raise ValueError("Chronologie incomplete.")
    packed = struct.pack(f"<{TICKS}I", *intervals)
    if hashlib.sha256(packed).hexdigest() != TIMING_SHA256:
        raise ValueError("Chronologie differente de la prise originale.")
    return packed, list(itertools.accumulate(intervals))


def validate_inputs(folder, times=None):
    raw = (folder / "inputs.bin").read_bytes()
    ticks, remainder = divmod(len(raw) - 8, 28)
    if not raw.startswith(b"LARPPAD1") or remainder or not 1 <= ticks <= 1_000_000:
        raise ValueError("Empty or invalid recording")
    log = (folder / "play.log.err").read_text(encoding="utf-8", errors="replace")
    if re.findall(r"benchmark: complete ticks=(\d+)\b", log) != [str(ticks)]:
        raise ValueError("Simulation tick count mismatch")
    for mask, lt, rt, *axes in struct.iter_unpack("<I6f", memoryview(raw)[8:]):
        if mask > 0x3fff or not (0 <= lt <= 1 and 0 <= rt <= 1 and all(-1 <= v <= 1 for v in axes)):
            raise ValueError("Invalid controller reading")
    frames = folder / "frames.csv"
    count = elapsed = frame = 0
    with frames.open(encoding="ascii", newline="") as stream:
        rows = csv.reader(stream)
        if next(rows, []) != ["tick", "elapsed_us", "frame"]:
            raise ValueError("Missing frame timeline")
        for row in rows:
            i, t, token = map(int, row)
            if i != count or t < elapsed or token < frame or (not i and t):
                raise ValueError("Discontinuous simulation timeline")
            if times is not None:
                times.append(t)
            count, elapsed, frame = count + 1, t, token
    if count != ticks:
        raise ValueError("Missing frame timestamps")
    return dict(ticks=ticks, elapsed_us=elapsed, inputs_sha256=hashlib.sha256(raw).hexdigest(),
                frames_sha256=sha(frames))


def replay_map(folder, reference_bytes, expected, times):
    """Audit the published readings against the untouched, time-indexed source."""
    with (folder / "source.csv").open(encoding="ascii") as stream:
        if next(stream, "").strip() != "source_tick":
            raise ValueError("Correspondance des cycles absente.")
        indices = [int(line) for line in stream]
    if (len(indices) != len(times) or not indices or indices[0] != 0 or indices[-1] != HANDOFF - 1
            or any(b < a for a, b in zip(indices, indices[1:]))):
        raise ValueError("Correspondance des cycles incomplete.")
    raw = (folder / "inputs.bin").read_bytes()
    seen = set(indices)
    previous = None
    for i, (buttons, lt, rt, lx, ly, rx, ry) in enumerate(
            struct.iter_unpack("<I6f", memoryview(reference_bytes)[8:8 + 28 * HANDOFF])):
        # A faster or slower renderer can repeat or omit analogue samples.
        # It must never lose a button edge, a trigger or a stick release.
        edges = buttons, lt > 0, rt > 0, bool(lx or ly), bool(rx or ry)
        if edges != previous and i not in seen:
            raise ValueError(f"Transition de manette manquante au cycle source {i}.")
        previous = edges
    for i, source in enumerate(indices):
        if raw[8 + 28*i:36 + 28*i] != reference_bytes[8 + 28*source:36 + 28*source]:
            raise ValueError(f"Les commandes appliquees different au cycle {i}. Resultat invalide.")

    def at(source):
        return times[bisect_left(indices, source)]

    # Compare elapsed time inside each active leg, not during loading or
    # while waiting for the game to reach the next checkpoint.
    phases = []
    failures = []
    for start, end in [(12587, 17170), (20315, 22822)]:
        elapsed = at(end) - at(start)
        target = expected[end] - expected[start]
        errors = sorted(abs(at(i) - at(start) - (expected[i] - expected[start]))
                        for i in range(start, end + 1))
        p99 = errors[len(errors) * 99 // 100]
        if p99 > 150_000 or errors[-1] > 500_000 or abs(elapsed - target) > 150_000:
            failures.append(f"derive temporelle a partir de {start}")
        phases.append(dict(first=start, release=end, expected_us=target, actual_us=elapsed,
                           p99_error_us=p99, max_error_us=errors[-1]))
    lt = at(20589) - at(20315)
    lt_target = expected[20589] - expected[20315]
    if abs(lt - lt_target) > 150_000:
        failures.append("duree de visee LT hors tolerance")
    # A late checkpoint can rescue the following inputs but cannot turn
    # minutes spent stuck in a room into a comparable performance sample.
    neutral = []
    for start, end in [(17170, 20315), (22822, HANDOFF - 1)]:
        target = expected[end] - expected[start]
        elapsed = at(end) - at(start)
        neutral.append(dict(first=start, expected_us=target, actual_us=elapsed))
        if abs(elapsed - target) > target // 10:
            failures.append(f"progression decalee avant {end}")
    timing = dict(mode="recorded_time", phases=phases, lt_us=lt, lt_expected_us=lt_target,
                  neutral=neutral, repeated=len(indices) - len(seen),
                  omitted=HANDOFF - len(seen), failures=failures)
    return timing, {i: at(i) for i in (1, 12587, 22822, HANDOFF - 1)}


def environment(build, cache, work):
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("LARP_")}
    for key in ("FRAME_RATE", "DISPLAY_MONITOR", "MIPS_PRECREATE", "FSR_FG_VERSION", "LOG_PSO"):
        if "LARP_" + key in os.environ:
            env["LARP_" + key] = os.environ["LARP_" + key]
    env.update(LARP_CACHE_DIR=str(cache), LARP_PIPELINE_CACHE_DIR=str(cache / "pipelines"),
               LARP_DATA_DIR=str(work / "data"), LARP_GPU_REPORT_PATH=str(work / "gpu-timings.log"),
               LARP_FSR_PATH=str(build / "bin/fsr"), LARP_DLSS_PATH=str(build / "bin/dlss"),
               LARP_GPU_STAGE_TIMES="1", LARP_GPU_PASS_TIMES="1", LARP_GPU_LIGHTING_TIMES="1",
               LARP_LOG="info", LARP_NO_MODS="1", LARP_CONTROLS="pad", LARP_PROMPTS="xbox",
               LARP_DS_TOUCHPAD="off", LARP_DS_TRIGGERS="0", LARP_DS_HAPTICS="0")
    env["LARP_BENCH_DIR"] = str(work)
    return env


@contextmanager
def capture_lock(base):
    """The OS releases this lock even when the console is closed abruptly."""
    base.mkdir(parents=True, exist_ok=True)
    with (base / "capture.lock").open("a+b") as lock:
        lock.seek(0)
        try:
            if os.name == "nt":
                import msvcrt
                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as error:
            raise ValueError("Un benchmark est deja actif.") from error
        yield


def game_running():
    # A child can outlive its launcher, including one from a pre-lock build.
    tasklist = Path(os.environ["SystemRoot"]) / "System32" / "tasklist.exe"
    result = subprocess.run(
        [str(tasklist), "/FI", "IMAGENAME eq larp.exe", "/FO", "CSV", "/NH"],
        check=True, stdout=subprocess.PIPE, timeout=10,
    )
    return any(line.lower().startswith(b'"larp.exe",') for line in result.stdout.splitlines())


def run(args, root=ROOT, base=None):
    base = base or root / "benchmarks"
    with capture_lock(base):
        if game_running():
            raise ValueError("Larp est encore actif. Attendez sa fermeture avant de relancer.")
        replay(args, root, base)


def replay(args, root, base):
    exe = root / "bin/larp.exe"
    binary = exe.read_bytes()
    if any(marker not in binary for marker in (b"benchmark: replay loaded ticks=",
            b"benchmark: timing loaded", b"benchmark: handoff", b"benchmark: manual finished")):
        raise ValueError("Ce build ne rend pas la main au joueur au debut du bateau.")
    fingerprint = hashlib.sha256(binary).hexdigest()
    del binary
    title = Path((root / "game-dir.txt").read_text(encoding="utf-8-sig").splitlines()[0].strip())
    title = (title / "game_scarlett_master.exe").resolve(strict=True)
    if sha(title) != TITLE_SHA256:
        raise ValueError("Version du jeu incompatible avec le prologue enregistre.")
    inputs = reference(root / "bin/prologue.csv")
    settings = (root / "bin/benchmark.ini").read_bytes().replace(b"\r\n", b"\n")
    if hashlib.sha256(settings).hexdigest() != SETTINGS_SHA256:
        raise ValueError("Le profil du benchmark a ete modifie.")
    # These paths are part of the warm pipeline manifest identity. Keep the
    # names stable, but archive the entire contents before any subsequent run.
    work = base / "active"
    archive = base / "runs" / datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S-%fZ")
    archive.parent.mkdir(parents=True, exist_ok=True)
    if work.exists():
        info = work.lstat()
        if (not stat.S_ISDIR(info.st_mode)
                or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
                or (work / "mode.txt").read_bytes() != b"replay"):
            raise ValueError(f"Dossier de session non reconnu - {work}")
        work.rename(archive.with_name(archive.name + "-interrupted"))
    work.mkdir()
    try:
        (work / "mode.txt").write_text("replay", encoding="ascii")
        try:
            benchmark(args, root, base, work, exe, title, fingerprint, inputs, settings)
        except (OSError, ValueError, csv.Error, struct.error, subprocess.SubprocessError) as error:
            if not args.check and not (work / "result.json").exists():
                save(work / "rejected.json", dict(version=3, scope=SCOPE, build_sha256=fingerprint,
                     comparable=False, rendered_fps=None, reason=str(error)))
            raise
    finally:
        work.rename(archive)
        print(f"Dossier du benchmark - {archive}")


def benchmark(args, root, base, work, exe, title, fingerprint, inputs, settings):
    packed, expected = timeline(root / "bin/prologue-us.csv")
    fresh = work / "data" / TITLE
    fresh.mkdir(parents=True)
    (fresh / "settings.ini").write_bytes(settings)
    if snapshot(fresh) != {"settings.ini": SETTINGS_SHA256}:
        raise ValueError("Le profil de depart doit etre vierge.")
    (work / "replay.bin").write_bytes(inputs)
    (work / "timeline.bin").write_bytes(packed)
    if sha(work / "replay.bin") != INPUTS_SHA256 or sha(work / "timeline.bin") != TIMING_SHA256:
        raise ValueError("Copie du trajet incomplete.")
    env = environment(root, base / "cache", work)
    env["LARP_FRAME_RATE"] = "60"
    profile = "series-s" if args.series_s else "series-x"
    command = [str(exe), "run", str(title), "--console", profile]
    if args.stream_budget != "default":
        command.extend(["--stream-budget", args.stream_budget])
    print(f"{profile} - profil vierge, chronologie verifiee ({TICKS} cycles source).")
    if args.check:
        with (work / "check.log").open("xb") as out:
            subprocess.run(command, cwd=root, env=env, stdout=out, stderr=out, check=True)
        print("Chargement verifie sans execution du jeu.")
        return
    print("Prologue automatique. Au bateau, reprenez la manette pour les trois colis (3 min 05 s).")
    with execute(command + ["--execute", "--", "-skipToIIS"], root, work, env, TICKS):
        result = report(work, args, profile, fingerprint, inputs, expected, env)
    # The controller is manual after handoff. Print only once the game has exited.
    log = (work / "play.log.err").read_text(encoding="utf-8", errors="replace")
    result["automatic_shutdown"] = ("benchmark: manual finished" in log
                                    and "title: ending (suspended)" in log)
    save(work / "result.json", result)
    if not result["automatic_shutdown"]:
        print("Fermeture automatique non confirmee. Seul le prologue a ete mesure.")
    if not result["comparable"]:
        raise ValueError(f"Mesure FPS indisponible - {result['performance']['reason']}")
    print(summary(result))


def report(work, args, profile, fingerprint, inputs, expected, env):
    times = []
    trace = validate_inputs(work, times)
    timing, markers = replay_map(work, inputs, expected, times)
    checks = progression(work, TITLE, markers)
    failures = checks["failures"] + timing["failures"]
    performance = (dict(rendered_fps=None, reason="; ".join(failures)) if failures else measure(work))
    return dict(version=3, scope=SCOPE, automated_source_ticks=HANDOFF,
                  manual_duration_us=expected[-1] - expected[HANDOFF],
                  build_sha256=fingerprint, title_sha256=TITLE_SHA256,
                  console=profile, cap=60, stream_budget=args.stream_budget,
                  mip_precreate=env.get("LARP_MIPS_PRECREATE", "default"),
                  settings_sha256=SETTINGS_SHA256, fresh=True, inputs_verified=True,
                  source_sha256=INPUTS_SHA256, source_ticks=TICKS, mapping_sha256=sha(work / "source.csv"),
                  timing_sha256=TIMING_SHA256, progression=checks, timing=timing,
                  comparable=performance["rendered_fps"] is not None,
                  performance=performance, **trace)


def summary(result):
    p = result["performance"]
    lines = ["", "=" * 65, f"  BILAN DU PROLOGUE  |  {result['console'].upper()}  |  Bateau exclu",
             "=" * 65,
             f"  {p['frames']} images en {p['seconds']:.2f} s mesurees  |  Couverture {p['coverage_pct']:.2f} %",
             f"  FPS moyens rendus     {p['rendered_fps']:.2f}"]
    for label in ("1%", "0.1%", "0.01%"):
        low = p["lows"].get(label)
        value = f"{low['fps']:.2f} FPS  ({low['frames']} images)" if low else "indisponible"
        lines.append(f"  {label + ' low':<22}{value}")
    lines.extend([f"  Temps par image       moyenne {p['mean_ms']:.2f} ms  |  pic {p['max_ms']:.2f} ms",
                  f"  Intervalles longs     >=50 ms {p['ge50']}  |  >=100 ms {p['ge100']}  |  >=500 ms {p['ge500']}",
                  "-" * 65, "  Ressources relevees        Moyenne            Pic"])
    for key, name, unit in (("cpu_process_pct", "CPU du jeu", "%"), ("gpu_busy_pct", "Activite GPU", "%"),
                            ("vram_local_mib", "VRAM locale du jeu", "Mio"),
                            ("ram_working_set_mib", "RAM du jeu", "Mio")):
        sample = p["resources"][key]
        value = (f"{sample['mean']:>11.1f} {unit:<4}  {sample['peak']:>10.1f} {unit}"
                 if sample else "   indisponible")
        lines.append(f"  {name:<22}{value}")
    lines.extend(["=" * 65, f"  {result['ticks']} lectures de manette verifiees. Rapport dans result.json."])
    return "\n".join(lines)


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--series-s", action="store_true")
    parser.add_argument("--stream-budget", default="default")
    parser.add_argument("--check", action="store_true")
    return parser.parse_args()


if __name__ == "__main__":
    try:
        run(arguments())
    except (OSError, ValueError, KeyError, IndexError, OverflowError, csv.Error,
            struct.error, subprocess.SubprocessError) as error:
        print(f"Benchmark interrompu - {error}", file=sys.stderr)
        sys.exit(1)
