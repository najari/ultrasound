//! 2단계의 엔진 시험: 시뮬레이터로 하는 실시간 처리와 교정 기록.
//!
//! 화면 없이 명령을 보내고 돌아오는 일을 확인한다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use contomo_app::engine::{
    self, Backend, Command, EngineHandle, EngineOptions, Event, ProcessingParams, VolumeView,
};
use contomo_core::{
    Calibration, CalibrationMethod, CalibrationRecord, Hertz, Meters, MetersPerSecond,
    ProbeGeometry, Project, RawFrame, Scan, ScanPlacement, Seconds, WaveMode,
};
use contomo_device::{AcquisitionParams, SimProbe, SimScene, SurfaceCrack};
use contomo_dsp::{Reading, echo_time_for};

const WAIT: Duration = Duration::from_secs(60);

/// 조건에 맞는 일이 올 때까지 받는다. 그 사이에 온 일도 함께 돌려준다.
fn wait_for(engine: &EngineHandle, mut done: impl FnMut(&Event) -> bool) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        let event = engine
            .events
            .recv_timeout(WAIT)
            .unwrap_or_else(|_| panic!("기다리던 일이 오지 않았다. 받은 일 {}개", seen.len()));
        let finished = done(&event);
        seen.push(event);
        if finished {
            return seen;
        }
    }
}

/// 한동안 아무 일도 오지 않을 때까지 받는다.
fn until_quiet(engine: &EngineHandle, quiet: Duration) -> Vec<Event> {
    let mut seen = Vec::new();
    while let Ok(event) = engine.events.recv_timeout(quiet) {
        seen.push(event);
    }
    seen
}

fn volumes(events: &[Event]) -> Vec<Arc<VolumeView>> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Volume(v) => Some(Arc::clone(v)),
            _ => None,
        })
        .collect()
}

fn start(engine: &EngineHandle, probe: SimProbe) {
    engine.commands.send(Command::UseSimulator(probe)).unwrap();
    let started = wait_for(engine, |e| matches!(e, Event::Playback { .. }));
    assert!(matches!(started.first(), Some(Event::Simulating { .. })));
}

#[test]
fn at_05_live_auto_calibration_keeps_the_previous_value_when_a_crack_appears() {
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    start(&engine, SimProbe::Linear12);
    send(Command::SetRate(20.0));
    send(Command::Play);

    // 자동 교정이 시뮬레이터의 음속(2,700 m/s)을 1 % 안에서 찾는다
    let first = wait_for(&engine, |e| matches!(e, Event::Volume(_)));
    let record = first
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Calibrated(r) => Some(*r),
            _ => None,
        })
        .expect("교정 기록이 오지 않았다");
    let velocity = record.calibration.velocity().value();
    assert!((velocity - 2700.0).abs() < 27.0, "{velocity}");
    assert!(matches!(
        record.calibration.method(),
        CalibrationMethod::SurfaceWave { .. }
    ));
    assert_eq!(volumes(&first)[0].calibration, record.calibration);

    // 균열이 생기면 경고가 뜨고, 그 뒤의 볼륨은 균열 전의 마지막 교정값으로 만든다
    let cracked = SimScene {
        crack: Some(SurfaceCrack {
            x: Meters::from_mm(15.0),
            depth: Meters::from_mm(30.0),
        }),
        ..SimScene::default()
    };
    send(Command::SetScene(Box::new(cracked)));
    let before = wait_for(&engine, |e| matches!(e, Event::CalibrationWarning(Some(_))));
    let kept = before
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Calibrated(r) => Some(r.calibration),
            _ => None,
        })
        .unwrap_or(record.calibration);
    let after = wait_for(&engine, |e| matches!(e, Event::Volume(_)));
    assert!(
        !after.iter().any(|e| matches!(e, Event::Calibrated(_))),
        "경고 뒤에 교정값이 바뀌었다"
    );
    assert_eq!(volumes(&after)[0].calibration, kept);

    // 균열이 없어지면 경고가 풀리고 다시 교정한다
    send(Command::SetScene(Box::default()));
    let cleared = wait_for(&engine, |e| matches!(e, Event::CalibrationWarning(None)));
    assert!(cleared.iter().any(|e| matches!(e, Event::Calibrated(_))));
    send(Command::Pause);
}

