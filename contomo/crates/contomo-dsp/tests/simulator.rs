//! 시뮬레이터 프레임으로 하는 시험: 자동 교정(AT-05)과 재구성 위치(DEV-01, PRC-02).

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use contomo_core::{
    Calibration, Hertz, Meters, MetersPerSecond, Position, ProbeGeometry, RawFrame, Seconds,
    VolumeGrid,
};
use contomo_device::{Device, Reflector, SimDevice, SimProbe, SimScene, SurfaceCrack};
use contomo_dsp::{
    AutoCalError, DirectMute, FrameParams, PreprocessParams, Preprocessor, SurfaceWaveParams,
    ThicknessParams, VolumeThicknessParams, calibrate_surface_wave, candidate, preprocess_frame,
    read_single, reconstruct_cpu, thickness_map,
};

fn band() -> PreprocessParams {
    PreprocessParams::around(Hertz::from_khz(50.0))
}

fn scene(velocity: f64, reflectors: Vec<Reflector>) -> SimScene {
    SimScene {
        velocity: MetersPerSecond::new(velocity),
        reflectors,
        ..SimScene::default()
    }
}

fn wall(depth_mm: f64) -> Reflector {
    Reflector::BackWall {
        depth: Meters::from_mm(depth_mm),
    }
}

/// 시뮬레이터에서 한 프레임을 받는다.
fn shot(probe: SimProbe, scene: SimScene) -> (RawFrame, ProbeGeometry) {
    let mut device = SimDevice::new(probe, scene);
    let geometry = device.info().geometry.clone();
    (device.synthesize().unwrap(), geometry)
}

/// 교정값을 아는 상태에서 직접파를 줄이는 조건
fn muted(calibration: &Calibration) -> FrameParams {
    FrameParams {
        band: band(),
        direct_mute: Some(DirectMute {
            velocity: calibration.velocity(),
            zero_time: calibration.zero_time(),
            tail: Seconds::from_micros(50.0),
            taper: Seconds::from_micros(20.0),
        }),
    }
}

#[test]
fn at_05_auto_calibration_is_within_one_percent_at_three_velocities() {
    let plain = FrameParams {
        band: band(),
        direct_mute: None,
    };
    for velocity in [2000.0, 2700.0, 3400.0] {
        for probe in [SimProbe::Matrix4x8, SimProbe::Linear12] {
            let (raw, geometry) = shot(probe, scene(velocity, vec![wall(300.0)]));
            let frame = preprocess_frame(&raw, &geometry, &plain).unwrap();
            let found =
                calibrate_surface_wave(&frame, &geometry, &SurfaceWaveParams::default()).unwrap();
            let error = (found.velocity().value() - velocity).abs() / velocity;
            eprintln!(
                "{probe:?} {velocity} m/s → {:.1} m/s ({:.2} %), 영점 {:.2} µs",
                found.velocity().value(),
                100.0 * error,
                found.zero_time().as_micros()
            );
            assert!(error < 0.01, "{probe:?} {velocity}: {found:?}");
            // 시뮬레이터의 영점 시간은 16 µs다
            assert!(
                (found.zero_time().as_micros() - 16.0).abs() < 1.5,
                "{found:?}"
            );
        }
    }
}

#[test]
fn at_05_surface_crack_is_reported_instead_of_a_wrong_calibration() {
    let plain = FrameParams {
        band: band(),
        direct_mute: None,
    };
    let mut cracked = scene(2700.0, vec![wall(300.0)]);
    // 가운데 두 열 사이에 깊이 30 mm의 균열
    cracked.crack = Some(SurfaceCrack {
        x: Meters::ZERO,
        depth: Meters::from_mm(30.0),
    });
    let (raw, geometry) = shot(SimProbe::Matrix4x8, cracked);
    let frame = preprocess_frame(&raw, &geometry, &plain).unwrap();
    let result = calibrate_surface_wave(&frame, &geometry, &SurfaceWaveParams::default());
    let Err(AutoCalError::ResidualTooLarge {
        residual_us,
        limit_us,
        ..
    }) = result
    else {
        panic!("잔차 오류가 나야 한다: {result:?}");
    };
    eprintln!("균열이 있을 때의 잔차 {residual_us:.1} µs (한계 {limit_us:.1} µs)");
    assert!(residual_us > limit_us);
}

