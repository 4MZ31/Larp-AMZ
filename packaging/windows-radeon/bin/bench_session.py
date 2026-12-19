"""Supervise an isolated replay. Align neutral spans to observed game events."""
import ctypes
from contextlib import contextmanager
from ctypes import wintypes
from datetime import datetime
from pathlib import Path
import re
import subprocess
import time

FIRST_MOVE, FIRST_RELEASE = 12_538, 17_119
AIM, AIM_RELEASE, LAST_RELEASE = 20_343, 20_718, 22_708
BOAT = 31_299  # First recorded acceleration after the third checkpoint.
TICKS = 32_966  # All recorded states through F8.
FIRST_MISSION_US = 325_475_749  # SARC0015/v1, observed before v2 pruned the file.
MISSION_SAVE_US = 846_690_928  # SARC0015/v2 at the end of the chase.


def first_mission_commit(folder):
    """A configured start contains no mission saves. Ignore staging directories."""
    manifests = list((folder / "data").glob("*/saves/*/*/SARC0015~*/v1/manifest"))
    if len(manifests) != 1:
        return None
    try:
        manifest = manifests[0]
        if manifest.is_file() and manifest.stat().st_size:
            return manifest.stat().st_mtime_ns // 1000
    except FileNotFoundError:
        pass  # The next committed generation can prune v1.
    return None


def _pid(hwnd):
    pid = wintypes.DWORD()
    ctypes.windll.user32.GetWindowThreadProcessId(wintypes.HWND(hwnd), ctypes.byref(pid))
    return pid.value


def close_game(pid):
    """Request normal suspend. WM_CLOSE would bypass Larp's SC_CLOSE handler."""
    ui = ctypes.windll.user32
    windows = []

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def collect(hwnd, _):
        if _pid(hwnd) == pid and ui.IsWindowVisible(wintypes.HWND(hwnd)):
            rect = wintypes.RECT()
            ui.GetClientRect(wintypes.HWND(hwnd), ctypes.byref(rect))
            windows.append((rect.right * rect.bottom, hwnd))
        return True

    ui.EnumWindows(collect, 0)
    if windows:
        hwnd = max(windows)[1]
        if _pid(hwnd) == pid:
            ui.PostMessageW(wintypes.HWND(hwnd), 0x0112, 0xF060, 0)


class _Menu:
    """Request navigation only while successive host reports suggest a stationary menu."""

    def __init__(self, folder):
        self.folder = folder
        self.previous = None
        self.sequence = 0
        self.awaiting = False

    def observe(self, line, now):
        if self.awaiting:
            if f"benchmark: menu {self.sequence} confirm" in line:
                self.awaiting = False
            return
        if self.sequence >= 16 or "larp_gpu::host:" not in line:
            return
        match = re.search(r" (\d+) draws/frame;", line)
        if not match:
            return
        draws = int(match[1])
        # Loading/idle screens were 1-11 draws. The legal list on a clean
        # profile settled at 38. Counts are a hint, not a screen identifier.
        # Two matching earlier startup screens must not consume the two-step
        # request intended for the legal list.
        eligible = 37 <= draws <= 39 if self.sequence == 0 else 16 <= draws <= 120
        if not eligible:
            self.previous = None
            return
        if self.previous is None or abs(self.previous[0] - draws) > 1:
            self.previous = draws, now
            return
        if now - self.previous[1] < 4:
            return
        # Copyright -> warning -> Next. On later pages advance one row at
        # a time, waiting for the engine and two more reports between tries.
        steps = 2 if self.sequence == 0 else 1
        self.sequence += 1
        temporary = self.folder / "menu-next.tmp"
        temporary.write_text(f"{self.sequence} {steps}", encoding="ascii")
        temporary.replace(self.folder / "menu-next")
        self.previous = None
        self.awaiting = True
        print(f"Menu {self.sequence} - Down x{steps}, then A ({draws} draws/frame).")


