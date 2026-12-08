//! 5단계의 엔진 시험: 연 프로젝트의 재처리와 주석(UI-09, 시나리오 3).

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use contomo_app::engine::{
    self, Command, EngineHandle, EngineOptions, Event, MapSpec, ProcessingParams, VolumeView,
};
use contomo_core::{
    Annotation, AnnotationKind, AnnotationShape, AnnotationTarget, Calibration, CalibrationMethod,
    Meters, MetersPerSecond, Position,
};
use contomo_device::SimProbe;

const WAIT: Duration = Duration::from_secs(120);

/// 시험이 끝나면 지우는 임시 폴더
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("contomo-analysis-{tag}-{}", std::process::id()));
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
        let finished = done(&event);
        seen.push(event);
        if finished {
            return seen;
        }
    }
}

fn last_volume(events: &[Event]) -> Arc<VolumeView> {
    events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Volume(view) => Some(Arc::clone(view)),
            _ => None,
        })
        .expect("볼륨이 오지 않았다")
}

fn mm(value: f64) -> Meters {
    Meters::from_mm(value)
}

/// 시뮬레이터(행렬 32소자)로 2 × 1칸을 재서 프로젝트 파일로 저장한다.
fn measured_project(work: &Path, file: &Path) {
    let options = EngineOptions {
        work_root: Some(work.to_owned()),
        ..EngineOptions::default()
    };
    let engine = engine::spawn_with(options, || {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    send(Command::UseSimulator(SimProbe::Matrix4x8));
    send(Command::SetProcessing(ProcessingParams {
        voxel: mm(10.0),
        ..ProcessingParams::default()
    }));
    send(Command::DefineMap(MapSpec {
        cols: 2,
        rows: 1,
        step_x: mm(100.0),
        step_y: mm(100.0),
    }));
    for cell in 1..=2 {
        send(Command::MapMeasure);
        wait_for(
            &engine,
            |e| matches!(e, Event::Map(view) if view.map.measured() == cell),
        );
    }
    send(Command::Save(file.to_owned()));
    wait_for(&engine, |e| matches!(e, Event::Saved(_)));
}

#[test]
fn ui_09_an_opened_project_is_recalibrated_reprocessed_and_annotated() {
    let dir = TempDir::new("scenario3");
    let file = dir.0.join("wall.contomo");
    measured_project(&dir.0.join("work"), &file);

    // --- 사무실에서: 프로젝트를 연다 ---
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    send(Command::SetProcessing(ProcessingParams {
        voxel: mm(10.0),
        ..ProcessingParams::default()
    }));
    send(Command::Open(file.clone()));
    let seen = wait_for(&engine, |e| matches!(e, Event::MapProgress(None)));
    // 어레이로 잰 스캔은 열자마자 볼륨으로 재구성된다. 주석은 아직 없다.
    let opened = last_volume(&seen);
    let thickness = opened.map.median().unwrap().as_mm();
    assert!((thickness - 300.0).abs() <= 20.0, "{thickness}");
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Annotations(notes) if notes.is_empty()))
    );
    let measured = opened.calibration;

    // --- 음속을 다시 교정하고 재처리한다: 음속을 10 % 올리면 두께도 10 % 깊어진다 ---
    let faster = Calibration::manual(
        MetersPerSecond::new(measured.velocity().value() * 1.1),
        measured.zero_time(),
    )
    .unwrap();
    send(Command::SetCalibration(faster));
    let seen = wait_for(&engine, |e| matches!(e, Event::MapProgress(None)));
    let reprocessed = last_volume(&seen);
    assert_eq!(reprocessed.calibration, faster);
    let deeper = reprocessed.map.median().unwrap().as_mm();
    assert!(
        (deeper / thickness - 1.1).abs() < 0.05,
        "{thickness} → {deeper}"
    );

    // 자동 교정은 저장한 파형의 표면 직접파에서 음속을 다시 구한다
    send(Command::AutoCalibrate);
    let seen = wait_for(&engine, |e| matches!(e, Event::MapProgress(None)));
    let auto = last_volume(&seen);
    assert!(matches!(
        auto.calibration.method(),
        CalibrationMethod::SurfaceWave { .. }
    ));
    let velocity = auto.calibration.velocity().value();
    assert!((velocity - 2700.0).abs() < 27.0, "{velocity}");
    let back = auto.map.median().unwrap().as_mm();
    assert!((back - 300.0).abs() <= 20.0, "{back}");

    // --- 반사체에 표식을 붙인다 ---
    let note = |kind, target| Annotation {
        kind,
        shape: AnnotationShape::Point(Position {
            x: mm(60.0),
            y: mm(10.0),
            z: mm(150.0),
        }),
        note: String::new(),
        target,
        placed_with: auto.calibration,
    };
    send(Command::AddAnnotation(Box::new(note(
        AnnotationKind::Other,
        AnnotationTarget::Scan(0),
    ))));
    send(Command::AddAnnotation(Box::new(Annotation {
        shape: AnnotationShape::Distance(
            Position::default(),
            Position {
                x: mm(30.0),
                y: mm(40.0),
                z: Meters::ZERO,
            },
        ),
        ..note(AnnotationKind::Duct, AnnotationTarget::Map(0))
    })));
    let seen = wait_for(
        &engine,
        |e| matches!(e, Event::Annotations(notes) if notes.len() == 2),
    );
    assert!(
        matches!(seen.last(), Some(Event::Annotations(notes)) if notes[1].kind == AnnotationKind::Duct)
    );
    // 종류와 메모를 고친다
    send(Command::UpdateAnnotation {
        index: 0,
        kind: AnnotationKind::Rebar,
        note: "상부 철근".to_owned(),
    });
    let seen = wait_for(&engine, |e| matches!(e, Event::Annotations(_)));
    let Some(Event::Annotations(notes)) = seen.last() else {
        unreachable!();
    };
    assert_eq!(
        (notes[0].kind, notes[0].note.as_str()),
        (AnnotationKind::Rebar, "상부 철근")
    );
    // 없는 스캔에 붙이는 주석은 받지 않는다
    send(Command::AddAnnotation(Box::new(note(
        AnnotationKind::Void,
        AnnotationTarget::Scan(99),
    ))));
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));
    send(Command::DeleteAnnotation(1));
    wait_for(
        &engine,
        |e| matches!(e, Event::Annotations(notes) if notes.len() == 1),
    );

    // --- 저장하고 다시 열면 교정과 주석이 그대로다 ---
    let again = dir.0.join("wall-analysed.contomo");
    send(Command::Save(again.clone()));
    wait_for(&engine, |e| matches!(e, Event::Saved(_)));
    let project = contomo_io::open_project(&again).unwrap();
    assert_eq!(project.annotations.len(), 1);
    assert_eq!(project.annotations[0].note, "상부 철근");
    // 표식을 찍을 때의 음속과 영점 시간이 남는다. 교정 방법은 주석에 적지 않는다.
    let placed = project.annotations[0].placed_with;
    assert_eq!(placed.velocity(), auto.calibration.velocity());
    assert_eq!(placed.zero_time(), auto.calibration.zero_time());
    assert_eq!(project.scans.len(), 2);
    assert_eq!(project.maps.len(), 1);
    send(Command::Open(again));
    let seen = wait_for(&engine, |e| matches!(e, Event::MapProgress(None)));
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Annotations(notes) if notes.len() == 1))
    );
    let reopened = last_volume(&seen);
    assert_eq!(reopened.calibration.velocity(), auto.calibration.velocity());

    // 다른 스캔을 고르면 그 스캔의 볼륨이 온다
    send(Command::Select(1));
    let seen = wait_for(
        &engine,
        |e| matches!(e, Event::Volume(view) if view.seq == 1),
    );
    assert_eq!(last_volume(&seen).volume.grid(), reopened.volume.grid());
}

#[test]
fn ui_09_annotations_and_auto_calibration_need_suitable_data() {
    // 연 프로젝트가 없으면 주석을 붙일 수 없다
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    send(Command::DeleteAnnotation(0));
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));
    // 자동 교정은 어레이로 잰 스캔에서만 된다
    send(Command::AutoCalibrate);
    let seen = wait_for(&engine, |e| matches!(e, Event::Failed(_)));
    assert!(matches!(seen.last(), Some(Event::Failed(reason)) if reason.ko.contains("어레이")));
}
