//! Capture or replay one virtual pad reading per in-game simulation tick.
//! Replay samples the recorded timeline at each real tick, without pacing the GPU.

mod timeline;

use super::{A, Hub, KEYBOARD, KeyState, PadState, Rumbler, Source, Value, host, lock, now};
use crate::modules::lifecycle;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use timeline::Replay;

const MAGIC: &[u8] = b"LARPPAD1";
const LIMIT: usize = 1_000_000;
const REFERENCE_TICKS: usize = 32_966;

// Reserve before timing starts. Leave room for repeated readings at faster
// simulation rates. This is a capacity hint only, never a new replay limit.
fn replay_capacity(ticks: usize) -> usize {
    ticks + ticks / 4
}

// Full input stream including the LARPPAD1 header.
const REFERENCE_BLAKE3: &str = "1706a4b82c257a89cca0b636d642f316feb28da410dbc09d3419c81fa0cd617a";
const PRESS: Duration = Duration::from_millis(250);
const MENU_RETRY: Duration = Duration::from_secs(2);
const MENU_REST: Duration = Duration::from_millis(250);
const MENU_DOWN: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Rest,
    Down,
    Confirm,
    Released,
}

struct MenuNext {
    number: u8,
    steps: u8,
    sent: u8,
    phase: Phase,
    since: Option<Instant>,
}

impl MenuNext {
    fn pad(&mut self, time: Instant) -> PadState {
        // Start each phase on a real poll. Even a late poll must publish the
        // neutral state separating two strokes before issuing the next one.
        let since = self.since.get_or_insert(time);
        let elapsed = time.duration_since(*since);
        self.phase = match self.phase {
            Phase::Rest if elapsed >= MENU_REST => {
                *since = time;
                if self.sent < self.steps {
                    self.sent += 1;
                    tracing::info!("benchmark: menu {} down {}", self.number, self.sent);
                    Phase::Down
                } else {
                    tracing::info!("benchmark: menu {} confirm", self.number);
                    Phase::Confirm
                }
            }
            Phase::Down if elapsed >= MENU_DOWN => {
                *since = time;
                Phase::Rest
            }
            Phase::Confirm if elapsed >= PRESS => {
                *since = time;
                Phase::Released
            }
            _ => self.phase,
        };
        let mut pad = PadState::default();
        match self.phase {
            Phase::Down => pad.left_y = -1.0,
            Phase::Confirm => pad.buttons = A,
            Phase::Released => return confirmation(time.duration_since(*since) + PRESS),
            Phase::Rest => {}
        }
        pad
    }
}

fn confirmation(elapsed: Duration) -> PadState {
    let pressed = elapsed.as_millis() % MENU_RETRY.as_millis() < PRESS.as_millis();
    PadState {
        buttons: if pressed { A } else { 0 },
        ..Default::default()
    }
}

fn words(p: PadState) -> [u32; 7] {
    [
        p.buttons,
        p.left_trigger.to_bits(),
        p.right_trigger.to_bits(),
        p.left_x.to_bits(),
        p.left_y.to_bits(),
        p.right_x.to_bits(),
        p.right_y.to_bits(),
    ]
}

fn decode(bytes: &[u8]) -> io::Result<Vec<PadState>> {
    let invalid = || io::Error::other("invalid LARPPAD1 recording");
    let data = bytes.strip_prefix(MAGIC).ok_or_else(invalid)?;
    if data.is_empty() || data.len() > LIMIT * 28 || !data.len().is_multiple_of(28) {
        return Err(invalid());
    }
    data.chunks_exact(28)
        .map(|row| {
            let word = |i: usize| u32::from_le_bytes(row[i..i + 4].try_into().unwrap());
            let buttons = word(0);
            let [lt, rt, lx, ly, rx, ry] = [4, 8, 12, 16, 20, 24].map(|i| f32::from_bits(word(i)));
            if buttons & !0x3fff != 0
                || ![lt, rt].iter().all(|v| (0.0..=1.0).contains(v))
                || ![lx, ly, rx, ry].iter().all(|v| (-1.0..=1.0).contains(v))
            {
                return Err(invalid());
            }
            Ok(PadState {
                buttons,
                left_trigger: lt,
                right_trigger: rt,
                left_x: lx,
                left_y: ly,
                right_x: rx,
                right_y: ry,
            })
        })
        .collect()
}

fn write_pads(mut out: impl Write, pads: &[PadState]) -> io::Result<()> {
    out.write_all(MAGIC)?;
    for &pad in pads {
        for word in words(pad) {
            out.write_all(&word.to_le_bytes())?;
        }
    }
    out.flush()
}

// The upscaler and simulation run on different threads. Never block either
// one or read the title's camera from the simulation thread. A frame's view
// is evidence of camera motion, not proof of the player's coordinates.
struct ViewSample {
    tick: usize,
    age_us: u64,
    position: [f32; 3],
    forward: [f32; 3],
}

type ViewSlot = Mutex<Option<(Instant, larp_gpu::dlssfg::Camera)>>;
// A camera from the end of a neutral leg must never supply the first
// views.csv sample of the next active leg, even when it is still fresh.
struct Views {
    active: ViewSlot,
    neutral: ViewSlot,
}

impl Views {
    fn slot(&self, active: bool) -> &ViewSlot {
        if active { &self.active } else { &self.neutral }
    }
}

static LAST_VIEW: Views = Views { active: Mutex::new(None), neutral: Mutex::new(None) };
static ACTIVE_LEG: AtomicBool = AtomicBool::new(false);
static OBSERVE_VIEW: AtomicBool = AtomicBool::new(false);

fn observe_camera(active: bool, incidents: bool, baseline: bool) -> bool {
    active || (incidents && !baseline)
}

fn observe_view(view: larp_gpu::dlssfg::Camera) {
    if OBSERVE_VIEW.load(Ordering::Relaxed)
        && let Ok(mut slot) = LAST_VIEW.slot(ACTIVE_LEG.load(Ordering::Relaxed)).try_lock()
    {
        *slot = Some((Instant::now(), view));
    }
}

