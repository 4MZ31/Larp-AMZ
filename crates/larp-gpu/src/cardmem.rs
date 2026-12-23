//! The card's memory as one budget for the whole layer: what the system
//! allows, what the layer aims to stay under, and what each pool may be
//! asked to give up for it.
//!
//! The system accounts a budget of the card's own memory to the process and
//! does not refuse what goes past it: it moves the excess to the PC's
//! memory, the card then reads it from there, and frames take seconds until
//! the device is removed (two release runs on a card with a budget of
//! 7.1 GB, as a Series S: 11.8 and 13.6 GB in use at the removal). Nothing
//! of the title's sizes itself by the host's card (its budgets are constants
//! by console), so the bound is the layer's to keep. `crate::hostmem` is
//! the account of what each pool holds; this module is what is done with it.
//!
//! **The figures.** The system's budget and use ([`figures`]) are asked once
//! a frame and held: every reader in a frame goes by the same figures, and
//! a copy made on a title thread costs no call into the system. The launch
//! may name a lower budget (`larp run --card-budget`, [`ask`]): for a
//! card other programs share, and for a run on a large card that is to
//! behave as a small one.
//!
//! **The target** is the budget less a margin ([`Figures::target`]): the
//! system's budget moves by hundreds of MB while a title runs, and what no
//! pool names (the runtime's and the driver's own) grows with it. The layer
//! aims to keep the use at or under the target.
//!
//! **The classes.** A pool is of one class ([`Class`]), which says what is
//! done with it when the use nears the target, in this order:
//! - a cache is dropped (the kept mip textures, `crate::mips` `Store::trim`;
//!   free space of the layer's heaps);
//! - what can be placed in the PC's memory instead is placed there
//!   ([`reserve_copy`], asked when a copy is made);
//! - the title's own demand is left to the title, which bounds it by its
//!   stream budget: that budget stepped down while the world ran had the
//!   title retry refused loads tens of thousands of times a frame and shed
//!   slowly, so nothing here moves it; the player can ask for coarser
//!   streamed textures (the texture detail, [`ask_texture_drop`]), which the
//!   title then streams by its own level choice;
//! - the rest is required and is never refused.
//!
//! What was given up is counted in every build and said with the account's
//! line ([`line`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::hostmem::Pool;

/// What may be done with a pool's memory when the use nears the target
/// (module comment), in the order it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// Held to save work, made again from what the title or the layer still
    /// has: dropped first.
    Cache = 0,
    /// On the card for speed, with a variant in the PC's memory.
    Placeable,
    /// What the title streams, bounded by its own stream budget.
    TitleDemand,
    /// What the title's frame cannot do without.
    Required,
}

/// Every class, in [`Class`]'s order, with its name in the line.
pub(crate) const CLASSES: [(Class, &str); 4] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
    (Class::Required, "required"),
];

/// The class of `pool`'s memory on the card. The streamed textures are two
/// classes in one pool: the kept ones are a cache, counted apart by the
/// caller (`crate::mips::kept_bytes`).
pub(crate) fn class(pool: Pool) -> Class {
    match pool {
        Pool::Streamed | Pool::Geometry => Class::TitleDemand,
        Pool::Copies | Pool::Bind => Class::Placeable,
        Pool::Textures
        | Pool::FedHeap
        | Pool::RayTracing
        | Pool::FrameGen
        | Pool::Sharpen
        | Pool::Upload
        | Pool::ReadBack
        | Pool::Diagnostics
        | Pool::AliasPool => Class::Required,
    }
}

/// The budget the launch asked for, in bytes; 0: the system's.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The launch names a budget of the card's memory (`larp run
/// --card-budget`), in bytes: it takes the place of the system's where it
/// is lower. Call before the title runs.
pub fn ask(budget: Option<u64>) {
    ASKED.store(budget.unwrap_or(0), Relaxed);
    if let Some(b) = budget {
        tracing::info!("card memory: budget {} MB (--card-budget); the lower of it and the system's holds", b >> 20);
    }
}

/// The card's memory as the layer goes by it, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// The budget: the system's, or the launch's where that is lower.
    pub(crate) budget: u64,
    /// The system's own budget.
    pub(crate) system: u64,
    /// The card's own memory in use, by the system's count.
    pub(crate) used: u64,
}

