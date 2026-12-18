//! Recorded time at each simulation tick, independent of render tokens.

use super::{PadState, REFERENCE_TICKS};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, Instant};

const REFERENCE_US: u64 = 1_242_353_321;
const TIMING_BLAKE3: &str = "b34f8a4c81754b2288837e74bd4e13bd1a72cf96f7995035d5e04b121c1ebcb8";

// Inclusive neutral regions. An anchor may date the first active sample,
// but that sample cannot be published before the anchor arrives.
pub(super) const HANDOFF: usize = 31_305;
const NEUTRAL: [(usize, usize); 3] = [(1, 12_586), (17_170, 20_314), (22_822, HANDOFF - 1)];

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

/// Keep every press and release visible for at least one simulation tick,
/// even if several analog samples have elapsed between two input jobs.
fn edge(a: PadState, b: PadState) -> bool {
    a.buttons != b.buttons
        || (a.left_trigger > 0.) != (b.left_trigger > 0.)
        || (a.right_trigger > 0.) != (b.right_trigger > 0.)
        || (a.left_x == 0. && a.left_y == 0.) != (b.left_x == 0. && b.left_y == 0.)
        || (a.right_x == 0. && a.right_y == 0.) != (b.right_x == 0. && b.right_y == 0.)
}

pub(super) struct Replay {
    pads: Vec<PadState>,
    pub(super) times: Vec<u64>,
    pub(super) source: Vec<usize>,
    origin: Option<(Instant, u64)>,
    anchors: usize,
}

impl Replay {
    pub(super) fn load(dir: &Path, pads: Vec<PadState>) -> io::Result<Self> {
        Ok(Self::new(pads, load(dir)?))
    }

    fn new(pads: Vec<PadState>, times: Vec<u64>) -> Self {
        assert_eq!(pads.len(), times.len());
        Self {
            pads,
            times,
            source: Vec::new(),
            origin: None,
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
        tracing::info!("benchmark: anchor {number} source_us={us}");
    }

    pub(super) fn anchored(&self) -> bool {
        self.anchors == NEUTRAL.len()
    }

    // Only the duration of the validated tail is used. Its inputs stay private
    // to the recording and are never published during the player's turn.
    pub(super) fn manual_duration(&self) -> Duration {
        Duration::from_micros(self.times[REFERENCE_TICKS - 1] - self.times[HANDOFF])
    }

    pub(super) fn next(&mut self, now: Instant) -> Option<PadState> {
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
                // Never read the first boat command. Even a hitch across that
                // boundary must leave the final neutral sample up for a tick.
                if self.anchored() && i == HANDOFF - 1 && target >= self.times[HANDOFF] {
                    return None;
                }
                let end = NEUTRAL
                    .get(self.anchors)
                    .map_or(HANDOFF - 1, |&(_, last)| last);
                // Walk forward only. Repeating the current sample after an
                // earlier anchor avoids replaying any edge twice.
                while i < end && self.times.get(i + 1).is_some_and(|&t| t <= target) {
                    i += 1;
                    if edge(self.pads[i - 1], self.pads[i]) {
                        break;
                    }
                }
                i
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
        self.source
            .last()
            .is_some_and(|i| i + 1 == self.pads.len() || (self.anchored() && i + 1 == HANDOFF))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn late_tick_never_crosses_into_the_boat_or_skips_the_last_neutral_sample() {
        let neutral = PadState::default();
        let mut pads = vec![neutral; REFERENCE_TICKS];
        pads[HANDOFF].right_trigger = 1.;
        let mut replay = Replay::fixture(pads);
        let now = Instant::now();
        replay.source.push(HANDOFF - 5);
        replay.anchors = 2;
        replay.anchor(&format!("3 {}", replay.times[HANDOFF]), now);
        let late = now + Duration::from_secs(60);
        assert_eq!(replay.next(late), Some(neutral));
        assert_eq!(replay.next(late), None);
        assert_eq!(replay.source, [HANDOFF - 5, HANDOFF - 1]);
        assert!(replay.complete());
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
            if let Some(&(next, _)) = NEUTRAL.get(n) {
                replay.next(t).unwrap();
                assert_eq!(replay.source.last(), Some(&(last + 1)));
                replay.anchor(&format!("{} {}", n + 1, replay.times[next]), t);
                assert_eq!(replay.anchors, n);
            } else {
                assert!(replay.next(t).is_none());
                assert_eq!(replay.source.last(), Some(&last));
            }
        }
        assert!(replay.anchored());
        assert!(replay.next(t + Duration::from_secs(60)).is_none());
        assert!(replay.complete());
    }
}
