//! PRC-05 맵 볼륨 합성: 시뮬레이터로 격자 스캔을 하고 칸마다의 볼륨을 합성한다.
//!
//! 수용 기준은 겹치는 두 칸에 함께 잡힌 반사체가 합성 볼륨에서 한 점으로 나타나고 위치 차가
//! 1복셀 이하인 것이다. 계산은 CPU로 하고 복셀을 10 mm로 해서 GPU 없이도 금방 끝난다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use contomo_core::{
    Calibration, Hertz, Meters, MetersPerSecond, Position, ScanMap, Seconds, Volume, VolumeGrid,
};
use contomo_device::{Device, Reflector, SimDevice, SimProbe, SimScene};
use contomo_dsp::{DirectMute, FrameParams, PreprocessParams, preprocess_frame, reconstruct_cpu};
use contomo_recon::{Compound, MapVolume};

fn mm(value: f64) -> Meters {
    Meters::from_mm(value)
}

/// 시편 좌표의 점 반사체들과 저면
fn scene(points: &[[f64; 3]]) -> SimScene {
    let mut reflectors = vec![Reflector::BackWall { depth: mm(400.0) }];
    reflectors.extend(points.iter().map(|p| Reflector::Point {
        position: Position {
            x: mm(p[0]),
            y: mm(p[1]),
            z: mm(p[2]),
        },
        strength: 1.0,
    }));
    SimScene {
        reflectors,
        noise_rms: 5.0,
        ..SimScene::default()
    }
}

/// 칸 하나를 재서 탐촉자 기준 볼륨을 만든다.
fn measure(device: &mut SimDevice, map: &ScanMap, col: u32, row: u32, grid: &VolumeGrid) -> Volume {
    device.set_placement(Some(map.placement(col, row).unwrap()));
    let geometry = device.info().geometry.clone();
    let truth = Calibration::manual(device.scene().velocity, device.scene().zero_time).unwrap();
    let raw = device.synthesize().unwrap();
    let params = FrameParams {
        band: PreprocessParams::around(Hertz::from_khz(50.0)),
        direct_mute: Some(DirectMute {
            velocity: MetersPerSecond::new(2700.0),
            zero_time: Seconds::from_micros(16.0),
            tail: Seconds::from_micros(50.0),
            taper: Seconds::from_micros(20.0),
        }),
    };
    let frame = preprocess_frame(&raw, &geometry, &params).unwrap();
    reconstruct_cpu(&frame, &geometry, &truth, grid).unwrap()
}

/// `center` 둘레 `reach`복셀 안에서 가장 큰 값의 복셀. 저면을 피하려고 범위를 좁혀 찾는다.
fn peak_near(volume: &Volume, center: Position, reach: i64) -> ([u32; 3], f32) {
    let grid = volume.grid();
    let c = grid.nearest(center);
    let range = |at: u32, n: u32| {
        let lo = (i64::from(at) - reach).max(0) as u32;
        let hi = (i64::from(at) + reach).min(i64::from(n) - 1) as u32;
        lo..=hi
    };
    let mut best = (c, f32::MIN);
    for iz in range(c[2], grid.nz()) {
        for iy in range(c[1], grid.ny()) {
            for ix in range(c[0], grid.nx()) {
                let value = volume.at(ix, iy, iz);
                if value > best.1 {
                    best = ([ix, iy, iz], value);
                }
            }
        }
    }
    best
}

/// 두 복셀의 가장 큰 축 차이
fn voxel_gap(a: [u32; 3], b: [u32; 3]) -> u32 {
    (0..3).map(|k| a[k].abs_diff(b[k])).max().unwrap()
}