impl Figures {
    /// What the layer aims to stay under: the budget less a sixteenth of
    /// it, at least [`MARGIN_LEAST`].
    pub(crate) fn target(&self) -> u64 {
        self.budget.saturating_sub((self.budget / 16).max(MARGIN_LEAST))
    }

    /// The free space the streamed textures' heaps are held at while the
    /// use is near the target (`crate::mips` `Store::trim`): what the
    /// textures of the next frames take with no heap made. A sixteenth of
    /// the budget, between [`RESERVE_LEAST`] and [`RESERVE_MOST`].
    pub(crate) fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(RESERVE_LEAST, RESERVE_MOST)
    }
}

/// The least margin between the budget and the target.
const MARGIN_LEAST: u64 = 256 << 20;
/// The bounds of [`Figures::reserve`].
const RESERVE_LEAST: u64 = 256 << 20;
const RESERVE_MOST: u64 = 1 << 30;

/// How long figures are held when no frame begins (a load).
const HELD: Duration = Duration::from_millis(50);

/// The last look at the system: the frame and the time of it, what it
/// gave, and the bytes of the streamed textures' heaps then.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    heaps: u64,
    /// Outstanding requests survive a refresh. Only completed copies are
    /// replaced by the next DXGI sample. D3D12MA accounts its own growth.
    pending_copies: u64,
    pending_mips: u64,
    copied: u64,
    pause_mips: bool,
}

const EMPTY: Look = Look {
    frame: 0, at: None, figures: None, heaps: 0, pending_copies: 0, pending_mips: 0, copied: 0,
    pause_mips: false,
};
static LOOK: Mutex<Look> = Mutex::new(EMPTY);

// Only governs optional placement by storage workers. Never withhold the
// upload or the drain's first-use allocation. A falling target or growing
// usage can consume another block before our next sample. Allow at most
// one additional block for that burst, and require the whole cushion to
// come back before resuming. Transient worker claims are checked separately.
fn pause_mips(previous: Option<Figures>, now: Figures, paused: bool) -> bool {
    let room = |f: Figures| f.target().saturating_sub(f.used);
    let available = room(now);
    let block = crate::texheap::BLOCK;
    let cushion = block.min(now.budget / 128);
    let loss = previous.map_or(0, |f| room(f).saturating_sub(available));
    available < block + if paused { cushion } else { loss.min(cushion) }
}

// Negative hint only. Re-check the snapshot on expiry even during a load.
static PAUSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn mip_paused() -> bool {
    PAUSED.load(Relaxed) && look().pause_mips
}

// While growth is paused, spend at most half the observed free space of
// the dedicated small pool, capped at half a block per sample. This is
// only an admission limit. The allocator checks actual availability
// without growing, and required placements never consult this gate.
const SMALL_MAX: u64 = 64 << 10;
const PROBES: u32 = 4;

#[derive(Default)]
struct Holes {
    sample: Option<Instant>,
    remaining: u64,
    pending: u32,
    misses: u32,
}

impl Holes {
    fn take(&mut self, now: Instant, free: impl FnOnce() -> u64) -> bool {
        if self.sample != Some(now) {
            // An old worker may have been descheduled after reading the
            // clock. Never re-open a spent allowance, or double-count an
            // allocation that hasn't returned yet.
            if self.pending != 0 || self.sample.is_some_and(|t| t > now) {
                return false;
            }
            self.sample = Some(now);
            self.remaining = free().min(crate::texheap::BLOCK) / 2;
            self.misses = 0;
        }
        if self.remaining < SMALL_MAX || self.pending + self.misses >= PROBES {
            return false;
        }
        self.pending += 1;
        self.remaining -= SMALL_MAX;
        true
    }

    fn finish(&mut self, bytes: Option<u64>) {
        self.pending -= 1;
        if let Some(size) = bytes {
            self.remaining += SMALL_MAX.saturating_sub(size);
        } else {
            self.misses += 1;
        }
    }
}

static HOLES: Mutex<Holes> = Mutex::new(Holes { sample: None, remaining: 0, pending: 0, misses: 0 });

pub(crate) struct SmallMip(Option<u64>);

impl SmallMip {
    pub(crate) fn placed(mut self, bytes: u64) {
        self.0 = Some(bytes);
    }
}

impl Drop for SmallMip {
    fn drop(&mut self) {
        // No pool inspection can start while this claim is pending.
        HOLES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).finish(self.0);
    }
}

