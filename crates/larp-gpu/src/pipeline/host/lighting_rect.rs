//! Geometry stage for the benchmark's position-only rectangle pipeline.
use std::sync::OnceLock;

// Exact host translations inspected in the v8 package. The VS writes 1.0
// to position.w on every path; the PS consumes only the pixel position.
const VERTEX_DXIL: &str = "b1f475a37582ea8378d7c8710d6cd1aac5910b0263aae7a330ecf8d578502301";
const PIXEL_DXIL: &str = "83d4241a818097586e1e822cb979df4d12d4f23bcbfc846de162bd4561cbdbe0";
// Compiled from packaging/windows-radeon/lighting-unit-w.gs.hlsl.
const GEOMETRY_DXIL: &str = "12b7b71050e68baf329a4cd11bb152c8be945c69e72e8e2d34b8d4d1fc79b809";
const FILE: &str = "lighting-unit-w.gs.dxil";

// Accept only the known geometry shader, including when a partial update
// left the primary file damaged. Never overwrite either file at runtime.
fn verified(
    expected: &str,
    mut read: impl FnMut(&str) -> std::io::Result<Vec<u8>>,
) -> Option<Vec<u8>> {
    for location in [FILE, "radeon/lighting-unit-w.gs.dxil"] {
        match read(location) {
            Ok(code) => {
                let hash = blake3::hash(&code).to_hex();
                if hash.as_str() == expected {
                    tracing::info!(location, bytes = code.len(), blake3 = %hash,
                        "lighting rectangle: verified unit-W GS");
                    return Some(code);
                }
                tracing::warn!(location, bytes = code.len(), actual = %hash, expected,
                    "lighting rectangle: GS checksum mismatch");
            }
            Err(error) => tracing::warn!(location, %error, "lighting rectangle: GS unavailable"),
        }
    }
    tracing::warn!("lighting rectangle: no verified unit-W shader, using generic GS");
    None
}

pub(super) fn code(vertex: &[u8], pixel: &[u8]) -> Option<&'static [u8]> {
    let vs = blake3::hash(vertex).to_hex();
    let ps = blake3::hash(pixel).to_hex();
    if vs.as_str() != VERTEX_DXIL || ps.as_str() != PIXEL_DXIL {
        tracing::info!(vs = %vs, ps = %ps, "lighting rectangle: generic GS for different host bytecode");
        return None;
    }

    static CODE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    CODE.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let bin = exe.parent()?;
        verified(GEOMETRY_DXIL, |name| std::fs::read(bin.join(name)))
    })
    .as_deref()
}

#[test]
fn lighting_shader_recovery_checks_both_files() {
    let expected = blake3::hash(b"valid").to_hex();
    let load = |primary: &[u8], backup: &[u8]| {
        verified(expected.as_str(), |name| {
            Ok(if name == FILE { primary.to_vec() } else { backup.to_vec() })
        })
    };
    assert_eq!(load(b"broken", b"valid").as_deref(), Some(&b"valid"[..]));
    assert!(load(b"bad", b"worse").is_none());
    assert!(verified(expected.as_str(), |name| {
        assert_eq!(name, FILE);
        Ok(b"valid".to_vec())
    }).is_some());
}