#[test]
fn cal_03_single_pair_cannot_be_calibrated_automatically() {
    let plain = FrameParams {
        band: band(),
        direct_mute: None,
    };
    let (raw, geometry) = shot(SimProbe::SinglePair, SimScene::default());
    let frame = preprocess_frame(&raw, &geometry, &plain).unwrap();
    assert!(matches!(
        calibrate_surface_wave(&frame, &geometry, &SurfaceWaveParams::default()),
        Err(AutoCalError::TooFewSpacings { found: 1, .. })
    ));
}

#[test]
fn dev_01_backwall_at_300_mm_shows_at_300_mm_in_the_image() {
    let truth =
        Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(16.0)).unwrap();
    for (probe, height_mm) in [(SimProbe::Matrix4x8, 200.0), (SimProbe::Linear12, 10.0)] {
        let (raw, geometry) = shot(probe, scene(2700.0, vec![wall(300.0)]));
        let frame = preprocess_frame(&raw, &geometry, &muted(&truth)).unwrap();
        let grid = VolumeGrid::covering(
            Meters::from_mm(400.0),
            Meters::from_mm(height_mm),
            Meters::from_mm(700.0),
            Meters::from_mm(5.0),
        )
        .unwrap();
        let volume = reconstruct_cpu(&frame, &geometry, &truth, &grid).unwrap();
        let map = thickness_map(&volume, &VolumeThicknessParams::default());
        let median = map.median().unwrap().as_mm();
        eprintln!(
            "{probe:?}: 판독한 열 {} / {}, 두께 중앙값 {median:.1} mm",
            map.readable(),
            map.columns().len()
        );
        assert!((median - 300.0).abs() <= 5.0, "{probe:?}: {median}");
        assert!(map.readable() >= 10, "{probe:?}: {}", map.readable());
    }

    // 탐촉자 한 쌍은 영상이 없다. 파형에서 구한 두께로 확인한다.
    let (raw, geometry) = shot(SimProbe::SinglePair, scene(2700.0, vec![wall(300.0)]));
    let mut pre = Preprocessor::new(raw.n_samples() as usize, raw.sample_rate(), &band()).unwrap();
    let envelope = pre.process(raw.pair(0).unwrap()).unwrap().envelope();
    let params = ThicknessParams::default();
    let found = candidate(&envelope, raw.sample_rate(), &truth, &params);
    let half = geometry
        .half_spacing(geometry.pair_list()[0])
        .unwrap_or(Meters::ZERO);
    let reading = read_single(found.as_ref(), &truth, half, &params);
    let d = reading.thickness().unwrap().as_mm();
    assert!((d - 300.0).abs() <= 5.0, "탐촉자 한 쌍: {d}");
}

