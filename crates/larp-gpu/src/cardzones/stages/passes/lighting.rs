//! Exclusive shader-signature intervals inside the title's lighting phase.
use super::Ticks;
use crate::cardzones::{LIGHTING_DISPATCH, LIGHTING_DRAW, LIGHTING_OVERFLOW, MarkName};
use crate::draw::lighting_probe::{PIXEL, VERTEX};
use std::collections::HashMap;
use std::sync::Arc;

// Per queue and reporting window. These limits apply after GPU timestamps land.
const TRACKED_SIGNATURES: usize = 4096;
const REPORTED_SIGNATURES: usize = 128;
const V7_SIGNATURE_LIMIT: usize = 128;
const ACTIVATE_RAYS: &str = "lighting dispatch compute 39f0e9aeb156a61c";
// CS_IrradianceCache_Shade measured on the night route. Count it in every scene.
const NIGHT_COMPUTE: &str = "lighting dispatch compute a53a7977fe762268";

// A busy five-second RX 7800 XT window contained 83,572 spans for 445
// signatures. Use a 4 KiB direct index on the landing thread. Zero means
// empty. Every entry refers to an immutable label owned by this window.
const SLOTS: usize = 2048;
const _: () = assert!(TRACKED_SIGNATURES <= u16::MAX as usize);

fn slot(label: &str) -> usize {
    let address = label.as_ptr() as usize;
    ((address >> 4) ^ (address >> 15)) % SLOTS
}

struct SignatureCost {
    label: Arc<str>,
    ticks: Ticks,
}