fn take_view(slot: &ViewSlot, tick: usize, now: Instant) -> Option<ViewSample> {
    let (at, view) = slot.try_lock().ok()?.take()?;
    let age = now.checked_duration_since(at)?;
    if age > Duration::from_millis(150) {
        return None;
    }
    Some(ViewSample {
        tick,
        age_us: age.as_micros() as u64,
        position: [0, 1, 2].map(|i| view.matrix[3][i]),
        forward: [0, 1, 2].map(|i| -view.matrix[2][i]),
    })
}

fn write_views(mut out: impl Write, views: &[ViewSample]) -> io::Result<()> {
    writeln!(out, "tick,age_us,x,y,z,forward_x,forward_y,forward_z")?;
    for v in views {
        let [x, y, z] = v.position;
        let [dx, dy, dz] = v.forward;
        writeln!(out, "{},{},{x},{y},{z},{dx},{dy},{dz}", v.tick, v.age_us)?;
    }
    out.flush()
}

#[derive(Default)]
struct Run {
    dir: PathBuf,
    replay: Option<Replay>,
    configured: bool,
    // The control thread sets go / stop. Only polling starts a menu press.
    go: bool,
    stop: bool,
    press: Option<Instant>,
    menu_next: Option<MenuNext>,
    physical: Option<PadState>,
    disconnected: bool,
    start: Option<Instant>,
    applied: Vec<PadState>,
    frames: Vec<(u64, u64)>,
    views: Vec<ViewSample>,
}

impl Run {
    fn load(dir: PathBuf) -> io::Result<Self> {
        if !dir.is_absolute() {
            return Err(io::Error::other("expected an absolute session directory"));
        }
        let replay = match fs::read_to_string(dir.join("mode.txt"))?.trim() {
            "record" => None,
            "replay" => {
                let mut bytes = Vec::new();
                // One extra byte detects an oversized input even if it grows while read.
                File::open(dir.join("replay.bin"))?
                    .take((MAGIC.len() + 28 * REFERENCE_TICKS + 1) as u64)
                    .read_to_end(&mut bytes)?;
                if bytes.len() != MAGIC.len() + 28 * REFERENCE_TICKS
                    || blake3::hash(&bytes).to_hex().as_str() != REFERENCE_BLAKE3
                {
                    return Err(io::Error::other("replay.bin does not match the reference"));
                }
                Some(Replay::load(&dir, decode(&bytes)?)?)
            }
            _ => return Err(io::Error::other("expected record or replay mode")),
        };
        let capacity = replay
            .as_ref()
            .map_or(0, |r| replay_capacity(r.times.len()));
        Ok(Self {
            configured: replay.is_some() && dir.join("configured").is_file(),
            frames: Vec::with_capacity(capacity),
            applied: Vec::with_capacity(capacity),
            views: Vec::with_capacity(capacity / 4),
            dir,
            replay,
            ..Self::default()
        })
    }

    fn sample(&mut self, pad: Option<PadState>) {
        if self.replay.is_some() {
            return;
        }
        // A brief disconnect followed by a reconnect between two ticks must
        // invalidate the recording even if the controller now looks healthy.
        self.disconnected |= self.start.is_some() && pad.is_none();
        self.physical = pad;
    }

    fn request_menu(&mut self, command: &str) {
        if self.configured || self.replay.is_none() || self.press.is_none() || self.start.is_some()
        {
            return;
        }
        let mut fields = command.split_ascii_whitespace();
        let Some(number @ 1..=16) = fields.next().and_then(|n| n.parse::<u8>().ok()) else {
            return;
        };
        let Some(steps @ 1..=2) = fields.next().and_then(|n| n.parse::<u8>().ok()) else {
            return;
        };
        if fields.next().is_some()
            || self
                .menu_next
                .as_ref()
                .is_some_and(|last| number <= last.number || last.phase != Phase::Released)
        {
            return;
        }
        self.menu_next = Some(MenuNext {
            number,
            steps,
            sent: 0,
            phase: Phase::Rest,
            since: None,
        });
    }

    fn menu_pad(&mut self, time: Instant, held: bool) -> PadState {
        if !self.go || held || self.start.is_some() {
            return PadState::default();
        }
        let elapsed = time.duration_since(*self.press.get_or_insert(time));
        if self.replay.is_some() && !self.configured {
            // Menus precede the recording. Keep the first press as the sole
            // start barrier, even if a later confirmation overlaps tick zero.
            if let Some(menu) = &mut self.menu_next {
                return menu.pad(time);
            }
            return confirmation(elapsed);
        }
        // Configured replays and recordings need just one start press.
        // Only recording samples physical controls. Preserve them for tick zero.
        let mut pad = self.physical.unwrap_or_default();
        if elapsed < PRESS {
            pad.buttons |= A;
        }
        pad
    }

    // The title skips the in-game tick while loading. The first simulation
    // after the menu button is released is frame zero of the recording.
    fn start_for_tick(&self, time: Instant) -> Option<Instant> {
        (time >= self.press? + PRESS).then_some(time)
    }

