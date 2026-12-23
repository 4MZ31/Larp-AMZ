//! Compare timestamp overhead with identical copies and submission boundaries.
//! Run in isolation with a fresh reporting configuration, outside replay/Tracy.
use super::*;
use crate::hostmem::Pool;
use std::time::Instant;

#[test]
#[ignore = "fresh process with LARP_GPU_REPORT_PATH and stage timings 1 or pacing"]
fn report_intervals_with_and_without_gpu_queries() {
    let path = std::path::PathBuf::from(std::env::var_os("LARP_GPU_REPORT_PATH").unwrap());
    assert!(!path.exists() && report_frames() && !on());
    assert!(std::env::var_os("LARP_BENCH_DIR").is_none());
    start_gpu_reports();
    let host = crate::host::host().unwrap();
    let list = host.new_list().unwrap();
    own(&list, START);
    list.close();
    host.execute(&[&list]);
    assert_eq!(list.zones.marks().stamps.is_some(), stage_times());
    list.release();
    frame();
    frame();
    report(vec![22_123, 32_999]);
    frame();
    report(vec![264_029]);
    finish_gpu_reports();
    let log = std::fs::read_to_string(path).unwrap();
    assert!(log.contains("Gameplay frame intervals window=1 values_us=[22123, 32999]"));
    assert!(log.contains("Gameplay frame intervals window=2 values_us=[264029]"));
    assert!(log.contains("title_presents=2"));
    assert_eq!(log.contains("GPU stage timings"), stage_times());
    assert!(!log.contains("Benchmark process"));
}

#[test]
#[ignore = "isolated D3D12 timestamp cost, stage + pass timing required"]
fn query_cost_across_many_short_lists() {
    const LISTS: usize = 240;
    const WARM: usize = 12;
    const PAIRS: usize = 96;
    assert!(pass_times() && !on() && !crate::incident::enabled());
    let host = crate::host::host().unwrap();
    let hz = host.stage_clock_hz(crate::queues::GRAPHICS).unwrap();
    let outer = stamps(2).unwrap();
    let lists: Vec<_> = (0..LISTS)
        .map(|_| host.new_closed_list().unwrap())
        .collect();
    let batch: Vec<_> = lists.iter().collect();
    let bytes = (LISTS * 3 * 64) as u64;
    let (src, ptr) = host.upload_buffer(Pool::Diagnostics, bytes).unwrap();
    let dst = host.read_back_buffer(Pool::Diagnostics, bytes).unwrap();
    // SAFETY: mapped for the allocation's full size, prior to first use.
    unsafe { ptr.write_bytes(0x5a, bytes as usize) };
    let mut measurements = [
        [Vec::new(), Vec::new(), Vec::new()],
        [Vec::new(), Vec::new(), Vec::new()],
    ];
    for pair in 0..WARM + PAIRS {
        for mode in [pair % 2, 1 - pair % 2] {
            let start = Instant::now();
            for (i, list) in lists.iter().enumerate() {
                list.reset();
                if i == 0 {
                    // SAFETY: this open list owns the first outer timestamp.
                    unsafe {
                        list.list
                            .EndQuery(&outer.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0)
                    };
                }
                if mode == 1 {
                    own(list, START);
                }
                for (j, label) in ["copy one", "copy two", "copy three"].iter().enumerate() {
                    if mode == 1 {
                        own(list, label);
                    }
                    let offset = ((3 * i + j) * 64) as u64;
                    // SAFETY: disjoint destinations, both allocations retained
                    // until after synchronous completion of the entire batch.
                    unsafe { list.list.CopyBufferRegion(&dst, offset, &src, offset, 64) };
                }
                if i + 1 == LISTS {
                    // SAFETY: both timestamps issued in this batch on the
                    // same direct queue. No reuse until completion below.
                    unsafe {
                        list.list
                            .EndQuery(&outer.heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                        list.list.ResolveQueryData(
                            &outer.heap,
                            D3D12_QUERY_TYPE_TIMESTAMP,
                            0,
                            2,
                            &outer.back,
                            0,
                        );
                    }
                }
                list.close();
            }
            let recorded = Instant::now();
            host.execute(&batch);
            let elapsed = start.elapsed();
            // SAFETY: the queue completed and the next batch has not started.
            let (a, b) = unsafe { (*outer.at, *outer.at.add(1)) };
            assert!(b >= a && a > 0);
            for list in &lists {
                let m = list.zones.marks();
                assert_eq!(m.closed, mode * 5);
                assert_eq!(m.stage_landed.is_some(), mode == 1);
                drop(m);
                list.release();
            }
            if pair >= WARM {
                measurements[mode][0].push((recorded - start).as_nanos() as u64);
                measurements[mode][1].push((b - a) * 1_000_000_000 / hz);
                measurements[mode][2].push(elapsed.as_nanos() as u64);
            }
        }
    }
    for (mode, results) in measurements.into_iter().enumerate() {
        for (name, mut ns) in ["record", "gpu", "total"].into_iter().zip(results) {
            ns.sort_unstable();
            println!(
                "queries={} lists={LISTS} pairs={PAIRS} phase={name} p50_ns={} p95_ns={}",
                mode * LISTS * 5,
                ns[PAIRS / 2 - 1],
                ns[(PAIRS * 95).div_ceil(100) - 1]
            );
        }
    }
}