/// 볼륨의 신뢰도 판정이 틀린 두께를 얼마나 막는지 가상 시편으로 조사한다.
///
/// 통과와 실패를 가르는 시험이 아니다. PRD 2절의 "틀린 두께의 차단" 수치를 검토할 때
/// 쓰는 분포를 출력한다. 결과는 `docs/phase2.md`에 옮겨 적었다.
///
/// ```text
/// cargo test -p contomo-dsp --test simulator -- --ignored --nocapture
/// ```
#[test]
#[ignore = "수치를 출력하는 조사다. 판정하지 않는다"]
fn prc_04_survey_blocking_of_wrong_thickness_in_simulated_volumes() {
    let truth =
        Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(16.0)).unwrap();
    let rebar = |z_mm: f64, strength: f64| Reflector::Cylinder {
        x: Meters::ZERO,
        z: Meters::from_mm(z_mm),
        radius: Meters::from_mm(16.0),
        strength,
    };
    let point = |z_mm: f64, strength: f64| Reflector::Point {
        position: Position {
            x: Meters::from_mm(40.0),
            y: Meters::ZERO,
            z: Meters::from_mm(z_mm),
        },
        strength,
    };
    // 조건마다 [틀림, 틀림 가운데 차단, 맞음, 맞음 가운데 차단]을 센다.
    // 조건은 (진폭 기준, 배열 바로 아래의 열만 세는가)다.
    let cases = [(0.25f32, false), (0.25, true), (0.10, true), (0.05, true)];
    let mut totals = [[0u32; 4]; 4];
    let mut volumes = Vec::new();
    for depth in [200.0, 300.0, 450.0, 600.0] {
        let extras: [(&str, Vec<Reflector>); 5] = [
            ("없음", vec![]),
            ("약한 철근", vec![rebar(0.4 * depth, 0.5)]),
            ("강한 철근", vec![rebar(0.4 * depth, 3.0)]),
            ("강한 점", vec![point(0.5 * depth, 3.0)]),
            ("덕트(저면을 가림)", vec![rebar(0.5 * depth, 6.0)]),
        ];
        for (name, extra) in extras {
            let mut reflectors = vec![wall(depth)];
            reflectors.extend(extra);
            let (raw, geometry) = shot(SimProbe::Matrix4x8, scene(2700.0, reflectors));
            let frame = preprocess_frame(&raw, &geometry, &muted(&truth)).unwrap();
            let grid = VolumeGrid::covering(
                Meters::from_mm(400.0),
                Meters::from_mm(200.0),
                Meters::from_mm(1000.0),
                Meters::from_mm(10.0),
            )
            .unwrap();
            let volume = reconstruct_cpu(&frame, &geometry, &truth, &grid).unwrap();
            volumes.push((depth, name, volume));
        }
    }
    println!("저면[mm]  반사체            틀림/차단 · 맞음/오차단 (조건마다)");
    for (depth, name, volume) in &volumes {
        let grid = *volume.grid();
        let mut line = format!("{depth:>7.0}  {name:<16}");
        for (case, (floor, under_aperture)) in cases.iter().enumerate() {
            let params = VolumeThicknessParams {
                min_relative_amplitude: *floor,
                ..VolumeThicknessParams::default()
            };
            let map = thickness_map(volume, &params);
            let mut row = [0u32; 4];
            for iy in 0..grid.ny() {
                for ix in 0..grid.nx() {
                    let p = grid.position(ix, iy, 0);
                    // 소자가 놓인 범위: X ±105 mm, Y ±45 mm
                    let inside = p.x.as_mm().abs() <= 105.0 && p.y.as_mm().abs() <= 45.0;
                    if *under_aperture && !inside {
                        continue;
                    }
                    let column = map.at(ix, iy).unwrap();
                    let Some(found) = column.depth else {
                        continue;
                    };
                    let is_wrong = (found.as_mm() - depth).abs() > 20.0;
                    let blocked = column.reading.thickness().is_none();
                    let base = if is_wrong { 0 } else { 2 };
                    row[base] += 1;
                    row[base + 1] += u32::from(blocked);
                }
            }
            line.push_str(&format!(
                "  {:>3}/{:<3} · {:>3}/{:<3}",
                row[0], row[1], row[2], row[3]
            ));
            for k in 0..4 {
                totals[case][k] += row[k];
            }
        }
        println!("{line}");
    }
    for ((floor, under_aperture), total) in cases.iter().zip(totals) {
        println!(
            "진폭 기준 {floor:.2}, {}: 틀린 값 {}개 가운데 {:.1} % 차단, 맞는 값 {}개 가운데 {:.1} % 오차단",
            if *under_aperture {
                "배열 아래만"
            } else {
                "모든 열"
            },
            total[0],
            100.0 * f64::from(total[1]) / f64::from(total[0].max(1)),
            total[2],
            100.0 * f64::from(total[3]) / f64::from(total[2].max(1))
        );
    }
}
#[test]
fn prc_02_point_reflector_in_a_simulated_specimen_is_within_one_voxel() {
    let truth =
        Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(16.0)).unwrap();
    let grid = VolumeGrid::covering(
        Meters::from_mm(400.0),
        Meters::from_mm(200.0),
        Meters::from_mm(400.0),
        Meters::from_mm(5.0),
    )
    .unwrap();
    let wanted = [52u32, 22, 40];
    let target: Position = grid.position(wanted[0], wanted[1], wanted[2]);
    let (raw, geometry) = shot(
        SimProbe::Matrix4x8,
        scene(
            2700.0,
            vec![Reflector::Point {
                position: target,
                strength: 1.0,
            }],
        ),
    );
    let frame = preprocess_frame(&raw, &geometry, &muted(&truth)).unwrap();
    let volume = reconstruct_cpu(&frame, &geometry, &truth, &grid).unwrap();
    let found = volume.peak();
    for axis in 0..3 {
        assert!(
            found[axis].abs_diff(wanted[axis]) <= 1,
            "넣은 자리 {wanted:?}, 찾은 자리 {found:?}"
        );
    }
}
