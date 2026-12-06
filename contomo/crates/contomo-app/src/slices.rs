//! 볼륨의 단면을 그림으로 만든다(UI-05, 설계 문서 7.2절의 "표시만 갱신" 항목).
//!
//! 볼륨 값을 최댓값에 대한 dB로 바꾸고, 디지털 이득과 표시 범위를 적용해 색을 입힌다.
//! 화면과 무관한 순수한 계산이어서 시험하기 쉽다.

use contomo_core::{Meters, Volume};
use contomo_dsp::{Reading, ThicknessMap};
use serde::{Deserialize, Serialize};

/// 색상표(설계 문서 7.2절: 네 가지)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Colormap {
    /// 검정에서 빨강, 노랑을 거쳐 흰색
    #[default]
    Heat,
    /// 흑백
    Gray,
    /// 남색에서 초록을 거쳐 노랑
    Viridis,
    /// 파랑에서 초록, 노랑을 거쳐 빨강
    Jet,
}

impl Colormap {
    pub const ALL: [Self; 4] = [Self::Heat, Self::Gray, Self::Viridis, Self::Jet];

    fn stops(self) -> &'static [(f32, [f32; 3])] {
        match self {
            Self::Heat => &[
                (0.00, [0.00, 0.00, 0.00]),
                (0.35, [0.70, 0.05, 0.05]),
                (0.70, [1.00, 0.70, 0.10]),
                (1.00, [1.00, 1.00, 1.00]),
            ],
            Self::Gray => &[(0.0, [0.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 1.0])],
            Self::Viridis => &[
                (0.00, [0.27, 0.00, 0.33]),
                (0.25, [0.23, 0.32, 0.55]),
                (0.50, [0.13, 0.57, 0.55]),
                (0.75, [0.37, 0.79, 0.38]),
                (1.00, [0.99, 0.91, 0.14]),
            ],
            Self::Jet => &[
                (0.00, [0.00, 0.00, 0.50]),
                (0.35, [0.00, 0.80, 1.00]),
                (0.50, [0.20, 1.00, 0.20]),
                (0.65, [1.00, 0.90, 0.00]),
                (1.00, [0.60, 0.00, 0.00]),
            ],
        }
    }

    /// 0–1의 값을 색으로 바꾼다.
    pub fn color(self, level: f32) -> [u8; 3] {
        let level = level.clamp(0.0, 1.0);
        let stops = self.stops();
        let upper = stops
            .iter()
            .position(|s| s.0 >= level)
            .unwrap_or(stops.len() - 1)
            .max(1);
        let (a, b) = (stops[upper - 1], stops[upper]);
        let f = (level - a.0) / (b.0 - a.0);
        let mix = |i: usize| ((a.1[i] + (b.1[i] - a.1[i]) * f).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        [mix(0), mix(1), mix(2)]
    }
}

/// 영상 평활화의 세기
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Smoothing {
    Off,
    Weak,
    #[default]
    Medium,
    Strong,
}

impl Smoothing {
    pub const ALL: [Self; 4] = [Self::Off, Self::Weak, Self::Medium, Self::Strong];

    /// 3 × 3 평균을 되풀이하는 횟수
    fn passes(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Weak => 1,
            Self::Medium => 2,
            Self::Strong => 3,
        }
    }
}

/// 표시 조건. 바꿔도 다시 계산하지 않고 그림만 다시 만든다.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayParams {
    /// 디지털 이득[dB]. −10–60
    pub digital_gain_db: f32,
    pub colormap: Colormap,
    /// 표시 범위[dB]. 10–60. 최댓값에서 이만큼 아래가 색상표의 바닥이다.
    pub range_db: f32,
    pub smoothing: Smoothing,
}

impl Default for DisplayParams {
    fn default() -> Self {
        Self {
            digital_gain_db: 0.0,
            colormap: Colormap::default(),
            range_db: 40.0,
            smoothing: Smoothing::default(),
        }
    }
}