def scene_time(samples):
    """Fit the pre-LT transition across 12 five-second host reports.

    The reports aggregate whole windows. Allow the same sequence to fall
    either side of a window boundary, but never accept one peak by itself.
    """
    curve = (2169, 2046, 2037, 1757, 772, 4631, 2514, 1988, 2769, 3544, 3242, 6134, 9718, 4547)
    if len(samples) != 12 or not 53 <= samples[-1][0] - samples[0][0] <= 60:
        return None
    values = [v for _, v in samples]
    if min(values) <= 0 or max(values[-2:]) < 2 * min(values[:5]):
        return None

    def fit(step):
        shift = step / 20
        side = 1 if shift >= 0 else -1
        model = [curve[i] + abs(shift) * (curve[i + side] - curve[i]) for i in range(1, 13)]
        scale = sum(values) / sum(model)
        if not 0.6 <= scale <= 1.5:
            return float("inf"), shift
        error = sum(abs(v / (m * scale) - 1) for v, m in zip(values, model)) / len(model)
        return error, shift

    error, shift = min(map(fit, range(-12, 13)))
    if error > 0.16:
        return None
    if shift == -0.6:
        # A first match can straddle two reports. Refine an already accepted
        # match across the rest of the preceding window, without accepting
        # new scenes or waiting for another (possibly missing) report.
        earlier_error, earlier = min(map(fit, range(-20, -12)))
        if earlier_error < error:
            shift = earlier
    # This take matches at shift -0.05, 680.111362 s after tick zero.
    return 680_366_362 + round(shift * 5_100_000)


