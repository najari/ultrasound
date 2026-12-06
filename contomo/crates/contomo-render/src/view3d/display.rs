//! 표시용 볼륨(설계 문서 8.2절). 너무 큰 볼륨은 줄여서 GPU에 올린다.

use std::borrow::Cow;

use super::RenderError;

/// 표시용 볼륨의 복셀 수 상한
pub const MAX_DISPLAY_VOXELS: u64 = 64_000_000;

/// 표시용 볼륨의 한 변 상한. wgpu가 보장하는 3D 텍스처의 한 변이다.
pub const MAX_DISPLAY_SIDE: u32 = 2048;

/// GPU에 올릴 볼륨. 줄일 필요가 없으면 받은 자료를 그대로 빌려 쓴다.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayVolume<'a> {
    /// 복셀 수 `[nx, ny, nz]`
    pub dims: [u32; 3],
    /// 복셀 크기[m]. 원래 크기에 `factor`를 곱한 값이다.
    pub voxel_m: f32,
    /// 복셀 (0, 0, 0) 중심의 좌표[m]
    pub origin_m: [f32; 3],
    /// 축마다 묶은 복셀 수. 1이면 줄이지 않았다.
    pub factor: u32,
    /// `[z][y][x]` 순서의 값
    pub data: Cow<'a, [f32]>,
}

/// 볼륨을 상한 안으로 줄이는 데 필요한 가장 작은 정수 배율
pub fn display_factor(dims: [u32; 3]) -> u32 {
    factor_for(dims, MAX_DISPLAY_VOXELS, MAX_DISPLAY_SIDE)
}

/// 볼륨이 6,400만 복셀이나 한 변 2,048을 넘으면 정수 배율로 줄인다.
///
/// 축마다 `factor`개씩 묶어 그 가운데 가장 큰 값을 남긴다. 작은 반사체가 줄인 뒤에도
/// 보인다. 복셀 수가 배율로 나누어떨어지지 않으면 마지막 묶음은 남은 복셀만으로 만들며,
/// 그만큼 표시용 볼륨의 상자가 원래보다 길다(한 축에서 원래 복셀 `factor − 1`개 이하).
///
/// `origin_m`은 복셀 (0, 0, 0) 중심의 좌표이고 `data`는 `[z][y][x]` 순서다.
pub fn display_volume(
    dims: [u32; 3],
    voxel_m: f32,
    origin_m: [f32; 3],
    data: &[f32],
) -> Result<DisplayVolume<'_>, RenderError> {
    check_volume(dims, voxel_m, data.len())?;
    let factor = display_factor(dims);
    if factor == 1 {
        return Ok(DisplayVolume {
            dims,
            voxel_m,
            origin_m,
            factor,
            data: Cow::Borrowed(data),
        });
    }
    let (pooled, pooled_dims) = max_pool(dims, data, factor);
    // 첫 묶음의 가운데는 첫 복셀의 가운데에서 (factor − 1) / 2 복셀만큼 안쪽이다
    let shift = 0.5 * (factor - 1) as f32 * voxel_m;
    Ok(DisplayVolume {
        dims: pooled_dims,
        voxel_m: voxel_m * factor as f32,
        origin_m: origin_m.map(|c| c + shift),
        factor,
        data: Cow::Owned(pooled),
    })
}

/// 볼륨의 크기와 자료의 길이가 맞는지 본다.
pub(crate) fn check_volume(dims: [u32; 3], voxel_m: f32, len: usize) -> Result<(), RenderError> {
    if dims.contains(&0) {
        return Err(RenderError::EmptyVolume);
    }
    if !(voxel_m.is_finite() && voxel_m > 0.0) {
        return Err(RenderError::BadVoxel(voxel_m));
    }
    let expected = dims.iter().map(|&n| u128::from(n)).product::<u128>();
    if expected != len as u128 {
        return Err(RenderError::DataLength {
            expected: usize::try_from(expected).unwrap_or(usize::MAX),
            actual: len,
        });
    }
    Ok(())
}

