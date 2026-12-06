//! AT-03 재구성 동등성: 시뮬레이터 프레임을 GPU와 CPU로 재구성해 견준다.
//!
//! 통과 기준은 차이가 최댓값의 0.1 % 이하, 점 반사체의 위치 오차가 1복셀 이하다.
//! GPU가 없는 환경(일부 CI 실행기)에서는 건너뛰고 그 사실을 출력한다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use contomo_core::{Calibration, Hertz, Meters, MetersPerSecond, Seconds, VolumeGrid};
use contomo_device::{Device, Reflector, SimDevice, SimProbe, SimScene};
use contomo_dsp::{DirectMute, FrameParams, PreprocessParams, preprocess_frame, reconstruct_cpu};
use contomo_recon::{DEFAULT_SLABS, GpuError, GpuReconstructor};

#[test]
fn at_03_gpu_reconstruction_matches_cpu() {
    let mut gpu = match GpuReconstructor::new() {
        Ok(gpu) => gpu,
        Err(GpuError::NoAdapter(reason) | GpuError::NoDevice(reason)) => {
            eprintln!("건너뜀: {reason}");
            return;
        }
        Err(other) => panic!("{other}"),
    };
    eprintln!("GPU: {}", gpu.adapter());

    // 설계 문서의 기본 격자: 400 × 200 × 1,000 mm, 5 mm 복셀, 64만 개
    let grid = VolumeGrid::covering(
        Meters::from_mm(400.0),
        Meters::from_mm(200.0),
        Meters::from_mm(1000.0),
        Meters::from_mm(5.0),
    )
    .unwrap();
    let wanted = [52u32, 22, 30];
    let scene = SimScene {
        reflectors: vec![
            Reflector::BackWall {
                depth: Meters::from_mm(300.0),
            },
            Reflector::Point {
                position: grid.position(wanted[0], wanted[1], wanted[2]),
                strength: 1.0,
            },
        ],
        ..SimScene::default()
    };
    let truth = Calibration::manual(scene.velocity, scene.zero_time).unwrap();
    let mut device = SimDevice::new(SimProbe::Matrix4x8, scene);
    let geometry = device.info().geometry.clone();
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

    let cpu = reconstruct_cpu(&frame, &geometry, &truth, &grid).unwrap();
    let whole = gpu
        .reconstruct(&frame, &geometry, &truth, &grid, 1)
        .unwrap();
    let sliced = gpu
        .reconstruct(&frame, &geometry, &truth, &grid, DEFAULT_SLABS)
        .unwrap();
    assert_eq!(cpu.data().len(), 640_000);
    assert!(
        whole.data() == sliced.data(),
        "나눠 제출한 볼륨이 한 번에 제출한 것과 다르다"
    );

    let max = cpu.max();
    assert!(max > 0.0);
    let worst = cpu
        .data()
        .iter()
        .zip(sliced.data())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    eprintln!(
        "GPU와 CPU의 최대 차이: 최댓값의 {:.5} %",
        100.0 * worst / max
    );
    assert!(worst <= 1.0e-3 * max, "{worst} / {max}");

    // 저면(60번째 층)보다 얕은 구간에서 가장 큰 값은 점 반사체 자리에 있다
    for volume in [&cpu, &sliced] {
        let mut best = ([0u32; 3], 0.0f32);
        for iz in 16..50 {
            for iy in 0..grid.ny() {
                for ix in 0..grid.nx() {
                    let v = volume.at(ix, iy, iz);
                    if v > best.1 {
                        best = ([ix, iy, iz], v);
                    }
                }
            }
        }
        for axis in 0..3 {
            assert!(
                best.0[axis].abs_diff(wanted[axis]) <= 1,
                "넣은 자리 {wanted:?}, 찾은 자리 {:?}",
                best.0
            );
        }
    }
}

#[test]
fn prc_03_gpu_reuses_buffers_and_follows_a_changed_grid() {
    let Ok(mut gpu) = GpuReconstructor::new() else {
        eprintln!("건너뜀: GPU가 없다");
        return;
    };
    let mut device = SimDevice::new(SimProbe::Linear12, SimScene::default());
    let geometry = device.info().geometry.clone();
    let truth =
        Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(16.0)).unwrap();
    let params = FrameParams {
        band: PreprocessParams::around(Hertz::from_khz(50.0)),
        direct_mute: None,
    };
    let frame = preprocess_frame(&device.synthesize().unwrap(), &geometry, &params).unwrap();
    for voxel_mm in [10.0, 5.0, 10.0] {
        let grid = VolumeGrid::covering(
            Meters::from_mm(400.0),
            Meters::from_mm(20.0),
            Meters::from_mm(500.0),
            Meters::from_mm(voxel_mm),
        )
        .unwrap();
        let cpu = reconstruct_cpu(&frame, &geometry, &truth, &grid).unwrap();
        let got = gpu
            .reconstruct(&frame, &geometry, &truth, &grid, 3)
            .unwrap();
        let worst = cpu
            .data()
            .iter()
            .zip(got.data())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst <= 1.0e-3 * cpu.max(), "{voxel_mm} mm: {worst}");
    }

    // 쌍 수가 맞지 않는 프레임은 받지 않는다
    let other = SimDevice::new(SimProbe::Matrix4x8, SimScene::default());
    let grid = VolumeGrid::covering(
        Meters::from_mm(100.0),
        Meters::from_mm(20.0),
        Meters::from_mm(100.0),
        Meters::from_mm(10.0),
    )
    .unwrap();
    assert!(matches!(
        gpu.reconstruct(&frame, &other.info().geometry, &truth, &grid, 1),
        Err(GpuError::PairCountMismatch {
            frame: 66,
            geometry: 496
        })
    ));
}
