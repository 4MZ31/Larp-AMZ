use super::*;
use crate::hostmem::Pool as Source;
use crate::sparse::{Class, Sparse};

// Run alone. One fresh device, real geometry mappings, no title data.
// The reference exercises the same contiguous allocation as before.
#[test]
#[ignore = "native Radeon, D3D12 debug layer, sparse buffers"]
fn fragmented_geometry_maps_all_tiles_and_retires_as_one_chunk() {
    assert!(crate::host::d3d12_debug_on());
    assert!(crate::host::host_if_initialized().is_none());
    let reference = std::env::var("LARP_TEST_REFERENCE").as_deref() == Ok("1");
    crate::incident::set_test_baseline_023(reference);
    larp_core::logging::init();
    let host = crate::host::host().unwrap();
    assert!(host.is_amd() && !crate::host::on_wine());
    let messages: ID3D12InfoQueue = host.device.cast().unwrap();
    sample_demand(true);
    let held = || {
        lock_pool(Kind::Card as usize)
            .heaps
            .iter()
            .flatten()
            .map(|h| h.capacity)
            .sum::<u64>()
    };
    let get = |len| {
        buffer(
            &host.device,
            Kind::Card,
            Source::RayTracing,
            len,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        )
        .unwrap()
    };
    // A completely full heap, then 32 disjoint 3.75 MiB holes.
    let chunk = GEOMETRY_CHUNK;
    let (holes, pins): (Vec<_>, Vec<_>) = (0..32)
        .map(|_| (get(chunk - 4 * STEP), get(4 * STEP)))
        .unzip();
    drop(holes);
    assert_eq!(held(), HEAP);
    let sparse = Sparse::new(
        3 * chunk,
        chunk,
        D3D12_RESOURCE_STATE_COMMON,
        Class::Geometry,
    )
    .unwrap();
    let start = Instant::now();
    let span = sparse.span(chunk, chunk).unwrap();
    let elapsed = start.elapsed().as_micros();
    assert_eq!(held(), if reference { 2 * HEAP } else { HEAP });
    eprintln!(
        "geometry reference={reference} held={} span_us={elapsed}",
        held()
    );
    let (src, ptr) = host.upload_buffer(Source::Diagnostics, chunk).unwrap();
    let dst = host.read_back_buffer(Source::Diagnostics, chunk).unwrap();
    let tile_len = STEP as usize;
    // SAFETY: mapped for the whole allocation before any GPU use.
    for i in 0..64 {
        unsafe { ptr.add(i * tile_len).write_bytes((i + 1) as u8, tile_len) };
    }
    let list = host.new_list().unwrap();
    // SAFETY: submit maps precisely this span before the copy. Upload,
    // buffer and span stay alive through both synchronous submissions.
    unsafe {
        list.list
            .CopyBufferRegion(sparse.resource(), chunk, &src, 0, chunk)
    };
    list.close();
    host.execute(&[&list]);
    list.reset();
    // SAFETY: buffer has decayed to COMMON and can promote to COPY_SOURCE.
    unsafe {
        list.list
            .CopyBufferRegion(&dst, 0, sparse.resource(), chunk, chunk)
    };
    list.close();
    host.execute(&[&list]);
    // SAFETY: no pending or subsequent GPU writes to this readback.
    unsafe {
        let mut bytes = std::ptr::null_mut();
        dst.Map(0, None, Some(&mut bytes)).unwrap();
        let data = std::slice::from_raw_parts(bytes.cast::<u8>(), chunk as usize);
        for (i, tile) in data.chunks_exact(tile_len).enumerate() {
            assert!(tile.iter().all(|&b| b == (i + 1) as u8), "tile {i}");
        }
        dst.Unmap(0, None);
    }
    drop((span, sparse));
    list.reset();
    list.close();
    host.execute(&[&list]);
    list.release();
    drop(pins);
    assert!(held() <= HEAP);
    // SAFETY: query this test's still-live device and diagnostic queue.
    unsafe {
        assert_eq!(messages.GetNumMessagesDiscardedByMessageCountLimit(), 0);
        host.device.GetDeviceRemovedReason().unwrap();
    }
    assert_eq!(host.log_messages(), None);
}
