//! 재구성 격자와 볼륨(설계 문서 5.1절, 6.3절).
//!
//! 볼륨은 캐시다. 원시 프레임과 교정, 처리 조건에서 언제든 다시 만든다.

use crate::geometry::Position;
use crate::units::Meters;

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum VolumeError {
    #[error("격자의 크기는 0일 수 없다")]
    EmptyGrid,
    #[error("복셀 크기 {0} m는 쓸 수 없다")]
    BadVoxel(f64),
    #[error("복셀이 {actual}개인데 격자는 {expected}개다")]
    LengthMismatch { expected: usize, actual: usize },
}

impl crate::Explain for VolumeError {
    fn english(&self) -> String {
        match self {
            Self::EmptyGrid => "The grid size cannot be 0.".to_string(),
            Self::BadVoxel(size) => format!("The voxel size {size} m cannot be used."),
            Self::LengthMismatch { expected, actual } => {
                format!("There are {actual} voxels, but the grid has {expected}.")
            }
        }
    }
}

/// 재구성 격자. X가 배열의 긴 방향, Y가 짧은 방향, Z가 깊이다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeGrid {
    nx: u32,
    ny: u32,
    nz: u32,
    voxel: Meters,
    /// 복셀 (0, 0, 0) 중심의 좌표
    origin: Position,
}

impl VolumeGrid {
    pub fn new(
        nx: u32,
        ny: u32,
        nz: u32,
        voxel: Meters,
        origin: Position,
    ) -> Result<Self, VolumeError> {
        if nx == 0 || ny == 0 || nz == 0 {
            return Err(VolumeError::EmptyGrid);
        }
        if !(voxel.is_finite() && voxel.value() > 0.0) {
            return Err(VolumeError::BadVoxel(voxel.value()));
        }
        Ok(Self {
            nx,
            ny,
            nz,
            voxel,
            origin,
        })
    }

    /// 측정면 아래의 영역을 덮는 격자. X와 Y는 원점을 가운데에 두고, Z는 측정면(0)에서
    /// 시작한다. 크기는 복셀 수로 올림한다.
    pub fn covering(
        width: Meters,
        height: Meters,
        depth: Meters,
        voxel: Meters,
    ) -> Result<Self, VolumeError> {
        if !(voxel.is_finite() && voxel.value() > 0.0) {
            return Err(VolumeError::BadVoxel(voxel.value()));
        }
        let count = |length: Meters| ((length / voxel) - 1.0e-9).ceil().max(0.0) as u32;
        let (nx, ny, nz) = (count(width), count(height), count(depth));
        let centered = |n: u32| voxel * (-0.5 * (f64::from(n) - 1.0));
        Self::new(
            nx,
            ny,
            nz,
            voxel,
            Position {
                x: centered(nx),
                y: centered(ny),
                z: voxel * 0.5,
            },
        )
    }

    pub fn nx(&self) -> u32 {
        self.nx
    }

    pub fn ny(&self) -> u32 {
        self.ny
    }

    pub fn nz(&self) -> u32 {
        self.nz
    }

    pub fn voxel(&self) -> Meters {
        self.voxel
    }

    pub fn origin(&self) -> Position {
        self.origin
    }

    pub fn voxel_count(&self) -> usize {
        self.nx as usize * self.ny as usize * self.nz as usize
    }

    /// 복셀 중심의 좌표
    pub fn position(&self, ix: u32, iy: u32, iz: u32) -> Position {
        Position {
            x: self.origin.x + self.voxel * f64::from(ix),
            y: self.origin.y + self.voxel * f64::from(iy),
            z: self.origin.z + self.voxel * f64::from(iz),
        }
    }

    /// 볼륨 배열에서의 자리. 순서는 `[z][y][x]`다.
    pub fn index(&self, ix: u32, iy: u32, iz: u32) -> usize {
        (iz as usize * self.ny as usize + iy as usize) * self.nx as usize + ix as usize
    }

    /// 좌표에 가장 가까운 복셀. 격자 밖이면 가장자리로 자른다.
    pub fn nearest(&self, p: Position) -> [u32; 3] {
        let pick = |value: Meters, start: Meters, n: u32| -> u32 {
            ((value - start) / self.voxel)
                .round()
                .clamp(0.0, f64::from(n) - 1.0) as u32
        };
        [
            pick(p.x, self.origin.x, self.nx),
            pick(p.y, self.origin.y, self.ny),
            pick(p.z, self.origin.z, self.nz),
        ]
    }

