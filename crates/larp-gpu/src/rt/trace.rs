//! Count only the builds that reach the recording loop. One list can contain
//! multiple batches and can be executed more than once. Join with rt_gpu
//! by (list id, batch id), never by the timestamp of a delayed read-back.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use super::Job;
use crate::incident;

#[derive(Default)]
struct Counts {
    full: [u64; 2],
    refit: [u64; 2],
    replaced: [u64; 2],
    instances: u64,
    fallback: u64,
    reused_slab: u64,
    result_max: u64,
    span: u64,
    scratch: u64,
    geometries: u64,
    triangles: u64,
    borrowable: u64,
    table_uploads: [u64; 2],
    table_bytes: [u64; 2],
}

impl Counts {
    fn add(&mut self, job: &Job, updating: bool, replacing: bool, reused_slab: bool, size: u64, triangles: u64) {
        let level = usize::from(job.top);
        if updating {
            self.refit[level] += 1;
            self.scratch = self.scratch.saturating_add(job.info.UpdateScratchDataSizeInBytes);
        } else {
            self.full[level] += 1;
            self.replaced[level] += u64::from(replacing);
            self.fallback += u64::from(job.flags & 0x20 != 0);
            self.scratch = self.scratch.saturating_add(job.info.ScratchDataSizeInBytes);
        }
        self.reused_slab += u64::from(reused_slab);
        self.result_max = self.result_max.saturating_add(job.info.ResultDataMaxSizeInBytes);
        self.span = self.span.saturating_add(size);
        if job.top {
            self.instances += u64::from(job.count);
        } else {
            self.geometries += job.geometries.len() as u64;
            self.triangles += triangles;
            if super::final_addresses(job) {
                self.borrowable += job.geometries.len() as u64;
            }
        }
    }

    fn recorded(&self) -> u64 {
        self.full[0] + self.full[1] + self.refit[0] + self.refit[1]
    }
}

// Like the host's other window counters these are deltas, not transactional
// snapshots. A batch concurrent with take() can straddle two windows.
const FIELDS: usize = 18;
static TOTALS: [AtomicU64; FIELDS] = [const { AtomicU64::new(0) }; FIELDS];

pub(crate) struct Window([u64; FIELDS]);

impl Window {
    fn add(counters: &[AtomicU64; FIELDS], c: &Counts, layer_scratch: u64, cpu_us: u64) {
        let values = [
            c.full[0],
            c.refit[0],
            c.full[1],
            c.refit[1],
            c.instances,
            c.triangles,
            c.geometries,
            c.replaced[0],
            c.replaced[1],
            c.fallback,
            c.span,
            c.scratch,
            layer_scratch,
            cpu_us,
            c.table_uploads[0],
            c.table_uploads[1],
            c.table_bytes[0],
            c.table_bytes[1],
        ];
        for (counter, value) in counters.iter().zip(values) {
            if value != 0 {
                counter.fetch_add(value, Ordering::Relaxed);
            }
        }
    }

    fn drain(counters: &[AtomicU64; FIELDS]) -> Self {
        Self(std::array::from_fn(|i| counters[i].swap(0, Ordering::Relaxed)))
    }

    pub(crate) fn take() -> Self {
        Self::drain(&TOTALS)
    }

    pub(crate) fn report(&self, window: u64) {
        if self.0 == [0; FIELDS] {
            return;
        }
        let [
            blas,
            blas_refit,
            tlas,
            tlas_refit,
            instances,
            triangles,
            geometries,
            replaced_blas,
            replaced_tlas,
            update_fallback,
            span_bytes,
            scratch_bytes,
            layer_scratch_bytes,
            cpu_us,
            table_uploads,
            table_reuses,
            table_bytes,
            table_saved_bytes,
        ] = self.0;
        tracing::info!(
            window,
            blas,
            blas_refit,
            tlas,
            tlas_refit,
            instances,
            triangles,
            geometries,
            replaced_blas,
            replaced_tlas,
            update_fallback,
            span_bytes,
            scratch_bytes,
            layer_scratch_bytes,
            cpu_us,
            table_uploads,
            table_reuses,
            table_bytes,
            table_saved_bytes,
            "RT recorded builds"
        );
    }
}

pub(super) struct Batch {
    id: u64,
    requested: u64,
    started: Instant,
    counts: Counts,
    pub(super) reused_positions: u64,
    prepare_us: Option<u64>,
    layer_scratch: u64,
    writes: u64,
    post_slots: u64,
    decode_request: u64,
}