    fn step(&mut self, hub: &Hub, time: Instant, frame: u64) -> io::Result<bool> {
        let mut neutral_view = None;
        let pad = if let Some(recording) = &mut self.replay {
            // Stop only on the following tick so the last reading is available
            // for the entire final simulation, including its input jobs.
            let Some(pad) = recording.next(time) else {
                return Ok(false);
            };
            let active = recording.in_active_leg();
            let observe = observe_camera(active, larp_gpu::incident::enabled(), larp_gpu::incident::baseline_021());
            ACTIVE_LEG.store(active, Ordering::Relaxed);
            OBSERVE_VIEW.store(observe, Ordering::Relaxed);
            if observe && let Some(view) = take_view(LAST_VIEW.slot(active), self.frames.len(), time) {
                if active {
                    self.views.push(view);
                } else {
                    neutral_view = Some(view);
                }
            }
            pad
        } else {
            let pad = self
                .physical
                .filter(|_| !self.disconnected)
                .ok_or_else(|| io::Error::other("controller disconnected or missing in slot 0"))?;
            if self.stop {
                return Ok(false);
            }
            pad
        };
        if self.applied.len() >= LIMIT {
            return Err(io::Error::other("tick limit exceeded"));
        }
        let actual = publish(hub, pad)?;
        if words(actual) != words(pad) {
            return Err(io::Error::other("published reading differs from input"));
        }
        let elapsed = time.duration_since(*self.start.get_or_insert(time));
        if let Some(replay) = &self.replay
            && larp_gpu::incident::enabled()
            && let Some((source, phase)) = replay.incident_position()
        {
            larp_gpu::incident::progress(source, phase);
            // Associate only a fresh observation consumed by this poll. The
            // token is the poll's context, not a GPU execution timestamp.
            let active_view = self.views.last().filter(|v| v.tick == self.frames.len());
            if let Some(v) = neutral_view.as_ref().or(active_view) {
                larp_gpu::incident::camera(
                    frame,
                    v.position.map(f64::from),
                    v.forward.map(f64::from),
                );
            }
        }
        self.applied.push(actual);
        self.frames.push((elapsed.as_micros() as u64, frame));
        Ok(true)
    }

    fn save(self) -> io::Result<()> {
        let complete = match &self.replay {
            Some(replay) => replay.complete() && self.applied.len() == replay.source.len(),
            None => self.stop && !self.disconnected,
        };
        if !complete || self.applied.is_empty() || self.applied.len() != self.frames.len() {
            return Err(io::Error::other("empty or incomplete capture"));
        }
        let create = |name| File::create_new(self.dir.join(name)).map(BufWriter::new);
        let mut csv = create("frames.csv")?;
        writeln!(csv, "tick,elapsed_us,frame")?;
        for (tick, (elapsed, frame)) in self.frames.into_iter().enumerate() {
            writeln!(csv, "{tick},{elapsed},{frame}")?;
        }
        csv.flush()?;
        if let Some(replay) = self.replay {
            let mut source = create("source.csv")?;
            writeln!(source, "source_tick")?;
            for tick in replay.source {
                writeln!(source, "{tick}")?;
            }
            source.flush()?;
        }
        write_pads(create("inputs.bin")?, &self.applied)?;
        if !self.views.is_empty()
            && let Err(e) = create("views.csv").and_then(|out| write_views(out, &self.views))
        {
            tracing::warn!("benchmark: camera diagnostics unavailable: {e}");
        }
        Ok(())
    }
}

struct Session {
    hub: &'static Hub,
    run: Mutex<Option<Run>>,
}

static SESSION: OnceLock<Session> = OnceLock::new();

/// Replay never opens physical controllers, including during the boat section.
struct Silent;

impl Source for Silent {
    fn pad(&mut self, _: usize) -> Option<PadState> {
        None
    }
    fn keys(&mut self) -> Vec<KeyState> {
        Vec::new()
    }
    fn rumbler(&self) -> Rumbler {
        Box::new(|_, _, _| {})
    }
}

fn fail(error: impl std::fmt::Display) {
    tracing::error!("benchmark: failed: {error}");
    lifecycle::end_title("benchmark error", Box::new(|| {}));
}

pub(super) fn open() -> Option<&'static Hub> {
    let dir = PathBuf::from(std::env::var_os("LARP_BENCH_DIR")?);
    let run = Run::load(dir.clone());
    let record = match &run {
        Ok(run) => {
            if let Some(replay) = &run.replay {
                larp_gpu::dlssfg::set_benchmark_camera_observer(&OBSERVE_VIEW, observe_view);
                tracing::info!("benchmark: replay loaded ticks={}", replay.times.len());
                tracing::info!("benchmark: timing loaded");
            }
            run.replay.is_none()
        }
        Err(e) => {
            fail(e);
            false
        }
    };
    let hub = Hub::new(if record { host() } else { Box::new(Silent) });
    let session = SESSION.get_or_init(|| Session {
        hub,
        run: Mutex::new(run.ok()),
    });
    if lock(&session.run).is_some() {
        std::thread::spawn(move || {
            let go = dir.join("go");
            let stop = dir.join("stop");
            let menu = dir.join("menu-next");
            let anchor = dir.join("anchor");
            let mut sent = false;
            loop {
                std::thread::sleep(Duration::from_millis(50));
                let ready = sent || go.is_file();
                let ended = record && stop.is_file();
                let mut command = String::new();
                let mut started = false;
                if !record && sent {
                    started = {
                        let guard = lock(&session.run);
                        let Some(run) = guard.as_ref() else { return };
                        run.start.is_some()
                    };
                    // Bound the read and keep filesystem access outside both locks.
                    if let Ok(file) = File::open(if started { &anchor } else { &menu })
                        && file.take(32).read_to_string(&mut command).is_err()
                    {
                        command.clear();
                    }
                }
                let mut guard = lock(&session.run);
                let Some(run) = guard.as_mut() else { return };
                run.go = ready;
                sent = ready;
                if ended {
                    run.stop = true;
                    return;
                }
                if !command.is_empty() && command.len() < 32 {
                    if started {
                        let Some(replay) = &mut run.replay else {
                            return;
                        };
                        replay.anchor(&command, Instant::now());
                        if replay.anchored() {
                            // Simulation ticks own the rest of the replay and its shutdown.
                            return;
                        }
                    } else {
                        run.request_menu(&command);
                    }
                }
            }
        });
        tracing::info!("benchmark: ready");
    }
    Some(hub)
}

