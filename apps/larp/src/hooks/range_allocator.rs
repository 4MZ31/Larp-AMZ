//! Serialize each resize of the retail title's paired range slots. See
//! larpcity/larp #709 (deebsy, following vMohammad24) and #1302.
//!
//! The individual free/allocate helpers take the same recursive lock. Their
//! caller inspected sizes outside it, so two workers could both replace a
//! live node, leaving the free-list walk unable to reach its sentinel.
//! Keep the size tests, both pairs of helpers and the tail under that lock.
//! The destroy path acquires the slot lock first, then this range lock. Do
//! not acquire the slot lock here or add a separate lock on the host.

use super::{AtomicUsize, Ordering, RETAIL_BUILD};

const ENSURE: usize = 0xbc0380;
const IS_FREE: usize = 0xad52d0;
const ENTER: usize = 0x4b40;
const LEAVE: usize = 0x4d9dab0;
const RANGE_LOCK: usize = 0x76b8e70;
const INIT: usize = 0x5ba9270;

// Check ensure, its helpers and the main tail path through its return
// (exclusive end +0xbc08f6), the predicate, lock entry up to the TLS load
// redirected by the loader, unlock and list initialization.
// Use a digest so none of the displaced instructions are embedded here.
const SITES: [(usize, usize); 5] = [
    (ENSURE, 0x576),
    (IS_FREE, 31),
    (ENTER, 18),
    (LEAVE, 51),
    (INIT, 0xba),
];
const EXPECTED: &str = "de875bc86320056243d2d39e6c2d6d6fddab96ebc353a24315b5352167ee495c";

const REJECT: usize = 0x12; // In IS_FREE, after cmp head_a, index.
const JE: u8 = 0x74;
const JBE: u8 = 0x76;

struct Edits {
    prologue: [u8; 15],
    before: [u8; 2],
    after: [u8; 2],
}

fn edits<'a>(hash: &str, mut read: impl FnMut(usize, usize) -> &'a [u8]) -> Option<Edits> {
    if hash != RETAIL_BUILD {
        return None;
    }
    let sections = SITES.map(|(rva, n)| read(rva, n));
    let mut digest = blake3::Hasher::new();
    for section in sections {
        digest.update(section);
    }
    if digest.finalize().to_hex().as_str() != EXPECTED {
        return None;
    }
    let prologue = sections[0][..15].try_into().ok()?;
    let before: [u8; 2] = sections[1][REJECT..REJECT + 2].try_into().ok()?;
    // INIT places the heads at capacity-2 and capacity-1. Reject the
    // entire unsigned range from the first head through u16::MAX, retaining
    // the same false return and the original lower-bound check.
    let after = [JBE, before[1]];
    (before[0] == JE).then_some(Edits {
        prologue,
        before,
        after,
    })
}

type LockOp = unsafe extern "system" fn(usize);
type Ensure = unsafe extern "system" fn(usize, u32, usize) -> usize;
static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

struct Allocator {
    lock: usize,
    enter: LockOp,
    leave: LockOp,
    ensure: Ensure,
}

impl Allocator {
    /// # Safety
    /// The callbacks, recursive lock and arguments must belong to one live allocator.
    unsafe fn update(&self, owner: usize, size: u32, slot: usize) -> usize {
        // SAFETY: this is the allocator's own lock. Nested calls by the
        // original use its owner and depth. No host work while locked.
        unsafe {
            (self.enter)(self.lock);
            let result = (self.ensure)(owner, size, slot);
            (self.leave)(self.lock);
            result
        }
    }
}

unsafe extern "system" fn ensure_locked(owner: usize, size: u32, slot: usize) -> usize {
    let original = ORIGINAL.load(Ordering::Acquire);
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the loader publishes the displaced entry after BASE is
    // initialized and before redirecting the first call. These are the
    // verified build's x64 functions, entered on the calling title thread.
    unsafe {
        Allocator {
            lock: base + RANGE_LOCK,
            enter: std::mem::transmute::<usize, LockOp>(base + ENTER),
            leave: std::mem::transmute::<usize, LockOp>(base + LEAVE),
            ensure: std::mem::transmute::<usize, Ensure>(original),
        }
        .update(owner, size, slot)
    }
}

/// # Safety
/// `base` maps the image identified by `hash`, before its threads start.
pub(crate) unsafe fn install(hash: &str, base: usize) {
    // SAFETY: edits checks the full build identity before reading any site.
    let Some(plan) = edits(hash, |rva, n| unsafe {
        std::slice::from_raw_parts((base + rva) as *const u8, n)
    }) else {
        tracing::warn!("range allocator: unrecognized image or changed code, left untouched");
        return;
    };
    let branch = base + IS_FREE + REJECT;
    // SAFETY: same short branch and destination, stronger range check.
    if let Err(error) = unsafe { larp_loader::patch(branch, &plan.before, &plan.after) } {
        tracing::warn!(%error, "range allocator: cannot install index check, left untouched");
        return;
    }
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: seven whole instructions without relative operands or
    // incoming branches. The original function and wrapper share the ABI.
    let placed = unsafe {
        larp_loader::detour(
            base + ENSURE,
            &plan.prologue,
            &[],
            ensure_locked as *const () as usize,
            &ORIGINAL,
        )
    };
    if let Err(error) = placed {
        tracing::warn!(%error, "range allocator: cannot serialize slot updates");
        // SAFETY: no title thread has started and the branch is still ours.
        if let Err(error) = unsafe { larp_loader::patch(branch, &plan.after, &plan.before) } {
            tracing::warn!(%error, "range allocator: only the index check remains active");
        }
        return;
    }
    tracing::info!(
        "range allocator: slot updates serialized under the recursive lock, invalid high links rejected"
    );
}

#[cfg(test)]
mod tests;
