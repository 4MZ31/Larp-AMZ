//! The WithFar replacements use inline traversal. A group-local spill stack
//! from the original shader had writes but no readers in the host programs.
//! Check the optimized DXIL, including both descriptor heap layouts.
use std::process::Command;

#[test]
#[ignore = "requires DXC named in DXC or on PATH"]
fn inline_lighting_keeps_ray_queries_and_external_writes_without_lds() {
    let compiler = std::env::var_os("DXC").unwrap_or_else(|| "dxc".into());
    // Counts for the shipped DXC, in order: trace, proceed, buffer and
    // texture stores, atomics. Ignore register numbering and block order.
    let expected = [
        ("3592426e3e9142d8", [8, 16, 21, 9, 3]),
        ("36f04a4ed0ad1d9b", [4, 8, 11, 1, 1]),
        ("b58eb3ca6ee46427", [8, 16, 13, 9, 3]),
        ("f22a76fcb967ee59", [5, 9, 10, 0, 1]),
        ("f607780aa8e502d0", [2, 2, 1, 0, 0]),
    ];
    for (id, operations) in expected {
        for heap in [1_000_000, 2_097_152] {
            let output = Command::new(&compiler)
                .current_dir(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../shaders/replace"
                ))
                .args([
                    "-nologo",
                    "-T",
                    "cs_6_6",
                    "-E",
                    "main",
                    "-HV",
                    "2021",
                    "-O3",
                    "-Qstrip_reflect",
                    "-Qstrip_debug",
                ])
                .arg(format!("-DLARP_VIEW_HEAP_SIZE={heap}u"))
                .arg(format!("{id}.compute.hlsl"))
                .output()
                .expect("run DXC");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let asm = String::from_utf8(output.stdout).unwrap();
            assert!(asm.contains("NumThreads=(32,1,1)") && asm.contains("WaveSize=32"));
            assert!(!asm.contains("addrspace(3)"), "{id}, heap {heap}");
            let actual = [
                "rayQuery_TraceRayInline",
                "rayQuery_Proceed",
                "bufferStore",
                "textureStore",
                "atomicBinOp",
            ]
            .map(|op| {
                let name = format!("@dx.op.{op}");
                asm.lines()
                    .filter(|s| s.contains("call ") && s.contains(&name))
                    .count()
            });
            assert_eq!(actual, operations, "{id}, heap {heap}");
        }
    }
}
