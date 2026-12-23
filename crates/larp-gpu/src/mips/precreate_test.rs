use super::*;
use std::time::Instant;

// Run in a fresh process per setting with room for a new texture heap.
// Workers finish before the drain to expose the two costs separately.
#[test]
#[ignore = "requires native Radeon D3D12"]
fn streamed_textures_are_ready_only_after_the_drain() {
    check_drain(false);
}

#[test]
#[ignore = "requires a fresh native Radeon process with mip precreation on"]
fn pressure_defers_optional_placement_and_preserves_every_mip() {
    assert!(crate::host::host_if_initialized().is_none());
    // A one-byte application target affects this process only.
    crate::cardmem::ask(Some(1));
    check_drain(true);
}

fn check_drain(pressure: bool) {
    // execute() drains the debug queue on every submission, before returning.
    if crate::host::d3d12_debug_on() || crate::cardzones::stage_times() {
        larp_core::logging::init();
    }
    let host = crate::host::host().unwrap();
    assert!(host.is_amd() && !crate::host::on_wine());
    if pressure {
        assert!(precreate_enabled());
        assert_eq!(crate::cardmem::figures().unwrap().budget, 1);
        assert!(crate::cardmem::mip_paused());
    }
    let early = precreate_enabled() && !pressure;
    // 128 x 128 RGBA8, one slice and one mip, console tiled layout.
    let desc = [3, 0, 0, 0, 128, 0, 128, 0x10001, 28, 1, 0, 0, 0, 0];
    let made = exercise(desc, 64, pressure, pressure);
    assert_eq!(made, if early { 64 } else { 0 });
}

#[test]
#[ignore = "fresh native Radeon process, optional LARP_TEST_REFERENCE, LARP_TEST_MIP_COUNT, LARP_TEST_MIP_EMPTY"]
fn radeon_small_mip_holes() {
    use crate::texheap::{self, Policy};
    assert!(crate::host::host_if_initialized().is_none());
    larp_core::logging::init();
    let reference = std::env::var("LARP_TEST_REFERENCE").as_deref() == Ok("1");
    let empty = std::env::var("LARP_TEST_MIP_EMPTY").as_deref() == Ok("1");
    let count = std::env::var("LARP_TEST_MIP_COUNT").map_or(64, |s| s.parse::<u32>().unwrap());
    assert!(matches!(count, 64 | 2048));
    crate::incident::set_test_baseline_023(reference);
    let host = crate::host::host().unwrap();
    assert!(host.is_amd() && !crate::host::on_wine() && precreate_enabled());

    // Seed only the regular pool. Force a *real* miss with no small
    // blocks. Neither another alignment nor a dedicated heap is allowed.
    let desc = [3, 0, 0, 0, 32, 0, 64, 0x10001, 28, 1, 0, 0, 0, 0];
    let mut large = desc;
    large[4] = 512;
    large[6] = 512;
    let place = crate::resource::placed_host_texture;
    let _regular = place(&large, Policy::Normal).unwrap();
    assert_eq!(texheap::small_free(), 0);
    let before = texheap::bytes();
    let start = Instant::now();
    for _ in 0..count {
        assert!(place(&desc, Policy::ReuseSmall).is_none());
    }
    let misses = start.elapsed();
    large[4] = 8192;
    large[6] = 8192;
    assert!(place(&large, Policy::ReuseSmall).is_none());
    assert_eq!(before, texheap::bytes());
    let _small = (!empty).then(|| place(&desc, Policy::Normal).unwrap());
    assert_eq!(texheap::small_free() == 0, empty);
    let [_budget, used, ..] = host.video_memory().unwrap();
    crate::cardmem::ask(Some(used + 2 * texheap::BLOCK));
    std::thread::sleep(std::time::Duration::from_millis(55));
    let f = crate::cardmem::figures().unwrap();
    assert!(crate::cardmem::mip_paused() && f.budget >= f.used + texheap::BLOCK);
    eprintln!(
        "reference={reference} empty={empty} count={count} direct_miss_us={} free={}",
        misses.as_micros(),
        texheap::small_free()
    );
    let made = exercise(desc, count, count == 64, true);
    if reference || empty {
        assert_eq!(made, 0);
    } else {
        assert!(made > 0);
    }
    // SAFETY: the live device completed all copies and readbacks.
    unsafe { host.device.GetDeviceRemovedReason().unwrap() };
    assert_eq!(host.log_messages(), None);
}