#[test]
fn prc_06_without_a_gpu_the_image_comes_from_the_cpu_on_a_coarser_grid() {
    let engine = engine::spawn_with(
        EngineOptions {
            allow_gpu: false,
            ..EngineOptions::default()
        },
        || {},
    )
    .unwrap();
    start(&engine, SimProbe::Matrix4x8);
    engine.commands.send(Command::Play).unwrap();
    let events = wait_for(&engine, |e| matches!(e, Event::Volume(_)));
    engine.commands.send(Command::Pause).unwrap();

    // 상태줄이 보여 줄 수 있게 CPU로 넘어갔다는 사실을 알린다
    assert!(events.contains(&Event::Backend(Backend::Cpu)));
    let view = &volumes(&events)[0];
    assert!(!view.on_gpu);
    // 기본 복셀 5 mm의 두 배로 계산한다. 복셀 수는 8분의 1이다.
    let grid = view.volume.grid();
    assert!((grid.voxel().as_mm() - 10.0).abs() < 1e-9);
    assert_eq!(grid.voxel_count(), 40 * 20 * 100);
    // 격자를 줄여도 저면은 제자리에 보인다
    let thickness = view.map.median().unwrap().as_mm();
    assert!((thickness - 300.0).abs() <= 10.0, "{thickness}");
}

#[test]
fn prc_03_backend_event_matches_where_the_volume_was_made() {
    let engine = engine::spawn(|| {}).unwrap();
    start(&engine, SimProbe::Linear12);
    engine.commands.send(Command::Play).unwrap();
    let events = wait_for(&engine, |e| matches!(e, Event::Volume(_)));
    engine.commands.send(Command::Pause).unwrap();
    let backend = events
        .iter()
        .find_map(|e| match e {
            Event::Backend(b) => Some(b.clone()),
            _ => None,
        })
        .expect("재구성한 곳을 알리지 않았다");
    let view = &volumes(&events)[0];
    eprintln!(
        "{backend:?}: 전처리 {:.1} ms, 재구성 {:.1} ms",
        view.preprocess_ms, view.recon_ms
    );
    assert_eq!(view.on_gpu, matches!(backend, Backend::Gpu(_)));
    // 선형 어레이는 얇은 한 장만 계산한다
    assert_eq!(view.volume.grid().ny(), 2);
    let thickness = view.map.median().unwrap().as_mm();
    assert!((thickness - 300.0).abs() <= 10.0, "{thickness}");
}

#[test]
fn prc_07_ten_rapid_velocity_changes_end_with_the_last_value() {
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    start(&engine, SimProbe::Linear12);
    send(Command::SetProcessing(ProcessingParams {
        auto_velocity: false,
        ..ProcessingParams::default()
    }));
    send(Command::Play);
    wait_for(&engine, |e| matches!(e, Event::Volume(_)));
    send(Command::Pause);
    until_quiet(&engine, Duration::from_millis(500));

    // 멈춘 상태에서 음속을 연달아 열 번 바꾼다. 마지막 프레임을 다시 처리한다.
    for step in 0..10 {
        let velocity = MetersPerSecond::new(2000.0 + 100.0 * f64::from(step));
        send(Command::SetCalibration(
            Calibration::manual(velocity, Seconds::from_micros(16.0)).unwrap(),
        ));
    }
    let made = volumes(&until_quiet(&engine, Duration::from_secs(2)));
    let last = made.last().expect("다시 처리한 볼륨이 없다");
    assert_eq!(last.calibration.velocity().value(), 2900.0);
    // 중간 요청은 건너뛴다
    assert!(made.len() < 10, "볼륨 {}개", made.len());
    eprintln!("열 번의 변경에 볼륨 {}개를 다시 만들었다", made.len());
    // 음속을 낮추면 같은 에코가 더 얕게 보인다
    let thickness = last.map.median().unwrap().as_mm();
    assert!(
        (thickness - 300.0 * 2900.0 / 2700.0).abs() <= 12.0,
        "{thickness}"
    );
}