    /// 볼륨이 차지하는 상자의 두 꼭짓점(복셀의 바깥 면 기준)
    pub fn bounds(&self) -> (Position, Position) {
        let half = self.voxel * 0.5;
        let min = Position {
            x: self.origin.x - half,
            y: self.origin.y - half,
            z: self.origin.z - half,
        };
        let max = Position {
            x: min.x + self.voxel * f64::from(self.nx),
            y: min.y + self.voxel * f64::from(self.ny),
            z: min.z + self.voxel * f64::from(self.nz),
        };
        (min, max)
    }
}

/// 재구성한 볼륨. 값은 `[z][y][x]` 순서의 32 bit 실수다.
#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    grid: VolumeGrid,
    data: Vec<f32>,
}

impl Volume {
    pub fn new(grid: VolumeGrid, data: Vec<f32>) -> Result<Self, VolumeError> {
        if data.len() != grid.voxel_count() {
            return Err(VolumeError::LengthMismatch {
                expected: grid.voxel_count(),
                actual: data.len(),
            });
        }
        Ok(Self { grid, data })
    }

    pub fn grid(&self) -> &VolumeGrid {
        &self.grid
    }

    pub fn data(&self) -> &[f32] {
        &self.data
    }

    pub fn at(&self, ix: u32, iy: u32, iz: u32) -> f32 {
        self.data[self.grid.index(ix, iy, iz)]
    }

    /// 가장 큰 값
    pub fn max(&self) -> f32 {
        self.data.iter().copied().fold(0.0, f32::max)
    }

    /// 가장 큰 값이 있는 복셀
    pub fn peak(&self) -> [u32; 3] {
        let at = self
            .data
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(0, |(i, _)| i);
        let (nx, ny) = (self.grid.nx as usize, self.grid.ny as usize);
        [
            (at % nx) as u32,
            ((at / nx) % ny) as u32,
            (at / (nx * ny)) as u32,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prc_03_default_grid_is_640k_voxels_over_400_by_200_by_1000_mm() {
        // 설계 문서 6.3절의 기본 격자
        let grid = VolumeGrid::covering(
            Meters::from_mm(400.0),
            Meters::from_mm(200.0),
            Meters::from_mm(1000.0),
            Meters::from_mm(5.0),
        )
        .unwrap();
        assert_eq!((grid.nx(), grid.ny(), grid.nz()), (80, 40, 200));
        assert_eq!(grid.voxel_count(), 640_000);
        let (min, max) = grid.bounds();
        assert!((min.x.as_mm() + 200.0).abs() < 1e-9 && (max.x.as_mm() - 200.0).abs() < 1e-9);
        assert!((min.y.as_mm() + 100.0).abs() < 1e-9 && (max.y.as_mm() - 100.0).abs() < 1e-9);
        assert!(min.z.as_mm().abs() < 1e-9 && (max.z.as_mm() - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn prc_03_grid_maps_between_voxels_and_positions() {
        let grid = VolumeGrid::covering(
            Meters::from_mm(400.0),
            Meters::from_mm(200.0),
            Meters::from_mm(1000.0),
            Meters::from_mm(5.0),
        )
        .unwrap();
        let p = grid.position(45, 17, 60);
        assert!((p.x.as_mm() - 27.5).abs() < 1e-9);
        assert!((p.y.as_mm() + 12.5).abs() < 1e-9);
        assert!((p.z.as_mm() - 302.5).abs() < 1e-9);
        assert_eq!(grid.nearest(p), [45, 17, 60]);
        assert_eq!(grid.index(45, 17, 60), (60 * 40 + 17) * 80 + 45);
        // 격자 밖의 좌표는 가장자리로 간다
        let outside = Position {
            x: Meters::new(9.0),
            y: Meters::new(-9.0),
            z: Meters::new(-1.0),
        };
        assert_eq!(grid.nearest(outside), [79, 0, 0]);
    }

    #[test]
    fn prc_03_volume_checks_its_size_and_finds_the_peak() {
        let grid = VolumeGrid::new(4, 3, 2, Meters::from_mm(5.0), Position::default()).unwrap();
        assert_eq!(
            Volume::new(grid, vec![0.0; 23]),
            Err(VolumeError::LengthMismatch {
                expected: 24,
                actual: 23
            })
        );
        let mut data = vec![0.0; 24];
        data[grid.index(2, 1, 1)] = 7.5;
        let volume = Volume::new(grid, data).unwrap();
        assert_eq!(volume.peak(), [2, 1, 1]);
        assert_eq!(volume.max(), 7.5);
        assert_eq!(volume.at(2, 1, 1), 7.5);
        assert_eq!(
            VolumeGrid::new(0, 1, 1, Meters::new(0.005), Position::default()),
            Err(VolumeError::EmptyGrid)
        );
        assert!(matches!(
            VolumeGrid::covering(
                Meters::new(1.0),
                Meters::new(1.0),
                Meters::new(1.0),
                Meters::ZERO
            ),
            Err(VolumeError::BadVoxel(_))
        ));
    }
}
