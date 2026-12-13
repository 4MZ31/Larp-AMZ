//! Exclusive attribution of the same landed GPU spans as the stage render sum.
mod lighting;

use super::Ticks;
use crate::cardzones::{AFTER_UPSCALER, LIGHTING_PHASE, Mark, PASS_OVERFLOW, START};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

// Bound both the interval map and log volume when every shader or target differs.
const MAX_SIGNATURES: usize = 128;
// The build-specific renderer hook accepts at most 256 phase objects.
const MAX_TITLE_PHASES: usize = 256;

// Keep counters for these busy passes inline, avoiding both map lookups on every
// landed lighting signature. Charge them the same slots as any other pass.
const PHASE_36: &str = "phase 36";
const RT_BUILDS: &str = "layer: ray-tracing structure builds";
const HOT_PASSES: [(&str, &str); 3] = [
    ("title_phase", LIGHTING_PHASE),
    ("title_phase", PHASE_36),
    ("layer", RT_BUILDS),
];

#[derive(Default)]
pub(super) struct Breakdown {
    hot: [Ticks; HOT_PASSES.len()],
    longest_span: [u64; HOT_PASSES.len()],
    groups: BTreeMap<&'static str, HashMap<Cow<'static, str>, Ticks>>,
    unclassified: Ticks,
    marker_overflow: Ticks,
    name_overflow: Ticks,
    lighting: Option<lighting::Breakdown>,
}

impl Breakdown {
    pub(super) fn configured() -> Self {
        Self {
            lighting: super::lighting_times().then(lighting::Breakdown::default),
            ..Self::default()
        }
    }

    pub(super) fn record(&mut self, mark: &Mark, duration: u64) {
        let name = mark.name.as_str();
        if name == PASS_OVERFLOW {
            self.marker_overflow.add(duration);
            return;
        }
        if matches!(name, START | AFTER_UPSCALER) {
            self.unclassified.add(duration);
            return;
        }
        let (source, phase) = if name.starts_with("layer:") {
            ("layer", None)
        } else if let Some(scope) = mark.scope {
            ("title_phase", Some(scope))
        } else {
            // Recorded target layout or shader signature when the title has no named phase.
            ("work_signature", None)
        };
        let label = phase.unwrap_or(name);
        let cap = if phase.is_some() {
            MAX_TITLE_PHASES
        } else {
            MAX_SIGNATURES
        };
        let hot = match (source, label) {
            ("title_phase", LIGHTING_PHASE) => Some(0),
            ("title_phase", PHASE_36) => Some(1),
            ("layer", RT_BUILDS) => Some(2),
            _ => None,
        };
        // Only computed on a new label.
        let reserved = |hot: &[Ticks]| {
            HOT_PASSES.iter().zip(hot)
                .filter(|((group, _), ticks)| *group == source && ticks.count > 0)
                .count()
        };
        if let Some(i) = hot {
            if self.hot[i].count == 0
                && self.groups.get(source).map_or(0, HashMap::len) + reserved(&self.hot) >= cap
            {
                self.name_overflow.add(duration);
                return;
            }
            self.hot[i].add(duration);
            self.longest_span[i] = self.longest_span[i].max(duration);
            if i == 0 {
                if let Some(lighting) = &mut self.lighting {
                    lighting.record(&mark.name, duration);
                }
            }
            return;
        }
        let group = self.groups.entry(source).or_default();
        if let Some(value) = group.get_mut(label) {
            value.add(duration);
        } else if group.len() + reserved(&self.hot) < cap {
            group.insert(
                phase.map(Cow::Borrowed).unwrap_or_else(|| mark.name.to_cow()),
                Ticks {
                    total: duration,
                    count: 1,
                },
            );
        } else {
            self.name_overflow.add(duration);
        }
    }

