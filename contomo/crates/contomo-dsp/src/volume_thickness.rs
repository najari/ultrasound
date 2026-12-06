//! 볼륨에서의 두께와 신뢰도(PRC-04, 설계 문서 6.5절).
//!
//! 볼륨의 (x, y) 열마다 깊이 탐색 구간에서 가장 큰 값의 깊이를 저면 후보로 삼는다.
//! 후보마다 신뢰도를 보고, 믿기 어려우면 두께 대신 "판독 불가"를 낸다.

use contomo_core::{Meters, Volume};

use crate::measure::Reading;
use crate::reliability::Unreadable;

/// 볼륨 두께 산출의 조건
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeThicknessParams {
    /// 탐색을 시작하는 깊이(불감대). 이보다 얕은 곳은 표면 직접파의 자리다.
    pub min_depth: Meters,
    /// 한 반사체가 깊이 방향으로 차지하는 길이의 절반
    pub guard: Meters,
    /// 열의 최댓값이 탐색 구간 전체 최댓값의 이 비율보다 작으면 에코가 없는 것으로 본다.
    pub min_relative_amplitude: f32,
    /// 피크와 열의 중앙값의 비가 이보다 낮으면 판독 불가[dB]
    pub min_contrast_db: f64,
    /// 경쟁 피크의 비가 이보다 크면 판독 불가
    pub max_rival_ratio: f64,
    /// 연속성을 볼 때 견주는 이웃 열의 범위(열 수)
    pub neighbors: u32,
    /// 이웃 열의 깊이 중앙값과 이보다 크게 다르면 판독 불가
    pub max_neighbor_gap: Meters,
}

impl Default for VolumeThicknessParams {
    fn default() -> Self {
        Self {
            min_depth: Meters::new(0.060),
            guard: Meters::new(0.040),
            // 가상 시편 조사에서 평탄한 벽의 오차단이 없던 값이다(docs/phase2.md)
            min_relative_amplitude: 0.10,
            min_contrast_db: 12.0,
            max_rival_ratio: 0.8,
            neighbors: 2,
            max_neighbor_gap: Meters::new(0.015),
        }
    }
}

/// 열 하나의 결과
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnReading {
    /// 저면 후보의 깊이. 탐색 구간이 비었으면 `None`이다.
    pub depth: Option<Meters>,
    /// 후보의 볼륨 값
    pub amplitude: f32,
    /// 두 배 깊이의 값과 후보 값의 비. 그 깊이가 볼륨 밖이면 `None`이다.
    pub multiple_ratio: Option<f32>,
    pub reading: Reading,
}

/// 두께 지도. 열은 `[y][x]` 순서다.
#[derive(Clone, Debug, PartialEq)]
pub struct ThicknessMap {
    nx: u32,
    ny: u32,
    columns: Vec<ColumnReading>,
}

impl ThicknessMap {
    pub fn nx(&self) -> u32 {
        self.nx
    }

    pub fn ny(&self) -> u32 {
        self.ny
    }

    pub fn columns(&self) -> &[ColumnReading] {
        &self.columns
    }

    pub fn at(&self, ix: u32, iy: u32) -> Option<&ColumnReading> {
        if ix >= self.nx || iy >= self.ny {
            return None;
        }
        self.columns
            .get(iy as usize * self.nx as usize + ix as usize)
    }

    /// 판독한 열의 수
    pub fn readable(&self) -> usize {
        self.columns
            .iter()
            .filter(|c| matches!(c.reading, Reading::Thickness(_)))
            .count()
    }

    /// 판독한 열들의 두께 중앙값. 영역 전체의 두께다.
    pub fn median(&self) -> Option<Meters> {
        let mut values: Vec<f64> = self
            .columns
            .iter()
            .filter_map(|c| c.reading.thickness().map(Meters::value))
            .collect();
        if values.is_empty() {
            return None;
        }
        values.sort_by(f64::total_cmp);
        Some(Meters::new(values[values.len() / 2]))
    }
}

/// 후보 하나의 중간 결과
#[derive(Clone, Copy)]
struct Candidate {
    /// 깊이 방향 색인(보간한 값)
    position: f64,
    amplitude: f32,
    contrast_db: f64,
    rival_ratio: f64,
    multiple_ratio: Option<f32>,
    is_local_peak: bool,
}

fn median_of(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    Some(if n % 2 == 1 {
        values[n / 2]
    } else {
        0.5 * (values[n / 2 - 1] + values[n / 2])
    })
}