impl Look {
    // Keep a full block of headroom after outstanding worker and copy
    // reservations. Only pause_mips on native Radeon opens this path.
    fn small_sample(&self, frame: u64, now: Instant) -> Option<(Instant, u64)> {
        let f = self.figures?;
        let sample = self.at?;
        if !self.pause_mips || self.frame != frame || now.checked_duration_since(sample)? >= HELD {
            return None;
        }
        let used = self.projected(f, self.heaps).saturating_add(self.pending_mips);
        let spare = f.budget.checked_sub(used)?.checked_sub(crate::texheap::BLOCK)?;
        Some((sample, self.heaps.saturating_add(spare)))
    }
}

pub(crate) fn try_small_mip() -> Option<SmallMip> {
    let (sample, limit) = LOOK.try_lock().ok()?.small_sample(crate::frame::current(), Instant::now())?;
    // Separate worker-only lock. A busy sample or full pool just defers.
    // Recheck heap growth once, outside LOOK, before sharing this sample.
    let mut holes = HOLES.try_lock().ok()?;
    holes.take(sample, || match crate::texheap::bytes() {
        Some([current, _]) if current <= limit => crate::texheap::small_free(),
        _ => 0,
    }).then(|| SmallMip(None))
}

/// Update the snapshot and check admission under the same lock. No lock is
/// held over creation, placement, mapping, or waiting on another producer.
fn look() -> std::sync::MutexGuard<'static, Look> {
    let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Before the look is kept: a later caller with a host gets its own.
    let Some(host) = crate::host::host_if_initialized() else {
        return l;
    };
    let frame = crate::frame::current();
    if l.at.is_some_and(|at| l.frame == frame && at.elapsed() < HELD) {
        return l;
    }
    let asked = ASKED.load(Relaxed);
    // Sample heap bytes first. Growth racing the DXGI read can briefly
    // count twice, never disappear between the two baselines.
    l.heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    let previous = l.figures;
    l.figures = host.video_memory().map(|[system, used, ..]| Figures {
        budget: if asked == 0 { system } else { system.min(asked) },
        system,
        used,
    });
    static NATIVE_AMD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    l.pause_mips = l.figures.is_some_and(|f| {
        *NATIVE_AMD.get_or_init(|| host.is_amd() && !crate::host::on_wine())
            && !crate::incident::reference()
            && pause_mips(previous, f, l.pause_mips)
    });
    PAUSED.store(l.pause_mips, Relaxed);
    if crate::incident::enabled() && let Some(f) = l.figures {
        crate::incident::emit("mip_budget", 0, 255, [
            f.budget, f.used, f.target(), l.pending_mips, l.pending_copies, u64::from(l.pause_mips),
        ]);
    }
    l.copied = 0;
    (l.frame, l.at) = (frame, Some(Instant::now()));
    add(LOOKS, 1);
    if l.figures.is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    l
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    look().figures
}

/// The texture detail the player asked for (`larp_game` `settings.rs`
/// `Target::TextureDetail`): how many levels below the title's choice every
/// streamed texture is asked for, 0 to 2. The title's own band choice is
/// replaced whole by one that takes this many bands off its answer
/// (`apps/larp` `hooks.rs` `stream_band`); the title then drops the
/// levels through its own jobs and sets its own views. Textures loaded
/// whole with their resource have no bands and keep every level.
static TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the title's band choice is the layer's (`stream_band` placed).
static TEXTURE_DROP_PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The player's texture detail: `levels` below the title's choice.
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    if TEXTURE_DROP.swap(u64::from(levels), Relaxed) != u64::from(levels) {
        tracing::info!("card memory: streamed textures {levels} levels below the title's choice");
    }
}

/// The most levels [`ask_texture_drop`] takes: the bands are four, and the
/// coarsest stays.
const MOST_TEXTURE_DROP: u32 = 2;

/// The levels below the title's choice; read at every band the title
/// chooses.
pub fn texture_drop() -> u32 {
    TEXTURE_DROP.load(Relaxed) as u32
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    if TEXTURE_DROP_PLACED.load(Relaxed) {
        String::new()
    } else {
        larp_core::i18n::text("status.texture_drop_inactive").to_owned()
    }
}

impl Look {
    fn projected(&self, f: Figures, heaps: u64) -> u64 {
        f.used.saturating_add(heaps.saturating_sub(self.heaps))
            .saturating_add(self.pending_copies)
            .saturating_add(self.copied)
    }

