//! 맵 볼륨 합성(PRC-05).
//!
//! 격자 스캔의 칸마다 재구성한 볼륨을 시편 좌표의 큰 볼륨 하나에 겹쳐 넣는다. 칸의 볼륨은
//! 탐촉자 기준 좌표이고, 탐촉자를 댄 자리와 방향으로 시편 좌표에 옮긴다. 깊이 방향은 두
//! 격자가 같아야 하고, 가로 두 방향은 어긋나 있으면 이웃 네 복셀로 보간한다.
//!
//! 평균은 칸의 가운데에 무게를 더 둔 가중 평균이다. 탐촉자는 바로 아래를 가장 잘 보고 영상의
//! 가장자리는 잘 보지 못한다. 무게를 같게 두면, 가장자리로만 그 자리를 덮는 옆 칸이 값을
//! 절반으로 깎아서 덮는 칸 수가 바뀌는 경계에서 봉우리가 밀린다.
//!
//! 계산은 CPU에서 한다. 칸 하나가 64만 복셀이어서 넣는 데 드는 시간이 재구성보다 짧다.

use contomo_core::{
    Explain, Meters, Position, ScanMap, ScanPlacement, Volume, VolumeError, VolumeGrid,
};

/// 합성 볼륨의 복셀 수 상한. 복셀마다 4바이트를 쥐므로 512 MB다.
pub const MAX_MAP_VOXELS: usize = 128_000_000;

/// 겹치는 칸의 값을 합치는 방법
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compound {
    /// 겹친 칸들의 가중 평균. 칸의 가운데에 무게를 더 둔다. 여러 칸에서 함께 보이는 반사체가
    /// 남고 한 칸에만 생긴 허상은 줄어든다.
    #[default]
    Mean,
    /// 겹친 칸들 가운데 가장 큰 값
    Max,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum MapVolumeError {
    #[error(
        "합성 볼륨이 {voxels}복셀로 상한 {max}복셀을 넘는다. 복셀을 키우거나 격자를 줄여야 한다"
    )]
    TooLarge { voxels: usize, max: usize },
    #[error("칸의 볼륨과 합성 볼륨의 깊이 방향 격자가 다르다")]
    DepthMismatch,
    #[error("칸의 복셀은 {cell} m인데 합성 볼륨의 복셀은 {map} m다")]
    VoxelMismatch { cell: f64, map: f64 },
    #[error(transparent)]
    Grid(#[from] VolumeError),
}

impl Explain for MapVolumeError {
    fn english(&self) -> String {
        match self {
            Self::TooLarge { voxels, max } => format!(
                "The map volume has {voxels} voxels, more than the limit of {max}. Make the voxels larger or the grid smaller."
            ),
            Self::DepthMismatch => {
                "The cell volume and the map volume have different depth grids.".to_string()
            }
            Self::VoxelMismatch { cell, map } => {
                format!("The cell voxels are {cell} m, but the map volume voxels are {map} m.")
            }
            Self::Grid(error) => error.english(),
        }
    }
}

/// 합성 중인 맵 볼륨
#[derive(Clone, Debug)]
pub struct MapVolume {
    grid: VolumeGrid,
    mode: Compound,
    /// 평균이면 무게를 곱한 합, 최댓값이면 지금까지의 최댓값
    acc: Vec<f32>,
    /// 열(X, Y)마다 그 열을 덮은 칸들의 무게 합. 무게는 깊이와 무관해서 열마다 하나만 둔다.
    weight: Vec<f32>,
    /// 열마다 그 열을 덮은 칸의 수
    count: Vec<u16>,
    cells: usize,
}

/// 칸 안에서의 무게. `t`는 칸 가운데가 0, 영상의 바깥 면이 ±1인 자리다. 가운데에서 1이고
/// 가장자리로 가며 0에 가까워진다.
fn taper(t: f64) -> f32 {
    let c = (0.5 * std::f64::consts::PI * t.clamp(-1.0, 1.0)).cos();
    (c * c) as f32
}

