# Prologue benchmark

Select **Series X** or **Series S** in the launcher. Open **Benchmark**,
choose **Check setup** to verify the installation without starting the game,
then choose **Run benchmark**. Each run starts without mission saves.
The benchmark replays the prologue automatically.

**Leave the controls untouched, including at the boat.** The game runs in
borderless fullscreen on the selected monitor. It replays and scores the
entire recording, including the final 56.681 seconds on the boat. The game
closes automatically where the recording ended. You do not need to press F8.

> **If the character gets stuck in prison**, close the game, wait for the
> launcher to report that the run stopped, then select **Run benchmark** again.
> Your PC hardware and actual frame rate (FPS) can affect the timing of recorded
> inputs. Discard the run if the character keeps walking into a wall or cannot
> get past an obstacle.

Results appear in the launcher once the game closes. Choose **Open report folder**
to inspect the files for this run. Compare only version 4 reports with
`scope = prologue_with_boat`, `comparable = true`, matching `source_sha256`,
`timing_sha256`, `fresh`, settings and similar cache conditions. Version 3
stopped scoring before the boat, even when it used the same recording.

## Before you start

- Select the game folder and close any other game sessions.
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

The benchmark stops measuring at the end of the last recorded input and waits
for a clean shutdown before writing the report. Each run has its own folder under
`benchmarks/runs/<UTC timestamp>/`. Even if a run was interrupted, the next one
starts with a separate copy of the benchmark preset. Manual saves stay in that
run's folder. The benchmark never imports your regular saves or storage.
The benchmark reuses the installation's shader and pipeline caches automatically.
To prepare known entries first, open **Shaders and pipelines** and select
**Precompile**. Both the launcher and `benchmark.cmd` use `cache/shaders` and
`cache/pipelines`, including a custom `pipeline_cache_dir` in the installation's
`settings.ini`. **Check setup** logs both resolved paths in `check.log`.

The benchmark may add missing entries to the shared caches. Old benchmark-only
pipeline folders are left untouched. Prepared images and DirectStorage still use
`benchmarks/cache/`. A new executable may need one pass to rebuild its fast
lookup table. A different GPU, driver or shader configuration may require more
work. The game still creates live graphics objects on startup.

The `graphics_cache` field in new reports is `installation`. Older reports without
that field used a separate cache. Compare runs with matching cache conditions.
The field identifies the cache source, not the number of hits.

| File | Contents |
|---|---|
| `result.json` | Build identity, settings, input verification and measurements. Check `comparable` before using a score. |
| `replay.bin` and `inputs.bin` | Full reference and controller states delivered through the final boat input. |
| `timeline.bin` | Recorded intervals in microseconds. |
| `source.csv` | Source index for each actual tick in the order of `frames.csv`. |
| `frames.csv` | Zero-based tick, monotonic time in microseconds and observed render frame number. |
| `views.csv` | Optional camera diagnostics during the three active sections. Each row gives the real tick, sample age in microseconds, camera position and viewing direction. |
| `play.log.err`, `gpu-timings.log` | Engine log and presentation windows. |
| `check.log` | Setup check only. No score. |
| `rejected.json` | Reason a run stopped before producing a report. |

After archiving a session, Python writes `LARP_BENCH_ARCHIVE=<UTC timestamp>`
on its own line. This identifies the folder for that specific run, including
setup checks and failed runs. The marker alone does not establish a valid score.

The runner exits with code 0 for a successful check or a comparable result.
Code 3 identifies an archived, completed run without a score. The launcher
opens its report and explains the failed check. An execution or archive error
returns code 1. The launcher never substitutes an older report.

## Reading the numbers

The benchmark compares each controller state with the 28 bytes at its source
index. An incomplete replay, a lost transition, a missed checkpoint or excessive
timing drift invalidates the run.

A completed run can show **Not comparable · No score**. If the route timing
drifts but the inputs, progression and measurement coverage pass their checks,
`diagnostic_metrics` contains the observed frame and resource data, including
any delay. The score stays unset (`performance.rendered_fps = null` and
`comparable = false`). Never compare these measurements to a completed route.
If reliable measurements are unavailable, the report shows only the reason.

