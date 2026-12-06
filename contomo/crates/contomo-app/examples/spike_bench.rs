//! 0단계 측정 프로그램. 창을 띄우지 않는다.
//!
//! ```text
//! cargo run --release -p contomo-app --example spike_bench
//! ```
//!
//! 장치 정보, `R32Float` 3D 텍스처의 쓰기와 선형 필터링 가능 여부, 재구성 시간,
//! 3D 표시 시간을 재서 Markdown으로 출력한다. 백엔드는 환경 변수 `WGPU_BACKEND`
//! (`vulkan`, `dx12`)로 바꾼다. 결과는 `docs/spike.md`에 옮겨 적는다.

#![forbid(unsafe_code)]

use std::time::Instant;

use contomo_recon::spike::{
    ArrayLayout, DasPipeline, Grid, Scene, VOLUME_FORMAT, WaveParams, cpu_das_voxel,
    create_volume_texture, read_volume, request_headless, synth_frame, wait_for,
};
use contomo_render::spike::{
    Mode, OrbitCamera, Sampling, ViewParams, VolumeRenderer, create_target, read_target,
};
use glam::Vec3;

const N_SAMPLES: u32 = 2048;
const WARMUP: usize = 10;
const RUNS: usize = 100;

/// 측정값의 요약. 단위는 ms다.
struct Stats {
    median: f64,
    p95: f64,
    min: f64,
    max: f64,
}

fn stats(mut ms: Vec<f64>) -> Stats {
    ms.sort_by(f64::total_cmp);
    let at = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
    Stats {
        median: at(0.5),
        p95: at(0.95),
        min: at(0.0),
        max: at(1.0),
    }
}

fn row(name: &str, s: &Stats) {
    println!(
        "| {name} | {:.1} | {:.1} | {:.1} | {:.1} |",
        s.median, s.p95, s.min, s.max
    );
}

fn yes_no(b: bool) -> &'static str {
    if b { "됨" } else { "안 됨" }
}

