//! Exclusive shader-signature intervals inside the title's lighting phase.
use super::Ticks;
use crate::cardzones::{LIGHTING_DISPATCH, LIGHTING_DRAW, LIGHTING_OVERFLOW, MarkName};
use crate::draw::lighting_probe::{PIXEL, VERTEX};
use std::borrow::Cow;
use std::collections::HashMap;

// Per queue and reporting window. These limits apply after GPU timestamps land.
const TRACKED_SIGNATURES: usize = 4096;
const REPORTED_SIGNATURES: usize = 128;
const V7_SIGNATURE_LIMIT: usize = 128;
const ACTIVATE_RAYS: &str = "lighting dispatch compute 39f0e9aeb156a61c";

struct SignatureCost {
    ticks: Ticks,
    beyond_v7_cap: bool,
}

#[derive(Default)]
pub(super) struct Breakdown {
    signatures: HashMap<Cow<'static, str>, SignatureCost>,
    unclassified: Ticks,
    marker_capacity: Ticks,
    longest_tail: u64,
    tail_start: Option<std::sync::Arc<str>>,
    signature_capacity: Ticks,
}

fn signature(name: &str) -> Option<(&'static str, &str)> {
    name.strip_prefix(LIGHTING_DRAW)
        .map(|id| ("graphics", id))
        .or_else(|| {
            name.strip_prefix(LIGHTING_DISPATCH)
                .map(|id| ("compute", id))
        })
        .filter(|(_, id)| !id.is_empty())
}

impl Breakdown {
    pub(super) fn record(&mut self, mark: &MarkName, duration: u64) {
        let name = mark.as_str();
        let target = if name == LIGHTING_OVERFLOW {
            // Report only the starting signature of the longest mixed interval.
            // Later lighting re-entries can already be capped and have no hint.
            if duration > self.longest_tail {
                self.longest_tail = duration;
                self.tail_start = match mark {
                    MarkName::LightingTail(first) => Some(first.clone()),
                    _ => None,
                };
            }
            &mut self.marker_capacity
        } else if let Some(cost) = self.signatures.get_mut(name) {
            cost.ticks.add(duration);
            return;
        } else if signature(name).is_none() {
            &mut self.unclassified
        } else if self.signatures.len() < TRACKED_SIGNATURES {
            let beyond_v7_cap = self.signatures.len() >= V7_SIGNATURE_LIMIT;
            &mut self
                .signatures
                .entry(Cow::Owned(name.to_owned()))
                .or_insert(SignatureCost {
                    ticks: Ticks::default(),
                    beyond_v7_cap,
                })
                .ticks
        } else {
            &mut self.signature_capacity
        };
        target.add(duration);
    }

    fn rows(&self) -> Vec<(&str, &str, Ticks, Option<bool>)> {
        let mut rows = Vec::with_capacity(self.signatures.len() + 4);
        for (name, cost) in &self.signatures {
            if let Some((kind, id)) = signature(name) {
                rows.push((kind, id, cost.ticks, Some(cost.beyond_v7_cap)));
            }
        }
        let order =
            |&(kind, id, ticks, _): &(_, _, Ticks, _)| (std::cmp::Reverse(ticks.total), kind, id);
        let mut ranked_tail = Ticks::default();
        if rows.len() > REPORTED_SIGNATURES {
            // The key includes the full signature. Partitioning keeps exactly the
            // same top rows and avoids sorting the hidden tail on every report.
            rows.select_nth_unstable_by_key(REPORTED_SIGNATURES, order);
            for (_, _, ticks, _) in rows.drain(REPORTED_SIGNATURES..) {
                ranked_tail.total += ticks.total;
                ranked_tail.count += ticks.count;
            }
        }
        for (name, ticks) in [
            ("ranked_tail", ranked_tail),
            ("unclassified", self.unclassified),
            ("marker_capacity", self.marker_capacity),
            ("signature_capacity", self.signature_capacity),
        ] {
            if ticks.count > 0 {
                rows.push(("remainder", name, ticks, None));
            }
        }
        rows.sort_unstable_by_key(order);
        rows
    }