impl MapVolume {
    /// 맵 전체를 덮는 격자. `cell`은 칸 하나를 재구성하는 격자(탐촉자 기준)다.
    ///
    /// 첫 칸의 복셀 자리에 맞춘다. 칸 간격이 복셀의 정수배면 모든 칸의 복셀이 합성 볼륨의
    /// 복셀과 겹쳐서 보간이 필요 없다.
    pub fn grid_for(map: &ScanMap, cell: &VolumeGrid) -> Result<VolumeGrid, MapVolumeError> {
        let voxel = cell.voxel();
        let extra = |step: Meters, count: u32| -> u32 {
            ((step * f64::from(count - 1)) / voxel - 1.0e-9)
                .ceil()
                .max(0.0) as u32
        };
        let (step, origin) = (map.step(), map.origin());
        let nx = cell.nx() + extra(step.0, map.cols());
        let ny = cell.ny() + extra(step.1, map.rows());
        let voxels = nx as usize * ny as usize * cell.nz() as usize;
        if voxels > MAX_MAP_VOXELS {
            return Err(MapVolumeError::TooLarge {
                voxels,
                max: MAX_MAP_VOXELS,
            });
        }
        Ok(VolumeGrid::new(
            nx,
            ny,
            cell.nz(),
            voxel,
            Position {
                x: origin.0 + cell.origin().x,
                y: origin.1 + cell.origin().y,
                z: cell.origin().z,
            },
        )?)
    }

    pub fn new(grid: VolumeGrid, mode: Compound) -> Result<Self, MapVolumeError> {
        let voxels = grid.voxel_count();
        if voxels > MAX_MAP_VOXELS {
            return Err(MapVolumeError::TooLarge {
                voxels,
                max: MAX_MAP_VOXELS,
            });
        }
        Ok(Self {
            grid,
            mode,
            acc: vec![0.0; voxels],
            weight: vec![0.0; grid.nx() as usize * grid.ny() as usize],
            count: vec![0; grid.nx() as usize * grid.ny() as usize],
            cells: 0,
        })
    }

    pub fn grid(&self) -> &VolumeGrid {
        &self.grid
    }

    pub fn mode(&self) -> Compound {
        self.mode
    }

    /// 넣은 칸의 수
    pub fn cells(&self) -> usize {
        self.cells
    }

    /// 넣은 것을 모두 비운다.
    pub fn clear(&mut self) {
        self.acc.fill(0.0);
        self.weight.fill(0.0);
        self.count.fill(0);
        self.cells = 0;
    }