/// 단면의 방향
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plane {
    /// B-스캔: X–Z 단면. 가로가 X, 세로가 깊이
    Xz,
    /// C-스캔: X–Y 단면. 가로가 X, 세로가 Y
    Xy,
    /// D-스캔: Y–Z 단면. 가로가 Y, 세로가 깊이
    Yz,
}

/// 색을 입힌 단면 그림. 화소는 위에서 아래, 왼쪽에서 오른쪽 순서의 RGBA다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SliceImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// 볼륨 값의 dB. 볼륨의 최댓값이 0 dB다.
pub fn amplitude_db(value: f32, max: f32) -> f32 {
    20.0 * (value.max(1.0e-12) / max.max(1.0e-12)).log10()
}

fn smooth(levels: &mut [f32], width: usize, height: usize, passes: usize) {
    for _ in 0..passes {
        let source = levels.to_vec();
        for y in 0..height {
            for x in 0..width {
                let (mut sum, mut count) = (0.0, 0.0);
                for dy in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for dx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        sum += source[dy * width + dx];
                        count += 1.0;
                    }
                }
                levels[y * width + x] = sum / count;
            }
        }
    }
}

/// 볼륨에서 `index`번째 단면을 잘라 색을 입힌다. `index`는 단면에 수직인 축의 복셀 번호다.
pub fn slice(volume: &Volume, plane: Plane, index: u32, display: &DisplayParams) -> SliceImage {
    let grid = volume.grid();
    let (nx, ny, nz) = (grid.nx(), grid.ny(), grid.nz());
    let (width, height) = match plane {
        Plane::Xz => (nx, nz),
        Plane::Xy => (nx, ny),
        Plane::Yz => (ny, nz),
    };
    let max = volume.max();
    let range = display.range_db.max(1.0);
    let mut levels: Vec<f32> = Vec::with_capacity(width as usize * height as usize);
    for v in 0..height {
        for u in 0..width {
            let value = match plane {
                Plane::Xz => volume.at(u, index.min(ny - 1), v),
                Plane::Xy => volume.at(u, v, index.min(nz - 1)),
                Plane::Yz => volume.at(index.min(nx - 1), u, v),
            };
            let db = amplitude_db(value, max) + display.digital_gain_db;
            levels.push(((db + range) / range).clamp(0.0, 1.0));
        }
    }
    smooth(
        &mut levels,
        width as usize,
        height as usize,
        display.smoothing.passes(),
    );
    let mut rgba = Vec::with_capacity(levels.len() * 4);
    for level in levels {
        rgba.extend_from_slice(&display.colormap.color(level));
        rgba.push(255);
    }
    SliceImage {
        width: width as usize,
        height: height as usize,
        rgba,
    }
}

/// 두께 지도 그림과 거기에 쓴 두께의 범위
#[derive(Clone, Debug, PartialEq)]
pub struct ThicknessImage {
    /// 가로가 X, 세로가 Y다. 첫 줄이 Y가 가장 작은 줄이다.
    pub image: SliceImage,
    /// 색을 입힌 두께의 가장 작은 값과 큰 값. 읽힌 열이 없으면 `None`이다.
    pub range: Option<(Meters, Meters)>,
}

/// 빗금의 주기[화소]
const HATCH: usize = 4;

