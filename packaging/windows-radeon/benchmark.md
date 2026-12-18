# Prologue benchmark

Select **Series X** or **Series S** in the launcher. Open **Benchmark**,
choose **Check setup** to verify the installation without starting the game,
then choose **Run benchmark**. The game starts with a fresh profile,
navigates the opening menus and replays the prologue automatically.

**Take the controller at the boat and collect the three packages dropped by
the plane.** There is no confirmation button. The game closes automatically
after 3 minutes and 5 seconds (184.880 seconds), even if paused. Scoring stops
before the first acceleration. The benchmark neither records your manual inputs
nor includes this section in the score.

Results appear in the launcher once the game closes. Choose **Open report folder**
to inspect the files for this run. Compare only version 3 reports with
`scope = prologue_before_boat`, `comparable = true`, matching settings and
similar cache conditions. Older scores that include the boat cover a different
part of the route.

## Before you start

- Connect a controller, select the game folder and close any other game sessions.
  Install Python 3.9 or later and make sure the `python` command works.
  The benchmark reads the game location from `game-dir.txt`.
- Check setup verifies the files and loads the profile. A different game build,
  a missing route or a failed checksum stops the run. There is no recording mode.
- Both console profiles use 2560 × 1440, FSR Native, frame generation off and
  a 60 FPS cap. The launcher passes the selected profile's streaming budget,
  monitor, FSR frame generation version preference and texture precreation setting.
  The benchmark uses its own graphics preset and keeps your saves separate.
- On the first run, shader compilation may take a while. Leave the menus alone
  while the benchmark advances through them.

### Running from a console

Double-click `benchmark.cmd` to run Series X. Keep the console open to see the
results after the game closes. Press a key at the end to close the window.
You can also run the following commands from the installation folder in PowerShell.

| Command | Action |
|---|---|
| `.\benchmark.cmd -Check` | Verify Series X setup without playing. |
| `.\benchmark.cmd -SeriesS -Check` | Verify Series S setup without playing. |
| `.\benchmark.cmd -SeriesS` | Run the benchmark on Series S. |
| `.\benchmark.cmd -NoMipPrecreate` | Run Series X with texture precreation disabled. |

The script reads the streaming budget, monitor and FSR frame generation version
preference from `options.ini`. The console defaults to Series X. Each variant
uses the same recording.

## Where the results go

The benchmark freezes measurements when you take control and waits for the game
to close before writing the report. Each run has its own folder under
`benchmarks/runs/<UTC timestamp>/`. Even if a run was interrupted, the next one
starts fresh with only the supplied settings file. Manual saves stay in that
run's folder. The benchmark never imports your regular saves or storage.
The separate `benchmarks/cache/` directory persists across runs on the same
installation. Distinguish cold and warm runs in comparisons.

| File | Contents |
|---|---|
| `result.json` | Build identity, settings, input verification and measurements. Check `comparable` before using a score. |
| `replay.bin` and `inputs.bin` | Full reference and controller states delivered during the automated prologue. |
| `timeline.bin` | Recorded intervals in microseconds. |
| `source.csv` | Source index for each actual tick in the order of `frames.csv`. |
| `frames.csv` | Zero-based tick, monotonic time in microseconds and observed render frame number. |
| `play.log.err`, `gpu-timings.log` | Engine log and presentation windows. |
| `check.log` | Setup check only. No score. |
| `rejected.json` | Reason a run stopped before producing a report. |

After archiving a session, Python writes `LARP_BENCH_ARCHIVE=<UTC timestamp>`
on its own line. This identifies the folder for that specific run, including
setup checks and failed runs. The marker alone does not establish a valid score.

## Reading the numbers

The benchmark compares each controller state with the 28 bytes at its source
index. An incomplete replay, a lost transition, a missed checkpoint or excessive
timing drift invalidates the run.

- **Average rendered FPS** divides the number of presentation intervals by
  their combined duration. Only complete, valid windows between
  `benchmark: started` and `benchmark: handoff` count. Windows crossing into
  manual play are excluded. Below 90% coverage, `rendered_fps` is `null`
  and the benchmark reports that FPS is unavailable.