    pub(super) fn report(
        &self,
        window: u64,
        queue: &str,
        hz: Option<u64>,
        frames: u64,
        render: Ticks,
    ) {
        let mut rows = Vec::new();
        for (&source, group) in &self.groups {
            for (name, &ticks) in group {
                rows.push((source, name.as_ref(), ticks));
            }
        }
        for ((source, name), ticks) in HOT_PASSES.into_iter().zip(self.hot) {
            if ticks.count > 0 {
                rows.push((source, name, ticks));
            }
        }
        for (name, ticks) in [
            ("unclassified", self.unclassified),
            ("marker_capacity", self.marker_overflow),
            ("name_capacity", self.name_overflow),
        ] {
            if ticks.count > 0 {
                rows.push(("remainder", name, ticks));
            }
        }
        rows.sort_unstable_by_key(|&(source, name, ticks)| {
            (std::cmp::Reverse(ticks.total), source, name)
        });
        tracing::info!(
            window, queue, title_presents = frames, pass_rows = rows.len(), render_ticks = render.total,
            lighting_max_span_ticks = self.longest_span[0], phase36_max_span_ticks = self.longest_span[1],
            rt_builds_max_span_ticks = self.longest_span[2],
            render_ms_per_present = %render.per_frame(hz, frames), "GPU render pass timings"
        );
        for (rank, (source, name, ticks)) in rows.into_iter().enumerate() {
            tracing::info!(
                window, queue, rank = rank + 1, source, pass = name, ticks = ticks.total,
                ms_per_present = %ticks.per_frame(hz, frames), spans = ticks.count, "GPU render pass"
            );
        }
        if let Some(lighting) = &self.lighting {
            lighting.report(window, queue, hz, frames, self.hot[0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_counters_share_the_existing_caps_and_preserve_scope() {
        let mut passes = Breakdown::default();
        let phase = Some(LIGHTING_PHASE);
        let work = Mark { scope: phase, name: Cow::Borrowed("work").into() };
        let group = passes.groups.entry("title_phase").or_default();
        for i in 1..MAX_TITLE_PHASES {
            group.insert(Cow::Owned(format!("other {i}")), Ticks::default());
        }
        passes.record(&work, 14);
        passes.record(&Mark { scope: Some(PHASE_36), name: Cow::Borrowed("work").into() }, 6);
        passes.record(&Mark { scope: Some("last"), name: Cow::Borrowed("work").into() }, 7);
        passes.record(&Mark { scope: phase, name: Cow::Borrowed(RT_BUILDS).into() }, 8);
        passes.record(&work, 3);
        assert_eq!(passes.name_overflow.total, 13);
        assert_eq!((passes.hot[0].total, passes.hot[0].count), (17, 2));
        assert_eq!(passes.hot[2].total, 8);
        assert_eq!(passes.longest_span, [14, 0, 8]);
    }

    #[test]
    fn every_render_tick_has_one_bucket_even_at_capacity() {
        let mut passes = Breakdown::default();
        let mark = |scope, name: Cow<'static, str>| Mark { scope, name: name.into() };
        let phase = Some("example phase");
        let title = mark(phase, "title phase work".into());
        passes.record(&title, 4);
        for (name, ticks) in [
            (START, 1),
            (AFTER_UPSCALER, 2),
            (PASS_OVERFLOW, 3),
            ("layer: setup", 5),
        ] {
            passes.record(&mark(phase, name.into()), ticks);
        }
        passes.record(&mark(None, "draws 640x480, depth only".into()), 9);
        for shader in 0..MAX_SIGNATURES {
            passes.record(&mark(None, format!("cs {shader}").into()), 1);
        }
        passes.record(&title, 6);

        assert_eq!(passes.groups["work_signature"].len(), MAX_SIGNATURES);
        assert_eq!(passes.groups["title_phase"]["example phase"].total, 10);
        assert_eq!(passes.groups["layer"]["layer: setup"].total, 5);
        assert_eq!(
            passes.groups["work_signature"]["draws 640x480, depth only"].total,
            9
        );
        assert_eq!(passes.unclassified.total, 3);
        assert_eq!(passes.marker_overflow.total, 3);
        assert_eq!(passes.name_overflow.total, 1);
        let named: u64 = passes
            .groups
            .values()
            .flat_map(|group| group.values())
            .map(|v| v.total)
            .sum();
        assert_eq!(
            named
                + passes.unclassified.total
                + passes.marker_overflow.total
                + passes.name_overflow.total,
            30 + MAX_SIGNATURES as u64
        );
    }
}
