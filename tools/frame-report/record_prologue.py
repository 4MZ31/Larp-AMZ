"""Local Series X recorder. Keep private profiles and takes outside the package."""
import argparse
import ctypes
from ctypes import wintypes
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "packaging/windows-radeon/bin"))
import benchmark as bench
import bench_session as session
sys.path.pop(0)

# This seal protects the first local recording even when the bundled route changes.
ORIGINAL_INPUTS_SHA256 = "989c69996b7ebdd6c759edab8dcb8e4f7f61e7739bc12d3881345100d8df846d"
profile_files = bench.profile_files


def verify_original(bank):
    seal = json.loads((bank / "reference.sha256.json").read_text(encoding="utf-8"))
    if (set(seal) != {"frames.csv", "inputs.bin", "route.json", "settings.ini"}
            or seal["inputs.bin"] != ORIGINAL_INPUTS_SHA256
            or any(bench.snapshot(bank / name) != seal for name in ("reference", "backup"))):
        raise ValueError("Check the original reference and backup before recording.")


def prepare(source, work, settings, expected):
    bench.prepare_profile(source, work, settings, expected)
    (work / "settings.ini").write_bytes(settings)


def stop_pressed(pid):
    ui = ctypes.windll.user32
    ui.GetForegroundWindow.restype = wintypes.HWND
    return session._pid(ui.GetForegroundWindow()) == pid and bool(ui.GetAsyncKeyState(0x77) & 0x8000)


def first_checkpoint(work, start_us):
    stamp = session.first_mission_commit(work)
    if stamp is not None and start_us < stamp <= time.time_ns() // 1000:
        return stamp - start_us
    return None


def watch(proc, work):
    """Native record mode sends a single start press and samples the physical pad."""
    ready = False
    preload = start_us = closing = checkpoint = None
    next_scan = 0
    deadline = time.monotonic() + 900
    pending = b""
    with (work / "play.log.err").open("rb") as stream:
        while proc.poll() is None:
            now = time.monotonic()
            *lines, pending = (pending + stream.read()).split(b"\n")
            for raw in lines:
                line = re.sub(rb"\x1b\[[0-9;]*m", b"", raw).decode("utf-8", "replace")
                if any(token in line for token in ("benchmark: failed", "benchmark: replay loaded",
                                                   "benchmark: menu ")):
                    raise ValueError(line)
                if "benchmark: ready" in line:
                    ready = True
                if "the title gets its input" in line and preload is None:
                    preload = now
                if "benchmark: started" in line:
                    if start_us is not None or not (work / "go").exists():
                        raise ValueError("Unexpected recording start.")
                    stamp = datetime.fromisoformat(line.split()[0].replace("Z", "+00:00"))
                    if stamp.tzinfo is None:
                        raise ValueError("Missing clock for the first checkpoint.")
                    start_us = round(stamp.timestamp() * 1_000_000)
                    deadline = float("inf")
                    print("Recording. Play the full prologue. Press F8 in the game to finish.")
            if preload is not None and now >= preload + 3 and not (work / "go").exists():
                if not ready:
                    raise ValueError("The controller recorder is unavailable.")
                (work / "go").touch(exist_ok=False)
                deadline = now + 300
                print("Starting the prologue. Leave the controller idle until gameplay.")
            if start_us is not None and checkpoint is None and now >= next_scan:
                # XGameSave may prune this generation later in the mission.
                checkpoint = first_checkpoint(work, start_us)
                next_scan = now + 0.2
                if checkpoint:
                    bench.save(work / "checkpoint.json", dict(first_mission_us=checkpoint))
                    print(f"First mission save at {checkpoint / 1e6:.3f} s.")
            if start_us is not None and closing is None and stop_pressed(proc.pid):
                (work / "stop").touch(exist_ok=False)
                closing = now
                deadline = now + 90
                print("Finishing. Wait for the game to close and both copies to be verified.")
            if now > deadline:
                raise ValueError("Recorder timed out. Check play.log.err.")
            time.sleep(0.05)
    if start_us is None or closing is None:
        raise ValueError("Recording interrupted. Use F8 in the game to save a take.")
    return checkpoint


