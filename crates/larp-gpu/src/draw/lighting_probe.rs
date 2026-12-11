//! Sparse CPU-side observations for the two shaders selected by the lighting benchmark.
use super::{HostPipeline, Root, State, This, View};
use crate::pipeline::host::Stage;
use larp_shader::RootType;
use std::sync::atomic::{AtomicU32, Ordering};

pub(crate) const VERTEX: &str = "25ebc92075b62822";
pub(crate) const PIXEL: &str = "48e74d16cbfa45e3";

pub(crate) fn matches(stages: &[Stage]) -> bool {
    matches!(stages, [vs, ps] if vs.shader.stage == "vertex" && vs.shader.hash == VERTEX
        && ps.shader.stage == "pixel" && ps.shader.hash == PIXEL)
}

pub(super) enum Geometry {
    Draw {
        vertices: u32,
        instances: u32,
    },
    Indexed {
        indices: u32,
        instances: u32,
    },
    Indirect {
        indexed: bool,
        max: u32,
        stride: u32,
    },
}

fn shape(object: usize) -> String {
    if crate::resource::is_resource(object as This) {
        crate::resource::shape(object as This)
    } else {
        "no texture".to_owned()
    }
}

// Report the base descriptor of a declared table range. A shader may index
// elsewhere within that range; its per-pixel choices are not available here.
fn binding(view: Option<View>) -> String {
    match view {
        // A copied base descriptor does not hold a reference to its resource.
        Some(View::Shader(_, desc) | View::Unordered(_, _, desc)) => match desc {
            Some(words) => format!("view_format={} view_dimension={}", words[0], words[1]),
            None => "default resource view".into(),
        },
        Some(View::Placed(_, resource, desc)) => {
            match crate::resource::placed_host_desc(&resource) {
                Some(d) => format!(
                    "placed {}x{}x{} view_format={}",
                    d.Width, d.Height, d.DepthOrArraySize, desc[0]
                ),
                None => format!("placed buffer view_format={}", desc[0]),
            }
        }
        Some(View::Constant(_, bytes)) => format!("cbv bytes={bytes}"),
        Some(View::Sampler(_) | View::ConsoleSampler(_)) => "sampler".into(),
        None => "no recorded view".into(),
    }
}

pub(super) fn sample(state: &State, pipeline: &HostPipeline, geometry: Geometry) {
    // At most three observations per draw kind for the whole run. Once the
    // last sample is taken there are no more increments, allocations or locks.
    static COUNTS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    let kind = match geometry {
        Geometry::Draw { .. } => 0,
        Geometry::Indexed { .. } => 1,
        Geometry::Indirect { indexed, .. } => 2 + usize::from(indexed),
    };
    let count = &COUNTS[kind];
    if count.load(Ordering::Relaxed) >= 1024 {
        return;
    }
    let ordinal = count.fetch_add(1, Ordering::Relaxed) + 1;
    if !matches!(ordinal, 1 | 64 | 1024) {
        return;
    }
    let draw = match geometry {
        Geometry::Draw {
            vertices,
            instances,
        } => format!("draw vertices={vertices} instances={instances}"),
        Geometry::Indexed { indices, instances } => {
            format!("indexed indices={indices} instances={instances}")
        }
        Geometry::Indirect {
            indexed,
            max,
            stride,
        } => format!("indirect indexed={indexed} max_records={max} stride={stride}"),
    };
    let targets: Vec<_> = state
        .target_views
        .iter()
        .map(|view| {
            (
                shape(view.resource as usize),
                view.desc().map(|d| d.Format.0),
            )
        })
        .collect();
    let depth = state.depth_view.as_ref().map(|view| {
        (
            shape(view.resource as usize),
            view.depth_desc().map(|d| d.Format.0),
        )
    });
    let viewports: Vec<_> = state
        .viewports
        .iter()
        .map(|v| (v.TopLeftX, v.TopLeftY, v.Width, v.Height))
        .collect();
    let scissors: Vec<_> = state
        .scissors
        .iter()
        .map(|r| (r.left, r.top, r.right, r.bottom))
        .collect();
    tracing::info!(
        vs = VERTEX, ps = PIXEL, phase = "phase 1: lighting", ordinal, draw,
        topology = state.topology, ?targets, ?depth, ?viewports, ?scissors,
        pipeline_state = %pipeline.state, samples = pipeline.samples, "GPU lighting pair context"
    );
    for stage in &pipeline.stages {
        let used = &stage.translated().used;
        let resources: Vec<_> = used
            .iter()
            .take(32)
            .map(|u| {
                let root = state.graphics.get(usize::from(u.slot));
                let base = match (u.root, root) {
                    (RootType::Table, Some(Root::Table(table))) => {
                        let handle = table.checked_add(u64::from(u.table_offset_dwords) * 4);
                        let slot = handle.filter(|&h| {
                            state.heap_of(h).is_some_and(|heap| {
                                h.is_multiple_of(4)
                                    && h.checked_add(15).is_some_and(|last| last < heap.end())
                            })
                        });
                        slot.map_or_else(
                            || "outside bound heaps".into(),
                            |h| binding(crate::descriptor::view(h)),
                        )
                    }
                    (_, Some(Root::View(_, bytes))) => format!("root view bytes={bytes}"),
                    (_, Some(Root::Constants(data))) => {
                        format!("root constants dwords={}", data.len())
                    }
                    _ => "no matching root argument".into(),
                };
                format!(
                    "{:?} register={} root={} offset_dw={} {base}",
                    u.kind, u.lower_bound, u.slot, u.table_offset_dwords
                )
            })
            .collect();
        tracing::info!(
            stage = stage.shader.stage,
            ordinal,
            draw,
            declared_ranges = used.len(),
            ?resources,
            "GPU lighting pair bindings"
        );
    }
}
