//! 재구성 성능 측정(AT-04, NFR-02, NFR-03).
//!
//! 시뮬레이터의 행렬 32소자 프레임(496쌍 × 2,048표본)을 기본 격자(64만 복셀)로
//! 재구성하는 시간을 잰다. 시간은 신호를 GPU로 올리고 볼륨을 CPU로 읽어 오는 것까지
//! 넣은 벽시계 시간이다.

use std::time::Instant;

use contomo_core::{Calibration, Hertz, Meters, Seconds, VolumeGrid};
use contomo_device::{Device, SimDevice, SimProbe, SimScene};
use contomo_dsp::{DirectMute, FrameParams, PreprocessParams, preprocess_frame, reconstruct_cpu};
use contomo_recon::GpuReconstructor;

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
