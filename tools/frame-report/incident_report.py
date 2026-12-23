"""Summarize retained benchmark incidents. Context at collection does not imply causality."""
import argparse
from collections import Counter, OrderedDict, deque
import heapq
import json
from pathlib import Path

HEADER = b"us,frame,source,phase,submission,queue,tid,event,a,b,c,d,e,f,trigger\n"
ACTIVATE = 0x39F0E9AEB156A61C
MAX32, MAX64 = (1 << 32) - 1, (1 << 64) - 1
LIMIT, PENDING, TOP = 64 << 20, 1024, 10
# Light and RT probes share the same list-local ordinal in cardzones/probes.rs.
MAX_PROBES = 8 + 40
OWNERS = ("unresolved", "fed_heap", "committed", "slab", "pieces", "uploaded",
          "other_owned", "card", "mapped", "system")
HINTS = ("none", "pending", "accepted", "declined")
WAITS = {"relay_wait", "synchronous_fence", "capacity_lists", "capacity_results"}
ALERTS = {"frame100", "frame250", "frame500", "long_wait", "over_budget",
          "activation_spike", "turn_gpu", "rt_spike"}
PROBES = {"probe_gpu", "probe_bind", "probe_groups"}
SPAN_LABELS = ("list_start", "after_upscaler", "upscaler", "card_inputs", "pass_overflow",
               "rt_builds", "other_layer", "unscoped", "unknown_scope")


def index(value):
    return None if value == MAX32 else value


def activation(parts):
    context, (shader, start, end, hz) = parts["probe_gpu"]
    if shader != ACTIVATE:
        return None
    _, (frame, prep, tables, resources) = parts["probe_bind"]
    _, (x, y, z, threads) = parts["probe_groups"]
    if (not prep <= start <= end or not hz or MAX64 in (frame, prep, start, end, hz)
            or any(v > MAX32 and v != MAX64 for v in (x, y, z))):
        raise ValueError("Invalid probe")
    # draw.rs packs two u32 table indices per field and three u16 thread counts.
    dims = [(threads >> shift) & 0xFFFF for shift in (0, 16, 32)]
    dims = dims if all(dims) and threads < 1 << 48 else None
    groups = None if MAX64 in (x, y, z) else [x, y, z]
    # 39f0e9aeb156a61c declares 32x1x1. An indirect counter can skip the
    # dispatch. This upper bound says nothing about active lanes or rays.
    ceiling = x * y * z * 32 if groups and dims == [32, 1, 1] else None
    return dict(context, frame=frame, gpu_us=(end-start)*1_000_000 // hz,
                prep_us=(start-prep)*1_000_000 // hz,
                groups=groups, threads=dims, theoretical_threads_max=ceiling,
                tables=[index(tables & MAX32), index(tables >> 32)],
                srv=index(resources & MAX32), uav=index(resources >> 32))


def activity_tail(samples, previous, us, duration, seq, tid):
    """Last complete sampling segment inside one presentation gap, never its entire duration."""
    if len(samples) != 2 or not previous or not previous[0] or not tid:
        return None
    (t0, age0, thread0, birth0, before), (t1, age1, thread1, birth1, after) = samples
    dt = t1 - t0
    # At age >=70 ms the writer samples every 40 ms. Allow one period of jitter.
    if not (previous == (seq-1, tid, t0-age0) and t0-age0 == t1-age1
            and thread0 == thread1 == tid and 0 < birth0 == birth1 < MAX64
            and us-duration <= t0 and 40_000 <= dt <= 80_000 and 0 <= us-t1 <= 80_000):
        return None
    names = ("process_cpu_us", "presenter_cpu_us", "submitted", "completed",
             "read_bytes", "write_bytes", "page_faults")
    delta = {name: b-a if a <= b < MAX64 else None for name, a, b in zip(names, before, after)}
    for key in ("read_bytes", "write_bytes"):
        delta[key + "_per_s"] = None if delta[key] is None else delta[key]*1_000_000 // dt
    return dict(delta, segment_us=dt, before_end_us=us-t1)


