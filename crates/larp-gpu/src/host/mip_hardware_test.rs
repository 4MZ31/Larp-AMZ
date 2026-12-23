//! Run this ignored test alone in a fresh process. GBV has to be enabled
//! before the first device, including the one used by HostTexture::new.
use super::*;
use crate::{barriers, resource::HostTexture};
use std::time::{Duration, Instant};

fn committed(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: Option<&D3D12_CLEAR_VALUE>,
) -> ID3D12Resource {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let mut resource = None;
    // SAFETY: all inputs live for the call, the out pointer receives a COM reference.
    unsafe {
        device
            .CreateCommittedResource(
                &properties,
                D3D12_HEAP_FLAG_NONE,
                desc,
                state,
                clear.map(std::ptr::from_ref),
                &mut resource,
            )
            .unwrap();
    }
    resource.unwrap()
}

fn subresource(texture: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed just for CopyTextureRegion. The owner outlives the fence.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    }
}

fn placed(
    buffer: &ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as for subresource.
        pResource: unsafe { std::mem::transmute_copy(buffer) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    }
}

fn check_messages(messages: &ID3D12InfoQueue) {
    // SAFETY: query each message's allocation size and keep the aligned allocation alive
    // while printing the description. Keep the queue intact, including informational messages.
    unsafe {
        let n = messages.GetNumStoredMessages();
        let mut errors = 0;
        for i in 0..n {
            let mut size = 0;
            messages.GetMessage(i, None, &mut size).unwrap();
            assert!(size >= size_of::<D3D12_MESSAGE>());
            let mut data = vec![0u64; size.div_ceil(8)];
            let ptr = data.as_mut_ptr().cast::<D3D12_MESSAGE>();
            messages.GetMessage(i, Some(ptr), &mut size).unwrap();
            let m = &*ptr;
            let bytes = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength);
            println!(
                "D3D12 id={} severity={} {}",
                m.ID.0,
                m.Severity.0,
                String::from_utf8_lossy(bytes)
            );
            if m.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
                errors += 1;
            }
        }
        println!("D3D12 messages={n}, errors={errors}");
        assert_eq!(messages.GetNumMessagesDiscardedByMessageCountLimit(), 0);
        assert_eq!(errors, 0);
    }
}

fn validated_list() -> (
    &'static Host,
    ID3D12CommandAllocator,
    ID3D12GraphicsCommandList,
) {
    assert!(
        HOST.get().is_none(),
        "run only this test in a fresh process"
    );
    assert!(!d3d12_gbv_on(), "the test enables full GBV itself");
    // SAFETY: enable validation before device creation. All command objects, resources
    // and descriptors below remain alive until the direct queue signals completion.
    unsafe {
        let mut layer: Option<ID3D12Debug> = None;
        D3D12GetDebugInterface(&mut layer).expect("install Windows Graphics Tools");
        let layer = layer.unwrap();
        layer.EnableDebugLayer();
        layer
            .cast::<ID3D12Debug1>()
            .unwrap()
            .SetEnableGPUBasedValidation(true);
        layer
            .cast::<ID3D12Debug2>()
            .unwrap()
            .SetGPUBasedValidationFlags(D3D12_GPU_BASED_VALIDATION_FLAGS_NONE);
        let host = host().expect("D3D12 device");
        println!(
            "{}: Debug Layer + GBV with state tracking",
            wait_test_support::adapter_name(host)
        );
        let device = &host.device;
        let direct = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(direct).unwrap();
        let list: ID3D12GraphicsCommandList = device
            .CreateCommandList(0, direct, &allocator, None)
            .unwrap();
        (host, allocator, list)
    }
}

fn execute(host: &Host, list: &ID3D12GraphicsCommandList) {
    let device = &host.device;
    let messages: ID3D12InfoQueue = device.cast().unwrap();
    let queue = &host.queues[crate::queues::GRAPHICS];
    // SAFETY: tests own the allocator and every resource through this fence.
    unsafe {
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let closed = list.Close();
        if closed.is_err() {
            check_messages(&messages);
        }
        closed.unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        queue.Signal(&fence, 1).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while fence.GetCompletedValue() == 0 {
            assert!(Instant::now() < deadline, "timeout awaiting mip readback");
            std::thread::sleep(Duration::from_millis(1));
        }
        let status = device.GetDeviceRemovedReason();
        println!("device status: {status:?}");
        check_messages(&messages);
        status.unwrap();
        assert_eq!(fence.GetCompletedValue(), 1);
    }
}