fn factor_for(dims: [u32; 3], max_voxels: u64, max_side: u32) -> u32 {
    let max_side = max_side.max(1);
    let longest = dims.iter().copied().max().unwrap_or(1).max(1);
    let mut factor = longest.div_ceil(max_side).max(1);
    loop {
        let voxels: u64 = dims
            .iter()
            .map(|&n| u64::from(n.div_ceil(factor)))
            .product();
        // 배율이 가장 긴 변에 이르면 복셀이 하나만 남으므로 반드시 끝난다
        if voxels <= max_voxels.max(1) || factor >= longest {
            return factor;
        }
        factor += 1;
    }
}

/// 축마다 `factor`개씩 묶어 가장 큰 값을 남긴다. 줄인 값과 복셀 수를 돌려준다.
fn max_pool(dims: [u32; 3], data: &[f32], factor: u32) -> (Vec<f32>, [u32; 3]) {
    let f = factor.max(1) as usize;
    let [nx, ny, nz] = dims.map(|n| n as usize);
    let out_dims = dims.map(|n| n.div_ceil(factor.max(1)));
    let [ox, oy, oz] = out_dims.map(|n| n as usize);
    let mut out = vec![f32::NEG_INFINITY; ox * oy * oz];
    for z in 0..nz {
        for y in 0..ny {
            let row = &data[(z * ny + y) * nx..][..nx];
            let out_row = &mut out[((z / f) * oy + y / f) * ox..][..ox];
            for (block, cell) in row.chunks(f).zip(out_row.iter_mut()) {
                // f32::max는 NaN을 버린다
                *cell = block.iter().copied().fold(*cell, f32::max);
            }
        }
    }
    // 묶음 전체가 NaN이면 값이 없다. 0으로 둔다
    for cell in &mut out {
        if *cell == f32::NEG_INFINITY {
            *cell = 0.0;
        }
    }
    (out, out_dims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_07_display_factor_is_the_smallest_that_fits_both_limits() {
        // 설계 문서의 기본 격자와 시간 측정에 쓰는 1,600만 복셀은 그대로 올린다
        assert_eq!(display_factor([80, 40, 200]), 1);
        assert_eq!(display_factor([400, 200, 200]), 1);
        assert_eq!(display_factor([400, 400, 400]), 1);
        // 복셀 수가 넘는 경우: 1억 → 2로 나눠 1,250만
        assert_eq!(display_factor([1000, 1000, 100]), 2);
        assert_eq!(display_factor([401, 400, 400]), 2);
        // 한 변이 넘는 경우
        assert_eq!(display_factor([2048, 10, 10]), 1);
        assert_eq!(display_factor([2049, 10, 10]), 2);
        assert_eq!(display_factor([10, 10, 9000]), 5);
        // 한 변 때문에 2로 나눠도 1억 복셀이 남아 3으로 나누는 경우
        assert_eq!(display_factor([4000, 1000, 100]), 2);
        assert_eq!(display_factor([4000, 2000, 100]), 3);
    }

    #[test]
    fn ui_07_factor_search_works_with_small_limits() {
        assert_eq!(factor_for([8, 8, 8], 512, 8), 1);
        assert_eq!(factor_for([8, 8, 8], 511, 8), 2);
        assert_eq!(factor_for([8, 8, 8], 1, 8), 8);
        assert_eq!(factor_for([9, 2, 2], 1000, 4), 3);
        assert_eq!(factor_for([1, 1, 1], 0, 0), 1);
    }

    #[test]
    fn ui_07_small_volume_is_borrowed_unchanged() {
        let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
        let shown = display_volume([4, 3, 2], 0.005, [0.1, 0.2, 0.3], &data).unwrap();
        assert_eq!(shown.factor, 1);
        assert_eq!(shown.dims, [4, 3, 2]);
        assert_eq!(shown.voxel_m, 0.005);
        assert_eq!(shown.origin_m, [0.1, 0.2, 0.3]);
        assert!(matches!(shown.data, Cow::Borrowed(_)));
        assert_eq!(&*shown.data, data.as_slice());
    }

    #[test]
    fn ui_07_max_pooling_keeps_a_single_bright_voxel() {
        let dims = [7u32, 5, 4];
        let index = |x: usize, y: usize, z: usize| (z * 5 + y) * 7 + x;
        let mut data = vec![0.1f32; 7 * 5 * 4];
        data[index(5, 3, 2)] = 9.0;
        data[index(6, 4, 3)] = f32::NAN;

        let (pooled, pooled_dims) = max_pool(dims, &data, 2);
        assert_eq!(pooled_dims, [4, 3, 2]);
        assert_eq!(pooled.len(), 24);
        let at = |x: usize, y: usize, z: usize| pooled[(z * 3 + y) * 4 + x];
        for z in 0..2 {
            for y in 0..3 {
                for x in 0..4 {
                    let want = if (x, y, z) == (2, 1, 1) { 9.0 } else { 0.1 };
                    assert_eq!(at(x, y, z), want, "({x}, {y}, {z})");
                }
            }
        }

        // 배율이 볼륨보다 크면 복셀 하나로 줄어든다
        let (one, one_dims) = max_pool(dims, &data, 8);
        assert_eq!((one, one_dims), (vec![9.0], [1, 1, 1]));
        // 묶음 전체가 NaN이면 0이다
        assert_eq!(max_pool([2, 1, 1], &[f32::NAN; 2], 2).0, vec![0.0]);
    }

    #[test]
    fn ui_07_oversized_volume_is_pooled_with_matching_size_and_position() {
        // 한 변이 상한을 넘는 가는 볼륨: 4,100 × 2 × 3 → 3으로 나눠 1,367 × 1 × 1
        let dims = [4100u32, 2, 3];
        let mut data = vec![0.0f32; 4100 * 2 * 3];
        // 복셀 (3000, 1, 2)
        data[(2 * 2 + 1) * 4100 + 3000] = 5.0;
        let shown = display_volume(dims, 0.002, [-1.0, 0.5, 0.001], &data).unwrap();
        assert_eq!(shown.factor, 3);
        assert_eq!(shown.dims, [1367, 1, 1]);
        assert!((shown.voxel_m - 0.006).abs() < 1.0e-9);
        // 첫 묶음(복셀 0–2)의 가운데는 복셀 1의 가운데다
        for (got, want) in shown.origin_m.iter().zip([-0.998, 0.502, 0.003]) {
            assert!((got - want).abs() < 1.0e-6);
        }
        assert_eq!(shown.data.len(), 1367);
        let peak = shown.data.iter().position(|&v| v == 5.0);
        assert_eq!(peak, Some(1000));
        assert_eq!(shown.data.iter().filter(|&&v| v != 0.0).count(), 1);
        // 줄인 복셀 1,000의 가운데는 원래 복셀 3,001의 가운데다
        let center = shown.origin_m[0] + 1000.0 * shown.voxel_m;
        assert!((center - (-1.0 + 3001.0 * 0.002)).abs() < 1.0e-5);
    }

    #[test]
    fn ui_07_display_volume_rejects_bad_input() {
        assert_eq!(
            display_volume([0, 1, 1], 0.005, [0.0; 3], &[]),
            Err(RenderError::EmptyVolume)
        );
        assert!(matches!(
            display_volume([1, 1, 1], 0.0, [0.0; 3], &[1.0]),
            Err(RenderError::BadVoxel(_))
        ));
        assert!(matches!(
            display_volume([1, 1, 1], f32::NAN, [0.0; 3], &[1.0]),
            Err(RenderError::BadVoxel(_))
        ));
        assert_eq!(
            display_volume([2, 2, 2], 0.005, [0.0; 3], &[0.0; 7]),
            Err(RenderError::DataLength {
                expected: 8,
                actual: 7
            })
        );
    }
}