    /// 칸 하나의 볼륨을 `placement` 자리에 겹쳐 넣는다.
    pub fn add(&mut self, cell: &Volume, placement: ScanPlacement) -> Result<(), MapVolumeError> {
        let (map, local) = (self.grid, *cell.grid());
        let voxel = map.voxel();
        if (local.voxel().value() - voxel.value()).abs() > 1.0e-9 * voxel.value() {
            return Err(MapVolumeError::VoxelMismatch {
                cell: local.voxel().value(),
                map: voxel.value(),
            });
        }
        if local.nz() != map.nz()
            || (local.origin().z.value() - map.origin().z.value()).abs() > 1.0e-9
        {
            return Err(MapVolumeError::DepthMismatch);
        }
        let h = voxel.value();
        let (sin, cos) = f64::from(placement.rotation_deg).to_radians().sin_cos();
        let (px, py) = (placement.x.value(), placement.y.value());
        let (lx0, ly0) = (local.origin().x.value(), local.origin().y.value());
        let (mx0, my0) = (map.origin().x.value(), map.origin().y.value());
        let (lnx, lny) = (local.nx() as usize, local.ny() as usize);
        let (mnx, mny, nz) = (map.nx() as usize, map.ny() as usize, map.nz() as usize);

        // 칸의 네 모서리가 시편 좌표에서 차지하는 범위만 훑는다
        let mut range = [f64::MAX, f64::MIN, f64::MAX, f64::MIN];
        for (u, v) in [(0, 0), (lnx - 1, 0), (0, lny - 1), (lnx - 1, lny - 1)] {
            let (lx, ly) = (lx0 + h * u as f64, ly0 + h * v as f64);
            let (wx, wy) = (px + lx * cos - ly * sin, py + lx * sin + ly * cos);
            range = [
                range[0].min(wx),
                range[1].max(wx),
                range[2].min(wy),
                range[3].max(wy),
            ];
        }
        let span = |lo: f64, hi: f64, start: f64, n: usize| {
            let first = ((lo - start) / h - 1.0e-6).ceil().max(0.0) as usize;
            let last = ((hi - start) / h + 1.0e-6).floor().min(n as f64 - 1.0);
            (first, last)
        };
        let (x_first, x_last) = span(range[0], range[1], mx0, mnx);
        let (y_first, y_last) = span(range[2], range[3], my0, mny);
        if x_last < 0.0 || y_last < 0.0 {
            self.cells += 1;
            return Ok(());
        }

        let data = cell.data();
        let (local_plane, map_plane) = (lnx * lny, mnx * mny);
        // 칸 가운데의 복셀 자리와, 가운데에서 영상의 바깥 면까지의 복셀 수
        let (uc, vc) = (0.5 * (lnx - 1) as f64, 0.5 * (lny - 1) as f64);
        let (half_u, half_v) = (0.5 * lnx as f64, 0.5 * lny as f64);
        for iy in y_first..=(y_last as usize) {
            for ix in x_first..=(x_last as usize) {
                // 시편 좌표의 복셀 중심을 탐촉자 기준으로 옮긴다
                let (dx, dy) = (mx0 + h * ix as f64 - px, my0 + h * iy as f64 - py);
                let u = ((dx * cos + dy * sin) - lx0) / h;
                let v = ((-dx * sin + dy * cos) - ly0) / h;
                // 복셀 자리에 거의 맞으면 맞은 것으로 본다. 칸 간격이 복셀의 정수배일 때다.
                let snap = |t: f64| {
                    if (t - t.round()).abs() < 1.0e-6 {
                        t.round()
                    } else {
                        t
                    }
                };
                let (u, v) = (snap(u), snap(v));
                if u < 0.0 || v < 0.0 || u > (lnx - 1) as f64 || v > (lny - 1) as f64 {
                    continue;
                }
                let (u0, v0) = (u.floor() as usize, v.floor() as usize);
                let (u1, v1) = ((u0 + 1).min(lnx - 1), (v0 + 1).min(lny - 1));
                let (fu, fv) = ((u - u0 as f64) as f32, (v - v0 as f64) as f32);
                let corners = [
                    (v0 * lnx + u0, (1.0 - fu) * (1.0 - fv)),
                    (v0 * lnx + u1, fu * (1.0 - fv)),
                    (v1 * lnx + u0, (1.0 - fu) * fv),
                    (v1 * lnx + u1, fu * fv),
                ];
                let column = iy * mnx + ix;
                let weight = taper((u - uc) / half_u) * taper((v - vc) / half_v);
                self.weight[column] += weight;
                self.count[column] = self.count[column].saturating_add(1);
                for iz in 0..nz {
                    let plane = &data[iz * local_plane..(iz + 1) * local_plane];
                    let value: f32 = corners.iter().map(|&(at, w)| w * plane[at]).sum();
                    let at = iz * map_plane + column;
                    match self.mode {
                        Compound::Mean => self.acc[at] += weight * value,
                        Compound::Max => self.acc[at] = self.acc[at].max(value),
                    }
                }
            }
        }
        self.cells += 1;
        Ok(())
    }

    /// 지금까지 넣은 칸으로 볼륨을 만든다. 아무 칸도 덮지 않은 복셀은 0이다.
    pub fn resolve(&self) -> Result<Volume, MapVolumeError> {
        let data = match self.mode {
            Compound::Max => self.acc.clone(),
            Compound::Mean => {
                let plane = self.weight.len();
                self.acc
                    .iter()
                    .enumerate()
                    .map(|(at, &sum)| {
                        let weight = self.weight[at % plane];
                        if weight > 0.0 { sum / weight } else { 0.0 }
                    })
                    .collect()
            }
        };
        Ok(Volume::new(self.grid, data)?)
    }