fn exercise(desc: [u32; 14], count: u32, read_all: bool, no_growth: bool) -> usize {
    let host = crate::host::host().unwrap();
    let size = crate::resource::placed_layout(&desc).unwrap().size;
    let list = host.new_list().unwrap();
    list.close();
    let before = crate::texheap::bytes().map_or(0, |[n, _]| n);
    let began = Instant::now();
    let handles = std::thread::scope(|s| {
        let workers: Vec<_> = (0..4)
            .map(|worker| {
                s.spawn(move || {
                    (1..=count / 4)
                        .map(|i| {
                            let id = worker * (count / 4) + i;
                            let handle = hand_out(&Range {
                                kind: Kind::Whole,
                                texinfo: id as usize,
                                class: 0,
                                desc,
                                first: 0,
                                size,
                                cpu_read: false,
                                shifted: false,
                                content: Some(Content { path: 1, index: id }),
                            });
                            let ptr = read_into(handle, 0, size);
                            let dest = destination(ptr as usize, size as usize);
                            assert!(matches!(dest, Destination::Buffer(_)));
                            issued(handle);
                            // SAFETY: this worker owns the entire request, held by dest until landed.
                            unsafe { ptr.write_bytes(id as u8, size as usize) };
                            landed(dest, true);
                            (handle, id as u8)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect::<Vec<_>>()
    });
    let produce = began.elapsed();
    let after = crate::texheap::bytes().map_or(0, |[n, _]| n);
    if no_growth {
        assert!(crate::cardmem::mip_paused());
        assert_eq!(before, after, "a suspended worker grew the texture heaps");
    }
    let textures = with_mips(|m| {
        handles
            .iter()
            .map(|&(handle, _)| {
                let (_, shape, hosted) = record(m, handle).unwrap().shown.as_ref().unwrap();
                assert!(!hosted.ready());
                (shape.clone(), hosted.clone())
            })
            .collect::<Vec<_>>()
    });
    let made = textures.iter().filter(|(_, t)| t.made().is_some()).count();
    let early = made == textures.len();
    let began = Instant::now();
    host.execute(&[&list]);
    let drain = began.elapsed();
    eprintln!(
        "early={early} textures={} produce_us={} submit_us={} worker_made={made} heaps_before={before} heaps_after={after}",
        textures.len(),
        produce.as_micros(),
        drain.as_micros()
    );
    assert!(
        textures
            .iter()
            .all(|(_, t)| t.ready() && t.made().is_some())
    );
    if crate::cardzones::stage_times() {
        crate::host::transfers::take().report(1, 1);
    }

    // Check the whole small pressure burst, sample larger bursts.
    // Outside the timings. Unlike a loaded
    // texture, a streamed texture rests in shader-read state only.
    let step = if read_all {
        1
    } else {
        (count as usize / 4).min(64)
    };
    for ((shape, hosted), &(_, expected)) in textures.iter().zip(&handles).step_by(step) {
        let texture = hosted.made().unwrap();
        let change = |from, to| {
            let list = host.new_list().unwrap();
            // SAFETY: the live texture has no other users and the prior submission completed.
            unsafe {
                list.list
                    .ResourceBarrier(&[crate::host::transition(texture, from, to)])
            };
            list.close();
            host.execute(&[&list]);
        };
        let p = plan(shape, hosted, 0).unwrap();
        change(hosted.rest(), D3D12_RESOURCE_STATE_COPY_SOURCE);
        let bytes = host.read_now(texture, &p.parts, p.total).unwrap();
        change(D3D12_RESOURCE_STATE_COPY_SOURCE, hosted.rest());
        // SAFETY: read_now returned all footprints from the plan.
        let pixels = unsafe { tight(bytes.as_ptr(), &p.parts, p.rows, p.row_bytes) };
        assert_eq!(pixels.len(), desc[4] as usize * desc[6] as usize * 4);
        assert!(pixels.iter().all(|&b| b == expected));
    }
    for (handle, _) in handles {
        release(handle);
    }
    made
}
