//! Dedicated launcher processes. Offline replay shares the real workers,
//! compiler guards, translation and blob writer with gameplay. A first
//! catalog can only be collected by a separate, explicit preload run.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};

use super::super::{blobs, created, manifest};
use super::{FINISHED, Pending, WAITING};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Prepare,
    Verify,
    Rebuild,
}

static REBUILD: AtomicBool = AtomicBool::new(false);
static BOOTSTRAP: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
pub(super) static BOOTSTRAP_AMD_EXCLUDED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn rebuilding() -> bool {
    REBUILD.load(Relaxed)
}

pub(super) fn bootstrapping() -> bool {
    BOOTSTRAP.load(Relaxed)
}

fn cancelled() -> bool {
    CANCEL.load(Relaxed)
}

fn listen() -> Result<()> {
    std::thread::Builder::new().name("larp-prep-control".into()).spawn(|| {
        let mut command = String::new();
        if io::stdin().read_line(&mut command).is_ok() && command.trim() == "cancel" {
            CANCEL.store(true, Relaxed);
            if bootstrapping() {
                end_bootstrap();
            }
        }
    })?;
    Ok(())
}

#[derive(Default)]
struct Progress {
    total: u64,
    visited: u64,
    reused: u64,
    incomplete: u64,
    amd_excluded: u64,
}

impl Progress {
    fn missing(&self, done: u64, made: u64, reused: u64) -> u64 {
        self.incomplete + done.saturating_sub(made + reused + self.amd_excluded)
    }

    fn report(&self, phase: &str) {
        let (hits, translated) = crate::shader_cache::counts();
        let made = blobs::MADE.load(Relaxed);
        let reused = self.reused + blobs::LOADED.load(Relaxed) + blobs::PASSED_OVER.load(Relaxed);
        let done = self.visited.saturating_sub(WAITING.load(Relaxed));
        let missing = self.missing(done, made, reused);
        let mut output = io::stdout().lock();
        let _ = writeln!(output, "LARP_PREP_V2 {phase} {done} {} {translated} {hits} {made} {reused} {missing} {}", self.total, self.amd_excluded);
        let _ = output.flush();
    }

    fn finish(&self) -> Result<()> {
        self.report("flush");
        let limit = Duration::from_secs(super::flush_limit_s(std::env::var("LARP_PRELOAD_FLUSH_S").ok().as_deref()));
        let start = Instant::now();
        while blobs::queued_writes() != 0 && start.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(50));
        }
        created::save().transpose().context("saving pipeline recipes")?;
        manifest::flush().transpose().context("saving pipeline manifest")?;
        ensure!(blobs::queued_writes() == 0, "pipeline writer timeout, restart preparation to resume");
        ensure!(blobs::persistence_failures() == 0, "some pipeline blobs could not be saved");
        if let Some(host) = crate::host::host_if_initialized() {
            // SAFETY: the live device is owned by the process-wide host.
            unsafe { host.device.GetDeviceRemovedReason() }.context("device removed during pipeline preparation")?;
        }
        if !cancelled() {
            ensure!(blobs::entries_dir().is_some(), "disk pipeline blobs disabled or GPU identity unavailable");
        }
        self.report(if cancelled() { "cancelled" } else { "done" });
        Ok(())
    }
}

/// Opt-in reporting for run --execute --prep-progress only.
pub fn bootstrap() -> Result<()> {
    ensure!(super::preload_asked(std::env::var("LARP_PRELOAD").ok().as_deref()), "--prep-progress requires LARP_PRELOAD=1");
    BOOTSTRAP.store(true, Relaxed);
    Progress::default().report("scan");
    listen()
}

// A cancel request and the normal end-of-hold notification can race.
static ENDING: Mutex<()> = Mutex::new(());

fn bootstrap_progress(final_snapshot: bool) -> Progress {
    let finished = FINISHED.load(Relaxed);
    let known = finished + WAITING.load(Relaxed);
    // New recipes are still arriving until the menu hold ends.
    Progress {
        visited: known,
        total: if final_snapshot { known } else { 0 },
        amd_excluded: BOOTSTRAP_AMD_EXCLUDED.load(Relaxed),
        ..Progress::default()
    }
}

pub(super) fn report_bootstrap() {
    if let Ok(_guard) = ENDING.try_lock() {
        bootstrap_progress(false).report("build");
    }
}