- **Frame times** include mean and peak intervals in milliseconds. Counts of
  intervals at least 50, 100 and 500 ms use inclusive thresholds. An interval
  of 500 ms counts in all three groups.
- **1%, 0.1% and 0.01% lows** use the slowest fraction of all retained frames,
  rounded up to a whole frame count. Each low divides that count by the combined
  duration of those frames in seconds. A small sample can move the 0.01% low
  considerably. All three are unavailable if individual frame data is incomplete.
- **Resource usage** includes average and peak readings. Game CPU is process
  time relative to the available logical processors. Game RAM is the resident
  working set. The engine samples GPU activity and local VRAM use. Periodic
  samples can miss brief peaks. Missing counters appear as unavailable.
  The engine keeps logging during manual play, which is excluded from all metrics.

## How the replay stays synchronized

### Opening menus

The original recording begins at tick zero, after menu navigation. Three seconds
after preload the benchmark starts confirming menus. Two successive stable
rendering reports suggest a menu is waiting for input. On the first screen,
both reports must show 37 to 39 draw calls per frame (38 observed on the legal
notice). The benchmark moves the left stick down twice to select Next and
presses A. On subsequent stationary pages it tries one move down followed by A,
up to 16 sequences overall. Draw counts depend on the screen. Check
`benchmark: menu` lines in `play.log.err` for the commands sent. Tick zero ends
menu navigation. If the menus never advance, the run stops without a score.

### Inputs and checkpoints

`bin/prologue.csv` stores changes to buttons, triggers and axes. The benchmark
restores each held state and neutral span through tick 36,841. The SHA-256
of the LARPPAD1 stream is
`989c69996b7ebdd6c759edab8dcb8e4f7f61e7739bc12d3881345100d8df846d`.
The engine also checks its BLAKE3 digest before starting.

`bin/prologue-us.csv` holds the original intervals, read left to right and
top to bottom. Both the script and the engine check the timing data. After
loading, the engine selects the original input corresponding to elapsed
monotonic time on each tick. It can repeat values or skip intermediate analog
samples while preserving button transitions and trigger and stick engagement
and release. Rendering proceeds independently.

Inputs stay neutral until the expected checkpoint before each active section.
The benchmark watches only the current session. Check `benchmark: anchor` lines
for synchronization events. A missing checkpoint eventually stops the run
without a score.

| Source tick | Checkpoint in the preceding neutral span |
|---|---|
| 12,587 | Fourth player profile write. |
| 20,315 | Transition before aiming, estimated from 12 consecutive rendering reports. |
| 31,305, manual control | Second mission save write. |

The engine checks all 36,842 states but replays only indices 0 through 31,304.
The final automatic input is neutral. At tick 31,305, about 17 minutes and
37 seconds into the recording excluding menus, the engine hands over control
without sending the first boat acceleration. The third checkpoint adjusts the
actual handoff time. The number of real ticks varies with FPS. The engine
schedules shutdown from the handoff even if scoring fails. The report's
`automatic_shutdown` field indicates whether the expected shutdown was confirmed.

The report checks both active spans and the final left trigger hold (10.516 s).
The tolerance is 150 ms for durations and the 99th percentile of timing errors,
and 500 ms for the worst error in each span. More than 10% drift in the neutral
span before aiming or before the boat invalidates the score, even if the replay
resynchronizes. These thresholds are empirical. Visual cues can vary with
settings. Position, physics and traffic may still vary between accepted runs.

## Windows packaging

Building `larp` stages benchmark files in `windows-radeon` next to the Cargo
binary. From the repository root, run
`./packaging/windows-radeon/build-update.ps1 -PackageDir <new-folder>`
to assemble an update for the corresponding full Radeon runtime. Runtime
libraries and shaders remain necessary. Never distribute user sessions, saves
or logs.

See also `docs/setup-and-quickstart.md`, `docs/environment-variables.md`,
`docs/controls-and-input.md` and `tools/frame-report/README.md`.