/// 두께 지도를 그림으로 만든다(설계 문서 9.2절).
///
/// 두께가 읽힌 열은 얇은 곳에서 두꺼운 곳으로 가며 남색에서 노랑으로 칠한다. 신뢰도가 낮아
/// 판독 불가인 열은 색을 칠하지 않고 빗금으로 둔다. 아무 칸도 덮지 않은 열은 비워 둔다.
/// `coverage`는 열을 덮은 칸의 수이고 순서는 `[y][x]`다.
pub fn thickness_image(map: &ThicknessMap, coverage: &[u8]) -> ThicknessImage {
    let (width, height) = (map.nx() as usize, map.ny() as usize);
    let covered = |index: usize| coverage.get(index).is_none_or(|&count| count > 0);
    let readable = map
        .columns()
        .iter()
        .enumerate()
        .filter(|(index, _)| covered(*index))
        .filter_map(|(_, column)| column.reading.thickness().map(Meters::value));
    let range = readable.fold(None, |range: Option<(f64, f64)>, d| match range {
        None => Some((d, d)),
        Some((lo, hi)) => Some((lo.min(d), hi.max(d))),
    });
    let mut rgba = Vec::with_capacity(width * height * 4);
    for (index, column) in map.columns().iter().enumerate() {
        let (x, y) = (index % width.max(1), index / width.max(1));
        let pixel = if !covered(index) {
            [0, 0, 0, 0]
        } else {
            match (column.reading, range) {
                (Reading::Thickness(d), Some((lo, hi))) => {
                    let level = if hi > lo {
                        ((d.value() - lo) / (hi - lo)) as f32
                    } else {
                        0.5
                    };
                    let [r, g, b] = Colormap::Viridis.color(level);
                    [r, g, b, 255]
                }
                _ if (x + y) % HATCH < HATCH / 2 => [150, 150, 150, 255],
                _ => [45, 45, 45, 255],
            }
        };
        rgba.extend_from_slice(&pixel);
    }
    ThicknessImage {
        image: SliceImage {
            width,
            height,
            rgba,
        },
        range: range.map(|(lo, hi)| (Meters::new(lo), Meters::new(hi))),
    }
}

#[cfg(test)]
mod tests {
    use contomo_core::{Meters, Position, VolumeGrid};
    use contomo_dsp::{VolumeThicknessParams, thickness_map};

    use super::*;