#[derive(Default)]
pub(super) struct Breakdown {
    signatures: HashMap<Arc<str>, usize>,
    costs: Vec<SignatureCost>,
    recent: Vec<u16>,
    direct_hits: u64,
    unclassified: Ticks,
    marker_capacity: Ticks,
    longest_tail: u64,
    tail_start: Option<Arc<str>>,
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
        // Most PSOs keep the same Arc across frames. Never use an address
        // alone as identity: check the owning Arc on every hit. On a
        // collision or a different PSO, the full label is authoritative.
        if let MarkName::Lighting(label) = mark {
            let slot = slot(label);
            if self.recent.is_empty() {
                self.recent.resize(SLOTS, 0);
            }
            if let Some(i) = self.recent[slot].checked_sub(1) {
                let cost = &mut self.costs[usize::from(i)];
                if Arc::ptr_eq(&cost.label, label) || cost.label.as_ref() == label.as_ref() {
                    cost.ticks.add(duration);
                    self.direct_hits += 1;
                    return;
                }
            }
        }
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
        } else if let Some(&i) = self.signatures.get(name) {
            // A collision used to defeat the direct lookup for the rest
            // of the window. Repair it for the most recent PSO, including
            // a distinct allocation with the same full shader signature.
            if let MarkName::Lighting(label) = mark {
                self.recent[slot(label)] = (i + 1) as u16;
            }
            self.costs[i].ticks.add(duration);
            return;
        } else if signature(name).is_none() {
            &mut self.unclassified
        } else if self.signatures.len() < TRACKED_SIGNATURES {
            let i = self.costs.len();
            let label = match mark {
                MarkName::Lighting(label) => {
                    self.recent[slot(label)] = (i + 1) as u16;
                    label.clone()
                }
                _ => Arc::from(name),
            };
            self.signatures.insert(label.clone(), i);
            self.costs.push(SignatureCost { label, ticks: Ticks::default() });
            &mut self.costs[i].ticks
        } else {
            &mut self.signature_capacity
        };
        target.add(duration);
    }

    fn rows(&self) -> Vec<(&str, &str, Ticks, Option<bool>)> {
        let mut rows = Vec::with_capacity(self.signatures.len() + 4);
        for (i, cost) in self.costs.iter().enumerate() {
            if let Some((kind, id)) = signature(&cost.label) {
                rows.push((kind, id, cost.ticks, Some(i >= V7_SIGNATURE_LIMIT)));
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

    fn measured(&self, label: &str) -> Ticks {
        self.signatures.get(label).map(|&i| self.costs[i].ticks).unwrap_or_default()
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
        let pair = self.measured(&pair_key);
        let activate_rays = self.measured(ACTIVATE_RAYS);
        let night = self.measured(NIGHT_COMPUTE);
        let beyond_v7_cap_ticks: u64 = self
            .costs
            .iter()
            .skip(V7_SIGNATURE_LIMIT)
            .map(|cost| cost.ticks.total)
            .sum();
        tracing::info!(
            window, queue, title_presents = frames, lighting_ticks = parent.total,
            lighting_ms_per_present = %parent.per_frame(hz, frames), lighting_spans = parent.count,
            accounted_ticks, detail_rows = rows.len(), tracked_signatures = self.signatures.len(),
            signature_direct_hits = self.direct_hits,
            marker_capacity_ticks = self.marker_capacity.total, marker_capacity_spans = self.marker_capacity.count,
            marker_capacity_max_span_ticks = self.longest_tail,
            marker_capacity_max_span_start = self.tail_start.as_deref().unwrap_or("unknown"),
            signature_limit = TRACKED_SIGNATURES, reported_signatures = self.signatures.len().min(REPORTED_SIGNATURES),
            beyond_v7_cap_ticks, pair_ticks = pair.total, pair_spans = pair.count,
            pair_ms_per_present = %pair.per_frame(hz, frames),
            night_compute_ticks = night.total, night_compute_spans = night.count,
            night_compute_ms_per_present = %night.per_frame(hz, frames),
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
    use std::borrow::Cow;
    use crate::cardzones::{LIGHTING_PHASE, Mark, PASS_OVERFLOW, START};

    #[test]
    fn night_compute_survives_ranking_without_charging_the_overflow() {
        let mut detail = Breakdown::default();
        for i in 0..REPORTED_SIGNATURES {
            detail.record(&MarkName::Lighting(format!("{LIGHTING_DISPATCH}compute {i}").into()), 100);
        }
        let mark = MarkName::Lighting(NIGHT_COMPUTE.into());
        detail.record(&mark, 4);
        detail.record(&mark, 6);
        detail.record(&MarkName::LightingTail(NIGHT_COMPUTE.into()), 30);
        assert!(detail.rows().iter().any(|r| r.1 == "ranked_tail" && r.2.total == 10));
        let actual = detail.measured(NIGHT_COMPUTE);
        assert_eq!((actual.count, actual.total), (2, 10));
        assert_eq!(detail.measured(ACTIVATE_RAYS).count, 0);
    }

    #[test]
    fn direct_lookup_checks_identity_and_combines_equal_labels() {
        let mut detail = Breakdown::default();
        let first = MarkName::Lighting(ACTIVATE_RAYS.into());
        let second = MarkName::Lighting("lighting draw vertex test".into());
        detail.record(&first, 5);
        detail.record(&first, 7);
        assert_eq!(detail.direct_hits, 1);
        detail.record(&second, 11);
        // Force a collision regardless of allocator alignment.
        detail.recent[slot(first.as_str())] = 2;
        detail.record(&first, 13);
        assert_eq!(detail.recent[slot(first.as_str())], 1);
        assert_eq!(detail.direct_hits, 1);
        detail.record(&first, 17);
        let variant = MarkName::Lighting(ACTIVATE_RAYS.into());
        detail.recent[slot(variant.as_str())] = 0;
        detail.record(&variant, 2);
        detail.record(&variant, 3);
        assert_eq!(detail.direct_hits, 3);
        assert_eq!(detail.signatures.len(), 2);
        let rows = detail.rows();
        assert_eq!((rows[0].2.total, rows[0].2.count), (47, 6));
        assert_eq!((rows[1].2.total, rows[1].2.count), (11, 1));
    }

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
        assert_eq!(detail.costs[detail.signatures[label]].ticks.total, 4);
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
