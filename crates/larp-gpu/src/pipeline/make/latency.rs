//! Timings for new PSO work during play. Never keep a shader, PSO or
//! resource alive, and never take this history lock across a driver call.
//! The queue may already be locked by the producer. No reverse lock order.
use super::{Pending, PHASES_DONE, holding_input};
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::time::{Duration, Instant};

const HISTORY: usize = 256;
type Recent<T> = Mutex<VecDeque<(Arc<str>, T)>>;
static QUEUED: Recent<Instant> = Mutex::new(VecDeque::new());
static DONE: Recent<Published> = Mutex::new(VecDeque::new());

fn enabled() -> bool {
    PHASES_DONE.load(Ordering::Relaxed) && !holding_input() && crate::cardzones::stage_times()
}

fn remember<T>(history: &Recent<T>, key: &Arc<str>, value: T) {
    let mut rows = history.lock().unwrap_or_else(|e| e.into_inner());
    push_recent(&mut rows, key, value);
}

fn push_recent<T>(rows: &mut VecDeque<(Arc<str>, T)>, key: &Arc<str>, value: T) {
    if rows.len() == HISTORY {
        rows.pop_front();
    }
    rows.push_back((key.clone(), value));
}

pub(super) fn try_queued(p: &Pending) {
    if enabled() && let Ok(mut rows) = QUEUED.try_lock() {
        push_recent(&mut rows, &p.key, Instant::now());
    }
}

pub(super) fn queued(p: &Pending) {
    if enabled() {
        remember(&QUEUED, &p.key, Instant::now());
    }
}

#[derive(Clone, Copy, Default)]
struct Driver {
    lookup: Duration,
    load: Duration,
    compile: Duration,
    loads: u32,
    compiles: u32,
}

thread_local! {
    static COST: Cell<Driver> = Cell::new(Driver::default());
}

// Sum the warm pass and any retry required by a racing draw, including
// a rejected blob followed by a fresh compile.
pub(in crate::pipeline) fn lookup(elapsed: Duration) {
    let mut d = COST.get();
    d.lookup += elapsed;
    COST.set(d);
}

pub(in crate::pipeline) fn driver(elapsed: Duration, from_blob: bool) {
    let mut d = COST.get();
    if from_blob {
        d.loads += 1;
        d.load += elapsed;
    } else {
        d.compiles += 1;
        d.compile += elapsed;
    }
    COST.set(d);
}

// LARP_LOG_* is already excluded from the warm-manifest identity. Observe
// only one exact title key, including startup when stage timing is inactive.
fn watch_key(raw: &str) -> Option<String> {
    let key = raw.trim();
    (key.len() == 32 && key.bytes().all(|c| c.is_ascii_hexdigit())).then(|| key.to_ascii_lowercase())
}

pub(super) fn watched(p: &Pending) -> bool {
    static KEY: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| {
        std::env::var("LARP_LOG_PSO").ok().as_deref().and_then(watch_key)
    });
    KEY.as_deref() == Some(p.key()) && super::native_amd_ready()
}

pub(super) fn driver_time() -> Duration {
    let d = COST.get();
    d.load + d.compile
}

pub(super) fn watch(p: &Pending) -> bool {
    let watching = watched(p);
    if watching {
        COST.take();
    }
    watching
}

pub(super) fn replay(p: &Pending, made: Option<bool>, keep_drawn: bool) {
    // Read without consuming the ordinary in-play wait breakdown.
    let cost = COST.get();
    tracing::info!(
        pso = %p.key(), holding = holding_input(), keep_drawn,
        passed_over = made.is_none(), created = made == Some(true),
        load_attempts = cost.loads, compile_attempts = cost.compiles,
        driver_load_us = cost.load.as_micros() as u64,
        driver_compile_us = cost.compile.as_micros() as u64,
        "PSO replay"
    );
}

#[derive(Clone, Copy)]
pub(super) struct Started {
    queue_to_make: Option<Duration>,
    began: Instant,
    worker: u32,
}

pub(super) fn start(p: &Pending) -> Option<Started> {
    // Residency decisions need this attempt's cost even with profiling off.
    COST.take();
    if !enabled() {
        return None;
    }
    let began = Instant::now();
    // Consumed even on a release. A later direct claim has no queue leg.
    let mut rows = QUEUED.lock().unwrap_or_else(|e| e.into_inner());
    let queue_to_make = rows.iter().rposition(|(key, _)| Arc::ptr_eq(key, &p.key))
        .and_then(|pos| rows.swap_remove_back(pos))
        .map(|(_, at)| began.saturating_duration_since(at));
    Some(Started { queue_to_make, began, worker: p.maker.load(Ordering::Acquire) })
}

#[derive(Clone, Copy)]
struct Published {
    job: Started,
    cost: Driver,
    ready: Instant,
}

// Immediately before made.set: all readers that observe the new slot
// can see this record too. The timestamp includes no waiter wake-up.
pub(super) fn publishing(p: &Pending, job: Option<Started>) {
    if let Some(job) = job {
        remember(&DONE, &p.key, Published { job, cost: COST.take(), ready: Instant::now() });
    }
}

pub(super) fn report(p: &Pending, frame: u64, began: Instant, resumed: Instant, warm_claim: bool) {
    if !enabled() || resumed.duration_since(began) < Duration::from_millis(25) {
        return;
    }
    let sample = DONE.lock().unwrap_or_else(|e| e.into_inner()).iter().rev()
        .find(|(key, _)| Arc::ptr_eq(key, &p.key)).map(|(_, row)| *row);
    let us = |d: Duration| d.as_micros() as u64;
    let wait_us = us(resumed.duration_since(began));
    let Some(Published { job, cost, ready }) = sample else {
        tracing::info!(frame, pso = %p.key(), wait_us, "PSO wait without recent creation sample");
        return;
    };
    tracing::info!(
        frame, pso = %p.key(), wait_us, warm_claim,
        worker_plus_one = job.worker,
        queue_to_make_us = job.queue_to_make.map(us),
        make_us = us(ready.saturating_duration_since(job.began)),
        wait_before_make_us = us(job.began.saturating_duration_since(began)),
        make_before_wait_us = us(began.saturating_duration_since(job.began)),
        publish_to_resume_us = us(resumed.saturating_duration_since(ready.max(began))),
        blob_lookup_us = us(cost.lookup), driver_load_us = us(cost.load),
        driver_compile_us = us(cost.compile), load_attempts = cost.loads,
        compile_attempts = cost.compiles, "PSO wait breakdown"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_only_accepts_a_full_title_key() {
        let key = "0123456789abcdef0123456789abcdef";
        assert_eq!(watch_key(&format!(" {} ", key.to_uppercase())).as_deref(), Some(key));
        assert_eq!(watch_key(&key[..31]), None);
        assert_eq!(watch_key(&key.replace('a', "?")), None);
        assert_eq!(watch_key(""), None);
    }

    #[test]
    fn refused_load_and_compile_are_measured_separately() {
        COST.take();
        lookup(Duration::from_micros(80));
        driver(Duration::from_micros(140), true);
        driver(Duration::from_millis(711), false);
        let costs = COST.take();
        assert_eq!((costs.loads, costs.compiles), (1, 1));
        assert_eq!(costs.lookup.as_micros(), 80);
        assert_eq!(costs.load.as_micros(), 140);
        assert_eq!(costs.compile.as_millis(), 711);
        assert_eq!(COST.get().compiles, 0);
    }
}