pub(super) fn end_bootstrap() {
    let _guard = ENDING.lock().unwrap_or_else(|e| e.into_inner());
    // Both worker and title claims publish their counters under this lock.
    // Drop the lock before waiting: a completing worker can need it too.
    {
        let mut queue = super::QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if !queue.close_for_discovery(WAITING.load(Relaxed), cancelled()) {
            return;
        }
    }
    while super::making_now() != 0 {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Pair with the counters' release decrements before checking the writer.
    std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
    if let Err(error) = bootstrap_progress(true).finish() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
    std::process::exit(0)
}

/// Replay without a swap chain, title entry point, or synthetic PSO layout.
pub fn replay(mode: Mode) -> Result<()> {
    REBUILD.store(mode == Mode::Rebuild, Relaxed);
    let mut progress = Progress::default();
    progress.report("scan");
    listen()?;
    let dir = blobs::dir().context("no pipeline cache configured")?;
    let mut recipes = Vec::new();
    let variants = created::quads();
    let read = created::read_listed(dir, |pending| {
        let p = Arc::new(pending);
        if !cancelled() {
            recipes.push(p.clone());
            if let Some(g) = p.graphics.as_deref()
                && (variants.contains(p.key()) || (super::quad_prewarm() && g.takes_quad_mask()))
            {
                recipes.push(Arc::new(Pending::quad_of(&p)));
            }
        }
        p
    }).context("reading saved pipeline recipes")?;
    progress.incomplete = read.incomplete_files() + read.without_shader;
    drop(read);
    if cancelled() || recipes.is_empty() {
        progress.report(if cancelled() { "cancelled" } else { "empty" });
        return Ok(());
    }

    crate::host::host().context("D3D12 device unavailable")?;
    ensure!(blobs::entries_dir().is_some(), "disk pipeline blobs disabled or GPU identity unavailable");
    manifest::load();
    ensure!(mode != Mode::Verify || manifest::mode() != manifest::Mode::Off,
        "verification needs the warm manifest; enable LARP_WARM_MANIFEST and check cache identity");
    progress.total = recipes.len() as u64;
    let phase = if mode == Mode::Verify { "scan" } else { "build" };
    progress.report(phase);
    let mut last = Instant::now();
    for p in recipes {
        if cancelled() {
            break;
        }
        let name = manifest::expected(p.key());
        // The driver workaround deliberately leaves these recipes without a
        // blob. Never treat a compiler-guard failure as a successful exclusion.
        if super::super::skipped_shader(&p.shaders).is_some()
            || super::is_bad_key(p.key())
            || p.shaders.iter().any(|s| super::leave_out().contains(&s.hash))
        {
            // These still count as visited but unresolved, even with a stale manifest hit.
        } else if super::amd_glass_left_out(&p.shaders) {
            progress.amd_excluded += 1;
        } else if mode == Mode::Verify {
            progress.reused += u64::from(name.as_deref().is_some_and(blobs::verified));
        } else if manifest::mode() == manifest::Mode::On && name.as_deref().is_some_and(blobs::on_disk) {
            // Include compute PSOs. No dispatch will need a live object here.
            progress.reused += 1;
        } else {
            super::queue(&p, false);
        }
        progress.visited += 1;
        // Bound both the driver's backlog and the time to stop after cancel.
        while WAITING.load(Relaxed) >= 64 && !cancelled() {
            tick(&progress, phase, &mut last);
            std::thread::sleep(Duration::from_millis(2));
        }
        tick(&progress, phase, &mut last);
    }
    while WAITING.load(Relaxed) != 0 {
        tick(&progress, phase, &mut last);
        std::thread::sleep(Duration::from_millis(10));
    }
    super::report_shader_work();
    if mode == Mode::Verify {
        progress.report(if cancelled() { "cancelled" } else { "done" });
        Ok(())
    } else {
        progress.finish()
    }
}

fn tick(progress: &Progress, phase: &str, last: &mut Instant) {
    if last.elapsed() >= Duration::from_millis(200) {
        progress.report(phase);
        *last = Instant::now();
    }
}

#[test]
fn precompile_amd_exclusions_do_not_hide_missing_or_corrupt_entries() {
    let mut p = Progress { amd_excluded: 6, ..Progress::default() };
    assert_eq!(p.missing(83908, 0, 83902), 0);
    assert_eq!(p.missing(83908, 0, 83901), 1);
    assert_eq!(p.missing(83908, 83902, 0), 0);
    p.incomplete = 1;
    assert_eq!(p.missing(83908, 0, 83902), 1);
    assert_eq!(Progress::default().missing(83908, 0, 83902), 6);
}
