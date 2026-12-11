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

#[derive(Default)]
pub(super) struct Breakdown {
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
        let name = mark.name.as_ref();
        if name == PASS_OVERFLOW {
            self.marker_overflow.add(duration);
            return;
        }
        if matches!(name, START | AFTER_UPSCALER) {
            self.unclassified.add(duration);
            return;
        }
        let (source, label) = if name.starts_with("layer:") {
            ("layer", &mark.name)
        } else if let Some(scope) = mark.scope {
            ("title_phase", &Cow::Borrowed(scope))
        } else {
            // Recorded target layout or shader signature when the title has no named phase.
            ("work_signature", &mark.name)
        };
        let cap = if source == "title_phase" {
            MAX_TITLE_PHASES
        } else {
            MAX_SIGNATURES
        };
        let group = self.groups.entry(source).or_default();
        if let Some(value) = group.get_mut(label.as_ref()) {
            value.add(duration);
        } else if group.len() < cap {
            group.insert(
                label.clone(),
                Ticks {
                    total: duration,
                    count: 1,
                },
            );
        } else {
            self.name_overflow.add(duration);
            return;
        }
        // Only subdivide intervals actually credited to the named parent above.
        if source == "title_phase" && mark.scope == Some(LIGHTING_PHASE) {
            if let Some(lighting) = &mut self.lighting {
                lighting.record(&mark.name, duration);
            }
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
            render_ms_per_present = %render.per_frame(hz, frames), "GPU render pass timings"
        );
        for (rank, (source, name, ticks)) in rows.into_iter().enumerate() {
            tracing::info!(
                window, queue, rank = rank + 1, source, pass = name, ticks = ticks.total,
                ms_per_present = %ticks.per_frame(hz, frames), spans = ticks.count, "GPU render pass"
            );
        }
        if let Some(lighting) = &self.lighting {
            let parent = self
                .groups
                .get("title_phase")
                .and_then(|group| group.get(LIGHTING_PHASE))
                .copied()
                .unwrap_or_default();
            lighting.report(window, queue, hz, frames, parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_render_tick_has_one_bucket_even_at_capacity() {
        let mut passes = Breakdown::default();
        let mark = |scope, name| Mark { scope, name };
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
