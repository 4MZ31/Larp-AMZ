//! Geometry stage for the benchmark's position-only rectangle pipeline.
use std::sync::OnceLock;

// Exact host translations inspected in the v8 package. The VS writes 1.0
// to position.w on every path; the PS consumes only the pixel position.
const VERTEX_DXIL: &str = "b1f475a37582ea8378d7c8710d6cd1aac5910b0263aae7a330ecf8d578502301";
const PIXEL_DXIL: &str = "83d4241a818097586e1e822cb979df4d12d4f23bcbfc846de162bd4561cbdbe0";
// Compiled from packaging/windows-radeon/lighting-unit-w.gs.hlsl.
const GEOMETRY_DXIL: &str = "12b7b71050e68baf329a4cd11bb152c8be945c69e72e8e2d34b8d4d1fc79b809";

pub(super) fn code(vertex: &[u8], pixel: &[u8]) -> Option<&'static [u8]> {
    let vs = blake3::hash(vertex).to_hex();
    let ps = blake3::hash(pixel).to_hex();
    if vs.as_str() != VERTEX_DXIL || ps.as_str() != PIXEL_DXIL {
        tracing::info!(vs = %vs, ps = %ps, "lighting rectangle: generic GS for different host bytecode");
        return None;
    }

    static CODE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    CODE.get_or_init(|| {
        let result = std::env::current_exe()
            .and_then(|exe| std::fs::read(exe.with_file_name("lighting-unit-w.gs.dxil")));
        match result {
            Ok(code) if blake3::hash(&code).to_hex().as_str() == GEOMETRY_DXIL => Some(code),
            Ok(_) => {
                tracing::warn!("lighting rectangle: GS checksum mismatch, using generic GS");
                None
            }
            Err(error) => {
                tracing::warn!(%error, "lighting rectangle: GS unavailable, using generic GS");
                None
            }
        }
    })
    .as_deref()
}