class _Anchors:
    def __init__(self, folder, first_mission_us=FIRST_MISSION_US):
        self.folder = folder
        self.first_mission_us = first_mission_us
        self.first_commit = None
        self.second_commit = None
        self.sent = self.accepted = 0
        self.samples = []
        self.next_scan = 0
        self.progress = 0

    def send(self, source_us):
        tmp = self.folder / "anchor.tmp"
        self.sent += 1
        tmp.write_text(f"{self.sent} {source_us}", encoding="ascii")
        tmp.replace(self.folder / "anchor")

    def observe(self, line):
        ack = re.search(r"benchmark: anchor (\d+) source_us=(\d+)", line)
        if ack:
            if int(ack[1]) != self.accepted + 1 or self.sent != int(ack[1]):
                raise ValueError("Synchronization point out of sequence.")
            self.accepted = self.sent
            if self.accepted == 1 and self.first_commit is not None:
                # v2 replaces v1 before scoring. Keep the acknowledged timestamp only.
                with (self.folder / "first-mission-us.txt").open("x", encoding="ascii") as out:
                    out.write(str(self.first_commit))
            if self.accepted == 3 and self.second_commit is not None:
                # The boat can advance the save again before the final report.
                with (self.folder / "second-mission-us.txt").open("x", encoding="ascii") as out:
                    out.write(str(self.second_commit))
            print(f"Checkpoint {self.accepted}/3 confirmed.")
        if self.sent != 1 or self.accepted != 1 or self.progress < 16800:
            return
        match = re.search(r"larp_gpu::host: .* (\d+) draws/frame;", line)
        if not match:
            return
        stamp = datetime.fromisoformat(line.split(" ", 1)[0].replace("Z", "+00:00"))
        self.samples = (self.samples + [(stamp.timestamp(), int(match[1]))])[-12:]
        source_us = scene_time(self.samples)
        if source_us is not None:
            age = time.time() - stamp.timestamp()
            if 0 <= age < 1:
                self.send(source_us + round(age * 1e6))

    def scan(self, now):
        if self.sent != self.accepted or self.sent not in (0, 2) or now < self.next_scan:
            return
        self.next_scan = now + 0.2
        if self.sent == 0:
            # Use the same event as the recording on both profile types.
            # Player/v4 is either pre-existing or written at a different time.
            stamp = first_mission_commit(self.folder)
            if stamp is not None:
                age_us = time.time_ns() // 1000 - stamp
                if 0 <= age_us < 5_000_000:
                    self.first_commit = stamp
                    self.send(self.first_mission_us + age_us)
            return
        # A committed XGameSave version is atomically renamed from vN.new.
        # Only the manifest timestamp is needed. Ignore all other sessions.
        for manifest in (self.folder / "data").glob("*/saves/*/*/SARC0015~*/v2/manifest"):
            try:
                status = manifest.stat()
            except FileNotFoundError:
                continue
            age = time.time_ns() - status.st_mtime_ns
            if status.st_size and 0 <= age < 5_000_000_000:
                self.second_commit = status.st_mtime_ns // 1000
                self.send(MISSION_SAVE_US + age // 1000)
                return


def _watch(proc, folder, ticks):
    deadline = time.monotonic() + 900
    ready = loaded = go = False
    menu = None
    navigation = None
    anchors = None
    pending = b""
    with (folder / "play.log.err").open("rb") as stream:
        while proc.poll() is None:
            now = time.monotonic()
            *lines, pending = (pending + stream.read()).split(b"\n")
            for raw in lines:
                line = re.sub(rb"\x1b\[[0-9;]*m", b"", raw).decode("utf-8", "replace")
                if "benchmark: failed" in line:
                    raise ValueError(line)
                if "frame_game_state_ingame_tick_q" in line and (
                        "not placed" in line or "none for this build" in line):
                    raise ValueError("This title build has no simulation hook")
                if "benchmark: ready" in line:
                    ready = True
                if f"benchmark: replay loaded ticks={ticks}" in line:
                    loaded = True
                if "the title gets its input" in line and menu is None:
                    menu = now
                    deadline = now + 300
                if "benchmark: started" in line:
                    navigation = None
                    anchors = _Anchors(folder)
                    # A cold cache can still require the second shader batch.
                    deadline = now + 900
                    print("Replaying the full prologue, including the boat.")
                progress = re.search(r"benchmark: progress ticks=(\d+)", line)
                if progress:
                    deadline = now + 300
                    if anchors is not None:
                        anchors.progress = int(progress[1])
                    print(f"Prologue {min(99, int(progress[1]) * 100 // ticks)}%", end="\r", flush=True)
                if "title: constraining then suspending (benchmark)" in line:
                    deadline = now + 90
                if navigation is not None:
                    navigation.observe(line, now)
                if anchors is not None:
                    anchors.observe(line)
            if anchors is not None:
                anchors.scan(now)
            if not go and menu is not None and now >= menu + 3:
                if not (ready and loaded):
                    raise ValueError("The engine did not confirm loading the route.")
                (folder / "go").touch(exist_ok=False)
                go = True
                if not (folder / "configured").is_file():
                    navigation = _Menu(folder)
                    print("Confirming the menu automatically.")
            if now > deadline:
                if navigation is not None:
                    raise ValueError(f"Stuck in the menu before tick zero ({navigation.sequence} attempts). "
                                     "No score. See play.log.err.")
                if anchors is not None and anchors.accepted < 3:
                    raise ValueError(f"Checkpoint {anchors.accepted + 1}/3 missing. Run not comparable.")
                raise ValueError("Benchmark timed out. See play.log.err.")
            time.sleep(0.05)


def _confirm_trace(proc, folder, ticks):
    # Read the complete log even when the child exited between two polls.
    log = (folder / "play.log.err").read_text(encoding="utf-8", errors="replace")
    sequence = ("benchmark: started", "benchmark: end of inputs",
                "title: constraining then suspending (benchmark)", "title: ending (suspended)",
                "benchmark: complete ticks=", "benchmark: replay finished")
    if (proc.poll() != 0 or "benchmark: failed" in log or "benchmark: handoff" in log
            or any(log.count(marker) != 1 for marker in sequence)
            or any(log.index(a) >= log.index(b) for a, b in zip(sequence, sequence[1:]))
            or re.findall(r"benchmark: replay loaded ticks=(\d+)\b", log) != [str(ticks)]
            or log.count("benchmark: timing loaded") != 1
            or re.findall(r"benchmark: anchor (\d+) source_us=", log) != ["1", "2", "3"]):
        raise ValueError("Incomplete replay. See play.log.err.")


@contextmanager
def execute(command, cwd: Path, folder: Path, env, ticks):
    with (folder / "play.log").open("xb") as out, (folder / "play.log.err").open("xb") as err:
        proc = subprocess.Popen(command, cwd=cwd, env=env, stdout=out, stderr=err)
        try:
            _watch(proc, folder, ticks)
            _confirm_trace(proc, folder, ticks)
            print("Prologue 100% - Full replay complete.", flush=True)
            yield
        finally:
            if proc.poll() is None:
                close_game(proc.pid)
                try:
                    proc.wait(timeout=45)
                except subprocess.TimeoutExpired:
                    # This child owns only the disposable working profile.
                    proc.kill()
                    proc.wait()