#[test]
#[ignore = "run alone on a D3D12 GPU with Enhanced Barriers and Graphics Tools"]
fn mixed_depth_and_legacy_mip_copies() {
    let (host, _allocator, list) = validated_list();
    let device = &host.device;
    // SAFETY: all resources remain alive through execute and CPU readback.
    unsafe {
        // Leave mip 0 of slice 0 in COPY_SOURCE. The depth write must only name
        // mips 1 and 2 of slice 1, even though its twin has a full mip chain.
        let depth_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 8,
            Height: 8,
            DepthOrArraySize: 2,
            MipLevels: 3,
            Format: DXGI_FORMAT_D32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
            ..Default::default()
        };
        let clear = D3D12_CLEAR_VALUE {
            Format: depth_desc.Format,
            Anonymous: D3D12_CLEAR_VALUE_0 {
                DepthStencil: D3D12_DEPTH_STENCIL_VALUE {
                    Depth: 0.75,
                    Stencil: 0,
                },
            },
        };
        let resource = committed(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            &depth_desc,
            D3D12_RESOURCE_STATE_COMMON,
            Some(&clear),
        );
        let depth = HostTexture::new(resource, barriers::LAYOUT_COMMON);
        let sub = barriers::normalize_subresources([3, 2, 1], [1, 2, 1, 1, 0, 1]).unwrap();
        let [first, restore] = barriers::around(
            &depth.texture,
            [0; 6],
            barriers::LAYOUT_COMMON,
            barriers::ACCESS_COPY_SOURCE,
        );
        let [write, done] = barriers::depth_written(&depth, sub);
        assert_eq!(write.sub, sub);
        assert_eq!(done.sub, sub);
        barriers::record_textures(&list, &[first, write]);
        depth.stated(first.sub, first.layout[1]);
        depth.stated(sub, write.layout[1]);
        let views: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .unwrap();
        let handle = views.GetCPUDescriptorHandleForHeapStart();
        for mip in 1..=2 {
            let view = D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: depth_desc.Format,
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_DSV {
                        MipSlice: mip,
                        FirstArraySlice: 1,
                        ArraySize: 1,
                    },
                },
                ..Default::default()
            };
            device.CreateDepthStencilView(&depth.texture, Some(&view), handle);
            list.ClearDepthStencilView(handle, D3D12_CLEAR_FLAG_DEPTH, 0.75, 0, None);
        }

        // Two depth footprints followed by one 8x8 R32_UINT footprint at 4096.
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 8192,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: depth_desc.SampleDesc,
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let read = committed(
            device,
            D3D12_HEAP_TYPE_READBACK,
            &buffer,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
        );
        let mut rows = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
        let mut bytes = 0;
        device.GetCopyableFootprints(
            &depth_desc,
            4,
            2,
            0,
            Some(rows.as_mut_ptr()),
            None,
            None,
            Some(&mut bytes),
        );
        assert!(bytes > 0 && bytes <= 4096);
        let (there, back) = barriers::bracket(&depth, barriers::ACCESS_COPY_SOURCE);
        assert_eq!(there.iter().map(|b| b.sub).collect::<Vec<_>>(), [sub]);
        barriers::record_textures(&list, &there);
        for (i, row) in rows.iter().enumerate() {
            list.CopyTextureRegion(
                &placed(&read, *row),
                0,
                0,
                0,
                &subresource(&depth.texture, i as u32 + 4),
                None,
            );
        }
        barriers::record_textures(&list, &back);
        barriers::record_textures(&list, &[done, restore]);
        depth.stated(sub, done.layout[1]);
        depth.stated(restore.sub, restore.layout[1]);
        assert!(
            depth
                .layouts()
                .iter()
                .all(|(_, l)| *l == barriers::LAYOUT_COMMON)
        );

        // The source is on the same legacy texture as the destination.
        // Transitioning ALL would take mip 1 out of COPY_SOURCE during this copy.
        let legacy = D3D12_RESOURCE_DESC {
            DepthOrArraySize: 1,
            MipLevels: 2,
            Format: DXGI_FORMAT_R32_UINT,
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..depth_desc
        };
        let rest = D3D12_RESOURCE_STATE_COPY_SOURCE
            | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE
            | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let texture = HostTexture::own(
            committed(device, D3D12_HEAP_TYPE_DEFAULT, &legacy, rest, None),
            rest.0 as u32,
        );
        let upload = committed(
            device,
            D3D12_HEAP_TYPE_UPLOAD,
            &buffer,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
        );
        let mut ptr = std::ptr::null_mut();
        upload.Map(0, None, Some(&mut ptr)).unwrap();
        ptr.cast::<u8>().write_bytes(0x5a, buffer.Width as usize);
        upload.Unmap(0, None);
        let mut small = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut large = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        device.GetCopyableFootprints(&legacy, 1, 1, 0, Some(&mut small), None, None, None);
        device.GetCopyableFootprints(&legacy, 0, 1, 4096, Some(&mut large), None, None, None);
        let dest = D3D12_RESOURCE_STATE_COPY_DEST;
        list.ResourceBarrier(&[transition(&texture.texture, rest, dest)]);
        list.CopyTextureRegion(
            &subresource(&texture.texture, 1),
            0,
            0,
            0,
            &placed(&upload, small),
            None,
        );
        list.ResourceBarrier(&[transition(&texture.texture, dest, rest)]);
        let [begin, end] = mip_copy_pair(&texture, 1, 0).unwrap();
        list.ResourceBarrier(&[begin]);
        list.CopyTextureRegion(
            &subresource(&texture.texture, 0),
            0,
            0,
            0,
            &subresource(&texture.texture, 1),
            None,
        );
        list.ResourceBarrier(&[end]);
        list.CopyTextureRegion(
            &placed(&read, large),
            0,
            0,
            0,
            &subresource(&texture.texture, 0),
            None,
        );

        execute(host, &list);
        read.Map(0, None, Some(&mut ptr)).unwrap();
        for (row, value) in [
            (rows[0], 0.75f32.to_bits()),
            (rows[1], 0.75f32.to_bits()),
            (large, 0x5a5a5a5a),
        ] {
            let edge = row.Footprint.Width.min(4) as usize;
            for y in 0..edge {
                let base = row.Offset as usize + y * row.Footprint.RowPitch as usize;
                for x in 0..edge {
                    let i = base + 4 * x;
                    assert!(i + 4 <= buffer.Width as usize);
                    assert_eq!(
                        ptr.cast::<u8>().add(i).cast::<u32>().read_unaligned(),
                        value
                    );
                }
            }
        }
        read.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
    }
}