    /// 그 열(X, Y)을 덮은 칸의 수
    pub fn coverage(&self, ix: u32, iy: u32) -> u32 {
        u32::from(self.count[iy as usize * self.grid.nx() as usize + ix as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 재구성 크레이트의 모든 오류가 영어 문장을 낸다.
    #[test]
    fn nfr_11_every_recon_error_has_an_english_sentence() {
        use contomo_core::{Message, has_hangul};

        use crate::GpuError;

        let errors: Vec<Box<dyn Explain>> = vec![
            Box::new(MapVolumeError::TooLarge {
                voxels: 200_000_000,
                max: MAX_MAP_VOXELS,
            }),
            Box::new(MapVolumeError::DepthMismatch),
            Box::new(MapVolumeError::VoxelMismatch {
                cell: 0.01,
                map: 0.02,
            }),
            Box::new(MapVolumeError::Grid(VolumeError::EmptyGrid)),
            Box::new(GpuError::NoAdapter("no adapter".to_owned())),
            Box::new(GpuError::NoDevice("no device".to_owned())),
            Box::new(GpuError::PairCountMismatch {
                frame: 2,
                geometry: 3,
            }),
            Box::new(GpuError::GridTooLarge { limit: 2048 }),
            Box::new(GpuError::Failed(Message::new(
                "자원을 만들지 못했다",
                "could not create the resources",
            ))),
            Box::new(GpuError::Failed(Message::of(&VolumeError::BadVoxel(0.0)))),
        ];
        for error in &errors {
            let english = error.english();
            assert!(!english.is_empty(), "{error}");
            assert!(!has_hangul(&english), "{english}");
            assert!(has_hangul(&error.to_string()), "{error}");
        }
        assert_eq!(
            GpuError::Failed(Message::new("자원을 만들지 못했다", "x")).to_string(),
            "GPU 작업이 실패했다: 자원을 만들지 못했다"
        );
    }

    fn mm(value: f64) -> Meters {
        Meters::from_mm(value)
    }

    /// 6 × 4 × 3복셀(10 mm)의 칸 격자. 탐촉자 기준 X는 −25…25 mm, Y는 −15…15 mm다.
    fn cell_grid() -> VolumeGrid {
        VolumeGrid::covering(mm(60.0), mm(40.0), mm(30.0), mm(10.0)).unwrap()
    }

    /// 한 복셀만 값이 있는 칸 볼륨
    fn cell_with(ix: u32, iy: u32, iz: u32, value: f32) -> Volume {
        let grid = cell_grid();
        let mut data = vec![0.0; grid.voxel_count()];
        data[grid.index(ix, iy, iz)] = value;
        Volume::new(grid, data).unwrap()
    }

    fn at(x_mm: f64, y_mm: f64, rotation_deg: f32) -> ScanPlacement {
        ScanPlacement {
            x: mm(x_mm),
            y: mm(y_mm),
            rotation_deg,
        }
    }

    fn map(cols: u32, rows: u32, step_mm: f64) -> ScanMap {
        ScanMap::new(
            "시험",
            (mm(100.0), mm(200.0)),
            (mm(step_mm), mm(step_mm)),
            cols,
            rows,
        )
        .unwrap()
    }

    #[test]
    fn prc_05_the_map_grid_covers_every_cell_and_lines_up_with_the_first() {
        let grid = MapVolume::grid_for(&map(3, 2, 30.0), &cell_grid()).unwrap();
        // 가로는 칸 폭 6복셀에 두 칸 더(30 mm씩), 세로는 4복셀에 한 칸 더
        assert_eq!((grid.nx(), grid.ny(), grid.nz()), (12, 7, 3));
        let origin = grid.origin();
        assert!((origin.x.as_mm() - 75.0).abs() < 1e-9 && (origin.y.as_mm() - 185.0).abs() < 1e-9);
        assert!((origin.z.as_mm() - 5.0).abs() < 1e-9);
        // 칸 간격이 복셀의 정수배가 아니면 올림한다
        let grid = MapVolume::grid_for(&map(2, 1, 25.0), &cell_grid()).unwrap();
        assert_eq!((grid.nx(), grid.ny()), (9, 4));

        // 너무 큰 맵은 만들지 않는다
        let big = VolumeGrid::covering(mm(400.0), mm(200.0), mm(1000.0), mm(1.0)).unwrap();
        assert!(matches!(
            MapVolume::grid_for(&map(20, 10, 100.0), &big),
            Err(MapVolumeError::TooLarge { .. })
        ));
    }

    #[test]
    fn prc_05_a_reflector_seen_from_two_cells_lands_on_one_voxel() {
        let scan_map = map(2, 1, 30.0);
        let grid = MapVolume::grid_for(&scan_map, &cell_grid()).unwrap();
        // 반사체는 시편 좌표 (115, 205, 15) mm에 있다. 첫 칸(100, 200)에서는 탐촉자 기준
        // (15, 5) mm, 둘째 칸(130, 200)에서는 (−15, 5) mm에 보인다.
        let first = cell_with(4, 2, 1, 2.0);
        let second = cell_with(1, 2, 1, 4.0);

        for (mode, expected) in [(Compound::Mean, 3.0), (Compound::Max, 4.0)] {
            let mut volume = MapVolume::new(grid, mode).unwrap();
            volume
                .add(&first, scan_map.placement(0, 0).unwrap())
                .unwrap();
            volume
                .add(&second, scan_map.placement(1, 0).unwrap())
                .unwrap();
            assert_eq!(volume.cells(), 2);
            let resolved = volume.resolve().unwrap();
            let peak = resolved.peak();
            let p = resolved.grid().position(peak[0], peak[1], peak[2]);
            assert!(
                (p.x.as_mm() - 115.0).abs() < 1e-6,
                "{mode:?} {}",
                p.x.as_mm()
            );
            assert!((p.y.as_mm() - 205.0).abs() < 1e-6 && (p.z.as_mm() - 15.0).abs() < 1e-6);
            assert!(
                (resolved.max() - expected).abs() < 1e-5,
                "{mode:?} {}",
                resolved.max()
            );
            // 값이 있는 복셀은 그 하나뿐이다
            assert_eq!(resolved.data().iter().filter(|v| **v > 0.0).count(), 1);
            // 두 칸이 겹치는 곳은 2, 한 칸만 덮는 곳은 1, 아무도 덮지 않는 곳은 없다
            assert_eq!(volume.coverage(peak[0], peak[1]), 2);
            assert_eq!(volume.coverage(0, 0), 1);
            assert_eq!(volume.coverage(grid.nx() - 1, 0), 1);
        }
    }

    #[test]
    fn prc_05_a_single_cell_reflector_is_halved_by_the_mean_where_two_cells_overlap() {
        let scan_map = map(2, 1, 30.0);
        let grid = MapVolume::grid_for(&scan_map, &cell_grid()).unwrap();
        let mut volume = MapVolume::new(grid, Compound::Mean).unwrap();
        // 첫 칸에만 보이는 값(허상). 둘째 칸은 같은 자리를 덮지만 아무것도 없다.
        volume
            .add(&cell_with(4, 2, 1, 2.0), scan_map.placement(0, 0).unwrap())
            .unwrap();
        volume
            .add(&cell_with(0, 0, 0, 0.0), scan_map.placement(1, 0).unwrap())
            .unwrap();
        assert_eq!(volume.resolve().unwrap().max(), 1.0);

        volume.clear();
        assert_eq!(volume.cells(), 0);
        assert_eq!(volume.resolve().unwrap().max(), 0.0);
        assert_eq!(volume.coverage(0, 0), 0);
    }

    #[test]
    fn prc_05_a_neighbour_that_only_grazes_a_spot_does_not_halve_it() {
        let scan_map = map(2, 1, 30.0);
        let grid = MapVolume::grid_for(&scan_map, &cell_grid()).unwrap();
        let mut volume = MapVolume::new(grid, Compound::Mean).unwrap();
        // 첫 칸의 가운데 가까이(탐촉자 기준 X 5 mm)에 값이 있다. 둘째 칸은 같은 자리를 영상의
        // 가장자리(X −25 mm)로 덮고 거기서 아무것도 보지 못했다.
        volume
            .add(&cell_with(3, 2, 1, 2.0), scan_map.placement(0, 0).unwrap())
            .unwrap();
        volume
            .add(&cell_with(0, 0, 0, 0.0), scan_map.placement(1, 0).unwrap())
            .unwrap();
        let resolved = volume.resolve().unwrap();
        let peak = resolved.peak();
        assert_eq!(volume.coverage(peak[0], peak[1]), 2);
        // 무게가 같았다면 1.0이 됐을 값이다. 가운데로 본 칸의 값이 거의 그대로 남는다.
        assert!(resolved.max() > 1.8, "{}", resolved.max());
        assert!(resolved.max() < 2.0);
    }

    #[test]
    fn prc_05_rotated_and_offset_cells_go_where_the_probe_was() {
        let grid = VolumeGrid::new(
            20,
            20,
            3,
            mm(10.0),
            Position {
                x: mm(5.0),
                y: mm(5.0),
                z: mm(5.0),
            },
        )
        .unwrap();
        // 탐촉자 기준 (25, 5) mm의 복셀. 90도 돌려 (100, 100)에 대면 시편의 (95, 125)가 된다.
        let mut volume = MapVolume::new(grid, Compound::Max).unwrap();
        volume
            .add(&cell_with(5, 2, 2, 1.0), at(100.0, 100.0, 90.0))
            .unwrap();
        let resolved = volume.resolve().unwrap();
        let peak = resolved.peak();
        let p = resolved.grid().position(peak[0], peak[1], peak[2]);
        assert!((p.x.as_mm() - 95.0).abs() < 1e-6, "{}", p.x.as_mm());
        assert!((p.y.as_mm() - 125.0).abs() < 1e-6, "{}", p.y.as_mm());
        assert!((p.z.as_mm() - 25.0).abs() < 1e-6);
        assert!((resolved.max() - 1.0).abs() < 1e-5);

        // 복셀 반 칸 어긋나게 대면 이웃 두 복셀에 반씩 나뉜다
        let mut volume = MapVolume::new(grid, Compound::Max).unwrap();
        volume
            .add(&cell_with(3, 2, 0, 1.0), at(100.0, 105.0, 0.0))
            .unwrap();
        let resolved = volume.resolve().unwrap();
        // 탐촉자 기준 (5, 5) → 시편 (105, 110). 복셀 중심 Y는 105와 115다.
        let near = resolved.grid().nearest(Position {
            x: mm(105.0),
            y: mm(105.0),
            z: mm(5.0),
        });
        let a = resolved.at(near[0], near[1], 0);
        let b = resolved.at(near[0], near[1] + 1, 0);
        assert!((a - 0.5).abs() < 1e-5 && (b - 0.5).abs() < 1e-5, "{a} {b}");

        // 맵 밖에 댄 칸은 아무것도 넣지 않는다
        let mut volume = MapVolume::new(grid, Compound::Max).unwrap();
        volume
            .add(&cell_with(3, 2, 0, 1.0), at(900.0, 900.0, 0.0))
            .unwrap();
        assert_eq!(volume.resolve().unwrap().max(), 0.0);
    }

    #[test]
    fn prc_05_mismatched_cell_grids_are_refused() {
        let grid = MapVolume::grid_for(&map(2, 1, 30.0), &cell_grid()).unwrap();
        let mut volume = MapVolume::new(grid, Compound::Mean).unwrap();
        let finer = VolumeGrid::covering(mm(60.0), mm(40.0), mm(30.0), mm(5.0)).unwrap();
        let cell = Volume::new(finer, vec![0.0; finer.voxel_count()]).unwrap();
        assert!(matches!(
            volume.add(&cell, at(100.0, 200.0, 0.0)),
            Err(MapVolumeError::VoxelMismatch { .. })
        ));
        let deeper = VolumeGrid::covering(mm(60.0), mm(40.0), mm(50.0), mm(10.0)).unwrap();
        let cell = Volume::new(deeper, vec![0.0; deeper.voxel_count()]).unwrap();
        assert_eq!(
            volume.add(&cell, at(100.0, 200.0, 0.0)),
            Err(MapVolumeError::DepthMismatch)
        );
        assert_eq!(volume.cells(), 0);
    }
}
