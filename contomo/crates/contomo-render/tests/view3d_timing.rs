//! UI-07 3D 뷰의 그리기 시간을 잰다. 기준은 조작하는 동안 초당 30장(장당 33 ms)이다.
//!
//! ```text
//! cargo test -p contomo-render --release --test view3d_timing -- --ignored --nocapture
//! ```
//!
//! 카메라를 돌리면서 300장을 그리고, 장마다 제출부터 GPU가 끝낼 때까지의 시간을 잰다.
//! 볼륨 전체가 보이는 거리와 2.5배 다가간 거리에서 각각 잰다. 결과는 Markdown 표로
//! 출력한다. 백엔드는 환경 변수 `WGPU_BACKEND`로 바꾼다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Instant;

use contomo_render::view3d::{
    DisplayMode, OrbitCamera, ViewParams, VolumeRenderer, optional_features,
};

const WARMUP: usize = 10;
const FRAMES: usize = 300;
/// 다가가서도 잰다. 볼륨이 그림을 다 덮어 화소마다 시선을 따라 읽는다.
const ZOOM: f32 = 2.5;

/// 0–1의 고른 난수. 자리마다 값이 정해져 있다.
fn noise(i: usize) -> f32 {
    let mut h = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h & 0xFFFF) as f32 / 65535.0
}

/// 재구성 결과를 흉내 낸 볼륨: −40 dB쯤의 잡음, 점 반사체 여럿, 깊이 80 %의 저면.
/// 가장 큰 값은 1쯤이다.
fn scene(dims: [u32; 3]) -> Vec<f32> {
    let [nx, ny, nz] = dims.map(|n| n as usize);
    let mut data: Vec<f32> = (0..nx * ny * nz).map(|i| 0.02 * noise(i)).collect();

    // 저면: 두께 두 복셀쯤의 층
    let wall = 0.8 * nz as f32;
    for z in 0..nz {
        let d = (z as f32 - wall) / 1.5;
        let value = 0.6 * (-0.5 * d * d).exp();
        if value > 1.0e-3 {
            for cell in &mut data[z * ny * nx..(z + 1) * ny * nx] {
                *cell += value;
            }
        }
    }

    // 점 반사체: 볼륨 크기에 비례하는 자리와 크기
    let reflectors = [
        ([0.30, 0.40, 0.25], 1.0),
        ([0.65, 0.55, 0.35], 0.7),
        ([0.50, 0.30, 0.55], 0.5),
        ([0.20, 0.70, 0.60], 0.35),
        ([0.80, 0.45, 0.15], 0.8),
    ];
    let width = (nz as f32 / 60.0).max(1.2);
    let reach = (3.0 * width).ceil() as usize;
    for (at, strength) in reflectors {
        let c = [at[0] * nx as f32, at[1] * ny as f32, at[2] * nz as f32];
        let range = |center: f32, n: usize| {
            (center as usize).saturating_sub(reach)..(center as usize + reach + 1).min(n)
        };
        for z in range(c[2], nz) {
            for y in range(c[1], ny) {
                for x in range(c[0], nx) {
                    let d2 = (x as f32 - c[0]).powi(2)
                        + (y as f32 - c[1]).powi(2)
                        + (z as f32 - c[2]).powi(2);
                    data[(z * ny + y) * nx + x] += strength * (-d2 / (2.0 * width * width)).exp();
                }
            }
        }
    }
    data
}

/// (중앙값, 95 백분위, 최대)[ms]
fn stats(mut ms: Vec<f64>) -> (f64, f64, f64) {
    ms.sort_by(f64::total_cmp);
    let at = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.95), at(1.0))
}

#[test]
#[ignore = "시간 측정이다. --ignored --nocapture로 돌린다"]
fn ui_07_timing_while_rotating() {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference:
            wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance),
        ..Default::default()
    })) {
        Ok(adapter) => adapter,
        Err(e) => {
            eprintln!("건너뜀: GPU 어댑터가 없다({e})");
            return;
        }
    };
    let info = adapter.get_info();
    println!(
        "GPU: {} ({:?}, {:?}), 드라이버 {} {}",
        info.name, info.device_type, info.backend, info.driver, info.driver_info
    );
    println!("{FRAMES}장, 장마다 카메라를 0.02 rad씩 돌린다. 단위 ms.\n");

    // 선형 필터링을 켠 장치와 켜지 않은 장치. 뒤의 것은 셰이더에서 직접 보간한다
    let mut feature_sets = vec![optional_features(&adapter)];
    if !feature_sets[0].is_empty() {
        feature_sets.push(wgpu::Features::empty());
    }

    println!(
        "| 읽는 방법 | 볼륨 | 그림 | 표시 방식 | 전체: 중앙값 | 95 백분위 | 최대 | {ZOOM}배 확대: 중앙값 | 95 백분위 | 최대 |"
    );
    println!("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
    for required_features in feature_sets {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("contomo view3d timing"),
            required_features,
            ..Default::default()
        }))
        .unwrap();
        let mut renderer = VolumeRenderer::new(&device, &queue);

        for (dims, voxel_m) in [([80u32, 40, 200], 0.005f32), ([400, 200, 200], 0.0025)] {
            let data = scene(dims);
            let max_value = data.iter().copied().fold(0.0, f32::max);
            // 복셀 (0, 0, 0)의 중심. X와 Y는 가운데에 두고 Z는 측정면에서 시작한다
            let origin = [
                -0.5 * voxel_m * (dims[0] - 1) as f32,
                -0.5 * voxel_m * (dims[1] - 1) as f32,
                0.5 * voxel_m,
            ];
            renderer.upload(dims, voxel_m, origin, &data).unwrap();
            let (min, max) = renderer.volume_bounds().unwrap();

            for (width, height) in [(1024u32, 768u32), (512, 384)] {
                renderer.resize(width, height);
                for mode in [
                    DisplayMode::Mip,
                    DisplayMode::Isosurface,
                    DisplayMode::Composite,
                ] {
                    let params = ViewParams {
                        mode,
                        max_value,
                        cursor_m: Some([0.0, 0.0, 0.5 * (min[2] + max[2])]),
                        ..ViewParams::default()
                    };
                    // 볼륨 전체가 보이는 거리와, 2.5배 다가가 볼륨이 그림을 다 덮는 거리
                    let mut cells = String::new();
                    for zoom in [1.0, ZOOM] {
                        let mut camera = OrbitCamera::default();
                        camera.reset(min, max, renderer.aspect());
                        camera.zoom(zoom);
                        let mut ms = Vec::with_capacity(FRAMES);
                        for frame in 0..WARMUP + FRAMES {
                            camera.rotate(0.02, 0.0);
                            let start = Instant::now();
                            renderer.render(&camera, &params);
                            renderer.wait_for_frame().unwrap();
                            if frame >= WARMUP {
                                ms.push(start.elapsed().as_secs_f64() * 1.0e3);
                            }
                        }
                        let (median, p95, worst) = stats(ms);
                        cells.push_str(&format!(" {median:.1} | {p95:.1} | {worst:.1} |"));
                    }
                    println!(
                        "| {:?} | {} × {} × {} | {width} × {height} | {mode:?} |{cells}",
                        renderer.sampling(),
                        dims[0],
                        dims[1],
                        dims[2],
                    );
                }
            }
        }
    }
}
