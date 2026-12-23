# Compare frame timing windows

Run with Python 3.9 or newer. Give the log, a start (inclusive), an end
(exclusive) and a new output stem. Use the same scene and settings for each run.

    python frame_report.py run.log 2026-01-01T09:00:00-03:00 2026-01-01T12:02:00Z sample
    python -m unittest

This example selects two minutes starting at noon UTC. Both boundaries and
the presentation summary timestamps must include `Z` or a numeric offset
such as `+05:30`. Fractions of a second may contain up to six digits. The
tool compares instants in UTC and writes UTC timestamps ending in `Z`.
It rejects missing offsets, invalid timestamps and empty or reversed intervals.

The CSV keeps individual reports, selected by the timestamp of the presentation
summary. The JSON gives FPS from frame-weighted milliseconds, the median of
window P95 values and the largest reported interval. A full-run P95 cannot be
reconstructed from window percentiles. Boundaries select whole reports.

Optional GPU columns need LARP_CARD_TIMES=1 and a matching frame count.
The logger lists only the heaviest zones. A missing zone stays unknown and
coverage counts reports containing each metric. Queue waits may overlap.

## Prologue replay and incident reports

From the repository root, use the completed run directories. Keep the new
output directory outside both archives. The second command writes
`windows.csv` and `comparison.json` and refuses to overwrite an existing run.

    python tools/frame-report/incident_report.py candidate/incidents.csv
    python tools/frame-report/compare_replays.py reference candidate comparison
    python tools/frame-report/sustained_report.py candidate slowdowns

The v4 score covers the whole measured route. Use `matched_by_phase` for the
subset with similar camera, controls and workload. Check blockers and rejected
sections before comparing, especially during turns. A partial CSV retains
its readable prefix. The footer distinguishes an incomplete trace from a
complete recording with dropped samples.

The third command writes `episodes.json` and `timeline.csv` in a new directory.
It reports the worst 36 intervals, frames completed in the worst full 30 s
and clusters of at least ten intervals over 100 ms lasting at least 2 s.
A single short recovery can connect clusters. Gaps always break a cluster.
These diagnostics do not replace a missing or rejected official score.

Since 0.2.4 the runtime automatically records a bounded light trace during replay.
For a separate experiment, place a single word in `benchmarks/runtime-024.txt`
next to the active directory. Use `off` to skip recording, `deep` for indirect
argument snapshots, or `reference` for the 0.2.3 allocation and priority
paths with the current diagnostics. Remove the file after the experiment.
Since 0.2.5 the reference switch also disables fragmented geometry mappings.
On 0.2.6 it additionally disables speculative reuse of small texture holes.
It leaves the range allocator protection, shader changes and small pipeline
blob cache in place. Compare releases with the original binaries.

The optional `mip_holes` event counts small textures considered while
precreation was paused, attempts admitted, placements completed, bytes
placed, failed attempts and cumulative worker microseconds (when timed).
The sampling boundary can split concurrent attempts. A successful placement
does not publish the texture before its copy completes. A miss defers to
the usual on-demand path.

On native Radeon, `pipeline blobs: small entries loaded` reports the estimated
reserved capacity of the in-memory index. `changed_bytes` counts stored slices,
including any unchanged bytes between the first and last differences. A
payload of a different length is stored in full.
Check `pipeline blobs: small index under pressure` for the decision
when retention pauses. A hit means that bytes were retrieved. Check driver
acceptance, compilation and in-play wait times separately.

The optional `geometry_tiles` event describes a successful 4 MiB reserved
geometry allocation after a contiguous miss. Fields a through d are the
heap generation, requested bytes, physical range count and remaining free
bytes in that heap. The ranges share one virtual chunk and retire together.
The event cannot tell how long a new heap would have taken to create.

### Gameplay and replay diagnostics since 0.2.5

The launcher's Detailed GPU timings setting defaults to `on` and keeps the
stage, pass, lighting and host reports. Choose `pacing` for an independent
measurement of presentation intervals with these probes disabled
(`LARP_GPU_STAGE_TIMES=pacing`). The timing worker still records windows,
interval counts and rolling lows. There is no GPU breakdown in this mode.
`off` disables the worker. The separate replay launcher requests full
timings regardless of this setting.

For gameplay, use `Gameplay frame intervals` in the worker log. Concatenate
disjoint `values_us` arrays in order, ignore zeros, check `intervals_lost`
and verify the sum of the sample counts. For a 1% low, take the reciprocal
of the mean of the largest ceil(N/100) intervals. For 0.1% use ceil(N/1000).
Never average rolling lows. A terminal stall without another presentation
does not contribute a completed interval. Replay keeps its own `Benchmark
frame intervals` and process samples.

On native Radeon outside PIX, a prepared `small-blobs-v1.bin` in the
adapter and driver specific plain Windows cache can serve small blobs
from memory. The original files stay in place. The optional index is
discardable and a missing or invalid index falls back to ordinary reads.
`small_blob_hits` covers the process and `in_play_small_blob_hits` covers
play. Both count lookup hits before the driver accepts or rejects a blob.
Neither measures compilations avoided or time saved.

The `probe_owner` event samples the final ActivateRays bindings at recording
time every seventh frame (every frame in deep mode) and when a priority
request is made. Slots 28 and 50 belong to table 0 and 114 denotes table 1,
entry 14. A zero copy ID indicates an unresolved view. The placement and
hint occupy the low and high bytes of field c. Fields d through f are the
copy length, relative offset and view length in bytes. An accepted priority
hint does not establish physical residency or command execution. Do not join
these samples to delayed GPU timings by proximity. `card_live` and
`card_space` describe allocation counters, not DXGI usage.

The last complete pair of process samples can describe a short segment of
a long interval. CPU totals cover all process threads or the last presenting
thread, respectively. Process I/O includes buffered operations and does not
imply physical disk access. Page faults include soft faults. A gap in both
queues does not identify a blocking API. The mirror breakdown groups lookup
and stripe acquisition, record decoding, registry decisions, and publication.
The maximum per-slot duration overlaps these totals. For storage completions,
match `storage_status` fields c, d and submission to `storage_poll` fields a, b
and e only for a nonzero generation. This event uses no graphics queue.