    fn admit(&mut self, kind: Request, bytes: u64, heaps: u64) -> bool {
        if self.pause_mips && matches!(kind, Request::Mip) {
            return false;
        }
        if let Some(f) = self.figures {
            let limit = match kind {
                Request::Copy => f.budget / 10 * 8,
                Request::Mip => f.target(),
            };
            let used = self.projected(f, heaps).saturating_add(self.pending_mips);
            if bytes > limit.saturating_sub(used) {
                return false;
            }
        }
        let pending = self.pending(kind);
        let Some(total) = pending.checked_add(bytes) else { return false };
        *pending = total;
        true
    }

    fn pending(&mut self, kind: Request) -> &mut u64 {
        match kind {
            Request::Copy => &mut self.pending_copies,
            Request::Mip => &mut self.pending_mips,
        }
    }

    fn finish(&mut self, kind: Request, bytes: u64, committed: bool) {
        *self.pending(kind) -= bytes;
        if committed && matches!(kind, Request::Copy) {
            self.copied = self.copied.saturating_add(bytes);
        }
    }
}

/// This hint is also asked inside an admitted placement. Do not charge a
/// speculative block twice. Required placements can still grow on demand.
pub(crate) fn may_grow(bytes: u64) -> bool {
    let heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    let l = look();
    let Some(f) = l.figures else { return true };
    bytes <= f.target().saturating_sub(l.projected(f, heaps))
}

#[derive(Clone, Copy)]
enum Request {
    Copy,
    Mip,
}

/// A claim on the layer's headroom, not a DXGI residency reservation.
/// On a failed request (or another thread winning) the entire claim goes
/// back. Successful texture growth is measured directly by D3D12MA.
pub(crate) struct Reservation {
    kind: Request,
    bytes: u64,
    committed: bool,
}

impl Reservation {
    pub(crate) fn commit_copy(mut self) {
        self.committed = true;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        l.finish(self.kind, self.bytes, self.committed);
    }
}

fn reserve(kind: Request, bytes: u64) -> Option<Reservation> {
    let mut l = look();
    let heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    if !l.admit(kind, bytes, heaps) {
        return None;
    }
    Some(Reservation { kind, bytes, committed: false })
}

/// Leave a fifth for the world's textures and targets. Account committed
/// buffers on the same 64 KiB boundary as hostmem.
pub(crate) fn reserve_copy(bytes: u64) -> Option<Reservation> {
    reserve(Request::Copy, bytes.max(1).checked_next_multiple_of(64 << 10)?)
}

/// A speculative texture may need a new pool block or, if larger, its own heap.
pub(crate) fn reserve_mip(bytes: u64) -> Option<Reservation> {
    if bytes == u64::MAX || bytes == 0 {
        return None;
    }
    reserve(Request::Mip, bytes.max(crate::texheap::BLOCK))
}

#[cfg(test)]
mod tests {
    use super::*;
    const MIB: u64 = 1 << 20;

    #[test]
    fn small_mip_holes_require_a_fresh_paused_sample_and_account_other_claims() {
        let now = Instant::now();
        let budget = 2048 * MIB;
        let f = Figures { budget, system: budget, used: budget - crate::texheap::BLOCK - MIB };
        let mut l = Look { figures: Some(f), at: Some(now), heaps: 256 * MIB, ..EMPTY };
        assert_eq!(l.small_sample(0, now), None);
        l.pause_mips = true;
        assert_eq!(l.small_sample(1, now), None);
        assert_eq!(l.small_sample(0, now + HELD), None);
        assert_eq!(l.small_sample(0, now), Some((now, l.heaps + MIB)));
        l.pending_copies = MIB;
        assert_eq!(l.small_sample(0, now), Some((now, l.heaps)));
        l.pending_mips = 1;
        assert_eq!(l.small_sample(0, now), None);
        l.pending_mips = 0;
        l.copied = u64::MAX;
        assert_eq!(l.small_sample(0, now), None);
    }

