//! GPU 재구성이 CPU 대조 계산과 같은 값을 내는지 확인한다.
//!
//! GPU가 없는 환경(일부 CI 실행기)에서는 건너뛰고 그 사실을 출력한다.

use contomo_recon::spike::{
    ArrayLayout, DasPipeline, Grid, Scene, WaveParams, cpu_das_voxel, create_volume_texture,
    read_volume, request_headless, synth_frame, wait_for,
};

#[test]
fn spike_gpu_das_matches_cpu() {
    let (adapter, device, queue) = match pollster::block_on(request_headless()) {
        Ok(found) => found,
        Err(reason) => {
            eprintln!("건너뜀: {reason}");
            return;
        }
    };
    eprintln!("어댑터: {:?}", adapter.get_info());

    let layout = ArrayLayout::matrix_4x8();
    let wave = WaveParams::default();
    let grid = Grid::default_640k();
    let reflector = [45u32, 17, 60];
    let scene = Scene {
        reflectors_m: vec![grid.position_m(reflector[0], reflector[1], reflector[2])],
        backwall_depth_m: Some(0.6),
        noise: 0.02,
    };
    let frame = synth_frame(&layout, &wave, &scene, 2048);

    let das = DasPipeline::new(&device, &layout, 2048);
    let volume = create_volume_texture(&device, &grid);
    let view = volume.create_view(&wgpu::TextureViewDescriptor::default());
    let target = das.bind_target(&device, &view);
    das.upload_frame(&queue, &frame).unwrap();
    let submission = das.reconstruct(&device, &queue, &grid, &wave, &target);
    wait_for(&device, submission).unwrap();
    let gpu = read_volume(&device, &queue, &volume, &grid).unwrap();

    // 조각내어 제출해도 같은 볼륨이 나와야 한다
    let sliced = create_volume_texture(&device, &grid);
    let sliced_view = sliced.create_view(&wgpu::TextureViewDescriptor::default());
    let sliced_target = das.bind_target(&device, &sliced_view);
    das.reconstruct_in_slabs(&device, &queue, &grid, &wave, &sliced_target, 7)
        .unwrap();
    let gpu_sliced = read_volume(&device, &queue, &sliced, &grid).unwrap();
    assert!(gpu == gpu_sliced, "조각내어 재구성한 볼륨이 다르다");
    assert_eq!(gpu.len() as u64, grid.voxel_count());
    let max = gpu.iter().copied().fold(0.0f32, f32::max);
    assert!(max > 0.0, "볼륨이 비어 있다");

    // 격자 전체에 고르게 퍼진 복셀 2,000여 개를 CPU 계산과 비교한다
    let mut worst = 0.0f32;
    let mut checked = 0;
    for i in (0..gpu.len()).step_by(311) {
        let ix = (i as u32) % grid.nx;
        let iy = (i as u32 / grid.nx) % grid.ny;
        let iz = i as u32 / (grid.nx * grid.ny);
        let cpu = cpu_das_voxel(&layout, &wave, &frame, grid.position_m(ix, iy, iz));
        worst = worst.max((gpu[i] - cpu).abs());
        checked += 1;
    }
    eprintln!(
        "비교한 복셀 {checked}개, 최대 차이 {:.3e} (볼륨 최댓값의 {:.4} %)",
        worst,
        100.0 * worst / max
    );
    // AT-03의 기준과 같다: 차이가 최댓값의 0.1 % 이하
    assert!(worst <= 1.0e-3 * max);

    // 저면보다 얕은 구간에서 가장 큰 값은 점 반사체 자리에 있어야 한다
    let shallow = (grid.nx * grid.ny * 100) as usize;
    let peak = gpu[..shallow]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(i, _)| i as u32)
        .unwrap();
    let found = [
        peak % grid.nx,
        (peak / grid.nx) % grid.ny,
        peak / (grid.nx * grid.ny),
    ];
    for axis in 0..3 {
        assert!(
            found[axis].abs_diff(reflector[axis]) <= 1,
            "반사체 위치 {reflector:?}, 찾은 위치 {found:?}"
        );
    }
}