/// The virtual slot stays connected through menu, loading and the run.
/// Update the menu in the poll thread, but never touch pad history during
/// simulation. Callbacks always run after releasing both locks.
pub(super) fn poll(hub: &Hub) -> bool {
    let Some(session) = SESSION.get() else {
        return false;
    };
    let physical = lock(&hub.source).pad(0);
    let events = {
        let mut guard = lock(&session.run);
        let mut state = hub.state();
        let mut events = std::mem::take(&mut state.pending);
        let time = now();
        if let Some(run) = guard.as_mut() {
            run.sample(physical);
            if run.start.is_none() {
                let pad = run.menu_pad(Instant::now(), larp_gpu::pipeline::holding_input());
                state.update(&hub.devices, 0, Some(Value::Pad(pad)), time, &mut events);
            }
        }
        state.update(
            &hub.devices,
            KEYBOARD,
            Some(Value::Keys(Vec::new())),
            time,
            &mut events,
        );
        events
    };
    hub.deliver(events);
    true
}

/// Read back what CurrentReading actually exposes, including unchanged frames.
fn publish(hub: &Hub, pad: PadState) -> io::Result<PadState> {
    let mut state = hub.state();
    if !state.slots[0].connected {
        return Err(io::Error::other("virtual pad disconnected"));
    }
    let slot = &mut state.slots[0];
    if let Some(Value::Pad(old)) = slot.history.back().map(|r| &r.value)
        && *old == pad
        && words(*old) != words(pad)
    {
        // State::update coalesces +0 and -0. Preserve this bit-only change
        // as a new immutable reading without changing ordinary pad semantics.
        slot.sequence += 1;
        let timestamp = now();
        super::stats::changed(0, slot.sequence, timestamp, &pad);
        if slot.history.len() == super::HISTORY {
            slot.history.pop_front();
        }
        slot.history.push_back(super::Ref::new(super::Reading {
            vtable: &super::READING,
            refs: std::sync::atomic::AtomicU32::new(1),
            device: &hub.devices[0],
            sequence: slot.sequence,
            timestamp,
            value: Value::Pad(pad),
        }));
    } else {
        state.update(
            &hub.devices,
            0,
            Some(Value::Pad(pad)),
            now(),
            &mut Vec::new(),
        );
    }
    match state.slots[0].history.back().map(|r| &r.value) {
        Some(Value::Pad(actual)) => Ok(*actual),
        _ => Err(io::Error::other("virtual pad has no reading")),
    }
}

