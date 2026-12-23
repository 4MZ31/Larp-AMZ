//! One interpretation of a D3D12_BARRIER_SUBRESOURCE_RANGE for both recording
//! and submission. A volume has one slice. Plane numbers are never mip numbers.
use super::WHOLE;

pub(crate) fn normalize_subresources(shape: [u32; 3], sub: [u32; 6]) -> Option<[u32; 6]> {
    let [mips, slices, planes] = shape;
    let [first, count, array, arrays, plane, nplanes] = sub;
    if count == 0 {
        // Index mode ignores all four remaining fields, even for ALL.
        if first == u32::MAX {
            return Some(WHOLE);
        }
        let total = mips.checked_mul(slices)?.checked_mul(planes)?;
        return (first < total).then_some(if total == 1 {
            WHOLE
        } else {
            [first, 0, 0, 0, 0, 0]
        });
    }
    if arrays == 0
        || nplanes == 0
        || first.checked_add(count)? > mips
        || array.checked_add(arrays)? > slices
        || plane.checked_add(nplanes)? > planes
    {
        return None;
    }
    Some(if [count, arrays, nplanes] == shape {
        WHOLE
    } else {
        sub
    })
}

/// Intersect a normalized range with one plane, as a rectangular mip/slice
/// range in the original resource. The twin has the same mip/slice indices.
pub(crate) fn plane_range(
    [mips, slices, planes]: [u32; 3],
    sub: [u32; 6],
    plane: u32,
) -> Option<[u32; 6]> {
    if plane >= planes {
        return None;
    }
    if sub == WHOLE {
        return Some([0, mips, 0, slices, plane, 1]);
    }
    if sub[1] == 0 {
        let slice = sub[0] / mips;
        return (slice / slices == plane).then_some([
            sub[0] % mips,
            1,
            slice % slices,
            1,
            plane,
            1,
        ]);
    }
    (sub[4]..sub[4] + sub[5])
        .contains(&plane)
        .then_some([sub[0], sub[1], sub[2], sub[3], plane, 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equivalent_whole_ranges_do_not_become_copy_indices() {
        let shape = [8, 33, 2];
        for sub in [WHOLE, [u32::MAX, 0, 4, 0, 7, 0], [0, 8, 0, 33, 0, 2]] {
            let range = normalize_subresources(shape, sub).unwrap();
            assert_eq!(range, WHOLE);
            assert_eq!(plane_range(shape, range, 1), Some([0, 8, 0, 33, 1, 1]));
        }
        assert_eq!(normalize_subresources([1; 3], [0; 6]), Some(WHOLE));
    }

    #[test]
    fn linear_indices_project_to_only_the_selected_mip_slice_and_plane() {
        for shape @ [mips, slices, planes] in [[7, 1, 1], [4, 2, 2], [8, 33, 2]] {
            for i in 0..mips * slices * planes {
                let sub = normalize_subresources(shape, [i, 0, 9, 8, 7, 6]).unwrap();
                for plane in 0..planes {
                    let r = plane_range(shape, sub, plane);
                    assert_eq!(r.is_some(), i / (mips * slices) == plane);
                    if let Some([m, 1, s, 1, p, 1]) = r {
                        assert_eq!(m + (s + p * slices) * mips, i);
                    }
                }
            }
        }
        let both = [1, 2, 3, 2, 0, 2];
        assert_eq!(plane_range([4, 5, 2], both, 0), Some([1, 2, 3, 2, 0, 1]));
        assert_eq!(plane_range([4, 5, 2], both, 1), Some([1, 2, 3, 2, 1, 1]));
    }

    #[test]
    fn invalid_ranges_are_never_clipped_or_wrapped() {
        for sub in [
            [16, 0, 0, 0, 0, 0],
            [3, 2, 0, 1, 0, 1],
            [0, 1, 0, 0, 0, 1],
            [0, 1, 0, 1, 0, 0],
            [0, 1, 1, u32::MAX, 0, 1],
            [0, 1, 0, 1, 1, 2],
            [u32::MAX, 1, 0, 1, 0, 1],
        ] {
            assert_eq!(normalize_subresources([4, 2, 2], sub), None);
        }
    }
}