/// 볼륨의 모든 열에서 두께를 구한다.
pub fn thickness_map(volume: &Volume, params: &VolumeThicknessParams) -> ThicknessMap {
    let grid = volume.grid();
    let (nx, ny, nz) = (grid.nx() as usize, grid.ny() as usize, grid.nz() as usize);
    let voxel = grid.voxel().value();
    let z0 = grid.origin().z.value();
    let depth_of = |position: f64| z0 + position * voxel;
    let start = (((params.min_depth.value() - z0) / voxel).ceil().max(0.0) as usize).min(nz);
    let guard = ((params.guard.value() / voxel).round() as usize).max(1);
    let data = volume.data();
    let at = |ix: usize, iy: usize, iz: usize| data[(iz * ny + iy) * nx + ix];
    // 기준은 탐색 구간의 최댓값이다. 불감대 안의 표면 직접파는 넣지 않는다.
    let search_max = data[(start * nx * ny).min(data.len())..]
        .iter()
        .copied()
        .fold(0.0f32, f32::max);
    let floor = params.min_relative_amplitude * search_max;

    let mut candidates: Vec<Option<Candidate>> = Vec::with_capacity(nx * ny);
    let mut column = vec![0.0f32; nz];
    for iy in 0..ny {
        for ix in 0..nx {
            for (iz, slot) in column.iter_mut().enumerate() {
                *slot = at(ix, iy, iz);
            }
            let search = &column[start..];
            let Some((offset, &amplitude)) =
                search.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))
            else {
                candidates.push(None);
                continue;
            };
            let k = start + offset;
            let is_local_peak =
                k > start && k + 1 < nz && column[k - 1] <= column[k] && column[k] >= column[k + 1];
            let mut position = k as f64;
            if is_local_peak {
                let (y0, y1, y2) = (
                    f64::from(column[k - 1]),
                    f64::from(column[k]),
                    f64::from(column[k + 1]),
                );
                let curvature = y0 - 2.0 * y1 + y2;
                if curvature < 0.0 {
                    position += (0.5 * (y0 - y2) / curvature).clamp(-0.5, 0.5);
                }
            }
            let peak = f64::from(amplitude).max(f64::MIN_POSITIVE);
            let median = median_of(search.iter().map(|v| f64::from(*v)).collect()).unwrap_or(0.0);
            let rival = column[start..k.saturating_sub(guard).max(start)]
                .iter()
                .chain(column[(k + guard + 1).min(nz)..].iter())
                .copied()
                .fold(0.0f32, f32::max);
            // 두 번째 저면 반사는 두 배 깊이에 생긴다
            let double = ((2.0 * depth_of(position) - z0) / voxel).round();
            let multiple_ratio = (double >= 0.0 && (double as usize) < nz).then(|| {
                let center = double as usize;
                let lo = center.saturating_sub(guard / 2);
                let hi = (center + guard / 2 + 1).min(nz);
                column[lo..hi].iter().copied().fold(0.0f32, f32::max)
                    / amplitude.max(f32::MIN_POSITIVE)
            });
            candidates.push(Some(Candidate {
                position,
                amplitude,
                contrast_db: 20.0 * (peak / median.max(f64::MIN_POSITIVE)).log10(),
                rival_ratio: f64::from(rival) / peak,
                multiple_ratio,
                is_local_peak,
            }));
        }
    }

    let radius = params.neighbors as i64;
    let columns = (0..ny)
        .flat_map(|iy| (0..nx).map(move |ix| (ix, iy)))
        .map(|(ix, iy)| {
            let Some(c) = candidates[iy * nx + ix] else {
                return ColumnReading {
                    depth: None,
                    amplitude: 0.0,
                    multiple_ratio: None,
                    reading: Reading::Unreadable(Unreadable::NoEcho),
                };
            };
            let depth = Meters::new(depth_of(c.position));
            // 이웃 열 가운데 에코가 있는 것들의 깊이 중앙값과 견준다
            let mut around = Vec::new();
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    let (jx, jy) = (ix as i64 + dx, iy as i64 + dy);
                    if (dx, dy) == (0, 0) || jx < 0 || jy < 0 || jx >= nx as i64 || jy >= ny as i64
                    {
                        continue;
                    }
                    if let Some(n) = candidates[jy as usize * nx + jx as usize]
                        && n.amplitude >= floor
                        && n.is_local_peak
                    {
                        around.push(depth_of(n.position));
                    }
                }
            }
            let gap = (around.len() >= 2)
                .then(|| median_of(around))
                .flatten()
                .map(|m| (depth.value() - m).abs());

            let reading = if c.amplitude < floor || !c.is_local_peak {
                Reading::Unreadable(Unreadable::NoEcho)
            } else if c.contrast_db < params.min_contrast_db {
                Reading::Unreadable(Unreadable::LowContrast)
            } else if c.rival_ratio > params.max_rival_ratio {
                Reading::Unreadable(Unreadable::Ambiguous)
            } else if gap.is_some_and(|g| g > params.max_neighbor_gap.value()) {
                Reading::Unreadable(Unreadable::Discontinuous)
            } else {
                Reading::Thickness(depth)
            };
            ColumnReading {
                depth: Some(depth),
                amplitude: c.amplitude,
                multiple_ratio: c.multiple_ratio,
                reading,
            }
        })
        .collect();

    ThicknessMap {
        nx: nx as u32,
        ny: ny as u32,
        columns,
    }
}

#[cfg(test)]
mod tests {
    use contomo_core::VolumeGrid;

    use super::*;

