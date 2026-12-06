//! 4단계의 엔진 시험: 격자 스캔, 맵 볼륨 합성, 두께 지도, 맵의 저장과 다시 열기(UI-08, PRC-05).

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use contomo_app::engine::{
    self, Command, Compound, EngineHandle, EngineOptions, Event, MapSpec, MapView, ProcessingParams,
};
use contomo_core::{Meters, Position, Volume};
use contomo_device::SimProbe;

const WAIT: Duration = Duration::from_secs(120);

/// 시험이 끝나면 지우는 임시 폴더
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("contomo-map-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 조건에 맞는 일이 올 때까지 받는다. 그 사이에 온 일도 함께 돌려준다.
fn wait_for(engine: &EngineHandle, mut done: impl FnMut(&Event) -> bool) -> Vec<Event> {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    loop {
        let event = engine
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("기다리던 일이 오지 않았다. 받은 일 {}개", seen.len()));
        if let Event::Failed(reason) = &event {
            eprintln!("엔진의 오류: {reason}");
        }
        let finished = done(&event);
        seen.push(event);
        if finished {
            return seen;
        }
    }
}

/// 조건에 맞는 맵 상태가 올 때까지 기다려 그 상태를 돌려준다.
fn wait_map(engine: &EngineHandle, mut wanted: impl FnMut(&MapView) -> bool) -> Arc<MapView> {
    let seen = wait_for(engine, |e| matches!(e, Event::Map(view) if wanted(view)));
    match seen.last() {
        Some(Event::Map(view)) => Arc::clone(view),
        _ => unreachable!(),
    }
}

fn engine_in(work: &Path) -> EngineHandle {
    let options = EngineOptions {
        work_root: Some(work.to_owned()),
        ..EngineOptions::default()
    };
    engine::spawn_with(options, || {}).unwrap()
}

fn mm(value: f64) -> Meters {
    Meters::from_mm(value)
}

/// `center` 둘레 `reach`복셀 안에서 가장 큰 값의 복셀
fn peak_near(volume: &Volume, center: Position, reach: i64) -> [u32; 3] {
    let grid = volume.grid();
    let c = grid.nearest(center);
    let range = |at: u32, n: u32| {
        (i64::from(at) - reach).max(0) as u32..=(i64::from(at) + reach).min(i64::from(n) - 1) as u32
    };
    let mut best = (c, f32::MIN);
    for iz in range(c[2], grid.nz()) {
        for iy in range(c[1], grid.ny()) {
            for ix in range(c[0], grid.nx()) {
                if volume.at(ix, iy, iz) > best.1 {
                    best = ([ix, iy, iz], volume.at(ix, iy, iz));
                }
            }
        }
    }
    best.0
}

/// 시뮬레이터(행렬 32소자)로 3 × 2칸 격자를 만들고 모두 잰다. 마지막 상태를 돌려준다.
fn scan_three_by_two(engine: &EngineHandle) -> Arc<MapView> {
    engine
        .commands
        .send(Command::UseSimulator(SimProbe::Matrix4x8))
        .unwrap();
    wait_for(engine, |e| matches!(e, Event::Playback { .. }));
    // 복셀을 10 mm로 해서 빨리 끝낸다
    let coarse = ProcessingParams {
        voxel: mm(10.0),
        ..ProcessingParams::default()
    };
    engine
        .commands
        .send(Command::SetProcessing(coarse))
        .unwrap();
    let spec = MapSpec {
        cols: 3,
        rows: 2,
        step_x: mm(100.0),
        step_y: mm(100.0),
    };
    engine.commands.send(Command::DefineMap(spec)).unwrap();
    let empty = wait_map(engine, |_| true);
    assert_eq!((empty.map.cols(), empty.map.rows()), (3, 2));
    assert_eq!(empty.map.measured(), 0);
    assert_eq!(empty.current, (0, 0));
    assert!(empty.editable && empty.volume.is_none());

    // 칸을 잴 때마다 다음 칸으로 간다. 행마다 방향을 바꾼다.
    let path = [(0, 0), (1, 0), (2, 0), (2, 1), (1, 1), (0, 1)];
    let mut last = empty;
    for (n, cell) in path.iter().enumerate() {
        assert_eq!(last.current, *cell);
        engine.commands.send(Command::MapMeasure).unwrap();
        last = wait_map(engine, |view| view.map.measured() == n + 1);
        assert!(last.map.cell(cell.0, cell.1).is_some());
        assert!(last.volume.is_some());
    }
    last
}