/// Runs on the title update thread before its input job graph. The frame
/// origin token is contextual and never selects a controller sample.
pub fn tick() {
    let Some(session) = SESSION.get() else { return };
    let mut guard = lock(&session.run);
    let Some(run) = guard.as_mut() else { return };
    let time = Instant::now();
    let frame = larp_gpu::frame::current();
    if run.start.is_none() {
        if run.start_for_tick(time).is_none() {
            return;
        }
        tracing::info!("benchmark: started");
        if run.replay.is_some() {
            larp_gpu::log_benchmark_cache_counts("start");
        }
    }
    let result = run.step(session.hub, time, frame);
    if matches!(result, Ok(true)) {
        if let Some(replay) = &run.replay {
            if let Some(ticks) = replay.progress() {
                tracing::info!("benchmark: progress ticks={ticks}");
            }
        }
        return;
    }
    OBSERVE_VIEW.store(false, Ordering::Relaxed);
    let run = guard.take().unwrap();
    let replay = run.replay.is_some();
    if replay && result.is_ok() {
        larp_gpu::log_benchmark_cache_counts("end");
        tracing::info!("benchmark: end of inputs");
    }
    // The final sample held for its entire simulation tick. Release it now,
    // without appending a synthetic neutral reading to the saved trace.
    let _ = publish(session.hub, PadState::default());
    drop(guard);
    if let Err(e) = result {
        fail(e);
        return;
    }
    let finish = move || {
        let ticks = run.applied.len();
        match run.save() {
            Ok(()) => {
                tracing::info!("benchmark: complete ticks={ticks}");
                if replay {
                    tracing::info!("benchmark: replay finished");
                }
            }
            Err(e) => tracing::error!("benchmark: failed: {e}"),
        }
    };
    // As with F8, run the writer exactly once before the process exits.
    lifecycle::end_title("benchmark", Box::new(finish));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_reservation_covers_observed_polls_and_views() {
        fn growths<T>(capacity: usize, count: usize, item: impl Fn() -> T) -> (usize, usize) {
            let mut vec = Vec::with_capacity(capacity);
            let mut growths = 0;
            for _ in 0..count {
                growths += usize::from(vec.len() == vec.capacity());
                vec.push(item());
            }
            (growths, vec.capacity() * size_of::<T>())
        }

        fn profile(capacity: usize) -> (usize, usize) {
            let polls = 33_371;
            [
                growths(capacity, polls, PadState::default),
                growths(capacity, polls, || 0usize),
                growths(capacity, polls, || (0u64, 0u64)),
                growths(capacity / 4, 8_727, || ViewSample {
                    tick: 0,
                    age_us: 0,
                    position: [0.; 3],
                    forward: [0.; 3],
                }),
            ]
            .into_iter()
            .fold((0, 0), |(n, size), (g, b)| (n + g, size + b))
        }

        let capacity = replay_capacity(REFERENCE_TICKS);
        let before = profile(0);
        let after = profile(capacity);
        eprintln!("replay vectors (growths, capacity bytes): {before:?} -> {after:?}");
        assert!(before.0 > 0);
        assert_eq!(after.0, 0);
        assert_eq!(replay_capacity(0), 0);
    }

    #[test]
    fn camera_neutral_capture_is_incident_only_and_cannot_seed_the_active_leg() {
        for incidents in [false, true] {
            for baseline in [false, true] {
                assert!(observe_camera(true, incidents, baseline));
                assert_eq!(observe_camera(false, incidents, baseline), incidents && !baseline);
            }
        }
        let now = Instant::now();
        let camera = larp_gpu::dlssfg::Camera {
            matrix: [[0.; 4]; 4],
            near: 0.1,
            far: 1000.,
            fov_degrees: 60.,
            aspect: 1.,
        };
        let views = Views { active: Mutex::new(None), neutral: Mutex::new(None) };
        *views.slot(false).lock().unwrap() = Some((now, camera));
        assert!(take_view(views.slot(true), 1, now).is_none());
        assert_eq!(take_view(views.slot(false), 1, now).unwrap().tick, 1);
        *views.slot(true).lock().unwrap() = Some((now, camera));
        assert!(take_view(views.slot(false), 2, now).is_none());
        assert_eq!(take_view(views.slot(true), 2, now).unwrap().tick, 2);
    }

    #[test]
    fn camera_sample_is_fresh_consumed_once_and_never_waits() {
        let now = Instant::now();
        let mut view = larp_gpu::dlssfg::Camera {
            matrix: [[0.; 4]; 4],
            near: 0.1,
            far: 1000.,
            fov_degrees: 60.,
            aspect: 1.,
        };
        view.matrix[3] = [1., 2., 3., 1.];
        view.matrix[2] = [0., 1., 0., 0.];
        let slot = Mutex::new(Some((now, view)));
        let held = slot.lock().unwrap();
        assert!(take_view(&slot, 8, now).is_none());
        drop(held);
        let sample = take_view(&slot, 9, now + Duration::from_millis(15)).unwrap();
        assert_eq!(sample.tick, 9);
        assert_eq!(sample.age_us, 15_000);
        assert_eq!(sample.position, [1., 2., 3.]);
        assert_eq!(sample.forward, [0., -1., 0.]);
        assert!(take_view(&slot, 10, now).is_none());
        *slot.lock().unwrap() = Some((now, view));
        assert!(take_view(&slot, 11, now + Duration::from_millis(151)).is_none());
    }

    #[test]
    fn exact_recording_rejects_bad_lengths_masks_and_axes() {
        let pad = PadState {
            buttons: 0x3fff,
            left_trigger: 0.1,
            right_trigger: 1.0,
            left_x: -1.0,
            left_y: -0.0,
            right_x: 0.625,
            right_y: -0.75,
        };
        let mut data = Vec::new();
        write_pads(&mut data, &[pad, pad]).unwrap();
        assert_eq!(
            decode(&data)
                .unwrap()
                .into_iter()
                .map(words)
                .collect::<Vec<_>>(),
            [words(pad); 2]
        );
        for n in [0, 7, 8, 35, 37] {
            assert!(decode(&data[..n]).is_err());
        }
        for (at, bits) in [
            (0, 0),
            (8, 0x4000),
            (12, (-0.1f32).to_bits()),
            (16, f32::NAN.to_bits()),
            (20, 1.1f32.to_bits()),
            (32, f32::INFINITY.to_bits()),
        ] {
            let mut bad = data.clone();
            bad[at..at + 4].copy_from_slice(&bits.to_le_bytes());
            assert!(decode(&bad).is_err());
        }
    }

    #[test]
    fn menu_press_waits_for_go_and_pipeline_release() {
        let a = PadState {
            buttons: A,
            ..Default::default()
        };
        let neutral = PadState::default();
        let mut run = Run::default();
        let t = Instant::now();
        run.sample(Some(a));
        assert_eq!(run.menu_pad(t, false), neutral);
        run.go = true;
        assert_eq!(run.menu_pad(t, true), neutral);
        assert!(run.press.is_none());
        run.sample(None);
        let ready = t + PRESS;
        assert_eq!(run.menu_pad(ready, false), a);
        assert_eq!(run.menu_pad(ready + PRESS, false), neutral);
    }

    #[test]
    fn physical_menu_controls_survive_the_initial_confirmation() {
        let mut run = Run {
            go: true,
            ..Default::default()
        };
        let physical = PadState {
            buttons: super::super::MENU,
            left_trigger: 0.125,
            right_trigger: 0.75,
            left_x: -0.5,
            left_y: 1.0,
            right_x: 0.25,
            right_y: -1.0,
        };
        let t = Instant::now();
        run.sample(Some(physical));
        let mut initial = physical;
        initial.buttons |= A;
        assert_eq!(run.menu_pad(t, false), initial);
        assert_eq!(run.physical, Some(physical));
        assert_eq!(run.menu_pad(t + PRESS, false), physical);
        assert_eq!(run.menu_pad(t + PRESS, true), PadState::default());
        let later = t + Duration::from_secs(30);
        for buttons in [0, A, 0, super::super::MENU, 0] {
            let pad = PadState {
                buttons,
                ..physical
            };
            run.sample(Some(pad));
            assert_eq!(words(run.menu_pad(later, false)), words(pad));
        }
        assert_eq!(run.press, Some(t));
        assert!(run.applied.is_empty());
        assert!(run.frames.is_empty());
    }

    fn connected() -> &'static Hub {
        let hub = Hub::new(Box::new(Silent));
        let neutral = PadState::default();
        assert!(publish(hub, neutral).is_err());
        hub.state().update(
            &hub.devices,
            0,
            Some(Value::Pad(neutral)),
            now(),
            &mut Vec::new(),
        );
        hub
    }

    #[test]
    fn virtual_reading_and_history_match_every_recorded_tick() {
        let hub = connected();
        let neutral = PadState::default();
        let held = PadState {
            buttons: A,
            left_trigger: 0.125,
            right_x: -0.75,
            ..neutral
        };
        let mut run = Run::default();
        let t = Instant::now();
        assert!(run.step(hub, t, 0).is_err());
        for pad in [neutral, held, held, neutral] {
            run.sample(Some(pad));
            let i = run.applied.len() as u64;
            assert!(run.step(hub, t + Duration::from_millis(i * 16), i).unwrap());
            assert_eq!(words(*run.applied.last().unwrap()), words(pad));
        }
        run.stop = true;
        assert!(!run.step(hub, t + PRESS, 4).unwrap());
        assert_eq!(run.applied.len(), 4);
        // A held input occupies two simulation ticks but one history entry.
        let state = hub.state();
        let history = &state.slots[0].history;
        assert_eq!(history.len(), 3);
        assert!(matches!(history[1].value, Value::Pad(pad) if pad == held));
        assert!(matches!(history[2].value, Value::Pad(pad) if pad == neutral));
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(mode: &str) -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir()
                .join(format!("larp-bench-{mode}-{}-{unique}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            let scratch = Self(dir);
            fs::write(scratch.0.join("mode.txt"), mode).unwrap();
            scratch
        }

        fn run(&self) -> Run {
            Run::load(self.0.clone()).unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            for name in [
                "mode.txt",
                "configured",
                "inputs.bin",
                "frames.csv",
                "source.csv",
                "replay.bin",
                "timeline.bin",
            ] {
                let _ = fs::remove_file(self.0.join(name));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn replay_rejects_missing_invalid_or_incomplete_input() {
        let dir = Scratch::new("replay");
        assert!(Run::load(dir.0.clone()).is_err());
        fs::write(dir.0.join("replay.bin"), MAGIC).unwrap();
        assert!(Run::load(dir.0.clone()).is_err());
        let mut bytes = Vec::new();
        write_pads(&mut bytes, &[PadState::default(); 2]).unwrap();
        fs::write(dir.0.join("replay.bin"), &bytes).unwrap();
        assert!(Run::load(dir.0.clone()).is_err());
        let mut run = Run {
            dir: dir.0.clone(),
            replay: Some(Replay::fixture(decode(&bytes).unwrap())),
            ..Default::default()
        };
        assert!(run.step(connected(), Instant::now(), 1).unwrap());
        run.stop = true;
        assert!(run.save().is_err());
        assert!(!dir.0.join("inputs.bin").exists());
        assert!(!dir.0.join("frames.csv").exists());
        // A syntactically valid but unrelated recording must not be accepted.
        bytes.resize(MAGIC.len() + REFERENCE_TICKS * 28, 0);
        fs::write(dir.0.join("replay.bin"), &bytes).unwrap();
        assert!(Run::load(dir.0.clone()).is_err());
    }

    #[test]
    fn replay_menu_requests_are_bounded_distinct_and_never_skip_releases() {
        let neutral = PadState::default();
        let down = PadState {
            left_y: -1.0,
            ..neutral
        };
        let a = PadState {
            buttons: A,
            ..neutral
        };
        let mut run = Run {
            go: true,
            replay: Some(Replay::fixture(vec![neutral])),
            ..Default::default()
        };
        let t = Instant::now();
        assert_eq!(run.menu_pad(t, false), a);
        for bad in [
            "", "0 1", "1", "17 2", "1 0", "1 3", "1 1 1", "1 -1", "256 1",
        ] {
            run.request_menu(bad);
            assert!(run.menu_next.is_none());
        }
        let mut at = t + MENU_RETRY;
        assert_eq!(run.menu_pad(at, false), a);
        run.request_menu("1 2\r\n");
        for expected in [neutral, down, neutral, down, neutral, a, neutral] {
            run.request_menu("1 1");
            // A stalled poll may stretch a state but must not skip the next one.
            assert_eq!(run.menu_pad(at, false), expected);
            at += Duration::from_secs(3);
        }
        run.request_menu("1 2");
        assert_eq!(run.menu_pad(at, false), neutral);
        run.request_menu("2 1");
        assert_eq!(run.menu_pad(at, false), neutral);
        at += MENU_REST;
        assert_eq!(run.menu_pad(at, false), down);
        assert_eq!(
            run.menu_pad(at + MENU_DOWN - Duration::from_millis(1), false),
            down
        );
        at += MENU_DOWN;
        assert_eq!(run.menu_pad(at, false), neutral);
        at += MENU_REST;
        assert_eq!(run.menu_pad(at, false), a);
        assert_eq!(run.menu_pad(at + PRESS, false), neutral);
        run.request_menu("1 1");
        run.request_menu("2 2");
        assert_eq!(run.menu_pad(at + MENU_RETRY, false), a);
        assert_eq!(run.press, Some(t));
        run.request_menu("16 2");
        assert_eq!(run.menu_next.unwrap().number, 16);
    }

    #[test]
    fn replay_menu_down_is_replaced_at_tick_zero_and_never_recorded() {
        let t = Instant::now();
        let hub = connected();
        let neutral = PadState::default();
        let first = PadState {
            buttons: super::super::MENU,
            right_x: 0.375,
            ..neutral
        };
        let mut run = Run {
            go: true,
            replay: Some(Replay::fixture(vec![first, neutral])),
            ..Default::default()
        };
        run.menu_pad(t, false);
        run.request_menu("1 2");
        run.menu_pad(t + MENU_RETRY, false);
        let at = t + MENU_RETRY + MENU_REST;
        let down = run.menu_pad(at, false);
        assert_eq!(down.left_y, -1.0);
        publish(hub, down).unwrap();
        assert_eq!(run.start_for_tick(at), Some(at));
        assert!(run.step(hub, at, 4).unwrap());
        run.request_menu("2 1");
        assert_eq!(run.menu_pad(at + MENU_RETRY, false), neutral);
        assert!(run.step(hub, at + MENU_RETRY, 6).unwrap());
        assert_eq!(run.applied, [first, neutral]);
        assert_eq!(run.menu_next.unwrap().number, 1);
        let mut record = Run {
            press: Some(t),
            go: true,
            ..Default::default()
        };
        record.request_menu("1 2");
        assert!(record.menu_next.is_none());
        record.sample(Some(first));
        assert_eq!(record.menu_pad(at, false), first);
    }

    #[test]
    fn configured_replay_starts_once_after_preload_and_ignores_menu_requests() {
        let neutral = PadState::default();
        let mut run = Run {
            configured: true,
            replay: Some(Replay::fixture(vec![neutral])),
            ..Default::default()
        };
        let t = Instant::now();
        assert_eq!(run.menu_pad(t, false), neutral);
        run.go = true;
        assert_eq!(run.menu_pad(t, true), neutral);
        let ready = t + MENU_RETRY;
        assert_eq!(run.menu_pad(ready, false).buttons, A);
        run.request_menu("1 2");
        assert!(run.menu_next.is_none());
        for delay in [PRESS, MENU_RETRY, MENU_RETRY * 2] {
            assert_eq!(run.menu_pad(ready + delay, false), neutral);
        }
        assert_eq!(run.start_for_tick(ready + PRESS), Some(ready + PRESS));
    }

    #[test]
    fn replay_menu_retries_do_not_delay_or_contaminate_tick_zero() {
        let hub = connected();
        let neutral = PadState::default();
        let t = Instant::now();
        let mut run = Run {
            replay: Some(Replay::fixture(vec![neutral])),
            ..Default::default()
        };
        let physical = PadState {
            buttons: super::super::MENU,
            ..neutral
        };
        run.sample(Some(physical));
        assert_eq!(run.menu_pad(t, false), neutral);
        run.go = true;
        assert_eq!(run.menu_pad(t, true), neutral);
        assert_eq!(run.menu_pad(t, false).buttons, A);
        assert_eq!(run.menu_pad(t + PRESS, false), neutral);
        let retry = t + MENU_RETRY;
        let pad = run.menu_pad(retry, false);
        assert_eq!(pad.buttons, A);
        publish(hub, pad).unwrap();
        assert_eq!(run.start_for_tick(retry), Some(retry));
        assert!(run.step(hub, retry, 11).unwrap());
        assert_eq!(run.applied, [neutral]);
        assert_eq!(run.menu_pad(retry + MENU_RETRY, false), neutral);
        assert!(!run.step(hub, retry + PRESS, 12).unwrap());
    }

    // Exercise the real history and compare the bytes independently of the
    // decoder. Neither repeated nor skipped render tokens affect the index.
    fn check_replay(mut run: Run, bytes: &[u8], ticks: usize) {
        let dir = run.dir.clone();
        let hub = connected();
        let t = Instant::now();
        for i in 0..ticks {
            let noise = PadState {
                buttons: 0x3fff,
                ..Default::default()
            };
            run.sample((i % 2 == 1).then_some(noise));
            run.stop = i == 1;
            let replay = run.replay.as_mut().unwrap();
            let us = replay.times[i];
            let time = t + Duration::from_micros(us);
            for (n, tick) in [timeline::FIRST_MOVE, timeline::AIM, timeline::BOAT]
                .into_iter()
                .enumerate()
            {
                if i == tick {
                    replay.anchor(&format!("{} {us}", n + 1), time);
                }
            }
            let token = 1234 + (i / 2) as u64 * 3;
            assert!(run.step(hub, time, token).unwrap());
            assert_eq!(run.replay.as_ref().unwrap().source[i], i);
            let at = MAGIC.len() + i * 28;
            let actual = words(run.applied[i]).map(u32::to_le_bytes);
            assert_eq!(actual.as_flattened(), &bytes[at..at + 28], "tick {i}");
        }
        assert_eq!(run.physical, None);
        assert!(!run.disconnected);
        assert!(
            !run.step(hub, t + Duration::from_secs(3600), u64::MAX)
                .unwrap()
        );
        assert_eq!(run.frames.len(), ticks);
        run.save().unwrap();
        assert_eq!(
            fs::read(dir.join("inputs.bin")).unwrap(),
            &bytes[..MAGIC.len() + ticks * 28]
        );
        let sources = fs::read_to_string(dir.join("source.csv")).unwrap();
        let mut lines = sources.lines();
        assert_eq!(lines.next(), Some("source_tick"));
        assert!(lines.map(|s| s.parse::<usize>().unwrap()).eq(0..ticks));
        assert_eq!(
            fs::read_to_string(dir.join("frames.csv"))
                .unwrap()
                .lines()
                .count(),
            ticks + 1
        );
    }

    #[test]
    fn replay_without_a_controller_ignores_stop_and_finishes_after_the_last_tick() {
        let neutral = PadState::default();
        let signed_zero = PadState {
            left_x: -0.0,
            ..neutral
        };
        let held = PadState {
            buttons: A,
            right_trigger: 1.0,
            left_y: -0.125,
            ..neutral
        };
        let mut bytes = Vec::new();
        write_pads(&mut bytes, &[neutral, signed_zero, neutral, held, held]).unwrap();
        let dir = Scratch::new("replay");
        let run = Run {
            dir: dir.0.clone(),
            replay: Some(Replay::fixture(decode(&bytes).unwrap())),
            ..Default::default()
        };
        check_replay(run, &bytes, 5);
    }

    #[test]
    fn replay_keeps_last_held_reading_and_rejects_an_existing_trace() {
        let dir = Scratch::new("replay");
        let hub = connected();
        let held = PadState {
            buttons: A,
            right_trigger: 0.75,
            ..PadState::default()
        };
        let mut run = Run {
            dir: dir.0.clone(),
            replay: Some(Replay::fixture(vec![PadState::default(), held])),
            ..Default::default()
        };
        let now = Instant::now();
        assert!(run.step(hub, now, 0).unwrap());
        run.sample(Some(PadState::default()));
        assert!(run.step(hub, now + PRESS, 1).unwrap());
        assert!(!run.step(hub, now + PRESS + PRESS, 2).unwrap());
        assert_eq!(run.applied.last(), Some(&held));
        publish(hub, PadState::default()).unwrap();
        assert_eq!(run.applied.last(), Some(&held));
        fs::write(dir.0.join("frames.csv"), b"original").unwrap();
        assert!(run.save().is_err());
        assert_eq!(fs::read(dir.0.join("frames.csv")).unwrap(), b"original");
        assert!(!dir.0.join("inputs.bin").exists());
    }

    #[test]
    fn replay_saves_the_real_ticks_and_their_repeated_or_skipped_source_indices() {
        let dir = Scratch::new("replay");
        let hub = connected();
        let pads = [0., 0.1, 0.3, 0.5, 0.].map(|left_x| PadState {
            left_x,
            ..Default::default()
        });
        let mut run = Run {
            dir: dir.0.clone(),
            replay: Some(Replay::fixture(pads.to_vec())),
            ..Default::default()
        };
        let t = Instant::now();
        for ms in [0, 1000, 1010, 1020, 1075, 1200] {
            assert!(run.step(hub, t + Duration::from_millis(ms), 1).unwrap());
        }
        assert!(!run.step(hub, t + Duration::from_secs(2), 1).unwrap());
        run.save().unwrap();
        assert_eq!(
            fs::read_to_string(dir.0.join("source.csv")).unwrap(),
            "source_tick\n0\n1\n1\n1\n3\n4\n"
        );
        let data = fs::read(dir.0.join("inputs.bin")).unwrap();
        assert_eq!(decode(&data).unwrap(), [0, 1, 1, 1, 3, 4].map(|i| pads[i]));
        assert_eq!(
            fs::read_to_string(dir.0.join("frames.csv"))
                .unwrap()
                .lines()
                .count(),
            7
        );
    }

    #[test]
    #[ignore = "requires the local input recording and timeline, read-only"]
    fn replay_local_reference_bit_exact() {
        let path = std::env::var_os("LARP_TEST_PAD_INPUTS").expect("path to local inputs.bin");
        let bytes = fs::read(path).unwrap();
        assert_eq!(bytes.len(), MAGIC.len() + REFERENCE_TICKS * 28);
        let dir = Scratch::new("replay");
        fs::write(dir.0.join("replay.bin"), &bytes).unwrap();
        assert!(Run::load(dir.0.clone()).is_err());
        let timing =
            std::env::var_os("LARP_TEST_PAD_TIMELINE").expect("path to local timeline.bin");
        fs::copy(timing, dir.0.join("timeline.bin")).unwrap();
        assert!(!dir.run().configured);
        fs::write(dir.0.join("configured"), b"").unwrap();
        let run = dir.run();
        assert!(run.configured);
        let times = &run.replay.as_ref().unwrap().times;
        assert_eq!(times.len(), REFERENCE_TICKS);
        assert_eq!(times[timeline::BOAT], 1_059_441_711);
        assert_eq!(
            times[REFERENCE_TICKS - 1] - times[timeline::BOAT],
            56_680_620
        );
        let pads = decode(&bytes).unwrap();
        let last = pads[timeline::BOAT - 1];
        assert_eq!(last.buttons, 0);
        assert_eq!((last.left_trigger, last.right_trigger), (0., 0.));
        assert!(
            [last.left_x, last.left_y, last.right_x, last.right_y]
                .iter()
                .all(|v| v.abs() <= 0.03)
        );
        assert!(pads[timeline::BOAT].right_trigger > 0.);
        check_replay(run, &bytes, REFERENCE_TICKS);
    }

    #[test]
    fn record_640_simulation_ticks_and_check_every_word_and_frame() {
        let record = Scratch::new("record");
        let physical = |i: u32| match i % 32 {
            0 | 2 => PadState::default(),
            1 => PadState {
                left_x: -0.0,
                right_trigger: -0.0,
                ..Default::default()
            },
            3..=5 => PadState {
                buttons: 0x3fff,
                left_x: -1.,
                left_y: 1.,
                right_x: 1.,
                right_y: -1.,
                left_trigger: 1.,
                right_trigger: 1.,
            },
            _ => PadState {
                buttons: 1 << (i / 4 % 14),
                left_trigger: (i % 256) as f32 / 255.,
                right_trigger: (255 - i % 256) as f32 / 255.,
                left_x: (i as f32 - 320.) / 320.,
                left_y: (i % 31) as f32 / 15. - 1.,
                right_x: (i % 17) as f32 / 8. - 1.,
                right_y: (i % 9) as f32 / 4. - 1.,
            },
        };
        let hub = connected();
        let mut run = record.run();
        let t = Instant::now();
        let mut csv = String::from("tick,elapsed_us,frame\n");
        for i in 0..640 {
            run.sample(Some(physical(i)));
            let us = u64::from(i) * 16_666 + u64::from(i % 5) * 1_000;
            let frame = 1234 + u64::from(i / 2) * 2;
            assert!(run.step(hub, t + Duration::from_micros(us), frame).unwrap());
            assert_eq!(words(run.applied[i as usize]), words(physical(i)));
            csv.push_str(&format!("{i},{us},{frame}\n"));
        }
        run.stop = true;
        assert!(!run.step(hub, t + Duration::from_secs(12), 2000).unwrap());
        run.save().unwrap();
        let bytes = fs::read(record.0.join("inputs.bin")).unwrap();
        assert_eq!(bytes.len(), MAGIC.len() + 640 * 28);
        for (i, pad) in decode(&bytes).unwrap().into_iter().enumerate() {
            assert_eq!(words(pad), words(physical(i as u32)));
        }
        assert_eq!(
            fs::read_to_string(record.0.join("frames.csv")).unwrap(),
            csv
        );
    }

    #[test]
    fn disconnect_between_ticks_invalidates_even_if_reconnected_before_stop() {
        let dir = Scratch::new("record");
        let hub = connected();
        let mut run = dir.run();
        let t = Instant::now();
        run.sample(None);
        run.sample(Some(PadState::default()));
        assert!(run.step(hub, t, 5).unwrap());
        run.sample(None);
        run.sample(Some(PadState::default()));
        run.stop = true;
        assert!(run.step(hub, t + PRESS, 6).is_err());
        assert!(run.save().is_err());
        assert!(!dir.0.join("inputs.bin").exists());
        assert!(!dir.0.join("frames.csv").exists());
    }

    #[test]
    fn first_gameplay_tick_after_menu_release_starts_the_route() {
        let t = Instant::now();
        let release = t + PRESS;
        let mut run = Run::default();
        assert_eq!(run.start_for_tick(t), None);
        run.go = true;
        run.menu_pad(t, false);
        assert_eq!(run.start_for_tick(release - Duration::from_nanos(1)), None);
        assert_eq!(run.start_for_tick(release), Some(release));
        let loaded = release + Duration::from_secs(42);
        assert_eq!(run.start_for_tick(loaded), Some(loaded));
    }
}