- **Average rendered FPS** divides the number of presentation intervals by
  their combined duration. Only complete, valid windows between
  `benchmark: started` and `benchmark: end of inputs` count. Windows crossing into
  shutdown are excluded. Below 90% coverage, `rendered_fps` is `null`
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
- **Cache reuse** separates startup from the replay. The first column covers
  process startup through tick zero. The second covers the recorded route.
  Shader reuse divides translation cache hits by hits plus misses. Pipeline
  reuse divides creations from accepted cached blobs by all counted pipeline
  creations. Entries skipped during preparation do not count as creations.
  Each percentage includes the reused and total counts. A zero denominator
  shows **No requests**. These counters measure work reused on this machine.
  They cannot establish texture quality or shader coverage across the game.

## How the replay stays synchronized

### Opening menus

The recording begins at tick zero, after menu navigation. If a local
`benchmarks/startup-profile` is installed, the runner verifies its six files
against the local manifest and copies only the player and settings containers.
The engine sends one start press after preload and skips menu navigation.
The report records `fresh = false`. Never distribute this private profile.

Other installations start with a fresh profile (`fresh = true`). Three seconds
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
restores each held state and neutral span through tick 32,965. The SHA-256
of the LARPPAD1 stream is
`c5cfa20a94f39da73e83cc025754a1a07fa993265a9124dc57b7aa4a64530d23`.
The engine also checks its BLAKE3 digest before starting.

`bin/prologue-us.csv` holds the original intervals, read left to right and
top to bottom. Both the script and the engine check the timing data. After
loading, the engine selects the original input corresponding to elapsed
monotonic time on each tick. It can repeat values or skip intermediate analog
samples while preserving button transitions and trigger and stick engagement
and release. The recorded sticks have small offsets at rest. For transition
detection, a stick engages when either axis exceeds 0.03 in absolute value.
The original values are preserved. Even the smallest trigger press counts.

The prison walk starts its clock on the first delivered movement at source
tick 12,538. Until the release at 17,119 the replay first selects the closest
sample in time, looking ahead by at most 25 ms. During camera-only turns
it tracks how far the stick was held over time. To limit accumulated turning
error, it can select an adjacent recorded sample within 50 ms of the target.
This adjustment cannot skip a button, trigger or stick transition, move
backwards or change a movement input. A stall over 100 ms clears the error.

On supported builds the benchmark can also record the view reported by
the upscaler, without saving images. The view log omits stale samples and
stops with the last input. Camera position can differ from character position.
The benchmark does not use this log to award or restore a score.

The second section starts when the game receives the aim input at
20,343. Through the release at 22,708 the replay also limits the lookahead
to half the last simulation interval. This keeps camera turns close to their
recorded timing even when the game polls the controller more often. When the
pre-aim scene first matches at the edge of a reporting window, the runner
refines the time estimate using the preceding part of that window. The same
scene checks still apply. The recording has no world positions, so collisions
can still change the route.

Inputs stay neutral until the expected checkpoint before each active section.
The benchmark watches only the current session. Check `benchmark: anchor` lines
for synchronization events. A missing checkpoint eventually stops the run
without a score.

| Source tick | Checkpoint in the preceding neutral span |
|---|---|
| 12,538 | First mission save, measured at 325.476 s in the recording. A fresh profile also needs a fourth player profile write for validation. |
| 20,343 | Transition before aiming, estimated from 12 consecutive rendering reports. |
| 31,299, first boat acceleration | Second mission save write. |

The source contains 32,966 states. Tick 31,298 is the last neutral sample
before the boat. The first acceleration starts the final leg at 1,059.441711 s.
The replay reaches tick 32,965 at 1,116.122331 s of source time and holds it
for one simulation tick before shutdown. Loading and checkpoint waits can
change the elapsed time. The number of real ticks varies with FPS.
The runner requires a complete trace, normal suspension and a clean exit.

The report checks all three active spans and the aiming hold (13.641 s).
The tolerance is 150 ms for durations and the 99th percentile of timing errors,
and 500 ms for the worst error in each span. The interval between the last
neutral poll and the first boat acceleration also has a 500 ms tolerance.
More than 10% drift in the neutral span before aiming or before the boat
invalidates the score, even if the replay resynchronizes. The second neutral
span includes any wait on the last neutral tick.
When the original mission checkpoint is available, `timing.neutral[1]`
splits the interval into `mission` (last input release to save) and
`after_mission` (save to the last neutral tick before the boat). The reference
durations are 69.70 and 212.72 seconds. A delay reported at tick 31,298 can
therefore originate earlier in the route.

These thresholds are empirical. Visual cues can vary with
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
