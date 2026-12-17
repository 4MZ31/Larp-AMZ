use super::*;
use std::time::Instant;

// Run in a fresh process per setting with room for a new texture heap.
// Workers finish before the drain to expose the two costs separately.
#[test]
#[ignore = "requires native Radeon D3D12"]
fn streamed_textures_are_ready_only_after_the_drain() {
    // execute() drains the debug queue on every submission, before returning.
    if crate::host::d3d12_debug_on() || crate::cardzones::stage_times() {
        larp_core::logging::init();
    }
    let host = crate::host::host().unwrap();
    assert!(host.is_amd() && !crate::host::on_wine());
    let early = precreate_enabled();
    // 128 x 128 RGBA8, one slice and one mip, console tiled layout.
    let desc = [3, 0, 0, 0, 128, 0, 128, 0x10001, 28, 1, 0, 0, 0, 0];
    let size = crate::resource::placed_layout(&desc).unwrap().size;
    let list = host.new_list().unwrap();
    list.close();
    let began = Instant::now();
    let handles = std::thread::scope(|s| {
        let workers: Vec<_> = (0..4)
            .map(|worker| {
                s.spawn(move || {
                    (1..=16)
                        .map(|i| {
                            let id = worker * 16 + i;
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
    let textures = with_mips(|m| {
        handles
            .iter()
            .map(|&(handle, _)| {
                let (_, shape, hosted) = record(m, handle).unwrap().shown.as_ref().unwrap();
                assert_eq!(hosted.made().is_some(), early);
                assert!(!hosted.ready());
                (shape.clone(), hosted.clone())
            })
            .collect::<Vec<_>>()
    });
    let began = Instant::now();
    host.execute(&[&list]);
    let drain = began.elapsed();
    eprintln!(
        "early={early} textures={} produce_us={} submit_us={}",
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

    // Sample one texture per worker, outside the timings. Unlike a loaded
    // texture, a streamed texture rests in shader-read state only.
    for ((shape, hosted), &(_, expected)) in textures.iter().zip(&handles).step_by(16) {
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
        assert_eq!(pixels.len(), 128 * 128 * 4);
        assert!(pixels.iter().all(|&b| b == expected));
    }
    for (handle, _) in handles {
        release(handle);
    }
}
