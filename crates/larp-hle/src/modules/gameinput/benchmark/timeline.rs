//! Recorded time at each simulation tick, independent of render tokens.

use super::{PadState, REFERENCE_TICKS};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::time::Instant;

const REFERENCE_US: u64 = 1_116_122_331;
const TIMING_BLAKE3: &str = "25695d818bef4bbf8d3158d4179ae5f79a35a8a0bc1e515705eafe4ad6928395";

// Inclusive neutral regions. An anchor may date the first active sample,
// but that sample cannot be published before the anchor arrives.
pub(super) const BOAT: usize = 31_299;
const NEUTRAL: [(usize, usize); 3] = [(1, 12_537), (17_119, 20_342), (22_708, BOAT - 1)];
pub(super) const FIRST_MOVE: usize = NEUTRAL[0].1 + 1;
const FIRST_RELEASE: usize = NEUTRAL[1].0;
pub(super) const AIM: usize = NEUTRAL[1].1 + 1;
const LAST_RELEASE: usize = NEUTRAL[2].0;

fn load(dir: &Path) -> io::Result<Vec<u64>> {
    let mut bytes = Vec::new();
    File::open(dir.join("timeline.bin"))?
        .take((REFERENCE_TICKS * 4 + 1) as u64)
        .read_to_end(&mut bytes)?;
    decode(&bytes)
}

fn decode(bytes: &[u8]) -> io::Result<Vec<u64>> {
    let invalid = || io::Error::other("timeline.bin does not match the reference");
    if bytes.len() != REFERENCE_TICKS * 4 {
        return Err(invalid());
    }
    let mut times = Vec::with_capacity(REFERENCE_TICKS);
    let mut elapsed = 0u64;
    for (tick, word) in bytes.chunks_exact(4).enumerate() {
        let delta = u32::from_le_bytes(word.try_into().unwrap());
        if (tick == 0) != (delta == 0) {
            return Err(invalid());
        }
        elapsed += u64::from(delta);
        times.push(elapsed);
    }
    if elapsed != REFERENCE_US || blake3::hash(bytes).to_hex().as_str() != TIMING_BLAKE3 {
        return Err(invalid());
    }
    Ok(times)
}

// This pad reports small nonzero values even at rest. Classify transitions
// only. The actual readings, including their idle values, remain untouched.
fn stick_active(x: f32, y: f32) -> bool {
    x.abs() > 0.03 || y.abs() > 0.03
}

/// Keep every press and release visible for at least one simulation tick,
/// even if several analog samples have elapsed between two input jobs.
fn edge(a: PadState, b: PadState) -> bool {
    a.buttons != b.buttons
        || (a.left_trigger > 0.) != (b.left_trigger > 0.)
        || (a.right_trigger > 0.) != (b.right_trigger > 0.)
        || stick_active(a.left_x, a.left_y) != stick_active(b.left_x, b.left_y)
        || stick_active(a.right_x, a.right_y) != stick_active(b.right_x, b.right_y)
}

pub(super) struct Replay {
    pads: Vec<PadState>,
    pub(super) times: Vec<u64>,
    pub(super) source: Vec<usize>,
    origin: Option<(Instant, u64)>,
    last_poll: Option<Instant>,
    camera_error: [f64; 2],
    anchors: usize,
}

impl Replay {
    pub(super) fn load(dir: &Path, pads: Vec<PadState>) -> io::Result<Self> {
        Ok(Self::new(pads, load(dir)?))
    }

