//! XeFG 3.0 exposes a proxy Present, with no public kernel profiling API.
//! Timestamp the interval on the direct queue passed to the SDK. It includes
//! any intervening waits, idle time, or concurrent submissions on that queue.
use crate::host::Host;
use std::sync::{Mutex, MutexGuard, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

// Host owns one device and one direct queue for the lifetime of the process.
// The two closed marker lists can be reused without resetting the allocator.
// Keeping the single slot alive also covers queue-signal failure after execution.
static SLOT: OnceLock<Option<Mutex<Probe>>> = OnceLock::new();

pub(super) struct Probe {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    _allocator: ID3D12CommandAllocator,
    _heap: ID3D12QueryHeap,
    before: Option<ID3D12CommandList>,
    after: Option<ID3D12CommandList>,
    readback: ID3D12Resource,
    frequency: u64,
    submitted: u64,
    confirmed: bool,
    disabled: bool,
}

impl Probe {
    fn new(host: &Host, queue: &ID3D12CommandQueue) -> Option<Self> {
        let device = &host.device;
        let readback = host.read_back_buffer(crate::hostmem::Pool::Diagnostics, 16)?;
        // SAFETY: two closed DIRECT lists, two non-overlapping timestamp
        // indices, and a 16-byte COPY_DEST readback. All referenced objects
        // are retained until the process exits.
        unsafe {
            let frequency = queue.GetTimestampFrequency().ok().filter(|n| *n != 0)?;
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            let mut heap = None;
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 2,
                        NodeMask: 0,
                    },
                    &mut heap,
                )
                .ok()?;
            let heap = heap?;
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .ok()?;
            let before: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .ok()?;
            before.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            before.Close().ok()?;
            let after: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .ok()?;
            after.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            after.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &readback, 0);
            after.Close().ok()?;
            Some(Self {
                queue: queue.clone(),
                fence,
                _allocator: allocator,
                _heap: heap,
                before: Some(before.cast().ok()?),
                after: Some(after.cast().ok()?),
                readback,
                frequency,
                submitted: 0,
                confirmed: false,
                disabled: false,
            })
        }
    }

    fn collect(&mut self) -> bool {
        if self.disabled {
            return false;
        }
        // SAFETY: our fence and buffer. Only read after the resolve landed.
        unsafe {
            let done = self.fence.GetCompletedValue();
            if done == u64::MAX || done < self.submitted {
                return false;
            }
            if std::mem::take(&mut self.confirmed) {
                let mut data = std::ptr::null_mut();
                if self
                    .readback
                    .Map(0, Some(&D3D12_RANGE { Begin: 0, End: 16 }), Some(&mut data))
                    .is_ok()
                {
                    if !data.is_null() {
                        let ticks = std::ptr::read_unaligned(data.cast::<[u64; 2]>());
                        if let Some(delta) = ticks[1].checked_sub(ticks[0]) {
                            crate::cardzones::xess_present_sample(
                                delta as f64 * 1000.0 / self.frequency as f64,
                            );
                        }
                    }
                    self.readback
                        .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
                }
            }
        }
        true
    }

    pub(super) fn end(&mut self) {
        self.submitted += 1;
        // SAFETY: same queue and same readback as the preceding start marker.
        unsafe {
            self.queue
                .ExecuteCommandLists(std::slice::from_ref(&self.after));
            if let Err(error) = self.queue.Signal(&self.fence, self.submitted) {
                self.disabled = true;
                tracing::warn!(%error, "XeSS GPU timestamp sampling disabled after queue signal failure");
            }
        }
    }

    pub(super) fn confirm(&mut self, confirmed: bool) {
        self.confirmed = confirmed;
    }
}

pub(super) fn begin(
    host: &Host,
    queue: &ID3D12CommandQueue,
    eligible: bool,
    frame: u64,
) -> Option<MutexGuard<'static, Probe>> {
    if !crate::cardzones::stage_times() || frame % 8 != 0 {
        return None;
    }
    let slot = if eligible {
        SLOT.get_or_init(|| {
            let probe = Probe::new(host, queue);
            if probe.is_none() {
                tracing::warn!("XeSS GPU timestamp sampling unavailable");
            }
            probe.map(Mutex::new)
        })
    } else {
        SLOT.get()?
    };
    // Never queue a presentation behind an optional clock readback.
    let mut probe = slot.as_ref()?.try_lock().ok()?;
    if !probe.collect() || !eligible {
        return None;
    }
    // SAFETY: the previous run of these lists has completed.
    unsafe { queue.ExecuteCommandLists(std::slice::from_ref(&probe.before)) };
    Some(probe)
}

pub(super) fn collect() {
    if let Some(Some(slot)) = SLOT.get() {
        if let Ok(mut probe) = slot.try_lock() {
            probe.collect();
        }
    }
}
