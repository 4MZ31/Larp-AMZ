//! A slow direct reload is a hint that another state of the same shader
//! may be expensive. Only suggest work to idle workers. Each recipe still
//! goes through Pending::make with its own key, blob and compiler guard.
use super::*;

const SESSION_LIMIT: u64 = 128;
const MAX_SIBLINGS: usize = 32;
const MAX_RECIPES: usize = 65_536;
const SLOW: Duration = Duration::from_millis(25);
static FAMILIES: OnceLock<Catalog> = OnceLock::new();
static ROOM: AtomicBool = AtomicBool::new(false);
static RESERVED: AtomicU64 = AtomicU64::new(0);
pub(super) static KEPT: AtomicU64 = AtomicU64::new(0);
pub(super) static HITS: AtomicU64 = AtomicU64::new(0);

// Shader containers are interned and live for the process. Pointer identity
// is only a local index, never a cache key or a reason to reuse a PSO.
fn pixel(p: &Pending) -> Option<usize> {
    p.shaders.iter().find(|s| s.stage == "pixel").map(|s| Arc::as_ptr(s) as usize)
}

#[derive(Default)]
pub(super) struct Catalog {
    families: HashMap<usize, Vec<Arc<Pending>>>,
    recipes: usize,
}

impl Catalog {
    pub(super) fn note(&mut self, p: &Arc<Pending>) {
        if self.recipes >= MAX_RECIPES || p.base.is_some() || p.lasting() {
            return;
        }
        let Some(id) = pixel(p) else { return };
        let group = self.families.entry(id).or_default();
        if group.len() < MAX_SIBLINGS {
            group.push(p.clone());
            self.recipes += 1;
        }
    }

    pub(super) fn publish(self) {
        let _ = FAMILIES.set(self);
    }

    fn siblings(&self, p: &Pending) -> Option<&[Arc<Pending>]> {
        self.families.get(&pixel(p)?).map(Vec::as_slice)
    }
}

pub(super) fn enough_room(commit: &SystemCommit) -> bool {
    commit.headroom() >= 16 << 30 && commit.physical_available >= 4 << 30
}

// Watchdog samples only. A failed sample closes admission immediately.
pub(super) fn observe(commit: Option<&SystemCommit>) {
    ROOM.store(commit.is_some_and(enough_room), Ordering::Relaxed);
}

pub(super) fn allowed() -> bool {
    ROOM.load(Ordering::Relaxed) && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
}

fn reserve(count: &AtomicU64) -> bool {
    count.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < SESSION_LIMIT).then_some(n + 1)).is_ok()
}

// Only retain a newly compiled, otherwise disposable in-play recipe when
// the driver work itself was costly. Do not retain startup compilations.
pub(super) fn keep_slow(p: &Pending, driver: Duration) -> bool {
    driver >= SLOW && allowed() && native_amd_ready() && keep_drawn_pipelines_enabled()
        && p.base.is_none() && !p.lasting() && reserve(&RESERVED)
}

fn candidate(p: &Pending) -> bool {
    p.warmed.load(Ordering::Relaxed) && p.queue_state.load(Ordering::Relaxed) == NOT_QUEUED
        && p.asked.load(Ordering::Relaxed) == u64::MAX && p.made.get().is_none()
        && !p.anticipated.load(Ordering::Relaxed)
}

// Called only for a native AMD direct warm claim, after make_here and
// outside all worker locks. No blocking, catalog scan or file I/O here.
pub(super) fn after_claim(p: &Pending, elapsed: Duration) {
    if elapsed < SLOW || !allowed() || waiting() != 0 || p.made.get().is_none_or(Option::is_none)
        || RESERVED.load(Ordering::Relaxed) >= SESSION_LIMIT || WORKERS.load(Ordering::Relaxed) == 0
    {
        return;
    }
    let Some(group) = FAMILIES.get().and_then(|c| c.siblings(p)) else { return };
    let Ok(mut queue) = QUEUE.try_lock() else { return };
    if waiting() != 0 {
        return;
    }
    for next in group.iter().filter(|next| candidate(next)).take(2) {
        if !allowed() || !reserve(&RESERVED) {
            break;
        }
        // State is NOT_QUEUED under QUEUE. A racing draw can promote or
        // claim this same job after unlock, exactly as with normal warmup.
        next.anticipated.store(true, Ordering::Relaxed);
        if queue.push_ordered(next, QUEUED, false) == Some(true) {
            latency::try_queued(next);
            count_queued();
            AVAILABLE.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_released_siblings_are_candidates_until_claimed() {
        let pixel = Arc::new(Shader {
            stage: "pixel",
            hash: "test".into(),
            container: Default::default(),
            translated: OnceLock::new(),
            quad: OnceLock::new(),
        });
        let recipe = |state| Arc::new(Pending::new_described(vec![pixel.clone()], None, state));
        let active = recipe("active");
        let next = recipe("next");
        let mut catalog = Catalog::default();
        catalog.note(&next);
        catalog.note(&Arc::new(Pending::quad_of(&next)));
        assert_eq!(catalog.siblings(&active).unwrap().len(), 1);
        assert!(!candidate(&next));
        assert!(next.release_if_unasked(false));
        assert!(candidate(&next));
        let mut queue = Queue::new();
        assert_eq!(queue.push(&next, QUEUED), Some(true));
        assert!(!candidate(&next));
        assert_eq!(queue.claim(&next, true), Some(false));
        assert!(queue.pop(0).is_none());
        assert!(!candidate(&next));
    }

    #[test]
    fn admission_requires_both_memory_margins_and_a_session_slot() {
        let mut sample = SystemCommit { limit: 32 << 30, used: 16 << 30, physical_available: 4 << 30 };
        assert!(enough_room(&sample));
        sample.used += 1;
        assert!(!enough_room(&sample));
        sample.used -= 1;
        sample.physical_available -= 1;
        assert!(!enough_room(&sample));
        let count = AtomicU64::new(SESSION_LIMIT - 1);
        assert!(reserve(&count));
        assert!(!reserve(&count));
        assert_eq!(count.load(Ordering::Relaxed), SESSION_LIMIT);
    }
}
