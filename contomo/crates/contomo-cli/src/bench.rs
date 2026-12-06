//! 재구성 성능 측정(AT-04, NFR-02, NFR-03).
//!
//! 시뮬레이터의 행렬 32소자 프레임(496쌍 × 2,048표본)을 기본 격자(64만 복셀)로
//! 재구성하는 시간을 잰다. 시간은 신호를 GPU로 올리고 볼륨을 CPU로 읽어 오는 것까지
//! 넣은 벽시계 시간이다.

use std::time::Instant;

use contomo_core::{Calibration, Hertz, Meters, Position, ScanMap, Seconds, VolumeGrid};
use contomo_device::{Device, Reflector, SimDevice, SimProbe, SimScene};
use contomo_dsp::{
    DirectMute, FrameParams, PreprocessParams, VolumeThicknessParams, preprocess_frame,
    reconstruct_cpu, thickness_map,
};
use contomo_recon::{Compound, DEFAULT_SLABS, GpuReconstructor, MapVolume};

/// AT-04의 통과 기준: 재구성 중앙값
const MAX_RECON_MS: f64 = 50.0;
/// NFR-02의 목표: 전처리
const MAX_PREPROCESS_MS: f64 = 30.0;
const WARMUP: usize = 5;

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
        "{name:<34}{:>9.1}{:>11.1}{:>9.1}{:>9.1}",
        s.median, s.p95, s.min, s.max
    );
}

fn time<T>(runs: usize, mut work: impl FnMut() -> Result<T, String>) -> Result<Stats, String> {
    let mut ms = Vec::with_capacity(runs);
    for run in 0..WARMUP + runs {
        let start = Instant::now();
        work()?;
        if run >= WARMUP {
            ms.push(start.elapsed().as_secs_f64() * 1e3);
        }
    }
    Ok(stats(ms))
}

/// 측정을 돌린다. 재구성 중앙값이 기준 안이면 `true`다.
pub fn recon(runs: usize, slabs: u32, with_cpu: bool) -> Result<bool, String> {
    let runs = runs.max(1);
    let scene = SimScene::default();
    let calibration =
        Calibration::manual(scene.velocity, scene.zero_time).map_err(|e| e.to_string())?;
    let mut device = SimDevice::new(SimProbe::Matrix4x8, scene);
    let geometry = device.info().geometry.clone();
    let raw = device.synthesize().map_err(|e| e.to_string())?;
    let params = FrameParams {
        band: PreprocessParams::around(Hertz::from_khz(50.0)),
        direct_mute: Some(DirectMute {
            velocity: calibration.velocity(),
            zero_time: calibration.zero_time(),
            tail: Seconds::from_micros(50.0),
            taper: Seconds::from_micros(20.0),
        }),
    };
    let grid = VolumeGrid::covering(
        Meters::from_mm(400.0),
        Meters::from_mm(200.0),
        Meters::from_mm(1000.0),
        Meters::from_mm(5.0),
    )
    .map_err(|e| e.to_string())?;
    let frame = preprocess_frame(&raw, &geometry, &params).map_err(|e| e.to_string())?;

    println!(
        "격자 {} × {} × {} = {}복셀, {}쌍 × {}표본, {runs}회. 단위 ms.",
        grid.nx(),
        grid.ny(),
        grid.nz(),
        grid.voxel_count(),
        frame.n_pairs(),
        frame.n_samples()
    );
    println!(
        "논리 코어 {}개",
        std::thread::available_parallelism().map_or(0, usize::from)
    );

    let preprocess = time(runs, || {
        preprocess_frame(&raw, &geometry, &params).map_err(|e| e.to_string())
    })?;

    let mut gpu = GpuReconstructor::new().map_err(|e| e.to_string())?;
    println!("GPU: {}", gpu.adapter());
    let gpu_stats = time(runs, || {
        gpu.reconstruct(&frame, &geometry, &calibration, &grid, slabs)
            .map_err(|e| e.to_string())
    })?;
    let whole = time(runs, || {
        gpu.reconstruct(&frame, &geometry, &calibration, &grid, 1)
            .map_err(|e| e.to_string())
    })?;

    println!(
        "\n{:<34}{:>9}{:>11}{:>9}{:>9}",
        "구간", "중앙값", "95백분위", "최소", "최대"
    );
    row("전처리(CPU, 모든 코어)", &preprocess);
    row(&format!("GPU 재구성, {slabs}조각"), &gpu_stats);
    row("GPU 재구성, 한 번에", &whole);
    if with_cpu {
        // CPU 재구성은 느려서 횟수를 줄인다
        let cpu = time(runs.min(10), || {
            reconstruct_cpu(&frame, &geometry, &calibration, &grid).map_err(|e| e.to_string())
        })?;
        row("CPU 재구성(모든 코어)", &cpu);
    }

    let recon_ok = gpu_stats.median <= MAX_RECON_MS;
    let preprocess_ok = preprocess.median <= MAX_PREPROCESS_MS;
    let verdict = |ok: bool| if ok { "통과" } else { "실패" };
    println!(
        "\n[{}] AT-04 재구성 중앙값 {:.1} ms (기준 {MAX_RECON_MS:.0} ms 이하)",
        verdict(recon_ok),
        gpu_stats.median
    );
    println!(
        "[{}] NFR-02 전처리 중앙값 {:.1} ms (목표 {MAX_PREPROCESS_MS:.0} ms 이하, 4코어 기준). 참고값이며 종료 코드에 넣지 않는다",
        verdict(preprocess_ok),
        preprocess.median
    );
    println!("기준 장비(PRD 10절)가 정해지지 않았다. 이 값은 지금 돌린 장비의 것이다.");
    Ok(recon_ok)
}