#[test]
fn dev_01_single_pair_simulator_gives_a_waveform_and_a_thickness() {
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    start(&engine, SimProbe::SinglePair);
    // 탐촉자 한 쌍은 자동 교정을 할 수 없다. 시뮬레이터의 값을 직접 넣는다.
    send(Command::SetCalibration(
        Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(16.0)).unwrap(),
    ));
    send(Command::Play);
    let events = wait_for(&engine, |e| matches!(e, Event::Readings(_)));
    send(Command::Pause);
    assert!(events.iter().any(|e| matches!(e, Event::Trace(_))));
    assert!(!events.iter().any(|e| matches!(e, Event::Volume(_))));
    let Some(Event::Readings(readings)) = events.last() else {
        unreachable!();
    };
    assert_eq!(readings.len(), 1);
    let Reading::Thickness(d) = readings[0].reading else {
        panic!("{:?}", readings[0]);
    };
    assert!((d.as_mm() - 300.0).abs() <= 5.0, "{}", d.as_mm());
}

#[test]
fn ui_06_acquisition_outside_the_device_range_is_refused() {
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    start(&engine, SimProbe::SinglePair);
    send(Command::SetAcquisition(AcquisitionParams {
        gain_db: 200.0,
        ..AcquisitionParams::default()
    }));
    let Some(Event::Failed(reason)) = wait_for(&engine, |e| matches!(e, Event::Failed(_))).pop()
    else {
        unreachable!();
    };
    assert!(reason.ko.contains("아날로그 이득"), "{reason}");
    // 범위 안의 조건은 받는다
    send(Command::SetAcquisition(AcquisitionParams {
        gain_db: 46.0,
        ..AcquisitionParams::default()
    }));
    assert!(until_quiet(&engine, Duration::from_millis(400)).is_empty());
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 두께 300 mm의 저면 에코가 든 스캔
fn scan(index: usize, calibration: usize, y_mm: f64) -> Scan {
    let truth =
        Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(20.0)).unwrap();
    let echo = echo_time_for(Meters::from_mm(300.0), &truth, Meters::ZERO).value();
    let samples = (0..4000)
        .map(|i| {
            let t = i as f64 / 2.0e6;
            let burst = |at: f64, amplitude: f64| {
                amplitude
                    * (-0.5 * ((t - at) * 50e3).powi(2)).exp()
                    * (std::f64::consts::TAU * 50e3 * (t - at)).cos()
            };
            (burst(25e-6, 20000.0) + burst(echo, 2000.0)).round() as i16
        })
        .collect();
    Scan {
        label: format!("스캔 {index}"),
        frame: RawFrame::new(index as u64, 1, 4000, Hertz::new(2.0e6), samples).unwrap(),
        geometry: ProbeGeometry::single_pair(Meters::ZERO, WaveMode::Shear, Hertz::from_khz(50.0)),
        placement: Some(ScanPlacement {
            x: Meters::from_mm(10.0 * index as f64),
            y: Meters::from_mm(y_mm),
            rotation_deg: 0.0,
        }),
        note: String::new(),
        calibration: Some(calibration),
    }
}