#[test]
fn ui_08_scanning_a_grid_builds_the_compound_volume_and_the_thickness_map() {
    let dir = TempDir::new("scan");
    let engine = engine_in(&dir.0.join("work"));
    let done = scan_three_by_two(&engine);
    // 다 재면 마지막 칸에 머문다
    assert_eq!(done.current, (0, 1));
    assert_eq!(done.compound, Compound::Mean);

    // 합성 볼륨은 칸 하나의 폭 400 × 200 mm에 칸 간격만큼을 더한 600 × 300 mm다
    let volume = done.volume.as_ref().unwrap();
    let grid = *volume.grid();
    let (min, max) = grid.bounds();
    assert!(
        (max.x.as_mm() - min.x.as_mm() - 600.0).abs() < 1.0,
        "{:?}",
        grid
    );
    assert!((max.y.as_mm() - min.y.as_mm() - 300.0).abs() < 1.0);
    assert!((min.x.as_mm() + 200.0).abs() < 1.0 && (min.y.as_mm() + 100.0).abs() < 1.0);

    // 시편의 점 반사체(60, 10, 150) mm가 합성 볼륨의 그 자리에 있다
    let truth = Position {
        x: mm(60.0),
        y: mm(10.0),
        z: mm(150.0),
    };
    let (found, wanted) = (peak_near(volume, truth, 3), grid.nearest(truth));
    eprintln!("점 반사체: 찾은 복셀 {found:?}, 참값 {wanted:?}");
    for axis in 0..3 {
        assert!(
            found[axis].abs_diff(wanted[axis]) <= 1,
            "{found:?} / {wanted:?}"
        );
    }
    // 두께 지도: 저면 300 mm. 모든 열을 적어도 한 칸이 덮었다.
    let thickness = done.thickness.as_ref().unwrap();
    assert_eq!((thickness.nx(), thickness.ny()), (grid.nx(), grid.ny()));
    let median = thickness.median().unwrap().as_mm();
    assert!((median - 300.0).abs() <= 20.0, "{median}");
    assert_eq!(done.coverage.len(), (grid.nx() * grid.ny()) as usize);
    assert!(done.coverage.iter().all(|&count| count >= 1));
    assert!(done.coverage.iter().any(|&count| count >= 4));

    // 가운데 칸을 지우면 남은 다섯 칸으로 다시 합성하고, 그 칸을 다시 재게 한다
    engine
        .commands
        .send(Command::MapDelete { col: 1, row: 0 })
        .unwrap();
    let seen = wait_for(&engine, |e| matches!(e, Event::MapProgress(None)));
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::MapProgress(Some((_, 5)))))
    );
    let after = wait_map(&engine, |view| view.version > done.version);
    assert_eq!(after.map.measured(), 5);
    assert_eq!(after.map.cell(1, 0), None);
    assert_eq!(after.current, (1, 0));
    engine.commands.send(Command::MapMeasure).unwrap();
    let again = wait_map(&engine, |view| view.map.measured() == 6);
    assert!(again.version > after.version);

    // 합성 방식을 바꾸면 다시 합성한다. 최댓값은 평균보다 작을 수 없다.
    engine
        .commands
        .send(Command::SetCompound(Compound::Max))
        .unwrap();
    let by_max = wait_map(&engine, |view| {
        view.compound == Compound::Max && view.version > again.version
    });
    let (mean_max, max_max) = (
        again.volume.as_ref().unwrap().max(),
        by_max.volume.as_ref().unwrap().max(),
    );
    assert!(max_max >= mean_max, "{max_max} / {mean_max}");

    // 격자가 없는 칸을 고르거나 지우라는 명령은 아무 일도 하지 않는다
    engine
        .commands
        .send(Command::MapSelect { col: 9, row: 9 })
        .unwrap();
    engine
        .commands
        .send(Command::MapDelete { col: 9, row: 9 })
        .unwrap();
    engine
        .commands
        .send(Command::MapSelect { col: 2, row: 1 })
        .unwrap();
    let moved = wait_map(&engine, |_| true);
    assert_eq!(moved.current, (2, 1));
}

#[test]
fn ui_08_a_saved_map_reopens_with_its_cells_and_is_read_only() {
    let dir = TempDir::new("save");
    let work = dir.0.join("work");
    let engine = engine_in(&work);
    let done = scan_three_by_two(&engine);
    let file = dir.0.join("wall.contomo");
    engine.commands.send(Command::Save(file.clone())).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Saved(_)));

    // 파일에는 스캔 여섯과 그 스캔을 가리키는 맵이 있다
    let project = contomo_io::open_project(&file).unwrap();
    assert_eq!(project.scans.len(), 6);
    assert_eq!(project.maps.len(), 1);
    let map = &project.maps[0];
    assert_eq!(map.measured(), 6);
    for row in 0..2 {
        for col in 0..3 {
            let scan = &project.scans[map.cell(col, row).unwrap()];
            let at = scan.placement.unwrap();
            assert!((at.x.as_mm() - 100.0 * f64::from(col)).abs() < 1e-6);
            assert!((at.y.as_mm() - 100.0 * f64::from(row)).abs() < 1e-6);
            assert_eq!(scan.frame.n_pairs(), 496);
            assert!(scan.calibration.is_some());
        }
    }

    // 다시 열면 스캔에서 맵을 다시 합성한다
    engine.commands.send(Command::Open(file)).unwrap();
    let seen = wait_for(&engine, |e| matches!(e, Event::MapProgress(None)));
    assert!(seen.iter().any(|e| matches!(e, Event::Loaded { .. })));
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::MapProgress(Some((6, 6)))))
    );
    let opened = wait_map(&engine, |view| view.volume.is_some());
    assert!(!opened.editable);
    assert_eq!(opened.map.measured(), 6);
    let (a, b) = (
        done.volume.as_ref().unwrap(),
        opened.volume.as_ref().unwrap(),
    );
    assert_eq!(a.grid(), b.grid());
    let median = opened.thickness.as_ref().unwrap().median().unwrap().as_mm();
    assert!((median - 300.0).abs() <= 20.0, "{median}");

    // 저장한 맵은 다시 재거나 지울 수 없다
    engine.commands.send(Command::MapMeasure).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));
    engine
        .commands
        .send(Command::MapDelete { col: 0, row: 0 })
        .unwrap();
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));

    // 장치가 없으면 격자를 만들 수 없다
    engine
        .commands
        .send(Command::DefineMap(MapSpec::default()))
        .unwrap();
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));
}
