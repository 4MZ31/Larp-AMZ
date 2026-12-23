//! Additional GPU boundaries for selected commands. Their queries have a
//! separate allowance at the far end of each title list's existing heap.
//! Never change the marks or denominator of the regular stage report.
use super::{HostList, Stamps};
use crate::incident;
use std::sync::atomic::Ordering;
use windows::Win32::Graphics::Direct3D12::{D3D12_QUERY_TYPE_TIMESTAMP, ID3D12GraphicsCommandList, ID3D12Resource};

const ACTIVATE: u64 = 0x39f0_e9ae_b156_a61c;
const LIGHTS: u32 = 8;
// The heaviest observed list had 39 build batches. Never borrow the
// lighting allowance. Empty slots add no EndQuery or resolved bytes.
const BUILDS: u32 = 40;
const INITIAL: usize = 16;
pub(super) const EXTRA: u32 = LIGHTS * 3 + BUILDS * 2;

#[derive(Default)]
pub(super) struct Probes {
    // Reserve the original small capacity first. Grow once for busy lists
    // and retain that capacity across resets.
    spans: Vec<Span>,
    pub(super) used: u32,
    builds: u32,
    dropped: u32,
    owner: Option<(u64, usize)>,
}

struct Span {
    frame: u64,
    first: u32,
    count: u32,
    work: Work,
}

enum Work {
    Build(u64),
    Light { hash: u64, binding: [u64; 3], args: Arguments },
}

pub(crate) enum Arguments {
    Direct([u32; 3]),
    Indirect { buffer: u64, offset: u64, max: u32, stride: u32, counter: Option<u64>, copied: bool },
}

impl Probes {
    pub(super) fn reset(&mut self) {
        self.spans.clear();
        self.used = 0;
        self.builds = 0;
        self.dropped = 0;
        self.owner = None;
    }

    fn reserve(&mut self, work: Work, frame: u64) -> Option<u32> {
        let n = self.spans.len() as u32;
        let build = matches!(work, Work::Build(_));
        let full = if build { self.builds == BUILDS } else { n - self.builds == LIGHTS };
        if full {
            self.dropped = self.dropped.saturating_add(1);
            return None;
        }
        if self.spans.len() == self.spans.capacity() {
            let goal = if n == 0 { INITIAL } else { (LIGHTS + BUILDS) as usize };
            self.spans.reserve_exact(goal - n as usize);
        }
        self.spans.push(Span { frame, first: self.used, count: 1, work });
        self.used += 1;
        self.builds += u32::from(build);
        Some(n)
    }

    // Only the most recent scope may advance. A failed prepare therefore
    // leaves one initialized timestamp, never a hole in the resolve range.
    fn next(&mut self, index: u32) -> Option<u32> {
        if index.checked_add(1)? as usize != self.spans.len() {
            return None;
        }
        let span = self.spans.last_mut()?;
        let limit = if matches!(span.work, Work::Build(_)) { 2 } else { 3 };
        if span.count == limit {
            return None;
        }
        span.count += 1;
        self.used += 1;
        Some(self.used - 1)
    }

    pub(super) fn resolve(&self, list: &ID3D12GraphicsCommandList, stamps: &Stamps) {
        if self.used != 0 {
            let at = stamps.count - EXTRA;
            // SAFETY: single-writer list. We emitted one EndQuery per
            // occupied slot, distinct from all normal timestamps.
            unsafe {
                list.ResolveQueryData(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, at, self.used, &stamps.back, u64::from(at) * 8);
            }
        }
    }

    fn submit(&mut self, number: u64, queue: usize) {
        // A queue serializes its writes to the same readback. Across
        // queues we have no such proof, and multiple executions within
        // one submission are indistinguishable. Skip both until reset.
        let ambiguous = self.owner.is_some_and(|(previous, q)| previous == 0 || q != queue || previous == number);
        self.owner = Some((if ambiguous { 0 } else { number }, queue));
    }

    pub(super) fn owns(&self, number: u64, queue: usize) -> bool {
        number != 0 && self.owner == Some((number, queue))
    }