    fn new(pads: Vec<PadState>, times: Vec<u64>) -> Self {
        assert_eq!(pads.len(), times.len());
        Self {
            source: Vec::with_capacity(super::replay_capacity(pads.len())),
            pads,
            times,
            origin: None,
            last_poll: None,
            camera_error: [0.; 2],
            anchors: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn fixture(pads: Vec<PadState>) -> Self {
        let times = (0..pads.len() as u64)
            .map(|i| i * 33_333 + (i % 7) * 500)
            .collect();
        Self::new(pads, times)
    }

    pub(super) fn anchor(&mut self, command: &str, now: Instant) {
        let Some(&(first, last)) = NEUTRAL.get(self.anchors) else {
            return;
        };
        let Some(&tick) = self.source.last() else {
            return;
        };
        if !(first..=last).contains(&tick) || self.times.len() <= last + 1 {
            return;
        }
        let mut fields = command.split_ascii_whitespace();
        let Some(number) = fields.next().and_then(|n| n.parse::<usize>().ok()) else {
            return;
        };
        let Some(us) = fields.next().and_then(|s| s.parse::<u64>().ok()) else {
            return;
        };
        if number != self.anchors + 1
            || fields.next().is_some()
            || !(self.times[first]..=self.times[last + 1]).contains(&us)
        {
            return;
        }
        self.anchors = number;
        self.origin = Some((now, us));
        self.camera_error = [0.; 2];
        tracing::info!("benchmark: anchor {number} source_us={us}");
    }

    pub(super) fn anchored(&self) -> bool {
        self.anchors == NEUTRAL.len()
    }

    pub(super) fn in_active_leg(&self) -> bool {
        self.source
            .last()
            .is_some_and(|&i| matches!(i, FIRST_MOVE..=FIRST_RELEASE | AIM..=LAST_RELEASE | BOAT..))
    }

    // Keep diagnostics aligned to the published source, including repeated
    // polls and the two release samples covered by the active view observer.
    pub(super) fn incident_position(&self) -> Option<(u32, u8)> {
        let &source = self.source.last()?;
        let phase = match source {
            FIRST_MOVE..=FIRST_RELEASE => 2,
            AIM..=LAST_RELEASE => 4,
            BOAT.. => 6,
            AIM.. => 5,
            FIRST_MOVE.. => 3,
            _ => 1,
        };
        Some((source as u32, phase))
    }

    // Time rounding can bias successive turns in the same direction. Compare
    // the stick held since the last poll with every recorded interval it spans.
    // This tracks stick-microseconds, not the character's position or heading.
    fn camera_sample(&mut self, last: usize, n: usize, target: u64, poll: u64) -> usize {
        const LIMIT: u64 = 50_000; // One poll at 20 Hz.
        if poll > 2 * LIMIT {
            // Never compensate for a stall by turning in a later scene.
            self.camera_error = [0.; 2];
            return n;
        }
        let held = self.pads[last];
        let mut from = target.saturating_sub(poll);
        let mut k = last;
        while k > FIRST_MOVE && self.times[k] > from {
            k -= 1;
        }
        while from < target && k + 1 < self.times.len() {
            let until = target.min(self.times[k + 1]);
            let dt = until.saturating_sub(from) as f64;
            let recorded = self.pads[k];
            self.camera_error[0] += (held.right_x as f64 - recorded.right_x as f64) * dt;
            self.camera_error[1] += (held.right_y as f64 - recorded.right_y as f64) * dt;
            from = from.max(until);
            k += 1;
        }

        // Only vary the interior of a pure camera turn. Never skip its start,
        // change another control, cross a release or move the clock.
        let pad = self.pads[n];
        if pad.buttons != 0
            || pad.left_trigger != 0.
            || pad.right_trigger != 0.
            || stick_active(pad.left_x, pad.left_y)
            || !stick_active(pad.right_x, pad.right_y)
            || edge(self.pads[n - 1], pad)
        {
            return n;
        }
        let dt = poll.min(LIMIT) as f64;
        let cost = |j: usize| {
            let candidate = self.pads[j];
            let x = self.camera_error[0] + (candidate.right_x as f64 - pad.right_x as f64) * dt;
            let y = self.camera_error[1] + (candidate.right_y as f64 - pad.right_y as f64) * dt;
            // Penalize timing error like a one-eighth stick deflection.
            let time = self.times[j].abs_diff(target) as f64 / 8.;
            x * x + y * y + time * time
        };
        let mut best = n;
        for j in [n - 1, n + 1] {
            if j >= last
                && j < FIRST_RELEASE
                && j < self.pads.len()
                && self.times[j].abs_diff(target) <= LIMIT
                && !edge(pad, self.pads[j])
                && cost(j) < cost(best)
            {
                best = j;
            }
        }
        best
    }

    pub(super) fn next(&mut self, now: Instant) -> Option<PadState> {
        let previous = self.last_poll.replace(now).unwrap_or(now);
        let index = match self.source.last().copied() {
            None => 0,
            Some(i) if i + 1 == self.pads.len() => return None,
            Some(0) => {
                // The load between 0 and 1 is machine-dependent. Start the
                // clock on the first tick back, at the same recorded offset.
                self.origin = Some((now, self.times[1]));
                1
            }
            Some(mut i) => {
                let (at, us) = self.origin.unwrap();
                let target = us.saturating_add(now.duration_since(at).as_micros() as u64);
                let poll = now.duration_since(previous).as_micros() as u64;
                let half_poll = poll / 2;
                let last = i;
                let end = NEUTRAL
                    .get(self.anchors)
                    .map_or(self.times.len() - 1, |&(_, last)| last);
                // Walk forward only. Repeating the current sample after an
                // earlier anchor avoids replaying any edge twice.
                while i < end && i + 1 < self.times.len() {
                    let next = self.times[i + 1];
                    // Bound anticipation on the chase and boat by half a live
                    // poll. Never finish before the final recorded timestamp.
                    let half_sample = (next - self.times[i]) / 2;
                    let lead = match i {
                        FIRST_MOVE..FIRST_RELEASE => half_sample.min(25_000),
                        AIM..LAST_RELEASE | BOAT.. if i + 2 < self.times.len() => {
                            half_sample.min(half_poll).min(25_000)
                        }
                        _ => 0,
                    };
                    if target < next - lead {
                        break;
                    }
                    i += 1;
                    if i == BOAT - 1 {
                        // Preserve the last neutral sample even across a hitch.
                        break;
                    }
                    if matches!(i, FIRST_MOVE | AIM | BOAT) {
                        // Wait for the anchor, then time each leg from the
                        // poll that actually delivered its first action.
                        self.origin = Some((now, next));
                        break;
                    }
                    if edge(self.pads[i - 1], self.pads[i]) {
                        break;
                    }
                }
                if last >= FIRST_MOVE && i < FIRST_RELEASE {
                    self.camera_sample(last, i, target, poll)
                } else {
                    i
                }
            }
        };
        self.source.push(index);
        Some(self.pads[index])
    }

    pub(super) fn progress(&self) -> Option<usize> {
        let [.., previous, current] = self.source.as_slice() else {
            return None;
        };
        ((previous + 1) / 600 < (current + 1) / 600).then_some(current + 1)
    }

    pub(super) fn complete(&self) -> bool {
        self.source.last().is_some_and(|i| i + 1 == self.pads.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn incident_position_only_observes_the_last_published_source() {
        let mut replay = Replay::fixture(vec![PadState::default(); 2]);
        assert_eq!(replay.incident_position(), None);
        for (tick, phase) in [
            (0, 1),
            (FIRST_MOVE - 1, 1),
            (FIRST_MOVE, 2),
            (FIRST_RELEASE, 2),
            (FIRST_RELEASE + 1, 3),
            (AIM - 1, 3),
            (AIM, 4),
            (AIM, 4),
            (LAST_RELEASE, 4),
            (LAST_RELEASE + 1, 5),
            (BOAT - 1, 5),
            (BOAT, 6),
            (REFERENCE_TICKS - 1, 6),
        ] {
            replay.source.push(tick);
            assert_eq!(replay.incident_position(), Some((tick as u32, phase)));
            assert_eq!(replay.in_active_leg(), phase % 2 == 0);
        }
    }

    #[test]
    fn timing_requires_exact_length_positive_intervals_total_and_hash() {
        let mut bytes = vec![0; REFERENCE_TICKS * 4];
        assert!(decode(&bytes[4..]).is_err());
        assert!(decode(&bytes).is_err());
        for word in bytes[4..].chunks_exact_mut(4) {
            word.copy_from_slice(&1u32.to_le_bytes());
        }
        assert!(decode(&bytes).is_err());
        // The size, initial zero, monotonicity and total now all match.
        let delta = REFERENCE_US as u32 - (REFERENCE_TICKS as u32 - 2);
        bytes[4..8].copy_from_slice(&delta.to_le_bytes());
        assert!(decode(&bytes).is_err());
        bytes.push(0);
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn idle_noise_is_not_an_edge_and_never_changes_the_published_axes() {
        let idle = PadState {
            left_x: 0.019607844,
            left_y: -0.003921569,
            right_x: -0.03,
            right_y: 0.03,
            ..PadState::default()
        };
        let turn = PadState {
            right_x: 0.043137256,
            ..idle
        };
        let walk = PadState {
            left_y: -0.031,
            ..turn
        };
        let boat = PadState {
            right_trigger: 0.003921569,
            ..idle
        };
        assert!(!edge(PadState::default(), idle));
        for (a, b) in [(idle, turn), (turn, walk), (idle, boat)] {
            assert!(edge(a, b) && edge(b, a));
        }
        let mut replay = Replay::fixture(vec![idle, idle, turn, walk, turn, idle, boat]);
        let now = Instant::now();
        for expected in [idle, idle] {
            assert_eq!(replay.next(now), Some(expected));
        }
        for expected in [turn, walk, turn, idle, boat] {
            assert_eq!(replay.next(now + Duration::from_secs(1)), Some(expected));
        }
    }

    #[test]
    fn fast_ticks_repeat_and_slow_ticks_skip_only_interior_analog_samples() {
        let mut pads = vec![PadState::default(); 17];
        pads[2].left_x = 0.1;
        pads[3].left_y = 0.2;
        pads[4].left_x = 1.;
        pads[6].right_y = 1.;
        pads[7].right_x = -1.;
        pads[9].buttons = 4;
        pads[10].buttons = 8;
        pads[12].left_trigger = f32::MIN_POSITIVE;
        pads[13].left_trigger = 1.;
        pads[14].right_trigger = 1.;
        let mut replay = Replay::fixture(pads);
        let start = Instant::now();
        let loaded = start + Duration::from_secs(60);
        replay.next(start).unwrap();
        replay.next(loaded).unwrap();
        replay.next(loaded + Duration::from_millis(5)).unwrap();
        assert_eq!(replay.source, [0, 1, 1]);
        let late = loaded + Duration::from_secs(1);
        for expected in [2, 5, 6, 8, 9, 10, 11, 12, 14, 15, 16] {
            replay.next(late).unwrap();
            assert_eq!(replay.source.last(), Some(&expected));
        }
        assert!(replay.complete());
        assert!(replay.next(late).is_none());
    }

    #[test]
    fn prison_walk_starts_on_delivery_and_rounds_without_skipping_edges() {
        let mut pads = vec![PadState::default(); REFERENCE_TICKS];
        pads[FIRST_MOVE].right_x = 0.3;
        pads[FIRST_MOVE + 1].right_x = 1.;
        pads[FIRST_MOVE + 2].right_x = 0.8;
        pads[FIRST_MOVE + 4].left_y = 1.;
        let times = (0..REFERENCE_TICKS as u64).map(|i| i * 36_000).collect();
        let mut replay = Replay::new(pads, times);
        let now = Instant::now();
        replay.source.push(FIRST_MOVE - 1);
        let start = replay.times[FIRST_MOVE];
        replay.anchor(&format!("1 {}", start - 10_000), now);
        let mut sample = |ms| {
            replay.next(now + Duration::from_millis(ms)).unwrap();
            *replay.source.last().unwrap() - (FIRST_MOVE - 1)
        };
        assert_eq!(sample(9), 0); // Never move early.
        assert_eq!(sample(35), 1); // The next actual poll is 25 ms late.
        assert_eq!(sample(51), 1); // 16 ms from delivery.
        assert_eq!(sample(54), 2); // 19 ms, closer to the next sample.
        assert_eq!(sample(89), 3);
        assert_eq!(sample(240), 4); // Release the camera even across a hitch.
        assert_eq!(sample(241), 5); // Then start walking.
    }

    #[test]
    fn camera_integral_corrects_only_nearby_recorded_samples_and_resets_after_stalls() {
        let now = Instant::now();
        let fixture = || {
            let mut pads = vec![PadState::default(); REFERENCE_TICKS];
            for (i, x) in [0.25, 1., 0.75, 0.5, 0.25].into_iter().enumerate() {
                pads[FIRST_MOVE + i].left_x = 0.019607844;
                pads[FIRST_MOVE + i].right_x = x;
            }
            let times = (0..REFERENCE_TICKS as u64).map(|i| i * 40_000).collect();
            let mut replay = Replay::new(pads, times);
            replay.source.push(FIRST_MOVE - 1);
            replay.anchor(&format!("1 {}", replay.times[FIRST_MOVE]), now);
            replay
        };
        let sample = |r: &mut Replay, ms, i| {
            let pad = r.next(now + Duration::from_millis(ms)).unwrap();
            assert_eq!(r.source.last(), Some(&(FIRST_MOVE + i)));
            assert_eq!(pad, r.pads[FIRST_MOVE + i]);
        };
        let mut exact = fixture();
        for i in 0..=5 {
            sample(&mut exact, i as u64 * 40, i);
            assert_eq!(exact.camera_error, [0.; 2]);
        }

        // Holding full deflection from 20 to 70 ms delivers 15 ms too much.
        // Sample 3 instead of 2 offsets that excess without moving the release.
        let mut turn = fixture();
        for (ms, i) in [(0, 0), (20, 1), (70, 3), (110, 3), (160, 4), (200, 5)] {
            sample(&mut turn, ms, i);
        }
        assert_eq!(turn.camera_error, [0.; 2]);

        let mut late = fixture();
        sample(&mut late, 0, 0);
        sample(&mut late, 20, 1);
        sample(&mut late, 69, 2); // Sample 3 is 51 ms ahead.
        assert_eq!(late.camera_error, [15_000., 0.]);
        sample(&mut late, 300, 5);
        assert_eq!(late.camera_error, [0.; 2]);

        let mut walking = fixture();
        walking.pads[FIRST_MOVE + 2..=FIRST_MOVE + 3]
            .iter_mut()
            .for_each(|p| p.left_y = 1.);
        sample(&mut walking, 0, 0);
        sample(&mut walking, 20, 1);
        sample(&mut walking, 70, 2); // Do not skip the start of movement.

        let mut moving = fixture();
        for pad in &mut moving.pads[FIRST_MOVE..=FIRST_MOVE + 3] {
            pad.left_y = 0.04;
        }
        sample(&mut moving, 0, 0);
        sample(&mut moving, 20, 1);
        sample(&mut moving, 70, 2); // Never retime an ongoing movement for a turn.
    }

    #[test]
    fn aim_waits_for_the_scene_and_turns_follow_the_live_poll_interval() {
        let mut pads = vec![PadState::default(); REFERENCE_TICKS];
        pads[AIM..AIM + 3].fill(PadState {
            left_trigger: 1.,
            ..PadState::default()
        });
        pads[AIM + 1].right_x = 0.2;
        pads[AIM + 2].right_x = 0.9;
        pads[AIM + 4].buttons = 4;
        let times = (0..REFERENCE_TICKS as u64).map(|i| i * 40_000).collect();
        let mut replay = Replay::new(pads, times);
        replay.anchors = 1;
        replay.source.push(AIM - 1);
        let now = Instant::now();
        replay.origin = Some((now, replay.times[AIM]));
        replay.next(now).unwrap();
        assert_eq!(replay.source.last(), Some(&(AIM - 1)));
        replay.anchor(&format!("2 {}", replay.times[AIM] - 10_000), now);
        let mut sample = |ms| {
            replay.next(now + Duration::from_millis(ms)).unwrap();
            *replay.source.last().unwrap()
        };
        assert_eq!(sample(9), AIM - 1);
        assert_eq!(sample(35), AIM); // 25 ms late, reset only once.
        assert_eq!(sample(51), AIM);
        assert_eq!(sample(67), AIM + 1); // 32 ms + half a 16 ms poll.
        assert_eq!(sample(95), AIM + 1); // 60 ms + 14 ms is still short.
        assert_eq!(sample(111), AIM + 2);
        assert_eq!(sample(280), AIM + 3); // Never skip the release.
        assert_eq!(sample(281), AIM + 4);
        assert_eq!(sample(282), AIM + 5);
    }

    #[test]
    fn boat_uses_its_first_real_poll_and_plays_to_the_final_timestamp() {
        let neutral = PadState::default();
        let mut pads = vec![neutral; REFERENCE_TICKS];
        let first = PadState {
            right_trigger: 0.01,
            ..neutral
        };
        let held = PadState {
            right_trigger: 0.8,
            ..neutral
        };
        pads[BOAT] = first;
        pads[BOAT + 1..].fill(held);
        let mut replay = Replay::fixture(pads);
        let now = Instant::now();
        replay.source.push(BOAT - 5);
        replay.anchors = 2;
        replay.anchor(&format!("3 {}", replay.times[BOAT]), now);
        let late = now + Duration::from_secs(60);
        assert_eq!(replay.next(late), Some(neutral));
        assert_eq!(replay.source.last(), Some(&(BOAT - 1)));
        assert!(!replay.complete());
        assert_eq!(replay.next(late), Some(first));
        assert_eq!(replay.source.last(), Some(&BOAT));
        assert!(replay.in_active_leg());
        let last = REFERENCE_TICKS - 1;
        let end = late + Duration::from_micros(replay.times[last] - replay.times[BOAT]);
        assert_eq!(replay.next(end - Duration::from_micros(1)), Some(held));
        assert_eq!(replay.source.last(), Some(&(last - 1)));
        assert!(!replay.complete());
        assert_eq!(replay.next(end), Some(held));
        assert_eq!(replay.source.last(), Some(&last));
        assert!(replay.complete());
        assert_eq!(replay.next(end), None);
    }

    #[test]
    fn anchors_gate_all_three_scenes_and_cannot_rewind_or_repeat() {
        let pads = vec![PadState::default(); REFERENCE_TICKS];
        let mut replay = Replay::new(
            pads,
            (0..REFERENCE_TICKS as u64).map(|i| i * 1000).collect(),
        );
        let mut t = Instant::now();
        replay.anchor("1 1000", t);
        replay.next(t).unwrap();
        replay.anchor("1 1000", t);
        replay.next(t).unwrap();
        assert_eq!(replay.anchors, 0);
        for (index, (first, last)) in NEUTRAL.into_iter().enumerate() {
            t += Duration::from_secs(60);
            replay.next(t).unwrap();
            assert_eq!(replay.source.last(), Some(&last));
            assert_eq!(replay.progress(), Some(last + 1));
            replay.next(t).unwrap();
            assert_eq!(replay.progress(), None);
            assert!(!replay.complete());
            let n = index + 1;
            let us = replay.times[first];
            for bad in [
                String::new(),
                format!("{n} {us} extra"),
                format!("{n} {}", us - 1),
                format!("{n} {}", replay.times[last + 1] + 1),
                format!("{} {us}", n + 1),
            ] {
                replay.anchor(&bad, t);
                assert_eq!(replay.anchors, index);
            }
            replay.anchor(&format!("{n} {us}"), t);
            replay.anchor(&format!("{n} {}", replay.times[last + 1]), t);
            assert_eq!(replay.anchors, n);
            assert_eq!(replay.origin, Some((t, us)));
            // A backward correction must hold the neutral state, not rewind.
            t += Duration::from_millis((last - first) as u64);
            replay.next(t).unwrap();
            assert_eq!(replay.source.last(), Some(&last));
            t += Duration::from_millis(1);
            replay.next(t).unwrap();
            assert_eq!(replay.source.last(), Some(&(last + 1)));
            if let Some(&(next, _)) = NEUTRAL.get(n) {
                replay.anchor(&format!("{} {}", n + 1, replay.times[next]), t);
                assert_eq!(replay.anchors, n);
            }
        }
        assert!(replay.anchored());
        assert_eq!(replay.source.last(), Some(&BOAT));
        assert!(!replay.complete());
        t += Duration::from_secs(60);
        replay.next(t).unwrap();
        assert_eq!(replay.source.last(), Some(&(REFERENCE_TICKS - 1)));
        assert!(replay.next(t).is_none());
        assert!(replay.complete());
    }
}