/// 격자 스캔과 맵 볼륨 합성(AT-08, PRC-05).
///
/// 시뮬레이터로 격자의 칸을 모두 재서 합성하고, 시편에 둔 점 반사체가 합성 볼륨의 제자리에
/// 있는지 본다. 화면 프로그램이 하는 대로 원시 프레임을 모두 메모리에 쥔다. 반사체가 모두
/// 1복셀 안에 있으면 `true`다. 메모리는 밖에서 잰다.
pub fn map(
    cols: u32,
    rows: u32,
    step: Meters,
    voxel: Meters,
    mute_tail: Seconds,
    on_cpu: bool,
) -> Result<bool, String> {
    let text = |e: &dyn std::fmt::Display| e.to_string();
    let scan = ScanMap::new(
        "AT-08",
        (Meters::ZERO, Meters::ZERO),
        (step, step),
        cols,
        rows,
    )
    .map_err(|e| text(&e))?;
    let (width, height) = (
        step.as_mm() * f64::from(cols - 1),
        step.as_mm() * f64::from(rows - 1),
    );
    // 점 반사체는 영역 안에 고르게 둔다. 칸 가운데, 칸 사이, 복셀 사이가 섞이게 자리를 정했다.
    let fractions = [
        (0.08, 0.15, 150.0),
        (0.21, 0.72, 215.0),
        (0.37, 0.41, 120.0),
        (0.52, 0.88, 265.0),
        (0.64, 0.23, 180.0),
        (0.79, 0.57, 232.0),
        (0.93, 0.36, 143.0),
        (0.46, 0.05, 301.0),
    ];
    let points: Vec<Position> = fractions
        .iter()
        .map(|&(fx, fy, depth)| Position {
            x: Meters::from_mm((fx * width * 10.0).round() / 10.0),
            y: Meters::from_mm((fy * height * 10.0).round() / 10.0),
            z: Meters::from_mm(depth),
        })
        .collect();
    let mut reflectors = vec![Reflector::BackWall {
        depth: Meters::from_mm(400.0),
    }];
    reflectors.extend(points.iter().map(|&position| Reflector::Point {
        position,
        strength: 1.0,
    }));
    let scene = SimScene {
        reflectors,
        ..SimScene::default()
    };
    let calibration = Calibration::manual(scene.velocity, scene.zero_time).map_err(|e| text(&e))?;
    let mut device = SimDevice::new(SimProbe::Matrix4x8, scene);
    let geometry = device.info().geometry.clone();
    // 표면파를 억제하는 구간의 기본값은 화면 프로그램과 같은 35 µs(50 kHz의 1.75주기)다.
    // 얕은 반사체의 깊이가 이 값에 따라 달라지므로 바꿔 볼 수 있게 했다. 음수면 억제하지 않는다.
    let params = FrameParams {
        band: PreprocessParams::around(Hertz::from_khz(50.0)),
        direct_mute: (mute_tail.value() >= 0.0).then_some(DirectMute {
            velocity: calibration.velocity(),
            zero_time: calibration.zero_time(),
            tail: mute_tail,
            taper: Seconds::from_micros(20.0),
        }),
    };
    let cell_grid = VolumeGrid::covering(
        Meters::from_mm(400.0),
        Meters::from_mm(200.0),
        Meters::from_mm(1000.0),
        voxel,
    )
    .map_err(|e| text(&e))?;
    let grid = MapVolume::grid_for(&scan, &cell_grid).map_err(|e| text(&e))?;
    let mut volume = MapVolume::new(grid, Compound::Mean).map_err(|e| text(&e))?;
    let mut gpu = if on_cpu {
        None
    } else {
        let gpu = GpuReconstructor::new().map_err(|e| text(&e))?;
        println!("GPU: {}", gpu.adapter());
        Some(gpu)
    };
    let (min, max) = grid.bounds();
    println!(
        "격자 {cols} × {rows}칸, 간격 {:.0} mm. 합성 볼륨 {} × {} × {} = {}복셀({:.2} × {:.2} × {:.2} m, {:.0} MB)",
        step.as_mm(),
        grid.nx(),
        grid.ny(),
        grid.nz(),
        grid.voxel_count(),
        max.x.value() - min.x.value(),
        max.y.value() - min.y.value(),
        max.z.value() - min.z.value(),
        grid.voxel_count() as f64 * 4.0 / 1.0e6
    );

    let started = Instant::now();
    let (mut measure_ms, mut preprocess_ms, mut recon_ms, mut add_ms) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    // 화면 프로그램은 칸을 지웠을 때 다시 합성하려고 원시 프레임을 모두 쥐고 있다
    let mut raw_frames = Vec::with_capacity(scan.cells().len());
    let ms = |from: Instant| from.elapsed().as_secs_f64() * 1e3;
    let mut at = Some((0, 0));
    while let Some((col, row)) = at {
        let placement = scan.placement(col, row).map_err(|e| text(&e))?;
        let clock = Instant::now();
        device.set_placement(Some(placement));
        let raw = device.synthesize().map_err(|e| text(&e))?;
        measure_ms.push(ms(clock));
        let clock = Instant::now();
        let frame = preprocess_frame(&raw, &geometry, &params).map_err(|e| text(&e))?;
        preprocess_ms.push(ms(clock));
        let clock = Instant::now();
        let cell = match &mut gpu {
            Some(gpu) => gpu
                .reconstruct(&frame, &geometry, &calibration, &cell_grid, DEFAULT_SLABS)
                .map_err(|e| text(&e))?,
            None => reconstruct_cpu(&frame, &geometry, &calibration, &cell_grid)
                .map_err(|e| text(&e))?,
        };
        recon_ms.push(ms(clock));
        let clock = Instant::now();
        volume.add(&cell, placement).map_err(|e| text(&e))?;
        add_ms.push(ms(clock));
        raw_frames.push(raw);
        at = scan.next_in_path(col, row);
    }
    let scanned = started.elapsed().as_secs_f64();
    let clock = Instant::now();
    let resolved = volume.resolve().map_err(|e| text(&e))?;
    let resolve_ms = ms(clock);
    let clock = Instant::now();
    let thickness = thickness_map(&resolved, &VolumeThicknessParams::default());
    let thickness_ms = ms(clock);

    println!(
        "\n{:<34}{:>9}{:>11}{:>9}{:>9}",
        "칸마다 걸린 시간[ms]", "중앙값", "95백분위", "최소", "최대"
    );
    row("시뮬레이터의 프레임 합성", &stats(measure_ms));
    row("전처리", &stats(preprocess_ms));
    row("재구성", &stats(recon_ms));
    row("합성 볼륨에 넣기", &stats(add_ms));
    println!(
        "칸 {}개를 재고 넣는 데 {scanned:.1}초. 볼륨 만들기 {resolve_ms:.0} ms, 두께 지도 {thickness_ms:.0} ms",
        volume.cells()
    );
    println!(
        "쥐고 있는 원시 프레임 {:.0} MB",
        raw_frames
            .iter()
            .map(|f| f.samples().len() * 2)
            .sum::<usize>() as f64
            / 1.0e6
    );

    // 반사체마다 그 둘레에서 가장 큰 값의 복셀을 찾아 참값과 견준다
    println!("\n점 반사체의 자리[mm]와 합성 볼륨에서 찾은 자리. 차이는 복셀 중심과 참값의 거리다");
    let h = voxel.as_mm();
    let reach = (30.0 / h).ceil() as i64;
    let mut all_within = true;
    for truth in &points {
        let c = grid.nearest(*truth);
        let span = |at: u32, n: u32| {
            (i64::from(at) - reach).max(0) as u32
                ..=(i64::from(at) + reach).min(i64::from(n) - 1) as u32
        };
        let mut best = (c, f32::MIN);
        for iz in span(c[2], grid.nz()) {
            for iy in span(c[1], grid.ny()) {
                for ix in span(c[0], grid.nx()) {
                    if resolved.at(ix, iy, iz) > best.1 {
                        best = ([ix, iy, iz], resolved.at(ix, iy, iz));
                    }
                }
            }
        }
        let found = grid.position(best.0[0], best.0[1], best.0[2]);
        let gap = [
            found.x.as_mm() - truth.x.as_mm(),
            found.y.as_mm() - truth.y.as_mm(),
            found.z.as_mm() - truth.z.as_mm(),
        ];
        let within = gap.iter().all(|d| d.abs() <= h + 1.0e-6);
        all_within &= within;
        println!(
            "  ({:7.1}, {:6.1}, {:5.1}) → ({:7.1}, {:6.1}, {:5.1})  차이 ({:+5.1}, {:+5.1}, {:+5.1})  {}",
            truth.x.as_mm(),
            truth.y.as_mm(),
            truth.z.as_mm(),
            found.x.as_mm(),
            found.y.as_mm(),
            found.z.as_mm(),
            gap[0],
            gap[1],
            gap[2],
            if within { "1복셀 안" } else { "벗어남" }
        );
    }
    let median = thickness.median().map_or(f64::NAN, Meters::as_mm);
    println!(
        "두께 지도: 중앙 두께 {median:.1} mm(저면 400 mm), 읽힌 열 {} / {}",
        thickness.readable(),
        thickness.columns().len()
    );
    println!(
        "\n[{}] AT-08 반사체 위치 오차 1복셀({h:.1} mm) 이하. 메모리 2 GB 이하는 프로세스의 최대 메모리를 밖에서 재서 본다",
        if all_within { "통과" } else { "실패" }
    );
    Ok(all_within)
}
