//! Activity between consecutive Presents. A video write-back can occur during
//! gameplay too; it is evidence of decode activity, not the identity of the picture.
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static GAME_TICKS: AtomicU64 = AtomicU64::new(0);
static VIDEO_WRITES: AtomicU64 = AtomicU64::new(0);
static LAST_MODES: AtomicU64 = AtomicU64::new(u64::MAX);

pub(crate) fn game_tick() { GAME_TICKS.fetch_add(1, Relaxed); }
pub(crate) fn video_write() { VIDEO_WRITES.fetch_add(1, Relaxed); }
pub(crate) fn mode_picked(picked: u32, answered: u32) {
    LAST_MODES.store((u64::from(picked) << 32) | u64::from(answered), Relaxed);
}

#[derive(Clone, Copy, Default)]
struct Rendering {
    ticks: u64,
    video: u64,
    draws: u64,
    dispatches: u64,
}

static PREVIOUS: Mutex<Option<Rendering>> = Mutex::new(None);
thread_local! {
    static INTERVAL: Cell<Option<Rendering>> = const { Cell::new(None) };
}

pub(crate) fn begin_present() {
    let mut previous = PREVIOUS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Rendering {
        ticks: GAME_TICKS.load(Relaxed),
        video: VIDEO_WRITES.load(Relaxed),
        draws: crate::draw::drawn(),
        dispatches: crate::draw::dispatched(),
    };
    INTERVAL.set(previous.replace(now).map(|p| Rendering {
        ticks: now.ticks.wrapping_sub(p.ticks),
        video: now.video.wrapping_sub(p.video),
        draws: now.draws.wrapping_sub(p.draws),
        dispatches: now.dispatches.wrapping_sub(p.dispatches),
    }));
}

#[derive(Default)]
pub(super) struct Run {
    presents: u64,
    no_upscale_call: u64,
    import_calls: u64,
    invalid_calls: u64,
    other_calls: u64,
    upscale_calls: u64,
    evaluations: u64,
    recorded: u64,
    rejected: u64,
    discarded: u64,
    published: u64,
    unlinked_failures: u64,
    ticks: u64,
    video: u64,
    draws: u64,
    dispatches: u64,
    last_modes: Option<(u32, u32)>,
}

impl Run {
    pub(super) fn observe(&mut self, passthrough: bool, reason: &'static str) {
        if !passthrough || reason == "native_swapchain" {
            self.finish(reason);
            return;
        }
        let sr = crate::dlssfg::sr_activity_at_present();
        if sr.selected_usable {
            self.finish(reason);
            return;
        }
        if self.presents == 0 {
            tracing::info!(reason, activity = ?sr, "XeSS-FG: missing capture interval begins");
        }
        self.presents += 1;
        self.no_upscale_call += u64::from(sr.upscale_calls == 0);
        self.import_calls += u64::from(sr.dispatch_calls);
        self.invalid_calls += u64::from(sr.invalid_calls);
        self.other_calls += u64::from(sr.other_calls);
        self.upscale_calls += u64::from(sr.upscale_calls);
        self.evaluations += u64::from(sr.evaluated);
        self.recorded += u64::from(sr.recorded);
        self.rejected += u64::from(sr.rejected);
        self.discarded += u64::from(sr.discarded);
        self.published += u64::from(sr.published);
        self.unlinked_failures += u64::from(sr.unlinked_failures);
        let modes = LAST_MODES.load(Relaxed);
        self.last_modes = (modes != u64::MAX).then_some(((modes >> 32) as u32, modes as u32));
        if let Some(render) = INTERVAL.get() {
            self.ticks += render.ticks;
            self.video += render.video;
            self.draws += render.draws;
            self.dispatches += render.dispatches;
        }
    }

    pub(super) fn report(&self, event: &str) {
        if self.presents == 0 { return; }
        tracing::info!(event, presents = self.presents, intervals_without_sr_dispatch = self.no_upscale_call,
            ffx_dispatch_calls = self.import_calls, invalid_calls = self.invalid_calls, other_calls = self.other_calls,
            sr_upscale_calls = self.upscale_calls, sr_evaluated = self.evaluations,
            captures_recorded = self.recorded, captures_published = self.published, captures_rejected = self.rejected,
            captures_discarded = self.discarded,
            unlinked_failures = self.unlinked_failures, game_ticks = self.ticks,
            video_writebacks = self.video, host_draws = self.draws, host_dispatches = self.dispatches,
            last_mode_picked_by_title = ?self.last_modes.map(|m| m.0),
            last_mode_returned_by_larp = ?self.last_modes.map(|m| m.1),
            "XeSS-FG: missing capture interval");
    }

    fn finish(&mut self, next: &str) {
        if self.presents != 0 {
            self.report(next);
            *self = Self::default();
        }
    }
}
