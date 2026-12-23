//! Follow the exact staged buffers of ScreenProbes ActivateRays. The read
//! table (t50) dominates its loops. The other two bindings are controls.
//! Never resolve a new descriptor, queue work or retain a copy here.
use super::Shadow;
use crate::residency::{self, ProbeOwner};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

pub(crate) fn probe_priorities() -> bool {
    static NATIVE: OnceLock<bool> = OnceLock::new();
    !crate::incident::baseline_023()
        && crate::host::host_if_initialized()
            .is_some_and(|host| *NATIVE.get_or_init(|| !crate::host::on_wine() && host.is_amd()))
        && residency::enabled()
}

pub(crate) fn observe_probes() -> bool {
    // The title alternates two tables. An even stride would miss one.
    crate::incident::enabled()
        && (crate::incident::deep() || crate::incident::frame().is_multiple_of(7))
}

// 0 untouched, 1 in flight, 2 accepted, 3 declined. A competing recorder
// never waits for the driver. This is a hint, not proof of local residency.
fn once(state: &AtomicU8, apply: impl FnOnce() -> bool) -> u8 {
    if state.load(Relaxed) == 0 && state.compare_exchange(0, 1, Relaxed, Relaxed).is_ok() {
        state.store(if apply() { 2 } else { 3 }, Relaxed);
    }
    state.load(Relaxed)
}

fn owner(copy: &Shadow) -> Option<ProbeOwner<'_>> {
    if let Some(lines) = &copy.lines {
        // Also owns the alternate element grids.
        Some(ProbeOwner::Heap(&lines.heap))
    } else if copy.committed_title {
        Some(ProbeOwner::Committed(&copy.buffer))
    } else {
        None
    }
}

fn placement(copy: &Shadow) -> u64 {
    if copy.fed {
        1
    } else if copy.committed_title {
        2
    } else if copy.slab.is_some() {
        3
    } else if copy.pieces {
        4
    } else if copy.uploaded.is_some() {
        5
    } else if copy.owned {
        6
    } else if copy.card.is_some() {
        7
    } else if copy.mapped {
        8
    } else {
        9
    }
}

/// Only a fully contained view of the hot read table can request HIGH.
/// No inference from heap properties, which also describe placed resources.
pub(crate) fn probe_binding(slot: u64, binding: Option<(&Shadow, u64, u64)>) {
    let observe = observe_probes();
    let Some((copy, address, bytes)) = binding else {
        if observe {
            crate::incident::emit("probe_owner", 0, 255, [slot, 0, 0, 0, 0, 0]);
        }
        return;
    };
    let offset = address
        .checked_sub(copy.start)
        .filter(|&at| at < copy.len && bytes != 0 && bytes <= copy.len - at);
    let mut changed = false;
    if slot == 50
        && offset.is_some()
        && copy.probe_hint.load(Relaxed) == 0
        && probe_priorities()
        && let Some(target) = owner(copy)
        && let Some(host) = crate::host::host_if_initialized()
    {
        once(&copy.probe_hint, || {
            changed = true;
            residency::promote_probe(&host.device, target)
        });
    }
    if observe || (changed && crate::incident::enabled()) {
        let state = u64::from(copy.probe_hint.load(Relaxed));
        crate::incident::emit(
            "probe_owner",
            0,
            255,
            [
                slot,
                copy.id(),
                placement(copy) | (state << 8),
                copy.len,
                offset.unwrap_or(u64::MAX),
                bytes,
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_driver_request_even_with_concurrent_recorders_or_failure() {
        for accepted in [true, false] {
            let state = AtomicU8::new(0);
            let calls = AtomicU8::new(0);
            std::thread::scope(|s| {
                for _ in 0..8 {
                    s.spawn(|| {
                        once(&state, || {
                            calls.fetch_add(1, Relaxed);
                            // A recorder arriving during the call does not wait.
                            assert_eq!(once(&state, || unreachable!()), 1);
                            accepted
                        });
                    });
                }
            });
            assert_eq!(calls.load(Relaxed), 1);
            assert_eq!(state.load(Relaxed), if accepted { 2 } else { 3 });
        }
    }

    #[test]
    #[ignore = "isolated native Radeon process with D3D12 debug layer"]
    fn radeon_probe_priority_targets_only_the_owner_once() {
        use windows::Win32::Graphics::Direct3D12::ID3D12InfoQueue;
        use windows::core::Interface;

        assert!(crate::host::d3d12_debug_on());
        assert!(crate::host::host_if_initialized().is_none());
        let reference = std::env::var("LARP_TEST_REFERENCE").as_deref() == Ok("1");
        crate::incident::set_test_baseline_023(reference);
        larp_core::logging::init();
        let host = crate::host::host().unwrap();
        assert!(host.is_amd() && !crate::host::on_wine());
        let messages: ID3D12InfoQueue = host.device.cast().unwrap();
        let candidate = !reference && residency::enabled();
        assert_eq!(probe_priorities(), candidate);
        let committed = Shadow::owned_copy(0x100000, 2 << 20, true).unwrap();
        let fed = Shadow::fed_copy(0x400000, 4 << 20).unwrap();
        let before = residency::counts();
        let slab = Shadow::owned_copy(0x900000, 65536, false).unwrap();
        let after = residency::counts();
        assert_eq!(after[1] - before[1], u64::from(candidate));
        assert!(slab.slab.is_some() && owner(&slab).is_none());
        assert!(matches!(owner(&committed), Some(ProbeOwner::Committed(_))));
        assert!(matches!(owner(&fed), Some(ProbeOwner::Heap(_))));
        probe_binding(50, None);
        for copy in [&committed, &fed, &slab] {
            probe_binding(28, Some((copy, copy.start, 256)));
            probe_binding(114, Some((copy, copy.start, 256)));
            probe_binding(50, Some((copy, copy.start - 1, 256)));
            probe_binding(50, Some((copy, copy.start, u64::MAX)));
            probe_binding(50, Some((copy, copy.start, 0)));
            assert_eq!(copy.probe_hint.load(Relaxed), 0);
            for _ in 0..660 {
                probe_binding(50, Some((copy, copy.start + 128, 256)));
            }
            assert_eq!(
                copy.probe_hint.load(Relaxed),
                if candidate && copy.slab.is_none() {
                    2
                } else {
                    0
                }
            );
        }
        let end = residency::counts();
        eprintln!("probe candidate={candidate} before={before:?} slab={after:?} end={end:?}");
        assert_eq!(end[0] - after[0], 2 * u64::from(candidate));
        assert_eq!(end[3], 0);
        drop((committed, fed, slab));
        // SAFETY: the initialized host owns the live device and its debug queue.
        unsafe {
            assert_eq!(messages.GetNumMessagesDiscardedByMessageCountLimit(), 0);
            host.device.GetDeviceRemovedReason().unwrap();
        }
        assert_eq!(host.log_messages(), None);
    }
}