def summarize(stream):
    """Single pass. The writer emits unquoted ASCII records and an exact byte count."""
    pending = OrderedDict()
    samples = deque(maxlen=2)
    previous = activity = mirror = None
    alerts, probes = Counter(), Counter()
    best = {k: [] for k in ("frames", "waits", "budgets", "activate_rays")}
    result = dict(status="incomplete", mode=None, losses=None, alerts=alerts, probes=probes)
    size = 0

    def keep(kind, value, row):
        heap = best.setdefault(kind, [])
        heapq.heappush(heap, (value, size, row))
        if len(heap) > TOP:
            heapq.heappop(heap)

    try:
        if stream.readline(512) != HEADER:
            raise ValueError("Invalid header")
        size = len(HEADER)
        while line := stream.readline(512):
            if size + len(line) > 2 * LIMIT or not line.endswith(b"\n"):
                raise ValueError("Trace length")
            fields = line[:-1].decode("ascii").split(",")
            if len(fields) != 15:
                raise ValueError("Invalid event")
            event, trigger = fields[7], fields[-1]
            values = [int(x) for x in fields[:7] + fields[8:14]]
            if min(values) < 0 or max(values) > MAX64:
                raise ValueError("Invalid integer")
            us, observed, source, phase, submission, queue, tid, a, b, c, d, e, f = values
            if phase > 6 or source >= 32_966 or queue > 255:
                raise ValueError("Invalid context")
            if event == "totals":
                if (d != size or e not in (LIMIT, 2 * LIMIT) or size + len(line) > e
                        or f not in (0, 1) or (f and e != LIMIT) or trigger or stream.read(1)):
                    raise ValueError("Invalid footer")
                result.update(losses=dict(dropped=a, evicted=b, limited=c),
                              mode="reference" if f else "deep" if e == 2 * LIMIT else "light",
                              status="loss" if a or b or c else "ok")
                break
            if trigger in ALERTS:
                alerts[trigger] += 1
            context = dict(us=us, observed_frame=observed, source_at_collection=source if phase else None,
                           phase_at_collection=phase, submission=submission, queue=None if queue == 255 else queue)
            # The writer emits each activity/IO pair consecutively with identical context.
            if activity is not None or event == "process_io":
                if event == "process_io" and activity and activity[:7] == values[:7]:
                    age, started, done, cpu, thread_cpu, birth = activity[7:]
                    samples.append((us, age, tid, birth, (cpu, thread_cpu, started, done, a, b, e)))
                else:
                    samples.clear()
            activity = values if event == "activity" else None
            # Only extend a contiguous mirrors -> mirror_time -> mirror_lock chain.
            last, mirror = mirror, None
            if last and last[0] == values[1:7] and last[2] <= us < MAX64 and MAX64 not in values[7:]:
                row = last[1]
                if event == "mirror_time" and row["timing"] is None and f in (0, 1):
                    row["timing"] = dict(stripe_and_preamble_us=a, decode_us=b, registry_us=c,
                                         write_us=d, max_handle_us=e, grouped=bool(f))
                    mirror = (last[0], row, us)
                elif (event == "mirror_lock" and row["timing"] is not None and not (d or e or f)
                      and a <= row["handles"] and c <= b and (a or b == 0)):
                    row["lock"] = dict(contentions=a, wait_ns=b, max_wait_ns=c)
            if event == "mirrors" and tid and b and MAX64 not in values[7:]:
                row = dict(context, duration_us=a, handles=b, repeated=c, writes=d,
                           outgoing=e, kept=f, timing=None)
                keep("mirrors", a, row)
                mirror = (values[1:7], row, us)
            elif event == "gpu_span":
                # The frame is the collection context, never the GPU execution frame.
                if (queue in (0, 1) and 0 < submission < MAX64 and MAX64 not in values[7:]
                        and c < 65536 + len(SPAN_LABELS) and f and (e-d)*100 >= f):
                    duration = (e-d)*1_000_000 // f
                    keep("gpu_spans", duration, dict(context, list_id=a, ordinal=b, phase_code=c,
                         scope="title" if c < 65536 else SPAN_LABELS[c-65536],
                         start_tick=d, end_tick=e, hz=f, gpu_us=duration))
            elif event in ("storage_lookup", "storage_lookup_miss") and MAX64 not in values[7:]:
                # Phase totals are truncated individually. A miss can precede any file read.
                total = c + d + e + f
                keep("storage_lookups", total, dict(context, storage_sequence=a, requested_bytes=b,
                     hit=event == "storage_lookup", index_us=c, prepare_us=d, read_us=e,
                     verify_us=f, measured_us=total))
            elif event == "fence_sample":
                # Each pair is sampled independently. Completed can advance past sent.
                snapshot = context.copy()
                for name, sent, done in (("graphics", a, b), ("compute", c, d), ("copy", e, f)):
                    snapshot[name] = dict(sent=None if sent == MAX64 else sent,
                                          completed=None if done == MAX64 else done, removed=done == MAX64)
                    if done == MAX64:
                        result.setdefault("fence_removed_samples", Counter())[name] += 1
                keep("fence_samples", us, snapshot)
            elif event == "frame":
                if 100_000 < a < MAX64:
                    row = dict(context, interval_us=a, sequence=b, draws=None if c == MAX64 else c,
                               dispatches=None if d == MAX64 else d)
                    tail = activity_tail(samples, previous, us, a, b, tid)
                    if tail:
                        row["tail_activity"] = tail
                    keep("frames", a, row)
                previous = (b, tid, us)
                samples.clear()
            elif event in WAITS and 50_000 < a < MAX64:
                keep("waits", a, dict(context, event=event, wait_us=a))
            elif event == "budget" and 0 < a < b < MAX64:
                keep("budgets", b-a, dict(context, usage_bytes=b, budget_bytes=a, excess_bytes=b-a))
            elif event == "probe_owner":
                # Binding-time samples. No submission yet, so never join them
                # to a GPU timestamp by nearest frame or by table position.
                kind, state = c & 255, c >> 8
                if (a not in (28, 50, 114) or queue != 255 or submission
                        or (not b and any((c, d, e, f)))
                        or (b and (not 1 <= kind < len(OWNERS) or state >= len(HINTS)
                                   or not f or e + f > d or (state and kind not in (1, 2))))):
                    probes["invalid_owner"] += 1
                else:
                    tag = f"binding_{a}_{OWNERS[kind]}_{HINTS[state]}"
                    probes[tag] += 1
                    keep("owner_samples", us, dict(context, slot=a, copy=b or None,
                         placement=OWNERS[kind], hint=HINTS[state], copy_bytes=d,
                         offset_bytes=e, view_bytes=f))
            elif event == "card_live":
                keep("card_live", sum((a, b, c, d, e, f)), dict(context, streamed=a,
                     textures=b, copies=c, fed_heap=d, geometry=e, ray_tracing=f))
            elif event == "card_space":
                keep("card_space", f, dict(context, bind=a, alias=b, frame_gen=c,
                     allocator_free=d, free=e, total=f))
            elif event in ("probe_missing", "probe_aborted", "probe_invalid", "probe_full", "probe_replay"):
                probes[event] += b if event == "probe_full" else 1
            elif event in PROBES and (not submission or queue not in (0, 1) or b >= MAX_PROBES):
                probes["invalid_parts"] += 1
            elif event in PROBES:
                # Ordinals repeat across lists. The readback frame may already be much later.
                key = (submission, queue, a, b)
                if key not in pending and len(pending) >= PENDING:
                    pending.popitem(last=False)
                    probes["evicted_joins"] += 1
                parts = pending.setdefault(key, {})
                if event in parts:
                    probes["invalid_parts"] += 1
                    pending.pop(key)
                else:
                    parts[event] = (context, (c, d, e, f))
                    if len(parts) == len(PROBES):
                        pending.pop(key)
                        try:
                            row = activation(parts)
                        except ValueError:
                            probes["invalid_timings_or_groups"] += 1
                        else:
                            if row is not None:
                                probes["activate_rays"] += 1
                                keep("activate_rays", row["gpu_us"], dict(row, list_id=a, probe_id=b))
            size += len(line)
    except ValueError:
        pass  # Keep the valid prefix. Never infer losses or a mode from a partial file.
    probes["unmatched_joins"] = len(pending)
    for name, heap in best.items():
        result["top_" + name] = [row for _, _, row in sorted(heap, reverse=True)]
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    try:
        with parser.parse_args().trace.open("rb") as stream:
            result = summarize(stream)
    except OSError:
        result = {"status": "unreadable"}
    print(json.dumps(result, indent=2))
    return 0 if result["status"] in ("ok", "loss") else 2


if __name__ == "__main__":
    raise SystemExit(main())