    pub(super) fn report(
        &self,
        window: u64,
        queue: &str,
        hz: Option<u64>,
        frames: u64,
        parent: Ticks,
    ) {
        let rows = self.rows();
        let accounted_ticks: u64 = rows.iter().map(|row| row.2.total).sum();
        // Read the full window map before the top-128 display cutoff.
        let pair_key = format!("{LIGHTING_DRAW}vertex {VERTEX} + pixel {PIXEL}");
        let pair = self
            .signatures
            .get(pair_key.as_str())
            .map(|cost| cost.ticks)
            .unwrap_or_default();
        let activate_rays = self
            .signatures
            .get(ACTIVATE_RAYS)
            .map(|cost| cost.ticks)
            .unwrap_or_default();
        let beyond_v7_cap_ticks: u64 = self
            .signatures
            .values()
            .filter(|cost| cost.beyond_v7_cap)
            .map(|cost| cost.ticks.total)
            .sum();
        tracing::info!(
            window, queue, title_presents = frames, lighting_ticks = parent.total,
            lighting_ms_per_present = %parent.per_frame(hz, frames), lighting_spans = parent.count,
            accounted_ticks, detail_rows = rows.len(), tracked_signatures = self.signatures.len(),
            marker_capacity_ticks = self.marker_capacity.total, marker_capacity_spans = self.marker_capacity.count,
            marker_capacity_max_span_ticks = self.longest_tail,
            marker_capacity_max_span_start = self.tail_start.as_deref().unwrap_or("unknown"),
            signature_limit = TRACKED_SIGNATURES, reported_signatures = self.signatures.len().min(REPORTED_SIGNATURES),
            beyond_v7_cap_ticks, pair_ticks = pair.total, pair_spans = pair.count,
            pair_ms_per_present = %pair.per_frame(hz, frames),
            activate_rays_ticks = activate_rays.total, activate_rays_spans = activate_rays.count,
            activate_rays_ms_per_present = %activate_rays.per_frame(hz, frames), "GPU lighting timings"
        );
        for (index, (kind, signature, ticks, beyond_v7_cap)) in rows.into_iter().enumerate() {
            tracing::info!(
                window, queue, rank = index + 1, kind, signature, ticks = ticks.total,
                ms_per_present = %ticks.per_frame(hz, frames), spans = ticks.count, beyond_v7_cap,
                "GPU lighting breakdown"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cardzones::{LIGHTING_PHASE, Mark, PASS_OVERFLOW, START};

    #[test]
    fn capped_intervals_never_credit_the_starting_shader() {
        let mut detail = Breakdown::default();
        let label = "lighting draw vertex test";
        let tail = MarkName::LightingTail(label.into());
        assert_eq!(tail.as_str(), LIGHTING_OVERFLOW);
        assert_eq!(tail.to_cow(), LIGHTING_OVERFLOW);
        detail.record(&tail, 10);
        detail.record(&MarkName::Lighting(label.into()), 4);
        assert_eq!(detail.tail_start.as_deref(), Some(label));
        detail.record(&MarkName::Text(Cow::Borrowed(LIGHTING_OVERFLOW)), 12);
        assert!(detail.tail_start.is_none());
        assert_eq!(detail.longest_tail, 12);
        assert_eq!(detail.marker_capacity.total, 22);
        assert_eq!(detail.signatures[label].ticks.total, 4);
    }

    #[test]
    fn only_accepted_parent_ticks_are_split_even_at_capacity() {
        let mut passes = super::super::Breakdown {
            lighting: Some(Breakdown::default()),
            ..Default::default()
        };
        let mut record = |scope, name: Cow<'static, str>, ticks| passes.record(&Mark { scope, name: name.into() }, ticks);
        let phase = Some(LIGHTING_PHASE);
        let draw = || format!("{LIGHTING_DRAW}shader-a").into();
        record(phase, draw(), 5);
        record(phase, format!("{LIGHTING_DISPATCH}shader-a").into(), 7);
        for id in 2..TRACKED_SIGNATURES {
            record(phase, format!("{LIGHTING_DRAW}shader-{id}").into(), 1);
        }
        // A late but expensive signature must outrank cheaper early arrivals.
        record(phase, format!("{LIGHTING_DRAW}shader-129").into(), 20);
        record(phase, format!("{LIGHTING_DRAW}new").into(), 3);
        record(phase, draw(), 4);
        record(phase, LIGHTING_OVERFLOW.into(), 8);
        record(phase, "title phase work".into(), 6);
        // These are separate v6 parent buckets, even with a lighting scope/name.
        record(phase, "layer: setup".into(), 101);
        record(phase, START.into(), 102);
        record(phase, PASS_OVERFLOW.into(), 103);
        record(Some("phase 2"), draw(), 104);

        let rows = passes.lighting.as_ref().unwrap().rows();
        let parent = passes.hot[0];
        assert_eq!(rows.len(), REPORTED_SIGNATURES + 4);
        assert_eq!(rows[0].1, "ranked_tail");
        assert_eq!(
            rows[0].2.count,
            (TRACKED_SIGNATURES - REPORTED_SIGNATURES) as u64
        );
        assert_eq!(
            (rows[1].1, rows[1].2.total, rows[1].3),
            ("shader-129", 21, Some(true))
        );
        assert_eq!(
            (rows[2].0, rows[2].1, rows[2].2.count, rows[2].3),
            ("graphics", "shader-a", 2, Some(false))
        );
        assert_eq!(rows[3].1, "marker_capacity");
        assert_eq!((rows[4].0, rows[4].1), ("compute", "shader-a"));
        assert_eq!(rows[5].1, "unclassified");
        assert_eq!(rows[6].1, "signature_capacity");
        assert_eq!(parent.total, TRACKED_SIGNATURES as u64 + 51);
        assert_eq!(
            rows.iter().map(|row| row.2.total).sum::<u64>(),
            parent.total
        );
        assert_eq!(
            rows.iter().map(|row| row.2.count).sum::<u64>(),
            parent.count
        );
    }
}