    #[test]
    fn small_mip_holes_bound_concurrency_and_preserve_demand_space() {
        let mut h = Holes::default();
        let start = Instant::now();
        let next = start + HELD;
        for _ in 0..PROBES {
            assert!(h.take(start, || u64::MAX));
        }
        assert_eq!(h.remaining, crate::texheap::BLOCK / 2 - u64::from(PROBES) * SMALL_MAX);
        assert!(!h.take(start, || unreachable!()));
        assert!(!h.take(next, || unreachable!()));
        for _ in 0..PROBES {
            h.finish(None);
        }
        assert!(!h.take(start, || unreachable!()));
        assert!(h.take(next, || 2 * SMALL_MAX));
        h.finish(Some(4096));
        assert_eq!(h.remaining, SMALL_MAX - 4096);
        assert!(!h.take(start, || unreachable!()));
        assert!(!h.take(next, || unreachable!()));
        assert!(!h.take(next + HELD, || 0));
        assert!(!h.take(next + HELD, || unreachable!()));
    }

    #[test]
    fn speculative_pressure_hysteresis_is_bounded_and_only_gates_mips() {
        for size in [2, 8, 24] {
            let budget = size * 1024 * MIB;
            let mut f = Figures { budget, system: budget, used: 0 };
            let block = crate::texheap::BLOCK;
            let exit = block + block.min(budget / 128);
            f.used = f.target() - exit;
            let mut near = f;
            near.used += 1;
            assert!(!pause_mips(None, near, false));
            assert!(pause_mips(Some(f), near, true));
            assert!(!pause_mips(Some(near), f, true));
            let mut falling = f;
            falling.used = f.target() - block;
            assert!(pause_mips(Some(f), falling, false));
            let mut reduced = f;
            reduced.budget -= block;
            assert!(pause_mips(Some(f), reduced, false));
            f.used = f.target() + 1;
            assert!(pause_mips(None, f, false));
        }
        let mut l = Look { pause_mips: true, ..EMPTY };
        assert!(!l.admit(Request::Mip, crate::texheap::BLOCK, 0));
        assert_eq!(l.pending_mips, 0);
        assert!(l.admit(Request::Copy, 1, 0));
    }

    #[test]
    fn concurrent_mip_workers_cannot_spend_the_same_headroom() {
        let f = Figures { budget: 2048 * MIB, system: 2048 * MIB, used: 1664 * MIB };
        assert_eq!(f.target() - f.used, 128 * MIB);
        let state = Mutex::new(Look { figures: Some(f), ..EMPTY });
        let barrier = std::sync::Barrier::new(12);
        std::thread::scope(|s| {
            for _ in 0..12 {
                s.spawn(|| {
                    barrier.wait();
                    state.lock().unwrap().admit(Request::Mip, crate::texheap::BLOCK, 0);
                });
            }
        });
        let mut l = state.into_inner().unwrap();
        assert_eq!(l.pending_mips, 128 * MIB);
        l.finish(Request::Mip, crate::texheap::BLOCK, false);
        assert!(!l.admit(Request::Mip, 65 * MIB, 0));
        assert!(l.admit(Request::Mip, crate::texheap::BLOCK, 0));
    }

    #[test]
    fn pending_copies_survive_refresh_and_failures_return_the_claim() {
        let f = Figures { budget: 2000 * MIB, system: 2000 * MIB, used: 1500 * MIB };
        let mut l = Look { figures: Some(f), ..EMPTY };
        assert!(l.admit(Request::Copy, 100 * MIB, 0));
        l.copied = 0; // A DXGI sample while creation is in flight.
        assert!(!l.admit(Request::Copy, 1, 0));
        assert!(!l.admit(Request::Mip, 145 * MIB, 0));
        l.finish(Request::Copy, 100 * MIB, false);
        assert!(l.admit(Request::Copy, 36 * MIB, 64 * MIB));
        l.finish(Request::Copy, 36 * MIB, true);
        assert_eq!(l.pending_copies, 0);
        assert_eq!(l.copied, 36 * MIB);
        assert!(!l.admit(Request::Copy, 1, 64 * MIB));
        assert!(l.admit(Request::Mip, 144 * MIB, 64 * MIB));
    }

    #[test]
    fn missing_budget_keeps_fallback_and_invalid_sizes_wrap_nothing() {
        let mut l = EMPTY;
        assert!(l.admit(Request::Mip, crate::texheap::BLOCK, 0));
        assert!(!l.admit(Request::Mip, u64::MAX, 0));
        assert!(reserve_mip(0).is_none());
        assert!(reserve_mip(u64::MAX).is_none());
        assert!(reserve_copy(u64::MAX).is_none());
    }
}