    fn grid() -> VolumeGrid {
        VolumeGrid::covering(
            Meters::from_mm(100.0),
            Meters::from_mm(50.0),
            Meters::from_mm(800.0),
            Meters::from_mm(5.0),
        )
        .unwrap()
    }

    /// 바닥값 0.01 위에, 열마다 `depth_mm(ix, iy)` 깊이에 봉우리를 둔 볼륨.
    /// `extra`는 모든 열에 더 넣는 `(깊이[mm], 높이)` 봉우리다.
    fn volume(depth_mm: impl Fn(u32, u32) -> Option<f64>, extra: &[(f64, f32)]) -> Volume {
        let g = grid();
        let mut data = vec![0.01f32; g.voxel_count()];
        for iy in 0..g.ny() {
            for ix in 0..g.nx() {
                let mut peaks: Vec<(f64, f32)> = extra.to_vec();
                if let Some(d) = depth_mm(ix, iy) {
                    peaks.push((d, 1.0));
                }
                for iz in 0..g.nz() {
                    let z = g.position(ix, iy, iz).z.as_mm();
                    for (center, height) in &peaks {
                        data[g.index(ix, iy, iz)] +=
                            height * (-0.5 * ((z - center) / 12.0).powi(2)).exp() as f32;
                    }
                }
            }
        }
        Volume::new(g, data).unwrap()
    }

    #[test]
    fn prc_04_flat_backwall_reads_the_same_depth_in_every_column() {
        let map = thickness_map(
            &volume(|_, _| Some(301.0), &[]),
            &VolumeThicknessParams::default(),
        );
        assert_eq!((map.nx(), map.ny()), (20, 10));
        assert_eq!(map.readable(), 200);
        for c in map.columns() {
            let d = c.reading.thickness().unwrap().as_mm();
            assert!((d - 301.0).abs() < 1.0, "{d}");
        }
        assert!((map.median().unwrap().as_mm() - 301.0).abs() < 1.0);
    }

    #[test]
    fn prc_04_weak_and_missing_columns_are_unreadable() {
        // 왼쪽 절반에만 저면 에코가 있다
        let v = volume(|ix, _| (ix < 10).then_some(300.0), &[]);
        let map = thickness_map(&v, &VolumeThicknessParams::default());
        assert!(map.at(3, 5).unwrap().reading.thickness().is_some());
        assert_eq!(
            map.at(15, 5).unwrap().reading,
            Reading::Unreadable(Unreadable::NoEcho)
        );
        assert_eq!(map.at(20, 0), None);
    }

    #[test]
    fn prc_04_a_second_reflector_of_similar_strength_is_ambiguous() {
        let v = volume(|_, _| Some(500.0), &[(200.0, 0.9)]);
        let map = thickness_map(&v, &VolumeThicknessParams::default());
        assert_eq!(
            map.at(10, 5).unwrap().reading,
            Reading::Unreadable(Unreadable::Ambiguous)
        );
        // 약한 반사체는 저면 판독을 막지 않는다
        let v = volume(|_, _| Some(500.0), &[(200.0, 0.3)]);
        let map = thickness_map(&v, &VolumeThicknessParams::default());
        let d = map.at(10, 5).unwrap().reading.thickness().unwrap().as_mm();
        assert!((d - 500.0).abs() < 1.0, "{d}");
    }

    #[test]
    fn prc_04_a_column_that_jumps_from_its_neighbors_is_unreadable() {
        let v = volume(
            |ix, iy| Some(if (ix, iy) == (10, 5) { 420.0 } else { 300.0 }),
            &[],
        );
        let map = thickness_map(&v, &VolumeThicknessParams::default());
        assert_eq!(
            map.at(10, 5).unwrap().reading,
            Reading::Unreadable(Unreadable::Discontinuous)
        );
        let neighbor = map.at(9, 5).unwrap().reading.thickness().unwrap().as_mm();
        assert!((neighbor - 300.0).abs() < 1.0);
    }

    #[test]
    fn prc_04_multiple_reflection_is_measured_at_twice_the_depth() {
        let v = volume(|_, _| Some(300.0), &[(600.0, 0.4)]);
        let map = thickness_map(&v, &VolumeThicknessParams::default());
        let c = map.at(10, 5).unwrap();
        assert!(
            (c.multiple_ratio.unwrap() - 0.4).abs() < 0.05,
            "{:?}",
            c.multiple_ratio
        );
        // 두 배 깊이가 볼륨 밖이면 값이 없다
        let deep = thickness_map(
            &volume(|_, _| Some(500.0), &[]),
            &VolumeThicknessParams::default(),
        );
        assert_eq!(deep.at(10, 5).unwrap().multiple_ratio, None);
    }

    #[test]
    fn prc_04_search_skips_the_dead_zone() {
        // 얕은 곳의 큰 값(표면 직접파)은 불감대 안이어서 무시한다
        let v = volume(|_, _| Some(300.0), &[(20.0, 5.0)]);
        let map = thickness_map(&v, &VolumeThicknessParams::default());
        let d = map.at(10, 5).unwrap().reading.thickness().unwrap().as_mm();
        assert!((d - 300.0).abs() < 1.0, "{d}");
    }
}