impl Batch {
    pub(super) fn start(requested: u64) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        incident::enabled().then(|| Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            requested,
            started: Instant::now(),
            counts: Counts::default(),
            reused_positions: 0,
            prepare_us: None,
            layer_scratch: 0,
            writes: 0,
            post_slots: 0,
            decode_request: 0,
        })
    }

    /// Pairs of read-only instance lookup SRVs. Count payload, excluding
    /// scratch padding, once per prepared dispatch in a recorded batch.
    pub(super) fn instance_table(&mut self, reused: bool, bytes: u64) {
        let i = usize::from(reused);
        self.counts.table_uploads[i] += 1;
        self.counts.table_bytes[i] += bytes;
    }

    pub(super) fn accepted(
        &mut self,
        job: &Job,
        updating: bool,
        replacing: bool,
        reused_slab: bool,
        size: u64,
        triangles: u64,
    ) {
        self.counts.add(job, updating, replacing, reused_slab, size, triangles);
    }

    /// The caller can still reject the *entire* batch if scratch allocation
    /// fails after accepting its jobs. Publish counts only after recording.
    pub(super) fn begin(
        &mut self,
        list: &super::HostList,
        layer_scratch: u64,
        writes: usize,
        slots: u32,
        decoded: u64,
    ) -> Option<u32> {
        self.layer_scratch = layer_scratch;
        self.writes = writes as u64;
        self.post_slots = u64::from(slots);
        self.decode_request = decoded;
        self.prepare_us = Some(self.elapsed());
        crate::cardzones::rt_begin(list, self.id)
    }

    fn elapsed(&self) -> u64 {
        self.started.elapsed().as_micros() as u64
    }

    fn recorded(&self) -> u64 {
        if self.prepare_us.is_some() { self.counts.recorded() } else { 0 }
    }

    pub(super) fn report(&self, list: u64, rehydrate: bool) {
        // Queue and submission are assigned later, when the list is sent.
        let emit = |kind: &'static str, data: [u64; 6]| incident::emit(kind, 0, 255, data);
        let id = self.id;
        let c = &self.counts;
        let total = self.elapsed();
        let recorded = self.recorded();
        emit(
            if rehydrate { "rt_rehydrate" } else { "rt_cpu" },
            [id, list, self.requested, recorded, self.prepare_us.unwrap_or(total), total],
        );
        if recorded == 0 {
            return;
        }
        Window::add(&TOTALS, c, self.layer_scratch, total);
        emit("rt_build", [id, c.full[0], c.refit[0], c.full[1], c.refit[1], c.instances]);
        emit("rt_bytes", [id, c.result_max, c.span, c.scratch, self.layer_scratch, c.reused_slab]);
        emit("rt_work", [id, c.replaced[0], c.replaced[1], c.fallback, c.geometries, c.triangles]);
        if incident::deep() {
            emit(
                "rt_detail",
                [id, self.writes, self.reused_positions, self.post_slots, self.decode_request, c.borrowable],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;

    #[test]
    fn distinguishes_full_builds_replacements_refits_and_forced_builds() {
        let mut c = Counts::default();
        let mut job = Job {
            info: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO {
                ResultDataMaxSizeInBytes: 1024,
                UpdateScratchDataSizeInBytes: 32,
                ScratchDataSizeInBytes: 128,
            },
            geometries: vec![D3D12_RAYTRACING_GEOMETRY_DESC::default(); 2],
            ..Job::default()
        };
        c.add(&job, false, false, false, 1024, 10);
        c.add(&job, false, true, true, 1536, 8);
        job.flags = 0x20;
        c.add(&job, true, true, false, 768, 6);
        c.add(&job, false, false, false, 1024, 7);
        job.top = true;
        job.count = 512;
        c.add(&job, true, true, false, 800, 0);
        job.flags = 0;
        job.count = 256;
        c.add(&job, false, true, false, 1024, 0);
        assert_eq!(c.recorded(), 6);
        assert_eq!(c.full, [3, 1]);
        assert_eq!(c.refit, [1, 1]);
        assert_eq!(c.replaced, [1, 1]);
        assert_eq!((c.instances, c.geometries, c.triangles), (768, 8, 31));
        assert_eq!((c.fallback, c.reused_slab), (1, 1));
        assert_eq!((c.result_max, c.span, c.scratch), (6144, 6176, 576));
        assert_eq!(c.borrowable, 8);
        let counters = [const { AtomicU64::new(0) }; FIELDS];
        Window::add(&counters, &c, 256, 21);
        Window::add(&counters, &c, 512, 8);
        assert_eq!(Window::drain(&counters).0, [6, 2, 2, 2, 1536, 62, 16, 2, 2, 2, 12352, 1152, 768, 29, 0, 0, 0, 0]);
        assert_eq!(Window::drain(&counters).0, [0; FIELDS]);
    }

    #[test]
    fn no_recorded_builds_when_scratch_rejects_the_whole_batch() {
        let mut batch = Batch {
            id: 1,
            requested: 2,
            started: Instant::now(),
            counts: Counts::default(),
            reused_positions: 0,
            prepare_us: None,
            layer_scratch: 0,
            writes: 0,
            post_slots: 0,
            decode_request: 0,
        };
        batch.accepted(&Job::default(), false, false, false, 1024, 0);
        assert_eq!(batch.recorded(), 0);
        batch.prepare_us = Some(0);
        assert_eq!(batch.recorded(), 1);
        batch.instance_table(false, 1280);
        batch.instance_table(true, 1280);
        batch.instance_table(true, 1280);
        let counters = [const { AtomicU64::new(0) }; FIELDS];
        Window::add(&counters, &batch.counts, 0, 0);
        assert_eq!(&Window::drain(&counters).0[14..], &[1, 2, 1280, 2560]);
    }

    #[test]
    fn sizing_only_copies_for_patched_addresses_and_preserves_actual_inputs() {
        use super::super::sizing_geometries;
        use std::borrow::Cow;
        let mut job = Job::default();
        assert!(sizing_geometries(&job, 4096, false).is_empty());
        job.geometries = vec![D3D12_RAYTRACING_GEOMETRY_DESC::default(); 2];
        job.geometries[1].Anonymous.Triangles.IndexBuffer = 1234;
        let addresses = |g: &D3D12_RAYTRACING_GEOMETRY_DESC| {
            // SAFETY: the two test descriptors are initialized as triangles.
            let t = unsafe { g.Anonymous.Triangles };
            (t.Transform3x4, t.IndexBuffer, t.VertexBuffer.StartAddress)
        };
        for mask in 0..8 {
            job.transforms = if mask & 1 != 0 { vec![(0, 0, [0; 12])] } else { vec![] };
            job.decodes = if mask & 2 != 0 { vec![(0, (0, 0), 0, false)] } else { vec![] };
            job.positions = if mask & 4 != 0 { vec![(0, (0, 0), 0, 0)] } else { vec![] };
            let reference = sizing_geometries(&job, 4096, true);
            let current = sizing_geometries(&job, 4096, false);
            assert!(matches!(reference, Cow::Owned(_)));
            assert_eq!(matches!(current, Cow::Borrowed(_)), mask == 0);
            let addr = |bit| if mask & bit != 0 { 4096u64 } else { 0 };
            assert_eq!(addresses(&current[0]), (addr(1), addr(2), addr(4)));
            assert_eq!(addresses(&current[0]), addresses(&reference[0]));
            assert_eq!(addresses(&current[1]), (0, 1234, 0));
            assert_eq!(addresses(&job.geometries[0]), (0, 0, 0));
        }
    }

    #[test]
    #[ignore = "CPU microbenchmark, no driver calls; run with --ignored --nocapture"]
    fn benchmark_prebuild_geometry_copy() {
        use super::super::sizing_geometries;
        use std::hint::black_box;

        for n in [1, 16, 128] {
            let job = Job { geometries: vec![D3D12_RAYTRACING_GEOMETRY_DESC::default(); n], ..Job::default() };
            let rounds = 100_000;
            let mut timings = [[0u128; 7]; 2];
            for i in 0..7 {
                for step in 0..2 {
                    let mode = (step + i) % 2;
                    let start = Instant::now();
                    for _ in 0..rounds {
                        black_box(sizing_geometries(black_box(&job), 4096, black_box(mode == 0)));
                    }
                    timings[mode][i] = start.elapsed().as_nanos();
                }
            }
            let per_call = timings.map(|mut t| {
                t.sort_unstable();
                t[3] as f64 / rounds as f64
            });
            println!(
                "RT prebuild descriptors={n} copied_bytes={} clone_ns={:.2} borrowed_ns={:.2}",
                std::mem::size_of_val(job.geometries.as_slice()),
                per_call[0],
                per_call[1]
            );
        }
    }
}