#[test]
fn prc_05_a_reflector_seen_from_two_overlapping_cells_becomes_one_point() {
    // 100 mm 간격으로 가로 세 칸. 칸의 영상 폭이 400 mm여서 이웃 칸이 넓게 겹친다.
    let map = ScanMap::new("시험", (mm(200.0), mm(100.0)), (mm(100.0), mm(100.0)), 3, 1).unwrap();
    // 첫 칸과 둘째 칸 사이, 깊이 150 mm
    let truth = Position {
        x: mm(255.0),
        y: mm(105.0),
        z: mm(155.0),
    };
    let points = [[truth.x.as_mm(), truth.y.as_mm(), truth.z.as_mm()]];
    let mut device = SimDevice::new(SimProbe::Matrix4x8, scene(&points));
    let cell_grid = VolumeGrid::covering(mm(400.0), mm(200.0), mm(600.0), mm(10.0)).unwrap();
    let grid = MapVolume::grid_for(&map, &cell_grid).unwrap();
    assert_eq!((grid.nx(), grid.ny(), grid.nz()), (60, 20, 60));

    let mut mean = MapVolume::new(grid, Compound::Mean).unwrap();
    let mut max = MapVolume::new(grid, Compound::Max).unwrap();
    let mut seen = Vec::new();
    for col in 0..3 {
        let cell = measure(&mut device, &map, col, 0, &cell_grid);
        let placement = map.placement(col, 0).unwrap();
        // 이 칸에서 본 반사체의 자리를 시편 좌표로 옮긴다
        let local = Position {
            x: truth.x - placement.x,
            y: truth.y - placement.y,
            z: truth.z,
        };
        let (at, value) = peak_near(&cell, local, 4);
        let p = cell.grid().position(at[0], at[1], at[2]);
        let world = Position {
            x: p.x + placement.x,
            y: p.y + placement.y,
            z: p.z,
        };
        seen.push((grid.nearest(world), value));
        mean.add(&cell, placement).unwrap();
        max.add(&cell, placement).unwrap();
    }
    let wanted = grid.nearest(truth);
    // 칸마다 본 자리가 서로 1복셀 안에 있다
    for (at, value) in &seen {
        assert!(*value > 0.0);
        assert!(
            voxel_gap(*at, wanted) <= 1,
            "칸에서 본 자리 {at:?}, 참값 {wanted:?}"
        );
    }
    assert!(voxel_gap(seen[0].0, seen[1].0) <= 1, "{seen:?}");

    for (name, volume) in [
        ("평균", mean.resolve().unwrap()),
        ("최댓값", max.resolve().unwrap()),
    ] {
        let (at, value) = peak_near(&volume, truth, 6);
        assert!(
            voxel_gap(at, wanted) <= 1,
            "{name}: {at:?}, 참값 {wanted:?}"
        );
        // 한 점으로 나타난다: 그 둘레에서 최댓값의 절반을 넘는 봉우리가 하나뿐이다
        let mut peaks = 0;
        for iz in at[2].saturating_sub(6)..=(at[2] + 6).min(grid.nz() - 2) {
            for iy in 1..grid.ny() - 1 {
                for ix in at[0].saturating_sub(8).max(1)..=(at[0] + 8).min(grid.nx() - 2) {
                    let v = volume.at(ix, iy, iz);
                    if v < 0.5 * value || iz == 0 {
                        continue;
                    }
                    let higher = [
                        volume.at(ix - 1, iy, iz),
                        volume.at(ix + 1, iy, iz),
                        volume.at(ix, iy - 1, iz),
                        volume.at(ix, iy + 1, iz),
                        volume.at(ix, iy, iz - 1),
                        volume.at(ix, iy, iz + 1),
                    ]
                    .iter()
                    .any(|n| *n > v);
                    peaks += usize::from(!higher);
                }
            }
        }
        assert_eq!(peaks, 1, "{name}");
    }
}

#[test]
fn at_08_small_grid_scan_puts_every_reflector_within_one_voxel() {
    // AT-08을 줄인 것이다. 0.8 × 0.4 m를 100 mm 간격 5 × 3칸으로 훑는다. 전체 크기의
    // 시험은 `contomo-cli bench map`으로 한다.
    let map = ScanMap::new("시험", (mm(200.0), mm(100.0)), (mm(100.0), mm(100.0)), 5, 3).unwrap();
    let points = [
        [215.0, 95.0, 125.0],
        [385.0, 205.0, 205.0],
        [545.0, 285.0, 155.0],
        [305.0, 305.0, 255.0],
    ];
    let mut device = SimDevice::new(SimProbe::Matrix4x8, scene(&points));
    let cell_grid = VolumeGrid::covering(mm(400.0), mm(200.0), mm(600.0), mm(10.0)).unwrap();
    let grid = MapVolume::grid_for(&map, &cell_grid).unwrap();
    let mut volume = MapVolume::new(grid, Compound::Mean).unwrap();
    for row in 0..map.rows() {
        for col in 0..map.cols() {
            let cell = measure(&mut device, &map, col, row, &cell_grid);
            volume.add(&cell, map.placement(col, row).unwrap()).unwrap();
        }
    }
    assert_eq!(volume.cells(), 15);
    let resolved = volume.resolve().unwrap();
    for p in points {
        let truth = Position {
            x: mm(p[0]),
            y: mm(p[1]),
            z: mm(p[2]),
        };
        let wanted = grid.nearest(truth);
        let (at, _) = peak_near(&resolved, truth, 4);
        assert!(voxel_gap(at, wanted) <= 1, "{p:?}: {at:?}, 참값 {wanted:?}");
    }
    // 저면은 맵 한가운데에서 400 mm에 나온다
    let center = grid.nearest(Position {
        x: mm(400.0),
        y: mm(200.0),
        z: mm(400.0),
    });
    let column: Vec<f32> = (30..grid.nz())
        .map(|iz| resolved.at(center[0], center[1], iz))
        .collect();
    let deepest = column
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(i, _)| i as u32 + 30)
        .unwrap();
    let depth = grid.position(center[0], center[1], deepest).z.as_mm();
    assert!((depth - 400.0).abs() <= 10.0, "{depth}");
}
