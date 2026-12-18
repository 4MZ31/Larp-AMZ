//! Capture or replay one virtual pad reading per in-game simulation tick.
//! Replay samples the recorded timeline at each real tick, without pacing the GPU.

mod timeline;

use super::{A, Hub, KEYBOARD, KeyState, PadState, Rumbler, Source, Value, host, lock, now};
use crate::modules::lifecycle;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};
use timeline::Replay;

const MAGIC: &[u8] = b"LARPPAD1";
const LIMIT: usize = 1_000_000;
const REFERENCE_TICKS: usize = 36_842;
// 14.83 seconds before handoff in the last neutral stretch, allowing for
// SDL startup (up to 10 seconds) and a native USB rescan (2 seconds).
const DISCOVERY_TICK: usize = 30_800;
// Full v20.1 input stream including the LARPPAD1 header.
const REFERENCE_BLAKE3: &str = "4bce6d8662f3ae8295d5ab774a2184fae73b8c94696910290a1561e655108917";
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

#[derive(Default)]
struct Run {
    dir: PathBuf,
    replay: Option<Replay>,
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
        Ok(Self {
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
        if self.replay.is_none() || self.press.is_none() || self.start.is_some() {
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
        if self.replay.is_some() {
            // Menus precede the recording. Keep the first press as the sole
            // start barrier, even if a later confirmation overlaps tick zero.
            if let Some(menu) = &mut self.menu_next {
                return menu.pad(time);
            }
            return confirmation(elapsed);
        }
        // The first confirmation can lead to more prompts before gameplay.
        // Overlay it on a copy, keeping the physical sample for the first tick.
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
        let pad = if let Some(recording) = &mut self.replay {
            // Stop only on the following tick so the last reading is available
            // for the entire final simulation, including its input jobs.
            let Some(pad) = recording.next(time) else {
                return Ok(false);
            };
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
        write_pads(create("inputs.bin")?, &self.applied)
    }
}

struct Session {
    hub: &'static Hub,
    run: Mutex<Option<Run>>,
    discover: AtomicBool,
    prepared: Once,
    handed_off: OnceLock<Instant>,
    restore: Once,
}

impl Session {
    fn new(hub: &'static Hub, run: Option<Run>) -> Self {
        Self {
            hub,
            run: Mutex::new(run),
            discover: AtomicBool::new(false),
            prepared: Once::new(),
            handed_off: OnceLock::new(),
            restore: Once::new(),
        }
    }

    fn handoff(&self) {
        self.handed_off.get_or_init(|| {
            tracing::info!("benchmark: handoff");
            Instant::now()
        });
    }

    fn prepare_player(&self, source_tick: usize) {
        if source_tick >= DISCOVERY_TICK {
            self.discover.store(true, Ordering::Release);
        }
    }

    // Keep the existing devices, callbacks and reading history. Opening the
    // host backend (including SDL discovery) must not stall the update thread.
    fn player_controls(
        &self,
        open: impl FnOnce() -> Box<dyn Source>,
        discard_motion: impl FnOnce(),
    ) -> bool {
        if self.handed_off.get().is_none() && !self.discover.load(Ordering::Acquire) {
            return false;
        }
        self.prepared.call_once(|| {
            let mut source = open();
            // The first XInput poll also starts asynchronous PlayStation HID
            // discovery. Never publish its (usually empty) initial snapshot.
            let _ = source.pad(0);
            *lock(&self.hub.source) = source;
        });
        if self.handed_off.get().is_none() {
            return false;
        }
        self.restore.call_once(|| {
            discard_motion();
            let rumbler = lock(&self.hub.source).rumbler();
            for pending in &self.hub.rumble {
                pending.store(0, Ordering::Relaxed);
            }
            *lock(&self.hub.rumbler) = rumbler;
        });
        true
    }
}

static SESSION: OnceLock<Session> = OnceLock::new();

fn wait_until(
    deadline: Instant,
    mut clock: impl FnMut() -> Instant,
    mut sleep: impl FnMut(Duration),
) {
    loop {
        let remaining = deadline.saturating_duration_since(clock());
        if remaining.is_zero() {
            return;
        }
        sleep(remaining);
    }
}

/// Silent until host discovery. Its rumbler stays installed until handoff.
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
    let session = SESSION.get_or_init(|| Session::new(hub, run.ok()));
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
                            // Reuse this session's control thread. The manual
                            // clock runs independently of ticks and trace I/O.
                            let duration = replay.manual_duration();
                            drop(guard);
                            let deadline = *session.handed_off.wait() + duration;
                            wait_until(deadline, Instant::now, std::thread::sleep);
                            // An earlier window close owns suspension and
                            // suppresses this callback, including its marker.
                            lifecycle::end_title(
                                "benchmark",
                                Box::new(|| {
                                    tracing::info!("benchmark: manual finished");
                                }),
                            );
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
    if session.player_controls(host, super::mouse::discard_motion) {
        // Continue through the normal Hub::poll path on this very poll.
        return false;
    }
    // A prepared source is reserved for the player, never the replay.
    let physical = if session.prepared.is_completed() {
        None
    } else {
        lock(&hub.source).pad(0)
    };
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
    }
    let result = run.step(session.hub, time, frame);
    if matches!(result, Ok(true)) {
        if let Some(replay) = &run.replay {
            session.prepare_player(*replay.source.last().unwrap());
            if let Some(ticks) = replay.progress() {
                tracing::info!("benchmark: progress ticks={ticks}");
            }
        }
        return;
    }
    let run = guard.take().unwrap();
    let replay = run.replay.is_some();
    if !replay || result.is_err() {
        let _ = publish(session.hub, PadState::default());
    }
    drop(guard);
    if let Err(e) = result {
        fail(e);
        return;
    }
    let finish = move || {
        let ticks = run.applied.len();
        match run.save() {
            Ok(()) => tracing::info!("benchmark: complete ticks={ticks}"),
            Err(e) => tracing::error!("benchmark: failed: {e}"),
        }
    };
    if replay {
        // The detached trace owns all automatic samples. Player input cannot
        // reach it and even a disk failure must leave the title running.
        session.handoff();
        if let Err(e) = std::thread::Builder::new().spawn(finish) {
            tracing::error!("benchmark: failed: cannot start trace writer: {e}");
        }
    } else {
        lifecycle::end_title("benchmark", Box::new(finish));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            for (n, tick) in [12_587, 20_315, timeline::HANDOFF - 1]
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
    fn manual_deadline_tracks_handoff_even_without_ticks_and_rechecks_early_wakes() {
        let session = Session::new(connected(), None);
        assert!(session.handed_off.get().is_none());
        session.handoff();
        let start = *session.handed_off.wait();
        session.handoff();
        assert_eq!(session.handed_off.get(), Some(&start));
        let duration = Duration::from_micros(184_879_948);
        let deadline = start + duration;
        let last = Duration::from_nanos(1);
        let mut clock = [
            start,
            start + Duration::from_secs(5),
            deadline - last,
            deadline,
        ]
        .into_iter();
        let mut waits = Vec::new();
        wait_until(deadline, || clock.next().unwrap(), |d| waits.push(d));
        assert_eq!(waits, [duration, duration - Duration::from_secs(5), last]);
        assert_eq!(clock.next(), None);
        wait_until(deadline, || deadline + last, |_| panic!("already due"));
    }

    #[test]
    fn handoff_restores_pad_keys_and_rumble_once_even_if_saving_fails() {
        use std::sync::Arc;

        struct Player(Arc<AtomicBool>, bool);
        impl Source for Player {
            fn pad(&mut self, slot: usize) -> Option<PadState> {
                if !std::mem::replace(&mut self.1, true) {
                    // First request starts discovery, before any HID report.
                    return None;
                }
                (slot == 0).then_some(PadState {
                    buttons: A,
                    ..Default::default()
                })
            }
            fn keys(&mut self) -> Vec<KeyState> {
                vec![KeyState {
                    virtual_key: 32,
                    ..Default::default()
                }]
            }
            fn rumbler(&self) -> Rumbler {
                let called = self.0.clone();
                Box::new(move |slot, low, high| {
                    assert_eq!((slot, low, high), (0, 1, 2));
                    called.store(true, Ordering::Relaxed);
                })
            }
        }

        let dir = Scratch::new("replay");
        let hub = connected();
        let mut run = Run {
            dir: dir.0.clone(),
            replay: Some(Replay::fixture(vec![PadState::default()])),
            ..Default::default()
        };
        assert!(run.step(hub, Instant::now(), 1).unwrap());
        assert!(!run.step(hub, Instant::now(), 2).unwrap());
        let session = Session::new(hub, Some(run));
        session.prepare_player(DISCOVERY_TICK - 1);
        assert!(!session.player_controls(|| panic!("host opened too early"), || unreachable!()));
        session.prepare_player(DISCOVERY_TICK + 1);
        let called = Arc::new(AtomicBool::new(false));
        assert!(!session.player_controls(
            || Box::new(Player(called.clone(), false)),
            || unreachable!()
        ));
        assert!(!session.player_controls(|| panic!("host opened twice"), || unreachable!()));
        assert!(hub.state().slots[0].connected);
        assert_eq!(hub.state().slots[0].history.len(), 1);
        hub.rumble[0].store(super::super::RUMBLE_SET | 3, Ordering::Relaxed);
        hub.rumble();
        assert!(!called.load(Ordering::Relaxed));
        hub.rumble[0].store(super::super::RUMBLE_SET | 3, Ordering::Relaxed);
        let run = lock(&session.run).take().unwrap();
        session.handoff();
        assert!(session.player_controls(|| panic!("host reopened at handoff"), || {}));
        hub.rumble();
        assert!(!called.load(Ordering::Relaxed));
        let pad = lock(&hub.source).pad(0).unwrap();
        assert_eq!(pad.buttons, A);
        assert_eq!(lock(&hub.source).keys()[0].virtual_key, 32);
        publish(hub, pad).unwrap();
        assert_eq!(run.applied, [PadState::default()]);
        File::create_new(dir.0.join("frames.csv")).unwrap();
        assert!(run.save().is_err());
        assert!(session.player_controls(|| panic!("host opened twice"), || unreachable!()));
        assert!(lock(&session.run).is_none());
        hub.rumble[0].store(super::super::RUMBLE_SET | (1 << 16) | 2, Ordering::Relaxed);
        hub.rumble();
        assert!(called.load(Ordering::Relaxed));
    }

    #[test]
    fn handoff_starts_discovery_even_if_a_stall_skipped_the_warmup_poll() {
        let session = Session::new(connected(), None);
        session.handoff();
        assert!(session.player_controls(|| Box::new(Silent), || {}));
        assert!(session.player_controls(|| unreachable!(), || unreachable!()));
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
        let run = dir.run();
        assert_eq!(run.replay.as_ref().unwrap().times.len(), REFERENCE_TICKS);
        assert_eq!(
            run.replay.as_ref().unwrap().manual_duration(),
            Duration::from_micros(184_879_948)
        );
        let pads = decode(&bytes).unwrap();
        assert_eq!(pads[timeline::HANDOFF - 1], PadState::default());
        assert!(pads[timeline::HANDOFF].right_trigger > 0.);
        check_replay(run, &bytes, timeline::HANDOFF);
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