def record(command, root, work, env):
    (work / "mode.txt").write_bytes(b"record")
    print("Series X, 60 FPS. Keep the primary controller connected. Loading pipelines...")
    with (work / "play.log").open("xb") as out, (work / "play.log.err").open("xb") as err:
        proc = subprocess.Popen(command + ["--execute", "--", "-skipToIIS"], cwd=root,
                                env=env, stdout=out, stderr=err)
        try:
            checkpoint = watch(proc, work)
        finally:
            if proc.poll() is None:
                session.close_game(proc.pid)
                proc.wait(timeout=45)
    log = (work / "play.log.err").read_text(encoding="utf-8", errors="replace")
    if (proc.returncode or "title: ending (suspended)" not in log or "benchmark: failed" in log
            or log.count("benchmark: started") != 1 or "benchmark: replay loaded" in log):
        raise ValueError("Unconfirmed recording. Inspect the take before using it.")
    return checkpoint


def keep_take(work, build, checkpoint):
    trace = bench.validate_inputs(work)
    if not checkpoint or not 0 < checkpoint < trace["elapsed_us"]:
        raise ValueError("First checkpoint missing. Raw files retained for inspection.")
    if bench.sha(work / "settings.ini") != bench.SETTINGS_SHA256:
        raise ValueError("The initial preset has changed.")
    package = work / "recording"
    package.mkdir()
    for name in ("settings.ini", "inputs.bin", "frames.csv"):
        shutil.copyfile(work / name, package / name)
        if bench.sha(package / name) != bench.sha(work / name):
            raise ValueError("Recording copy mismatch.")
    bench.save(package / "route.json", dict(
        version=2, recorded_on=build, settings_sha256=bench.SETTINGS_SHA256,
        identity=dict(title_sha256=bench.TITLE_SHA256, console="series-x", cap="60",
                      stream_budget="default", fresh=False, startup="configured-no-mission"),
        first_mission_us=checkpoint, **trace))
    seal = bench.snapshot(package)
    bench.save(work / "recording.sha256.json", seal)
    shutil.copytree(package, work / "backup")
    if bench.snapshot(work / "backup") != seal:
        raise ValueError("Recording backup mismatch.")
    print(f"Saved {trace['ticks']} verified controller samples and a backup. Route review pending.")


def run(root, bank, check):
    base = root / "benchmarks"
    with bench.capture_lock(base), bench.capture_lock(bank):
        if bench.game_running() or (base / "active").exists() or (bank / "active").exists():
            raise ValueError("Another game or benchmark session is active.")
        verify_original(bank)
        setup = json.loads((bank / "recording-setup.json").read_text(encoding="utf-8"))
        if not re.fullmatch(r"[0-9]{8}T[0-9]{6}-[0-9]{6}Z", setup["session"]):
            raise ValueError("Invalid source session.")
        source = bank / "sessions" / setup["session"] / "data" / bench.TITLE
        exe = root / "bin/larp.exe"
        game = (root / "game-dir.txt").read_text(encoding="utf-8-sig").splitlines()[0].strip()
        title = (Path(game) / "game_scarlett_master.exe").resolve(strict=True)
        if bench.sha(exe) != setup["build"] or bench.sha(title) != bench.TITLE_SHA256:
            raise ValueError("The game or recorder build has changed. Check setup again.")
        settings = (root / "bin/benchmark.ini").read_bytes().replace(b"\r\n", b"\n")
        kind = "checks" if check else "takes"
        work = bank / kind / datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S-%fZ")
        if work.resolve() != work:
            raise ValueError("Unexpected session path.")
        work.mkdir(parents=True)
        print(f"Session folder - {work}")
        prepare(source, work, settings, setup["profile"])
        env = bench.environment(root, base / "cache", work)
        env["LARP_FRAME_RATE"] = "60"
        command = [str(exe), "run", str(title), "--console", "series-x",
                   "--graphics-cache-from", str(root)]
        if check:
            env.pop("LARP_BENCH_DIR")
            with (work / "check.log").open("xb") as out:
                subprocess.run(command, cwd=root, env=env, stdout=out, stderr=out, check=True)
            print("Series X setup verified. No game or recording started.")
            return
        checkpoint = record(command, root, work, env)
        keep_take(work, setup["build"], checkpoint)
        verify_original(bank)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--bank", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--record", action="store_true")
    args = parser.parse_args()
    try:
        run(args.root.resolve(strict=True), args.bank.resolve(strict=True), args.check)
    except (OSError, ValueError, KeyError, IndexError, subprocess.SubprocessError) as error:
        print(f"Recorder stopped - {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