fn main() -> Result<(), String> {
    let (adapter, device, queue) = pollster::block_on(request_headless())?;
    let info = adapter.get_info();
    let grid = Grid::default_640k();
    let layout = ArrayLayout::matrix_4x8();
    let wave = WaveParams::default();

    println!("## 장치\n");
    println!("| 항목 | 값 |");
    println!("| --- | --- |");
    println!("| GPU | {} |", info.name);
    println!("| 종류 | {:?} |", info.device_type);
    println!("| 백엔드 | {:?} |", info.backend);
    println!("| 드라이버 | {} {} |", info.driver, info.driver_info);
    let limits = device.limits();
    println!(
        "| 3D 텍스처 한 변 한계 | {} |",
        limits.max_texture_dimension_3d
    );
    println!(
        "| 워크그룹당 호출 한계 | {} |",
        limits.max_compute_invocations_per_workgroup
    );

    // --- R32Float 3D 텍스처: 쓰기와 선형 필터링 ---
    let format = adapter.get_texture_format_features(VOLUME_FORMAT);
    let storage_usage = format
        .allowed_usages
        .contains(wgpu::TextureUsages::STORAGE_BINDING);
    let storage_write = format
        .flags
        .contains(wgpu::TextureFormatFeatureFlags::STORAGE_WRITE_ONLY);
    let adapter_filterable = adapter
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);
    let device_filterable = device
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);

    println!("\n## R32Float 3D 텍스처\n");
    println!("| 확인 항목 | 결과 |");
    println!("| --- | --- |");
    println!(
        "| 저장 텍스처로 쓰기(형식 기능 조회) | {} |",
        yes_no(storage_usage && storage_write)
    );
    println!(
        "| 선형 필터링 기능 `FLOAT32_FILTERABLE`(어댑터) | {} |",
        yes_no(adapter_filterable)
    );
    println!(
        "| 선형 필터링 기능(이 장치에서 켬) | {} |",
        yes_no(device_filterable)
    );

    // --- 재구성: 파이프라인 생성과 결과 대조 ---
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let das = DasPipeline::new(&device, &layout, N_SAMPLES);
    let volume = create_volume_texture(&device, &grid);
    let volume_view = volume.create_view(&wgpu::TextureViewDescriptor::default());
    let das_target = das.bind_target(&device, &volume_view);
    let reflector = [45u32, 17, 60];
    let scene = Scene {
        reflectors_m: vec![
            grid.position_m(reflector[0], reflector[1], reflector[2]),
            grid.position_m(20, 25, 110),
        ],
        backwall_depth_m: Some(0.8),
        noise: 0.02,
    };
    let frame = synth_frame(&layout, &wave, &scene, N_SAMPLES);
    das.upload_frame(&queue, &frame)?;
    wait_for(
        &device,
        das.reconstruct(&device, &queue, &grid, &wave, &das_target),
    )?;
    let compute_error = pollster::block_on(scope.pop());
    println!(
        "| 컴퓨트 셰이더로 쓰기(실행, 검증 오류 없음) | {} |",
        yes_no(compute_error.is_none())
    );
    if let Some(e) = compute_error {
        return Err(format!("재구성 파이프라인 검증 오류: {e}"));
    }

    let gpu = read_volume(&device, &queue, &volume, &grid)?;
    let peak_value = gpu.iter().copied().fold(0.0f32, f32::max);
    let mut worst = 0.0f32;
    let mut checked = 0u32;
    for i in (0..gpu.len()).step_by(311) {
        let ix = (i as u32) % grid.nx;
        let iy = (i as u32 / grid.nx) % grid.ny;
        let iz = i as u32 / (grid.nx * grid.ny);
        let cpu = cpu_das_voxel(&layout, &wave, &frame, grid.position_m(ix, iy, iz));
        worst = worst.max((gpu[i] - cpu).abs());
        checked += 1;
    }
    println!(
        "| GPU와 CPU 계산의 차이(복셀 {checked}개) | 최댓값의 {:.4} % |",
        100.0 * worst / peak_value
    );

    // --- 표시: 필터링 경로와 직접 보간 경로 ---
    let (box_min, box_max) = grid.bounds_m();
    let (box_min, box_max) = (Vec3::from_array(box_min), Vec3::from_array(box_max));
    let reflector_value =
        gpu[((reflector[2] * grid.ny + reflector[1]) * grid.nx + reflector[0]) as usize];
    let base = ViewParams {
        mode: Mode::SliceXz {
            y: (reflector[1] as f32 + 0.5) / grid.ny as f32,
        },
        box_min_m: box_min,
        box_max_m: box_max,
        dims: [grid.nx, grid.ny, grid.nz],
        voxel_m: grid.voxel_m,
        gain: 1.0 / reflector_value.max(1.0e-9),
    };

    let mut samplings = vec![Sampling::Manual];
    if device_filterable {
        samplings.insert(0, Sampling::Filtered);
    }
    let mut renderers = Vec::new();
    for sampling in &samplings {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let renderer = VolumeRenderer::new(&device, &queue, *sampling);
        let slot = renderer.create_view_slot(&device);
        let bound = renderer.bind_volume(&device, &volume_view);
        let target = create_target(&device, 400, 1000);
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        wait_for(
            &device,
            renderer.render(&device, &queue, &slot, &bound, &target_view, &base),
        )?;
        let error = pollster::block_on(scope.pop());
        let pixels = read_target(&device, &queue, &target)?;
        renderers.push((*sampling, renderer, slot, bound, error, pixels));
    }
    for (sampling, _, _, _, error, pixels) in &renderers {
        let lit = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 128)
            .count();
        println!(
            "| 표시 경로 {sampling:?}: 검증 오류 없음, 밝은 화소 수 | {}, {lit} |",
            yes_no(error.is_none())
        );
    }
    if let [(_, _, _, _, _, a), (_, _, _, _, _, b)] = renderers.as_slice() {
        let diff = a
            .iter()
            .zip(b.iter())
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        println!("| 두 표시 경로의 단면 그림 차이(최대, 0–255) | {diff} |");
    }

    // --- 재구성 시간 ---
    println!(
        "\n## 재구성 시간\n\n격자 {} × {} × {} = {}복셀, {}쌍 × {}표본. {RUNS}회, 단위 ms.\n",
        grid.nx,
        grid.ny,
        grid.nz,
        grid.voxel_count(),
        layout.pairs.len(),
        N_SAMPLES
    );
    println!("| 구간 | 중앙값 | 95 백분위 | 최소 | 최대 |");
    println!("| --- | --- | --- | --- | --- |");

    let mut only = Vec::with_capacity(RUNS);
    for run in 0..WARMUP + RUNS {
        let start = Instant::now();
        wait_for(
            &device,
            das.reconstruct(&device, &queue, &grid, &wave, &das_target),
        )?;
        if run >= WARMUP {
            only.push(start.elapsed().as_secs_f64() * 1e3);
        }
    }
    row("재구성만(제출부터 GPU 완료까지)", &stats(only));

    let mut with_upload = Vec::with_capacity(RUNS);
    for run in 0..WARMUP + RUNS {
        let start = Instant::now();
        das.upload_frame(&queue, &frame)?;
        wait_for(
            &device,
            das.reconstruct(&device, &queue, &grid, &wave, &das_target),
        )?;
        if run >= WARMUP {
            with_upload.push(start.elapsed().as_secs_f64() * 1e3);
        }
    }
    row("신호 올리기(8.1 MB) + 재구성", &stats(with_upload));

    // 깊이 방향으로 조각내어 조각마다 제출하고 기다린다. 값은 볼륨 하나의 합계다.
    for slabs in [5u32, 10, 25] {
        let mut ms = Vec::with_capacity(RUNS);
        for run in 0..WARMUP + RUNS {
            let start = Instant::now();
            das.reconstruct_in_slabs(&device, &queue, &grid, &wave, &das_target, slabs)?;
            if run >= WARMUP {
                ms.push(start.elapsed().as_secs_f64() * 1e3);
            }
        }
        row(&format!("재구성만, {slabs}조각으로 나눠 제출"), &stats(ms));
    }

    // --- 3D 표시 시간 ---
    println!("\n## 3D 표시 시간\n\n최대 강도 투영, 시선 표본 간격 2.5 mm. {RUNS}회, 단위 ms.\n");
    println!("| 경로와 해상도 | 중앙값 | 95 백분위 | 최소 | 최대 |");
    println!("| --- | --- | --- | --- | --- |");
    let center = 0.5 * (box_min + box_max);
    for (sampling, renderer, slot, bound, _, _) in &renderers {
        for (width, height) in [(1280u32, 800u32), (640, 400)] {
            let target = create_target(&device, width, height);
            let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let mut camera = OrbitCamera::default();
            let mut ms = Vec::with_capacity(RUNS);
            for run in 0..WARMUP + RUNS {
                camera.rotate(0.03, 0.0);
                let params = ViewParams {
                    mode: Mode::MaxIntensity {
                        inv_view_proj: camera.inv_view_proj(width as f32 / height as f32, center),
                    },
                    ..base
                };
                let start = Instant::now();
                wait_for(
                    &device,
                    renderer.render(&device, &queue, slot, bound, &target_view, &params),
                )?;
                if run >= WARMUP {
                    ms.push(start.elapsed().as_secs_f64() * 1e3);
                }
            }
            row(&format!("{sampling:?}, {width} × {height}"), &stats(ms));
        }
    }

    Ok(())
}
