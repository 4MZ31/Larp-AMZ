# Radeon frame pacing reports

Use the same Series launcher, output resolution, FSR quality, XeSS mode, driver, route and overlay state for comparisons. Record the start and end of gameplay. Keep the warm cache consistent across runs. A different executable may rebuild the startup manifest even when the shader and pipeline keys are unchanged.

## Finding a hitch

1. Locate a long interval in the ordinary play log. The host timestamps are UTC. The line covers the preceding reporting period, usually about five seconds.
2. In the corresponding GPU log, match the collection time in `captured_unix_us` and the title frame count. Use `window` to join rows from the same process. A busy counter or full queue defers collection and combines windows. Check `intervals_lost` and the `GPU report completed` footer.
3. Find the `Host execution timings` row for `Present / title_interval`. Compare its `peak_frame` and `peak_us` with the rest of the window and adjacent windows. The frame is the title frame token observed when measuring, not a GPU fence ID. A worker can finish after the frame that submitted its work. A recording concurrent with collection can split counts and totals between windows.
4. Check pipeline waits, commit headroom and the XeSS session counters in the ordinary log. Compare several occurrences before attributing a stall to a stage.

| Host group | What it measures |
| --- | --- |
| Prepare | Six consecutive CPU stages from write tracking through card preparation. Rechecks exclude the time spent settling work. These stages can be summed. |
| Settle | How long callers wait for pending work, grouped by the reason for the wait. |
| Relay | Graphics and compute fence waits and completion work on the background thread. Landing includes fetch time. |
| Submit | Submission lock waits, synchronous work including its fence, and separate fence and fetch measurements. |
| Present | Time between title presents and CPU time inside the XeSS proxy Present call, split by confirmed 2x status. |

The groups overlap. A fence wait can occur inside another measurement. `peak_us` measures the largest individual call. `ms_per_present` divides the window total by title presentations. The sampled XeSS queue duration is a separate GPU measurement.

## Comparing versions

Use the rolling lows only after `complete_minute=true`. Each low is the reciprocal of the mean duration of the slowest fraction of rendered frames. Consecutive minute samples overlap. Count windows with a maximum of at least 100 ms separately from the number of slow frames.

`lighting_markers_saved` counts adjacent boundaries omitted because the lighting signatures were identical within the same command list. Compare lighting time per title present and accounted ticks. Span counts may change even with identical GPU work. The shader code, shader cache keys and native pipeline blob scope are unchanged.

The watchdog prints `pipelines: live waits` when counters change. Memory headroom is a point sample of Windows commit. The retention guard remains latched after it trips. The reported structure sizes exclude indirect allocations and driver memory.

## Long frames in v14

Use `Frame pacing: interval counts` to count rendered intervals in each disjoint report window. Each threshold is inclusive. A 260 ms interval increments the 50, 100 and 250 ms columns. Sum one column across completed windows, keeping restarts separate. Check `intervals_lost` and the ending timestamp. A partial window at exit may be absent. Generated frames do not enter these counts.

For an interval of at least 100 ms, find `Hitch history` and join `Hitch frame` to `Hitch transfers` by process and `seq`. Up to four earlier and three later intervals can appear in adjacent windows. Overlapping incidents share context. The buffer holds 64 rows per collection. Check `dropped_rows`. A busy recorder can skip a sample to avoid delaying presentation. Use interval counts for totals.

- `trigger_unix_us` marks the observation of a long interval. `inside_present_us` runs from the current title Present entry to the meter sample on that thread, bounded by the interval. The remaining `before_present_us` includes the tail of the previous call and work between calls. If the matching entry is unavailable, both fields are absent.
- Counter deltas describe work that finished between samples. Several threads may contribute. A long relay fence alone does not establish that the title waited. Check Settle, Submit, Pacing and Present alongside it.
- Upload divides Prepare/uploads into pieces, textures, objects, batch, signal and tiles. Texture details belong to Upload/textures. CopyBatch/gather and send cover parts of Upload/batch. Queue timings measure the CPU cost of recording a driver Wait. GPU idle time cannot be inferred from that cost.
- `Host transfer volumes` groups buffer bytes by class, counts texture copy regions and records why queue waits were issued. Texture regions have no byte estimate. Counters are sampled independently near window boundaries.
- `RT batch timings context` counts title build/update calls and input descriptions before validation. Equal or decreasing scratch starts require a sorted index and count as unordered. Internal rebuilds are excluded. Compare the longest lighting, phase 36 and RT build spans in GPU ticks on the same queue. When the marker budget runs out, `marker_capacity_max_span_start` names only the start of a mixed span.

In the ordinary log, `pipelines: memory pressure` samples Windows memory about every 500 ms. Each five-second report pairs process, scratch and pipeline counts with the lowest observed system commit headroom. The minimum free physical memory can occur at a different time. The 4 GiB guard pauses additional retention for the rest of the process. It leaves live pipeline lifetimes intact.

## Reading the v15 reports

Start with the same Series profile and warm cache. A pipeline encountered during the previous session may already be available at startup. Count newly encountered pipelines separately before interpreting fewer stalls as a scheduling improvement.

1. In the ordinary log, look for `PSO wait breakdown` on waits of at least 25 ms for another pipeline producer during play. Use the PSO key, frame and timestamp to group concurrent waiters. Compare the longest wait for each incident. Adding simultaneous waits overstates the stall. Missing recent creation records are reported separately. The timing history is bounded.
2. `queue_to_make_us` covers the time between enqueue and creation start when both events were observed. `make_us` covers creation through the start of publication. Blob lookup, driver load and driver compilation are parts of this time and can include retries. `publish_to_resume_us` includes publication, notification and scheduling after the waiter began. New native Radeon mesh jobs in play have precedence over speculative graphics work. Requested jobs and compute work retain their priority.
3. Join `Hitch textures` and `Hitch CPU and memory` to the two earlier hitch rows by process and sequence number. Mips separates gathering, dependencies and opening, recording, submission, retirement and descriptor updates. Drain separates preparation, recording, submission and retirement. Each duration counts work completed during the interval and can include work on other threads. Texture allocation bytes include failed requests and speculative arenas. System heap bytes count successful new heaps only.
4. On native Radeon, below 1 GiB of system commit headroom, new upload, readback and shared buffer heaps use 64 MiB instead of 128 MiB. At 2 GiB or more they return to 128 MiB. Existing heaps keep their original capacities. The separate 4 GiB pipeline retention guard stays latched. Watch `Host system heap creations`, heap creation time and allocation failures together. Smaller heaps can increase creation frequency.
5. A hitch row carries the most recent available feeder sample. Compare `sample_unix_us` with the incident timestamp. Many rows can share one sample. `process_faults` is the cumulative 32-bit process page fault count, including soft faults. A limit change or at least 32,768 faults between samples produces an ordinary log entry. Neither event alone proves disk activity.
6. `signature_direct_hits` counts lighting labels resolved without a full hash lookup. Compare it with `lighting_spans` and verify that `accounted_ticks` still equals `lighting_ticks`. This optimization reduces CPU profiling work. The shaders and marker budget are unchanged.

The unit-W geometry shader is checked against its pinned BLAKE3 digest in both locations. A missing or mismatched primary file triggers a second lookup in `bin/radeon`. Check for `verified unit-W GS` and then `unit-W GS active`. A generic shader remains available if neither copy verifies or the driver refuses the specialization. The packaging script checks SHA-256 separately and never overwrites an existing conflicting file.