    #[test]
    fn ui_08_thickness_map_colours_readable_columns_and_hatches_the_rest() {
        // 4 × 3열, 깊이 60복셀(5 mm). 왼쪽 두 열은 200 mm, 그다음 열은 250 mm에 저면이 있고
        // 맨 오른쪽 열에는 아무것도 없다.
        let grid = VolumeGrid::new(4, 3, 60, Meters::from_mm(5.0), Position::default()).unwrap();
        let mut data = vec![0.001f32; grid.voxel_count()];
        for iy in 0..3 {
            for (ix, depth) in [(0u32, 40u32), (1, 40), (2, 50)] {
                data[grid.index(ix, iy, depth)] = 1.0;
            }
        }
        let volume = Volume::new(grid, data).unwrap();
        let params = VolumeThicknessParams {
            neighbors: 0,
            ..VolumeThicknessParams::default()
        };
        let map = thickness_map(&volume, &params);
        // 마지막 줄(Y가 가장 큰 줄)은 아무 칸도 덮지 않았다
        let mut coverage = vec![1u8; 12];
        coverage[8..].fill(0);
        let made = thickness_image(&map, &coverage);
        assert_eq!((made.image.width, made.image.height), (4, 3));
        let (lo, hi) = made.range.unwrap();
        assert!((lo.as_mm() - 200.0).abs() <= 5.0 && (hi.as_mm() - 250.0).abs() <= 5.0);

        let at = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 4 + x) * 4;
            [
                made.image.rgba[i],
                made.image.rgba[i + 1],
                made.image.rgba[i + 2],
                made.image.rgba[i + 3],
            ]
        };
        // 얇은 곳은 색상표의 아래 끝, 두꺼운 곳은 위 끝
        let [r, g, b] = Colormap::Viridis.color(0.0);
        assert_eq!(at(0, 0), [r, g, b, 255]);
        assert_eq!(at(1, 1), [r, g, b, 255]);
        let [r, g, b] = Colormap::Viridis.color(1.0);
        assert_eq!(at(2, 0), [r, g, b, 255]);
        // 판독 불가인 열은 회색 빗금이다. 색이 없다.
        for y in 0..2 {
            let p = at(3, y);
            assert!(p[0] == p[1] && p[1] == p[2] && p[3] == 255, "{p:?}");
        }
        assert_ne!(at(3, 0), at(3, 1));
        // 덮지 않은 줄은 비어 있다
        for x in 0..4 {
            assert_eq!(at(x, 2), [0, 0, 0, 0]);
        }
    }

    fn volume() -> Volume {
        let grid = VolumeGrid::new(4, 3, 5, Meters::from_mm(5.0), Position::default()).unwrap();
        let mut data = vec![0.001f32; grid.voxel_count()];
        data[grid.index(1, 2, 3)] = 1.0;
        data[grid.index(2, 2, 3)] = 0.1;
        Volume::new(grid, data).unwrap()
    }

    fn plain() -> DisplayParams {
        DisplayParams {
            smoothing: Smoothing::Off,
            colormap: Colormap::Gray,
            ..DisplayParams::default()
        }
    }

    fn pixel(image: &SliceImage, x: usize, y: usize) -> u8 {
        image.rgba[(y * image.width + x) * 4]
    }

    #[test]
    fn ui_05_three_planes_cut_through_the_same_voxel() {
        let v = volume();
        let b = slice(&v, Plane::Xz, 2, &plain());
        assert_eq!((b.width, b.height), (4, 5));
        assert_eq!(pixel(&b, 1, 3), 255);
        let c = slice(&v, Plane::Xy, 3, &plain());
        assert_eq!((c.width, c.height), (4, 3));
        assert_eq!(pixel(&c, 1, 2), 255);
        let d = slice(&v, Plane::Yz, 1, &plain());
        assert_eq!((d.width, d.height), (3, 5));
        assert_eq!(pixel(&d, 2, 3), 255);
        // 다른 층을 자르면 그 복셀이 보이지 않는다
        assert_eq!(pixel(&slice(&v, Plane::Xz, 0, &plain()), 1, 3), 0);
        assert!(b.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }

    #[test]
    fn ui_06_range_and_digital_gain_change_only_the_picture() {
        let v = volume();
        // −20 dB인 복셀: 범위 40 dB에서는 절반 밝기, 범위 20 dB에서는 바닥
        let at_40 = pixel(&slice(&v, Plane::Xz, 2, &plain()), 2, 3);
        assert!((i32::from(at_40) - 128).abs() <= 2, "{at_40}");
        let narrow = DisplayParams {
            range_db: 20.0,
            ..plain()
        };
        assert_eq!(pixel(&slice(&v, Plane::Xz, 2, &narrow), 2, 3), 0);
        // 디지털 이득 20 dB를 주면 그 복셀이 최댓값과 같은 밝기가 된다
        let boosted = DisplayParams {
            digital_gain_db: 20.0,
            ..plain()
        };
        assert_eq!(pixel(&slice(&v, Plane::Xz, 2, &boosted), 2, 3), 255);
        assert!((amplitude_db(0.1, 1.0) + 20.0).abs() < 1e-4);
    }

    #[test]
    fn ui_06_smoothing_spreads_a_single_bright_voxel() {
        let v = volume();
        let sharp = slice(&v, Plane::Xz, 2, &plain());
        let soft = slice(
            &v,
            Plane::Xz,
            2,
            &DisplayParams {
                smoothing: Smoothing::Strong,
                ..plain()
            },
        );
        assert!(pixel(&soft, 1, 3) < pixel(&sharp, 1, 3));
        assert!(pixel(&soft, 1, 2) > pixel(&sharp, 1, 2));
    }

    #[test]
    fn ui_06_four_colormaps_run_from_dark_to_bright() {
        for map in Colormap::ALL {
            let sum = |c: [u8; 3]| u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2]);
            let (low, mid, high) = (map.color(0.0), map.color(0.5), map.color(1.0));
            assert_ne!(low, high, "{map:?}");
            if map != Colormap::Jet {
                assert!(sum(low) < sum(mid) && sum(mid) < sum(high), "{map:?}");
            }
            // 범위 밖의 값은 끝의 색으로 간다
            assert_eq!(map.color(-1.0), low);
            assert_eq!(map.color(2.0), high);
        }
    }
}
