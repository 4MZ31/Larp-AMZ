# Radeon route comparison

Use Python 3.9 or newer in this directory. Keep one session in each log
directory, including `gpu-timings.log` and `play.log.err` (or the merged
`play.log` after a normal exit). Preserve the files before restarting.

1. Pick two saved starting points. For the southern route, drive past water,
   trees and traffic. For the city route, drive the same streets at night.
   Record the route, weather, camera and the start and end times with UTC
   offsets. Allow the game to settle before starting each five-minute run.
2. Keep the Series profile, GPU, driver, overlay, FSR Native at 2560 × 1440,
   frame generation off and 60 FPS target fixed. Keep the first visit separate. Warm
   each build on the route, then alternate builds for three runs each.
   Compare the median and range by route. Note visible artifacts separately.
3. Use timestamps from each run. Omit `--compare` for one run.

```powershell
python route_report.py --no-fg baseline/logs 2026-01-01T10:00:00Z 2026-01-01T10:05:00Z --compare candidate/logs 2026-01-01T11:00:00Z 2026-01-01T11:05:00Z
python -B -m unittest
```

The tool selects whole completed GPU reports by midpoint in the requested
half-open interval. It uses the closest [host summary](README.md) within
250 ms with matching interval and presentation counts. It excludes merged
or lost windows, fewer than 1,000 draws per frame, and FSR coverage
below 95%. With --no-fg both routes require zero captures and zero confirmed
2x frames. Without it the legacy filter requires at least 95% capture coverage.
Confirm settings and the active resolution in the startup log separately. Check skipped reports and retained seconds before
comparing. This filter can hide failures and light scenes.

From v17, dependencies groups observed samples by title interval (under
50 ms, 50 to under 100 ms, at least 100 ms). Presenter averages use paired
endpoints on the same thread. Relay and upload work may run concurrently.
Capacity is part of settle. Do not sum these fields. Check sample counts
against frames, since a busy recorder may miss samples. Older logs return
an empty dependencies object.

Rendered FPS uses total frames divided by retained seconds. Compare
`confirmed_2x` with `frames` for XeSS coverage. Physical display cadence
requires a separate measurement. `ms50_lt100` excludes 100 ms and above.
`ge100` includes `ge500`. The peak is in microseconds. GPU times are weighted
by frames and omitted if any retained window lacks the metric. The
`night_compute` entry tracks `CS_IrradianceCache_Shade` (`a53a7977fe762268`) in all scenes.
`rolling_minutes` counts overlapping complete minute reports inside the
requested interval with enough contiguous accepted frames. The two median
lows summarize those reports. They are null when no full minute qualifies.
See the [frame pacing guide](../../packaging/windows-radeon/frame-pacing.md)
for incident-level interpretation.