    pub(super) fn valid(&self, number: u64, queue: usize) -> bool {
        // Ordinary untracked stage reports may still read a list, but
        // must never attribute a submission to it in the incident trace.
        (self.used == 0 && self.owner.is_none()) || self.owns(number, queue)
    }
}

fn capture(list: &HostList, work: Work) -> Option<u32> {
    let mut m = list.zones.marks();
    if !m.on || m.closed != 0 || m.truncated || !m.stamps.as_ref()?.probes {
        incident::emit("probe_missing", 0, 255, [list.id(), incident::frame(), 0, 0, 0, 0]);
        return None;
    }
    let at = m.probes.used;
    let lighting = matches!(work, Work::Light { .. });
    let index = m.probes.reserve(work, incident::frame())?;
    if lighting {
        incident::around_probe(list.id(), u64::from(index));
    }
    let stamps = m.stamps.as_ref()?;
    // SAFETY: open list with a separate reserved query range.
    unsafe { list.list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, stamps.count - EXTRA + at) };
    list.zones.has_probes.store(1, Ordering::Release);
    Some(index)
}

pub(crate) fn rt_begin(list: &HostList, batch: u64) -> Option<u32> {
    if !incident::enabled() || !super::stage_times() {
        return None;
    }
    capture(list, Work::Build(batch))
}

pub(crate) fn advance(list: &HostList, probe: Option<u32>) {
    let Some(index) = probe else { return };
    let mut m = list.zones.marks();
    let Some(at) = m.probes.next(index) else { return };
    if let Some(stamps) = &m.stamps {
        // SAFETY: the previous call on this open list reserved all
        // remaining slots for the command, including the final stamp.
        unsafe { list.list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, stamps.count - EXTRA + at) };
    }
}

pub(crate) fn prepare(
    list: &HostList,
    shader: &str,
    args: Arguments,
    binding: impl FnOnce() -> [u64; 3],
) -> Option<u32> {
    if !incident::enabled() || !super::stage_times() {
        return None;
    }
    let hash = match shader {
        "39f0e9aeb156a61c" => ACTIVATE,
        "cb6adcc6da2613ff" => 0xcb6a_dcc6_da26_13ff,
        "f22a76fcb967ee59" => 0xf22a_76fc_b967_ee59,
        _ => return None,
    };
    capture(list, Work::Light { hash, binding: binding(), args })
}

// In deep mode only, snapshot the argument at its point of consumption.
// No ordinary-stage probing uses the second half of the readback; full
// LARP_CARD_TIMES has its own probe there and is deliberately excluded.
pub(crate) fn snapshot(list: &HostList, probe: Option<u32>, buffer: &ID3D12Resource, offset: u64) {
    let Some(index) = probe else { return };
    if !incident::deep() || super::times() {
        return;
    }
    let (back, destination) = {
        let mut m = list.zones.marks();
        let Some(span) = m.probes.spans.get_mut(index as usize) else { return };
        let Work::Light { args: Arguments::Indirect { max: 1, counter: None, stride, copied, .. }, .. } = &mut span.work else {
            return;
        };
        // One valid dispatch record, not a counted or split sequence.
        if *stride < 12 || !offset.is_multiple_of(4) {
            return;
        }
        // SAFETY: the indirect argument buffer is live through execution.
        let width = unsafe { buffer.GetDesc() }.Width;
        if offset.checked_add(12).is_none_or(|end| end > width) {
            return;
        }
        let slot = u64::from(index) * 16;
        // The extra query range alone guarantees at least two u64
        // per possible command in the second half of the readback.
        if slot + 12 > u64::from(EXTRA) * 8 {
            return;
        }
        *copied = true;
        let Some(stamps) = &m.stamps else { return };
        (stamps.back.clone(), u64::from(stamps.count) * 8 + slot)
    };
    crate::barriers::wait(list, crate::barriers::Wait::CopyBefore);
    // SAFETY: both buffers are held through list completion. The
    // destination is in the second half, in the checked 16-byte slot.
    // Only the first three u32 count words are copied, no shader data.
    unsafe { list.list.CopyBufferRegion(&back, destination, buffer, offset, 12) };
    crate::barriers::wait(list, crate::barriers::Wait::CopyAfter);
}