/// Whether the host copies of the title's alias pool share memory as the
/// title's resources share pages (`crate::poolheap`): on a card whose
/// budget is under [`SHARE_UNDER`]. Sharing saves memory and nothing else,
/// so a card with room keeps a host copy of its own for each resource.
/// `LARP_ALIAS_SHARE=1` or `0` says it for the run, whatever the card.
pub(crate) fn share_pool() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| match std::env::var("LARP_ALIAS_SHARE").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        });
    // By the first figures there are, and then for the run: the budget
    // moves while the title runs, and a pool laid out is not taken apart.
    static BY_BUDGET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_BUDGET.get() {
        Some(&share) => share,
        None => figures().is_some_and(|f| *BY_BUDGET.get_or_init(|| f.budget < SHARE_UNDER)),
    })
}

/// The budget under which the alias pool's host copies share memory
/// ([`share_pool`]): as a Series S, with a host copy each, the layer held
/// 9.4 to 9.7 GB on the card. (The system's budget is under the card's
/// size: a card of 10 GB has about 9.)
const SHARE_UNDER: u64 = 10 << 30;

// What was given up and what went past the target, since the last line.
const LOOKS: usize = 0;
const LOOKS_OVER: usize = 1;
/// Kept textures dropped for the target, and their bytes.
pub(crate) const KEPT_DROPPED: usize = 2;
pub(crate) const KEPT_DROPPED_BYTES: usize = 3;
/// Textures placed in a heap made past the target (no room in the heaps
/// there were), and textures larger than a heap, given one of their own.
pub(crate) const PAST_TARGET: usize = 4;
pub(crate) const OWN_HEAP: usize = 5;
/// Streamed textures placed; those of them placed on 4 KiB, and the bytes
/// that took less than the default alignment would have
/// (`crate::texheap`).
pub(crate) const PLACED: usize = 6;
pub(crate) const PLACED_SMALL: usize = 7;
pub(crate) const PLACED_SMALL_SAVED: usize = 8;
const COUNTS: usize = 9;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Counts `n` of `what` (one of the constants above).
pub(crate) fn add(what: usize, n: u64) {
    COUNT[what].fetch_add(n, Relaxed);
}

/// The budget's part of the account's line (`crate::hostmem` `line`), with
/// `kept` bytes of kept textures and the account `a`; the counts are since
/// the last call.
pub(crate) fn line(a: &crate::hostmem::Account, kept: u64) -> String {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else {
        return "; the card's budget: the system reports no figures, so nothing is bounded".to_owned();
    };
    let mut by = [0u64; CLASSES.len()];
    for (pool, bytes) in a.largest(crate::hostmem::Place::Card) {
        by[class(pool) as usize] += bytes;
    }
    // The kept textures are the streamed pool's cache; the heaps' free
    // space is nobody's.
    let kept = kept.min(by[Class::TitleDemand as usize]);
    by[Class::TitleDemand as usize] -= kept;
    by[Class::Cache as usize] += kept + a.free[crate::hostmem::Place::Card as usize];
    let named: u64 = by.iter().sum();
    by[Class::Required as usize] += f.used.saturating_sub(named);
    let classes = CLASSES.iter().map(|&(class, name)| format!("{name} {}", mb(by[class as usize]))).collect::<Vec<_>>().join(", ");
    let heaps = crate::texheap::blocks().map_or(String::new(), |[blocks, pooled, all]| {
        format!(
            "; the streamed textures' heaps: {blocks} of {} MB, {} MB in heaps of one texture",
            mb(crate::texheap::BLOCK),
            mb(all.saturating_sub(pooled))
        )
    });
    format!(
        "; the card's budget: target {} of a budget of {}{}, the use {} it by {}; by class: {classes} (what no pool names \
         is with the required){heaps}; since the last line: {} of {} looks over the target, {} kept textures dropped for \
         it ({} MB), {} textures placed in a heap made past it, {} given a heap of their own; of {} streamed textures \
         placed {} on 4 KiB, {} MB less than at 64 KiB",
        mb(f.target()),
        mb(f.budget),
        if f.budget < f.system { " (--card-budget)" } else { "" },
        if f.used > f.target() { "over" } else { "under" },
        mb(f.used.abs_diff(f.target())),
        c[LOOKS_OVER],
        c[LOOKS],
        c[KEPT_DROPPED],
        mb(c[KEPT_DROPPED_BYTES]),
        c[PAST_TARGET],
        c[OWN_HEAP],
        c[PLACED],
        c[PLACED_SMALL],
        mb(c[PLACED_SMALL_SAVED]),
    )
}
