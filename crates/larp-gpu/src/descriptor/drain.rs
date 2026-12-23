//! Publish every mirror in order. Only the release of outgoing COM references
//! is grouped, and only inside one texture drain of one submission.
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

#[derive(Default)]
pub(super) struct Batch {
    held: Vec<ID3D12Resource>,
    clock: Option<Instant>,
    times: [Duration; 4],
    phase: usize,
    max: Duration,
    writes: u64,
    outgoing: u64,
    kept: u64,
    group: bool,
    observe_locks: bool,
    contended: u64,
    waited: Duration,
    longest: Duration,
}

impl Batch {
    // The old first phase includes handle lookup and preemption. Only
    // attribute a wait to contention when try_lock actually observed it.
    pub(super) fn lock<'a>(&mut self, stripe: &'a std::sync::Mutex<()>) -> std::sync::MutexGuard<'a, ()> {
        if self.observe_locks {
            match stripe.try_lock() {
                Ok(guard) => return guard,
                Err(std::sync::TryLockError::Poisoned(err)) => return err.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => (),
            }
            let start = Instant::now();
            let guard = stripe.lock().unwrap_or_else(|e| e.into_inner());
            let waited = start.elapsed();
            self.contended += 1;
            self.waited += waited;
            self.longest = self.longest.max(waited);
            return guard;
        }
        stripe.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn mark(&mut self, phase: usize) {
        if let Some(start) = &mut self.clock {
            let now = Instant::now();
            self.times[phase] += now.saturating_duration_since(*start);
            self.phase = phase + 1;
            *start = now;
        }
    }

    pub(super) fn replaced(&mut self, old: Option<ID3D12Resource>) {
        self.writes += 1;
        let Some(old) = old else { return };
        self.outgoing += 1;
        if self.group {
            retain_run(&mut self.held, old, |r| r.as_raw());
        } else {
            crate::host::retire(old);
        }
    }

    fn retire(&mut self) {
        if !self.held.is_empty() {
            self.kept = self.held.len() as u64;
            crate::host::retire(std::mem::take(&mut self.held));
        }
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        // Also keep already replaced resources alive on an early exit.
        self.retire();
    }
}

fn retain_run<T, K: Eq>(v: &mut Vec<T>, item: T, key: impl Fn(&T) -> K) {
    // The first reference stays alive, ruling out address reuse.
    if v.last().is_none_or(|last| key(last) != key(&item)) {
        v.push(item);
    }
}

pub(crate) fn mirrors(number: u64, handles: Vec<u64>) {
    if handles.is_empty() {
        return;
    }
    let start = crate::incident::enabled().then(Instant::now);
    let mut batch = Batch::default();
    batch.group = !crate::incident::baseline_021();
    batch.observe_locks = start.is_some() && !crate::incident::baseline_022();
    let mut repeated = 0;
    let mut last = None;
    for &handle in &handles {
        if start.is_some() {
            repeated += u64::from(last.replace(handle) == Some(handle));
            batch.phase = 0;
            batch.clock = Some(Instant::now());
        }
        let began = batch.clock;
        super::mirror_with(handle, super::host::By::Drain, Some(&mut batch));
        if let Some(began) = began {
            // Early returns end the current phase. A held or unchanged
            // record never advances to publication.
            batch.mark(batch.phase);
            if let Some(end) = batch.clock {
                batch.max = batch.max.max(end.saturating_duration_since(began));
            }
        }
    }
    batch.retire();
    if let Some(start) = start {
        let us = start.elapsed().as_micros() as u64;
        if us >= 2_000 || crate::incident::deep() {
            crate::incident::emit(
                "mirrors",
                number,
                255,
                [
                    us,
                    handles.len() as u64,
                    repeated,
                    batch.writes,
                    batch.outgoing,
                    batch.kept,
                ],
            );
            let [stripe, record, registry, publish] = batch.times.map(|d| d.as_micros() as u64);
            crate::incident::emit(
                "mirror_time",
                number,
                255,
                [
                    stripe,
                    record,
                    registry,
                    publish,
                    batch.max.as_micros() as u64,
                    u64::from(batch.group),
                ],
            );
            if batch.observe_locks {
                crate::incident::emit(
                    "mirror_lock",
                    number,
                    255,
                    [batch.contended, batch.waited.as_nanos() as u64, batch.longest.as_nanos() as u64, 0, 0, 0],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn uncontended_stripe_is_exclusive_without_counting_a_wait() {
        let stripe = std::sync::Mutex::new(());
        for observe_locks in [false, true] {
            let mut batch = Batch::default();
            batch.observe_locks = observe_locks;
            let guard = batch.lock(&stripe);
            assert!(stripe.try_lock().is_err());
            drop(guard);
            assert!(stripe.try_lock().is_ok());
            assert_eq!((batch.contended, batch.waited, batch.longest), (0, Duration::ZERO, Duration::ZERO));
        }
    }

    #[test]
    #[ignore = "isolated D3D12 process"]
    fn outgoing_slots_keep_the_last_com_reference_until_retirement() {
        let h = crate::host::host().expect("device");
        let mut batch = Batch::default();
        batch.group = true;
        let mut expected = Vec::new();
        for size in [4096, 8192, 16384] {
            let resource = h
                .read_back_buffer(crate::hostmem::Pool::ReadBack, size)
                .unwrap();
            expected.push(resource.as_raw());
            for _ in 0..127 {
                batch.replaced(Some(resource.clone()));
            }
            batch.replaced(Some(resource));
            batch.replaced(None);
        }
        assert_eq!((batch.writes, batch.outgoing), (387, 384));
        assert_eq!(batch.held.len(), 3);
        for (resource, pointer) in batch.held.iter().zip(expected) {
            assert_eq!(resource.as_raw(), pointer);
            // SAFETY: the batch owns the sole remaining resource reference.
            assert!(unsafe { resource.GetDesc() }.Width >= 4096);
        }
        batch.retire();
        assert_eq!(batch.kept, 3);
        assert!(batch.held.is_empty());
    }

    #[test]
    fn only_consecutive_live_references_in_one_drain_share_a_hold() {
        let a = Arc::new(1);
        let b = Arc::new(1);
        let mut batch = Vec::new();
        for r in [&a, &a, &b, &a, &a] {
            retain_run(&mut batch, r.clone(), Arc::as_ptr);
        }
        assert_eq!(batch.len(), 3);
        assert_eq!(Arc::strong_count(&a), 3);
        assert_eq!(Arc::strong_count(&b), 2);
        let mut next = Vec::new();
        retain_run(&mut next, a.clone(), Arc::as_ptr);
        drop(batch);
        assert_eq!(Arc::strong_count(&a), 2);
        assert_eq!(Arc::strong_count(&b), 1);
        drop(next);
        assert_eq!(Arc::strong_count(&a), 1);
    }
}