pub(crate) fn submitted(list: &HostList, number: u64, queue: usize) {
    let tracked = list.zones.has_probes.load(Ordering::Acquire) != 0;
    if tracked || (incident::enabled() && super::stage_times()) {
        // An ordinary stage interval can be slow even with no selected
        // command. Serialize ownership changes with the reader before
        // ExecuteCommandLists. Keep tracking replays until list reset.
        let mut m = list.zones.marks();
        if tracked || (m.closed != 0 && !m.truncated) {
            m.probes.submit(number, queue);
            if !tracked {
                list.zones.has_probes.store(1, Ordering::Release);
            }
        }
    }
}

fn duration_us(start: u64, end: u64, hz: u64) -> Option<u64> {
    (end.checked_sub(start)? as u128 * 1_000_000).checked_div(u128::from(hz))?.try_into().ok()
}

impl Probes {
    pub(super) fn landed(&self, list: u64, number: u64, queue: usize, stamps: &Stamps, bounds: (u64, u64)) {
        if self.used == 0 {
            return;
        }
        let q = queue as u8;
        let hz = crate::host::host().and_then(|host| host.stage_clock_hz(queue)).unwrap_or(0);
        // SAFETY: called after the matching submission fence, before
        // reclaiming this list and under the same mutex as submitted().
        let ticks = unsafe { std::slice::from_raw_parts(stamps.at.add((stamps.count - EXTRA) as usize), self.used as usize) };
        if ticks[0] < bounds.0 || ticks[ticks.len() - 1] > bounds.1 || ticks.windows(2).any(|pair| pair[0] > pair[1]) {
            incident::emit("probe_invalid", number, q, [list, self.used.into(), 0, 0, 0, 0]);
            return;
        }
        if self.dropped != 0 {
            incident::emit("probe_full", number, q, [list, self.dropped.into(), 0, 0, 0, 0]);
        }
        for (i, span) in self.spans.iter().enumerate() {
            let frame = span.frame;
            let t = &ticks[span.first as usize..(span.first + span.count) as usize];
            match (&span.work, t) {
                (Work::Build(batch), &[start, end]) => {
                    incident::emit("rt_gpu", number, q, [frame, list, *batch, start, end, hz]);
                }
                (Work::Light { hash, binding, args }, &[prep, start, end]) => {
                    // List and local ordinal identify a command even when
                    // two dispatches on this list share a shader and frame.
                    let id = i as u64;
                    incident::emit("probe_gpu", number, q, [list, id, *hash, start, end, hz]);
                    incident::emit("probe_bind", number, q, [list, id, frame, prep, binding[0], binding[1]]);
                    let mut groups = None;
                    match args {
                        Arguments::Direct(dims) => groups = Some(*dims),
                        Arguments::Indirect { buffer, offset, stride, max, counter, copied } => {
                            incident::emit("probe_indirect", number, q, [
                                list, id, *buffer, *offset, u64::from(*max) << 32 | u64::from(*stride), counter.unwrap_or(u64::MAX),
                            ]);
                            if *copied {
                                // SAFETY: snapshot copied one complete record to the
                                // second half for this span, behind the same fence.
                                let at = unsafe { stamps.at.add(stamps.count as usize + 2 * i) };
                                groups = Some(unsafe { at.cast::<[u32; 3]>().read() });
                            }
                        }
                    }
                    let [x, y, z] = groups.map(|d| d.map(u64::from)).unwrap_or([u64::MAX; 3]);
                    incident::emit("probe_groups", number, q, [list, id, x, y, z, binding[2]]);
                    if *hash == ACTIVATE && let Some(us) = duration_us(start, end, hz) {
                        incident::activation(number, q, frame, us);
                    }
                }
                (work, _) => {
                    let key = match work { Work::Build(batch) => *batch, Work::Light { hash, .. } => *hash };
                    incident::emit("probe_aborted", number, q, [list, i as u64, frame, key, span.count.into(), 0]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light() -> Work {
        Work::Light { hash: ACTIVATE, binding: [0; 3], args: Arguments::Direct([1, 2, 3]) }
    }

    #[test]
    fn aborted_bind_and_duplicate_signature_keep_individual_boundaries() {
        let mut p = Probes::default();
        for n in 0..3 {
            assert_eq!(p.reserve(light(), 10), Some(n));
            if n != 0 {
                assert_eq!(p.next(n), Some(3 * n - 1));
                assert_eq!(p.next(n), Some(3 * n));
                assert_eq!(p.next(n), None);
            }
        }
        assert_eq!(p.used, 7);
        assert_eq!(p.spans[0].count, 1);
        assert_eq!(p.spans[2].first, 4);
        assert_eq!(p.next(0), None);
    }

    #[test]
    fn burst_of_builds_preserves_all_lighting_and_readback_slots() {
        let mut p = Probes::default();
        for n in 0..39 {
            assert_eq!(p.reserve(Work::Build(n.into()), 1), Some(n));
            assert!(p.next(n).is_some());
        }
        let capacity = p.spans.capacity();
        for n in 39..39 + LIGHTS {
            assert_eq!(p.reserve(light(), 1), Some(n));
            assert!(p.next(n).is_some());
            assert!(p.next(n).is_some());
        }
        assert_eq!(p.dropped, 0);
        assert!(p.used <= EXTRA);
        assert!((LIGHTS + BUILDS) * 16 <= EXTRA * 8);
        p.reset();
        assert_eq!(p.reserve(light(), 2), Some(0));
        assert_eq!(p.spans.capacity(), capacity);
    }

    #[test]
    fn stage_owner_is_required_even_without_command_probes() {
        let mut p = Probes::default();
        assert!(p.valid(1, 0));
        assert!(!p.owns(1, 0));
        p.submit(1, 0);
        assert!(p.owns(1, 0));
        p.submit(2, 0);
        assert!(!p.valid(1, 0));
        assert!(p.owns(2, 0));
        p.submit(2, 0);
        assert!(!p.valid(2, 0));
        assert!(!p.owns(0, 0));
        p.reset();
        p.submit(3, 0);
        p.submit(4, 1);
        assert!(!p.valid(3, 0));
        assert!(!p.valid(4, 1));
        p.reset();
        assert!(!p.owns(4, 1));
        p.submit(5, 1);
        assert!(p.owns(5, 1));
        assert_eq!(p.used, 0);
    }

    #[test]
    fn disjoint_query_allowances_and_resubmission() {
        let mut p = Probes::default();
        for n in 0..BUILDS {
            assert_eq!(p.reserve(Work::Build(31), 10), Some(n));
            assert!(p.next(n).is_some());
        }
        assert_eq!(p.reserve(Work::Build(31), 10), None);
        for n in BUILDS..BUILDS + LIGHTS {
            assert_eq!(p.reserve(light(), 11), Some(n));
            assert!(p.next(n).is_some());
            assert!(p.next(n).is_some());
        }
        assert_eq!(p.reserve(light(), 11), None);
        assert_eq!((p.used, p.dropped), (EXTRA, 2));
        assert!(!p.valid(0, 0));
        p.submit(1, 0);
        p.submit(2, 0);
        assert!(!p.valid(1, 0));
        assert!(!p.valid(2, 1));
        assert!(p.valid(2, 0));
        p.submit(2, 0);
        assert!(!p.valid(2, 0));
        let capacity = p.spans.capacity();
        p.reset();
        assert_eq!(p.reserve(light(), 12), Some(0));
        assert_eq!(p.spans.capacity(), capacity);
        assert_eq!(p.owner, None);
        assert_eq!(p.dropped, 0);
        p.submit(3, 0);
        p.submit(4, 1);
        assert!(!p.valid(3, 0));
        assert!(!p.valid(4, 1));
        p.submit(5, 1);
        assert!(!p.valid(5, 1));
    }

    #[test]
    #[ignore = "requires D3D12, a fresh deep replay fixture and LARP_GPU_STAGE_TIMES=1"]
    fn gpu_query_ranges_and_indirect_record() {
        incident::start();
        assert!(incident::deep() && super::super::stage_times() && !super::super::times());
        let host = crate::host::host().unwrap();
        // Exercise the non-probed submission path on a real timed list.
        let plain = host.new_list().unwrap();
        super::super::own(&plain, super::super::START);
        plain.close();
        host.execute(&[&plain]);
        {
            let m = plain.zones.marks();
            let (queue, first, last) = m.stage_landed.unwrap();
            assert!(first <= last);
            assert_eq!(m.probes.used, 0);
            let (number, _) = m.probes.owner.unwrap();
            assert!(m.probes.owns(number, queue));
        }
        plain.release();

        let list = host.new_list().unwrap();
        let (args, ptr) = host.upload_buffer(crate::hostmem::Pool::Diagnostics, 64).unwrap();
        let record = [33u32, 7, 11];
        // SAFETY: mapped upload allocation of 64 bytes, before submission.
        unsafe { ptr.add(4).cast::<[u32; 3]>().write(record) };
        super::super::own(&list, super::super::START);
        assert!(prepare(&list, "other", Arguments::Direct([1; 3]), || unreachable!()).is_none());
        for batch in 0..BUILDS {
            let at = rt_begin(&list, u64::from(batch)).unwrap();
            advance(&list, Some(at));
        }
        // A dropped preparation and six direct spans leave the final
        // lighting slot available for the argument snapshot.
        capture(&list, light()).unwrap();
        for _ in 1..LIGHTS - 1 {
            let at = capture(&list, light()).unwrap();
            advance(&list, Some(at));
            advance(&list, Some(at));
        }
        let source = Arguments::Indirect { buffer: 42, offset: 4, max: 1, stride: 12, counter: None, copied: false };
        let index = prepare(&list, "39f0e9aeb156a61c", source, || [3, 5, 7]).unwrap();
        snapshot(&list, Some(index), &args, 4);
        advance(&list, Some(index));
        advance(&list, Some(index));
        assert!(capture(&list, light()).is_none());
        list.close();
        host.execute(&[&list]);
        {
            let m = list.zones.marks();
            assert!(m.stage_landed.is_some());
            assert_eq!(m.probes.used, EXTRA - 2);
            let stamps = m.stamps.as_ref().unwrap();
            let at = (stamps.count - EXTRA) as usize;
            assert!(m.closed <= at);
            // SAFETY: execute waited for the fence, no list reset or
            // subsequent submission; the probed slots are contiguous.
            let t = unsafe { std::slice::from_raw_parts(stamps.at.add(at), m.probes.used as usize) };
            let (_, first, last) = m.stage_landed.unwrap();
            assert!(first <= t[0] && t[t.len() - 1] <= last);
            assert!(t.windows(2).all(|pair| pair[0] <= pair[1]));
            let offset = stamps.count as usize + 2 * index as usize;
            // SAFETY: the snapshot is in this list's mapped second half.
            assert_eq!(unsafe { stamps.at.add(offset).cast::<[u32; 3]>().read() }, record);
        }
        list.release();
        incident::emit("frame", 0, 255, [510000, 0, 0, 0, 0, 0]);
        incident::finish();
    }

    #[test]
    #[ignore = "D3D12, run in separate fresh light and off replay fixtures with stage times"]
    fn gpu_probe_recording_cost() {
        use crate::hostmem::Pool;
        use std::time::Instant;

        const WARM: usize = 64;
        const N: usize = 512;
        const SHADERS: [&str; 3] = ["39f0e9aeb156a61c", "cb6adcc6da2613ff", "f22a76fcb967ee59"];
        let dir = std::path::PathBuf::from(std::env::var_os("LARP_BENCH_DIR").unwrap());
        let option = std::fs::read_to_string(dir.parent().unwrap().join("runtime-024.txt")).unwrap();
        let mode = option.trim_start_matches('\u{feff}').trim();
        assert!(matches!(mode, "light" | "off"));
        assert_eq!(std::fs::read_to_string(dir.join("mode.txt")).unwrap().trim(), "replay");
        incident::start();
        let enabled = mode == "light";
        let plain = std::env::var("LARP_TEST_PLAIN").as_deref() == Ok("1");
        let shaders = if plain { ["0000000000000000"; 3] } else { SHADERS };
        assert_eq!(incident::enabled(), enabled);
        assert!(super::super::stage_times() && !super::super::times() && !incident::deep());
        let host = crate::host::host().unwrap();
        let list = host.new_closed_list().unwrap();
        let (src, ptr) = host.upload_buffer(Pool::Diagnostics, 192).unwrap();
        let dst = host.read_back_buffer(Pool::Diagnostics, 192).unwrap();
        // SAFETY: mapped upload allocation, initialized before any submission.
        unsafe { ptr.write_bytes(0x5a, 192) };
        let mut samples = [[0u64; N]; 3];
        let mut resolved = 0;
        for i in 0..WARM + N {
            let start = Instant::now();
            list.reset();
            super::super::own(&list, super::super::START);
            for (j, hash) in shaders.iter().enumerate() {
                // A fixed synthetic copy stands in for each selected command.
                // Neither run loads a shader or performs descriptor lookups.
                let at = prepare(&list, hash, Arguments::Direct([1; 3]), || [0; 3]);
                advance(&list, at);
                let offset = j as u64 * 64;
                // SAFETY: stable upload and readback buffers, non-overlapping
                // destinations. The previous submission completed before reset.
                unsafe { list.list.CopyBufferRegion(&dst, offset, &src, offset, 64) };
                advance(&list, at);
            }
            list.close();
            let submit = Instant::now();
            host.execute(&[&list]);
            let end = Instant::now();
            if i >= WARM {
                samples[0][i - WARM] = (submit - start).as_nanos() as u64;
                samples[1][i - WARM] = (end - submit).as_nanos() as u64;
                samples[2][i - WARM] = (end - start).as_nanos() as u64;
            }
            // Validate outside the measured interval, after the same
            // synchronous fence in both processes, before any reset.
            let m = list.zones.marks();
            let (_, first, last) = m.stage_landed.unwrap();
            assert_eq!(m.probes.owner.is_some(), enabled);
            assert_eq!(m.probes.used, if enabled && !plain { 9 } else { 0 });
            if enabled && !plain {
                let stamps = m.stamps.as_ref().unwrap();
                // SAFETY: all nine slots were recorded and resolved into this
                // list's readback. The completed list is still held here.
                let ticks = unsafe { std::slice::from_raw_parts(stamps.at.add((stamps.count - EXTRA) as usize), 9) };
                assert!(ticks[0] != 0 && first <= ticks[0] && ticks[8] <= last);
                assert!(ticks.windows(2).all(|t| t[0] <= t[1]));
                if i >= WARM {
                    resolved += ticks.len();
                }
            }
        }
        list.release();
        incident::emit("frame", 0, 255, [510000, 0, 0, 0, 0, 0]);
        incident::finish();
        println!("probe_mode={mode} plain={plain} warmup={WARM} samples={N} copies_per_list=3 bytes_per_copy=64 resolved_probe_ticks={resolved}");
        for (stage, mut ns) in ["record", "submit_to_completion", "total"].into_iter().zip(samples) {
            ns.sort_unstable();
            println!("{stage} p50_ns={} p95_ns={}", ns[N / 2 - 1], ns[(N * 95).div_ceil(100) - 1]);
        }
    }

    #[test]
    fn tick_conversion_has_no_clock_fallback_or_wrap() {
        assert_eq!(duration_us(3, 7_256_730, 100_000_000), Some(72_567));
        assert_eq!(duration_us(3, 2, 100_000_000), None);
        assert_eq!(duration_us(0, 1, 0), None);
        assert_eq!(duration_us(0, u64::MAX, 1), None);
    }
}