#[test]
#[ignore = "run alone on a D3D12 GPU with Enhanced Barriers and Graphics Tools"]
fn depth_twin_views_survive_264_draws() {
    const N: usize = 8 * 33;
    let (host, _allocator, list) = validated_list();
    let device = &host.device;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 128,
        Height: 128,
        DepthOrArraySize: 33,
        MipLevels: 8,
        Format: DXGI_FORMAT_R32G8X24_TYPELESS,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        ..Default::default()
    };
    let depth = HostTexture::new(
        committed(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
        ),
        barriers::LAYOUT_COMMON,
    );
    assert_eq!(depth.shape(), [8, 33, 2]);
    // The title requests both flags. The host gives UAV access to the twins.
    let title = D3D12_RESOURCE_DESC {
        Flags: desc.Flags | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..desc
    };
    // SAFETY: ResourceDesc is the repr(C) mirror of D3D12_RESOURCE_DESC.
    let title =
        unsafe { std::mem::transmute::<D3D12_RESOURCE_DESC, crate::resource::ResourceDesc>(title) };
    let twin = crate::resource::twin_texture(&title, &depth.texture).unwrap();
    let plane = &twin.plane.as_ref().unwrap().texture;
    let stencil = &twin.colour.texture;
    let mut rows = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2 * N];
    let mut bytes = 0;
    // SAFETY: one footprint per depth and stencil subresource. Both buffers
    // cover the complete transfer and all resources live through the fence.
    unsafe {
        device.GetCopyableFootprints(
            &desc,
            0,
            rows.len() as u32,
            0,
            Some(rows.as_mut_ptr()),
            None,
            None,
            Some(&mut bytes),
        );
        assert!(bytes > 0 && bytes < 16 * 1024 * 1024);
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: desc.SampleDesc,
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let upload = committed(
            device,
            D3D12_HEAP_TYPE_UPLOAD,
            &buffer,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
        );
        let read = committed(
            device,
            D3D12_HEAP_TYPE_READBACK,
            &buffer,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
        );
        let mut ptr = std::ptr::null_mut();
        upload.Map(0, None, Some(&mut ptr)).unwrap();
        ptr.cast::<u8>().write_bytes(0, bytes as usize);
        // All 264 first pixels differ. A 256-slot ring overwrites the first
        // eight descriptors before this one command list is submitted.
        let expected = |i: usize| (i + 1) as f32 / 512.0;
        for (i, row) in rows[..N].iter().enumerate() {
            assert!(row.Offset + 4 <= bytes);
            ptr.cast::<u8>()
                .add(row.Offset as usize)
                .cast::<f32>()
                .write_unaligned(expected(i));
        }
        for (i, value) in [(254, 0x11), (262, 0x22), (263, 0x33)] {
            assert!(rows[N + i].Offset < bytes);
            ptr.cast::<u8>()
                .add(rows[N + i].Offset as usize)
                .write(value);
        }
        upload.Unmap(0, None);
        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let dest = D3D12_RESOURCE_STATE_COPY_DEST;
        let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
        let srv = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        list.ResourceBarrier(&[transition(plane, uav, dest), transition(stencil, uav, dest)]);
        for (i, row) in rows[..N].iter().enumerate() {
            list.CopyTextureRegion(
                &subresource(plane, i as u32),
                0,
                0,
                0,
                &placed(&upload, *row),
                None,
            );
        }
        for i in [262, 263] {
            list.CopyTextureRegion(
                &subresource(stencil, i as u32),
                0,
                0,
                0,
                &placed(&upload, rows[N + i]),
                None,
            );
        }
        list.ResourceBarrier(&[transition(plane, dest, srv), transition(stencil, dest, src)]);
        let all_depth = barriers::plane_range(depth.shape(), barriers::WHOLE, 0).unwrap();
        let [write, done] = barriers::depth_written(&depth, all_depth);
        barriers::record_textures(&list, &[write]);
        record_plane_pass(&list, &depth.texture, plane, &twin.views, all_depth);
        assert_eq!(twin.views.get().unwrap().GetDesc().NumDescriptors, N as u32);
        barriers::record_textures(&list, &[done]);

        // Seed the neighbour with a different value from its twin, then copy
        // ONLY the last stencil mip. An accidental whole copy changes 0x11.
        let pair = [6, 2, 32, 1, 1, 1];
        let [to, back] = barriers::around(
            &depth.texture,
            pair,
            barriers::LAYOUT_COMMON,
            barriers::ACCESS_COPY_DEST,
        );
        barriers::record_textures(&list, &[to]);
        list.CopyTextureRegion(
            &subresource(&depth.texture, (N + 262) as u32),
            0,
            0,
            0,
            &placed(&upload, rows[N + 254]),
            None,
        );
        let last =
            barriers::plane_range(depth.shape(), [(2 * N - 1) as u32, 0, 0, 0, 0, 0], 1).unwrap();
        record_twin_copy(&list, &depth, &twin, last, false);
        barriers::record_textures(&list, &[back]);
        list.ResourceBarrier(&[transition(plane, srv, uav), transition(stencil, src, uav)]);
        for i in (0..N).chain([N + 262, N + 263]) {
            list.CopyTextureRegion(
                &placed(&read, rows[i]),
                0,
                0,
                0,
                &subresource(&depth.texture, i as u32),
                None,
            );
        }
        execute(host, &list);
        read.Map(0, None, Some(&mut ptr)).unwrap();
        let pixel = |i: usize| ptr.cast::<u8>().add(rows[i].Offset as usize);
        for i in 0..N {
            assert_eq!(
                pixel(i).cast::<f32>().read_unaligned(),
                expected(i),
                "slot {i}"
            );
        }
        assert_eq!(pixel(N + 262).read(), 0x11, "untouched neighbour");
        assert_eq!(pixel(N + 263).read(), 0x33, "selected stencil mip");
        read.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
    }
}