#[test]
fn cal_04_editing_a_calibration_recomputes_every_scan_that_uses_it() {
    let dir = TempDir(std::env::temp_dir().join(format!("contomo-cal04-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let truth =
        Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(20.0)).unwrap();
    // 앞의 세 스캔은 교정 1번을, 뒤의 세 스캔은 교정 2번을 가리킨다
    let project = Project {
        calibrations: vec![
            CalibrationRecord::bare(truth),
            CalibrationRecord::bare(truth),
        ],
        scans: (0..6)
            .map(|i| scan(i, i / 3, if i < 3 { 0.0 } else { 100.0 }))
            .collect(),
        ..Project::default()
    };
    let path = dir.0.join("두 교정.contomo");
    contomo_io::save_project(&path, &project).unwrap();

    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    send(Command::Open(path.clone()));
    let opened = wait_for(&engine, |e| matches!(e, Event::Playback { .. }));
    let thickness = |events: &[Event]| -> Vec<f64> {
        let readings = events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::Readings(r) => Some(r.clone()),
                _ => None,
            })
            .expect("판독이 오지 않았다");
        readings
            .iter()
            .map(|r| r.reading.thickness().map_or(f64::NAN, |d| d.as_mm()))
            .collect()
    };
    for d in thickness(&opened) {
        assert!((d - 300.0).abs() < 1.5, "{d}");
    }

    // 둘째 스캔을 고르고 그 스캔의 교정(1번)을 고친다
    send(Command::Select(1));
    wait_for(&engine, |e| matches!(e, Event::Playback { .. }));
    let faster =
        Calibration::manual(MetersPerSecond::new(2970.0), Seconds::from_micros(20.0)).unwrap();
    send(Command::SetCalibration(faster));
    let edited = wait_for(&engine, |e| matches!(e, Event::Trace(_)));
    let after = thickness(&edited);
    // 교정 1번을 쓰는 세 스캔만 10 % 두꺼워지고, 2번을 쓰는 스캔은 그대로다
    for d in &after[..3] {
        assert!((d - 330.0).abs() < 2.0, "{after:?}");
    }
    for d in &after[3..] {
        assert!((d - 300.0).abs() < 1.5, "{after:?}");
    }

    // 저장하면 고친 교정에 구한 자리와 시각이 남는다
    send(Command::Save(path.clone()));
    wait_for(&engine, |e| matches!(e, Event::Saved(_)));
    let saved = contomo_io::open_project(&path).unwrap();
    assert_eq!(saved.calibrations[0].calibration, faster);
    assert!(saved.calibrations[0].recorded_at_unix_s.is_some());
    assert_eq!(saved.calibrations[0].placement, saved.scans[1].placement);
    assert_eq!(saved.calibrations[1], CalibrationRecord::bare(truth));
    assert_eq!(saved.scans[4].calibration, Some(1));
}

#[test]
fn ui_12_the_32_element_simulator_gives_31_received_waveforms_per_transmitter() {
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    start(&engine, SimProbe::Matrix4x8);
    send(Command::SetGather(Some(4)));
    send(Command::SetRate(10.0));
    send(Command::Play);
    let seen = wait_for(&engine, |e| matches!(e, Event::Gather(_)));
    let Some(Event::Gather(gather)) = seen.last() else {
        unreachable!()
    };
    assert_eq!(gather.tx, 4);
    assert_eq!(gather.traces.len(), 32);
    assert_eq!(gather.shown(), 31);
    assert!(gather.traces[4].samples.is_none());
    assert!(gather.peak > 0.0);

    // 송신 소자를 바꾸면 지금 프레임으로 바로 다시 온다. 끄면 더 오지 않는다.
    send(Command::Pause);
    until_quiet(&engine, Duration::from_millis(500));
    send(Command::SetGather(Some(31)));
    let seen = wait_for(&engine, |e| matches!(e, Event::Gather(_)));
    let Some(Event::Gather(gather)) = seen.last() else {
        unreachable!()
    };
    assert_eq!(gather.tx, 31);
    send(Command::SetGather(None));
    send(Command::Play);
    // 재생 중에는 일이 끊이지 않으므로 정해진 시간 동안만 받는다
    let until = std::time::Instant::now() + Duration::from_millis(800);
    let mut later = Vec::new();
    while let Some(left) = until.checked_duration_since(std::time::Instant::now()) {
        if let Ok(event) = engine.events.recv_timeout(left) {
            later.push(event);
        }
    }
    assert!(later.iter().any(|e| matches!(e, Event::Volume(_))));
    assert!(!later.iter().any(|e| matches!(e, Event::Gather(_))));
}
