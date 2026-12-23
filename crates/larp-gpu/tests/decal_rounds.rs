//! CS_ProjDecalResolve_Vectorized. The 64 pixels follow the console group index, whereas the
//! host can assign them to waves in any order. Check every mask bit, including word advances.

#[derive(Clone, Copy)]
struct Pixel {
    inside: bool,
    live: bool,
    mask: [u32; 4],
}

type Tile = [Pixel; 64];
type Rounds = [u32; 5];

// Independent scalar reference: 32*w + firstbitlow(bits) for each set bit and the advance
// after it is spent. The advance of word w aliases bit 31 of word w-1 (even across masks).
fn sequence(pixel: &Pixel) -> Vec<i32> {
    let mut seq = Vec::new();
    if pixel.live {
        for (i, &bits) in pixel.mask.iter().enumerate() {
            let base = i as i32 * 32;
            seq.extend((0..32).filter(|b| bits & (1 << b) != 0).map(|b| base + b));
            seq.push(base - 1);
        }
    }
    seq
}

fn reference(tile: &Tile) -> Rounds {
    let seq: Vec<_> = tile.iter().filter(|p| p.inside).map(sequence).collect();
    let mut result = [0; 5];
    for (r, value) in seq[0].iter().enumerate() {
        if seq.iter().all(|other| other.get(r) == Some(value)) {
            result[r / 32] |= 1 << (r % 32);
        }
    }
    result
}

// Model the shader's per-thread walk. A zero word returns 32*w - 1 before advancing.
fn step(m: &mut [u32; 4], i: &mut usize) -> i32 {
    let base = (*i * 32) as i32;
    let bits = m[*i];
    if bits == 0 {
        *i += 1;
        base - 1
    } else {
        m[*i] &= bits - 1;
        base + bits.trailing_zeros() as i32
    }
}

fn reduced(tile: &Tile, order: &[usize; 64], width: usize) -> Rounds {
    let mut result = [0; 5];
    if !tile[0].live {
        return result;
    }
    let seed = tile[0].mask;
    let n = 4 + seed.iter().map(|m| m.count_ones()).sum::<u32>();
    let mut remaining = n;
    for word in &mut result {
        let take = remaining.min(32);
        *word = if take == 32 {
            u32::MAX
        } else {
            (1 << take) - 1
        };
        remaining -= take;
    }
    for wave in order.chunks(width) {
        let mut common = [u32::MAX; 5];
        let participants = wave
            .iter()
            .map(|&idx| tile[idx])
            .filter(|p| p.inside && (!p.live || p.mask != seed));
        let end = participants
            .clone()
            .map(|p| {
                if p.live {
                    4 + p.mask.iter().map(|m| m.count_ones()).sum::<u32>()
                } else {
                    0
                }
            })
            .fold(n, u32::min);
        for pixel in participants {
            let (mut a, mut b, mut i, mut j) = (pixel.mask, seed, 0, 0);
            for (k, word) in common.iter_mut().take(n.div_ceil(32) as usize).enumerate() {
                let mut bits = 0;
                for bit in 0..end.saturating_sub(k as u32 * 32).min(32) {
                    if step(&mut a, &mut i) == step(&mut b, &mut j) {
                        bits |= 1 << bit;
                    }
                }
                *word &= bits;
            }
        }
        for (dst, src) in result.iter_mut().zip(common) {
            *dst &= src;
        }
    }
    result
}

fn check(tile: Tile) {
    let expected = reference(&tile);
    for stride in [1, 17] {
        let order = std::array::from_fn(|i| (stride * i + 13) % 64);
        for width in [4, 8, 16, 32, 64, 128] {
            assert_eq!(
                reduced(&tile, &order, width),
                expected,
                "width={width}, stride={stride}"
            );
        }
    }
}

#[test]
fn decal_sequence_lengths_and_unequal_masks() {
    for bits in 0..=128 {
        let mut mask = [0; 4];
        for bit in 0..bits {
            mask[bit / 32] |= 1 << (bit % 32);
        }
        let mut tile = [Pixel {
            inside: true,
            live: true,
            mask,
        }; 64];
        check(tile);
        tile[63].mask[0] ^= 1 << 31;
        tile[1].mask[3] ^= 1 << 31;
        check(tile);
    }
    let mut tile = [Pixel {
        inside: true,
        live: true,
        mask: [0, 0, 0, 0],
    }; 64];
    tile[63].mask[0] = 0x80000001;
    assert_eq!(reference(&tile), [2, 0, 0, 0, 0]);
    check(tile);
}

#[test]
fn decal_dead_pixels_only_veto_rounds_inside_the_target() {
    for i in 0..64 {
        let mut tile = [Pixel {
            inside: true,
            live: true,
            mask: [!0; 4],
        }; 64];
        tile[i].live = false;
        check(tile);
        if i != 0 {
            tile[i].inside = false;
            check(tile);
        }
    }
    for extent in 0..64 {
        let tile = std::array::from_fn(|i| {
            let inside = (i & 7) <= (extent & 7) && (i >> 3) <= (extent >> 3);
            let word = (i as u32 + 17).wrapping_mul(0x9e3779b9);
            Pixel {
                inside,
                live: inside,
                mask: [3, word, !word, 0],
            }
        });
        check(tile);
    }
}

#[test]
#[ignore = "requires DXC named in DXC or on PATH"]
fn decal_replacement_compiles_for_both_view_heaps() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../shaders/replace/c4183d3cbee28e8e.compute.hlsl"
    );
    for count in [1_000_000, 2_097_152] {
        let output =
            std::process::Command::new(std::env::var_os("DXC").unwrap_or_else(|| "dxc".into()))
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
                .arg(format!("-DLARP_VIEW_HEAP_SIZE={count}u"))
                .arg(path)
                .output()
                .expect("run DXC");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let asm = String::from_utf8(output.stdout).unwrap();
        assert!(asm.contains("NumThreads=(64,1,1)"));
        assert_eq!(asm.matches("call void @dx.op.barrier(").count(), 3);
        assert!(asm.contains("call i32 @dx.op.waveActiveOp."));
        assert!(asm.contains("call i32 @dx.op.waveActiveBit."));
        assert!(asm.contains("call i1 @dx.op.waveIsFirstLane("));
    }
}
