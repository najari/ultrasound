//! 처리 스레드와 장치 스레드를 실제 파일로 끝까지 돌려 본다.
//!
//! 화면 없이 명령을 보내고 돌아오는 일을 확인한다: 가져오기, 재생, 일시 정지, 스캔 고르기,
//! 두 두께 교정, 메모, 저장.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::time::Duration;

use contomo_app::engine::{self, Command, EngineHandle, Event, ProcessingParams};
use contomo_core::{Calibration, CalibrationRecord, Meters, MetersPerSecond, Seconds};
use contomo_dsp::{Reading, echo_time_for};

const WAIT: Duration = Duration::from_secs(10);
/// 가상 시편의 음속과 영점 시간
const TRUE_VELOCITY: f64 = 2700.0;
const TRUE_ZERO_US: f64 = 20.0;
/// 측정 위치마다의 두께[mm]. 가운데에 계단이 하나 있다.
const THICKNESS_MM: [f64; 8] = [500.0, 500.0, 500.0, 500.0, 300.0, 300.0, 300.0, 300.0];

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("contomo-engine-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Pk266과 같은 모양의 CSV를 만든다. 위치마다 송신 누설과 저면 에코 하나가 있다.
fn write_line_csv(dir: &TempDir) -> PathBuf {
    let truth = Calibration::manual(
        MetersPerSecond::new(TRUE_VELOCITY),
        Seconds::from_micros(TRUE_ZERO_US),
    )
    .unwrap();
    let mut text = String::new();
    for thickness in THICKNESS_MM {
        let echo = echo_time_for(Meters::from_mm(thickness), &truth, Meters::ZERO).value();
        let row: Vec<String> = (0..4000)
            .map(|i| {
                let t = i as f64 / 2.0e6;
                let burst = |at: f64, amplitude: f64| {
                    amplitude
                        * (-0.5 * ((t - at) * 50e3).powi(2)).exp()
                        * (std::f64::consts::TAU * 50e3 * (t - at)).cos()
                };
                format!(
                    "{:.1}",
                    (burst(25e-6, 20000.0) + burst(echo, 2000.0)).round()
                )
            })
            .collect();
        text.push_str(&row.join(","));
        text.push('\n');
    }
    let path = dir.0.join("Pk266_Shear_X001-X201_Y041_Rot00.csv");
    std::fs::write(&path, text).unwrap();
    path
}

/// 조건에 맞는 일이 올 때까지 받는다. 그 사이에 온 일도 함께 돌려준다.
fn wait_for(engine: &EngineHandle, mut done: impl FnMut(&Event) -> bool) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        let event = engine
            .events
            .recv_timeout(WAIT)
            .unwrap_or_else(|_| panic!("기다리던 일이 오지 않았다. 받은 일: {seen:?}"));
        let finished = done(&event);
        seen.push(event);
        if finished {
            return seen;
        }
    }
}

fn trace_indices(events: &[Event]) -> Vec<usize> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Trace(view) => Some(view.index),
            _ => None,
        })
        .collect()
}

#[test]
fn engine_runs_a_whole_session_on_a_line_file() {
    let dir = TempDir::new("session");
    let csv = write_line_csv(&dir);
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();

    // --- 가져오기(DAT-02): 스캔 목록, 판독, 첫 파형이 온다 ---
    send(Command::Open(csv.clone()));
    let opened = wait_for(&engine, |e| matches!(e, Event::Playback { .. }));
    let Some(Event::Loaded { scans, source, .. }) = opened.first() else {
        panic!("첫 일이 Loaded가 아니다: {opened:?}");
    };
    assert_eq!(source, &csv);
    assert_eq!(scans.len(), 8);
    assert_eq!(scans[3].label, "Pk266 Y041 Rot00 X0030");
    assert!(opened.contains(&Event::Calibrated(CalibrationRecord::bare(
        Calibration::nominal()
    ))));
    assert!(
        opened
            .iter()
            .any(|e| matches!(e, Event::Readings(r) if r.len() == 8))
    );
    assert_eq!(trace_indices(&opened), [0]);
    assert_eq!(
        opened.last(),
        Some(&Event::Playback {
            playing: false,
            position: 0,
            finished: false
        })
    );

    // --- 재생(DEV-02): 모든 위치가 순서대로 나오고 끝에서 멈춘다 ---
    // 느린 장비에서도 처리가 따라가도록 천천히 재생한다
    send(Command::SetRate(8.0));
    send(Command::Play);
    let played = wait_for(&engine, |e| {
        matches!(e, Event::Playback { finished: true, .. })
    });
    assert_eq!(trace_indices(&played), [0, 1, 2, 3, 4, 5, 6, 7]);

    // 처리보다 빠르게 재생하면 오래된 프레임을 버린다(설계 문서 3.3절). 순서는 지키고
    // 마지막 프레임은 반드시 나온다.
    send(Command::SetRate(2000.0));
    send(Command::Restart);
    send(Command::Play);
    let rushed = wait_for(&engine, |e| {
        matches!(e, Event::Playback { finished: true, .. })
    });
    // 첫 파형은 "처음부터"가 보여 준 0번이다
    let shown = trace_indices(&rushed);
    assert!(shown.windows(2).all(|w| w[0] <= w[1]), "{shown:?}");
    assert_eq!(shown.last(), Some(&7), "{shown:?}");
    assert_eq!(
        played.last(),
        Some(&Event::Playback {
            playing: false,
            position: 7,
            finished: true
        })
    );

    // --- 처음부터 다시, 그리고 일시 정지 ---
    send(Command::SetRate(4.0));
    send(Command::Restart);
    send(Command::Play);
    wait_for(&engine, |e| {
        matches!(
            e,
            Event::Playback {
                playing: true,
                position: 1,
                ..
            }
        )
    });
    send(Command::Pause);
    let paused = wait_for(&engine, |e| {
        matches!(e, Event::Playback { playing: false, .. })
    });
    let Some(Event::Playback { position, .. }) = paused.last() else {
        unreachable!();
    };
    assert!(*position <= 2, "멈춘 자리 {position}");
    // 멈춘 뒤에는 프레임이 더 오지 않는다
    assert!(
        engine
            .events
            .recv_timeout(Duration::from_millis(600))
            .is_err()
    );

    // --- 스캔 고르기 ---
    send(Command::Select(5));
    let selected = wait_for(&engine, |e| matches!(e, Event::Playback { .. }));
    assert_eq!(trace_indices(&selected), [5]);

    // --- 두 두께 교정(CAL-02): 가상 시편의 음속과 영점 시간을 되찾는다 ---
    send(Command::CalibrateTwoThickness([
        (0, Meters::from_mm(THICKNESS_MM[0])),
        (7, Meters::from_mm(THICKNESS_MM[7])),
    ]));
    // 교정을 고치면 교정 기록, 프로젝트의 교정 기록 전체, 모든 판독, 고른 스캔의 파형이 차례로 온다
    let calibrated = wait_for(&engine, |e| matches!(e, Event::Trace(_)));
    let Some(Event::Calibrated(record)) = calibrated.first() else {
        panic!("교정 결과가 오지 않았다: {calibrated:?}");
    };
    let found = record.calibration;
    assert!(
        (found.velocity().value() - TRUE_VELOCITY).abs() < 5.0,
        "{found:?}"
    );
    assert!(
        (found.zero_time().as_micros() - TRUE_ZERO_US).abs() < 0.5,
        "{found:?}"
    );
    // 교정 기록에는 구한 자리(고른 스캔의 위치)와 시각이 남는다(CAL-04)
    assert!(record.recorded_at_unix_s.is_some_and(|t| t > 1_700_000_000));
    assert!(
        record
            .placement
            .is_some_and(|p| (p.x.as_mm() - 50.0).abs() < 1e-9)
    );
    assert!(
        matches!(calibrated.get(1), Some(Event::Details(details)) if details.calibrations.contains(record)),
        "{calibrated:?}"
    );
    let Some(Event::Readings(readings)) = calibrated.get(2) else {
        panic!("판독이 오지 않았다: {calibrated:?}");
    };
    for (i, (reading, truth)) in readings.iter().zip(THICKNESS_MM).enumerate() {
        match reading.reading {
            Reading::Thickness(d) => assert!((d.as_mm() - truth).abs() < 1.5, "{i}: {d:?}"),
            // 계단 바로 옆의 두 자리는 이웃의 절반이 다른 두께여서 판독 불가가 된다
            Reading::Unreadable(_) => assert!((3..=4).contains(&i), "{i}: {reading:?}"),
        }
    }
    assert!(matches!(readings[0].reading, Reading::Thickness(_)));
    assert!(matches!(readings[7].reading, Reading::Thickness(_)));

    // --- 수동 교정(CAL-01): 값을 바꾸면 두께가 바로 다시 계산된다 ---
    let faster = Calibration::manual(
        MetersPerSecond::new(TRUE_VELOCITY * 1.1),
        Seconds::from_micros(TRUE_ZERO_US),
    )
    .unwrap();
    send(Command::SetCalibration(faster));
    let recomputed = wait_for(&engine, |e| matches!(e, Event::Trace(_)));
    let Some(readings) = recomputed.iter().find_map(|e| match e {
        Event::Readings(readings) => Some(readings),
        _ => None,
    }) else {
        panic!("판독이 오지 않았다: {recomputed:?}");
    };
    let d = readings[0].reading.thickness().unwrap().as_mm();
    assert!((d - THICKNESS_MM[0] * 1.1).abs() < 2.0, "{d}");

    // --- 한 두께 교정(CAL-05): 틀린 음속에서 출발해도, 두 두께 교정의 영점 시간을 둔 채
    // 다른 한 곳으로 음속만 구하면 두 두께 교정과 ±20 m/s 안에서 같다 ---
    let wrong_velocity =
        Calibration::manual(MetersPerSecond::new(3300.0), found.zero_time()).unwrap();
    send(Command::SetCalibration(wrong_velocity));
    wait_for(&engine, |e| matches!(e, Event::Trace(_)));
    send(Command::CalibrateOneThickness(
        2,
        Meters::from_mm(THICKNESS_MM[2]),
    ));
    let one = wait_for(&engine, |e| matches!(e, Event::Trace(_)));
    let Some(Event::Calibrated(record)) = one.first() else {
        panic!("교정 결과가 오지 않았다: {one:?}");
    };
    let single = record.calibration;
    assert!(
        (single.velocity().value() - found.velocity().value()).abs() <= 20.0,
        "{single:?} / {found:?}"
    );
    assert_eq!(single.zero_time(), found.zero_time());
    assert!(matches!(
        single.method(),
        contomo_core::CalibrationMethod::OneThickness { .. }
    ));
    send(Command::SetCalibration(found));
    wait_for(&engine, |e| matches!(e, Event::Trace(_)));

    // --- 처리 조건: 불감대를 에코 뒤로 밀면 그 에코를 찾지 못한다 ---
    send(Command::SetProcessing(ProcessingParams {
        dead_time: Seconds::from_micros(1900.0),
        ..ProcessingParams::default()
    }));
    let reprocessed = wait_for(&engine, |e| matches!(e, Event::Trace(_)));
    let Some(Event::Readings(readings)) = reprocessed.first() else {
        panic!("판독이 다시 오지 않았다: {reprocessed:?}");
    };
    assert!(
        readings.iter().all(|r| r.reading.thickness().is_none()),
        "{readings:?}"
    );
    send(Command::SetProcessing(ProcessingParams::default()));
    wait_for(&engine, |e| matches!(e, Event::Trace(_)));

    // --- 메모와 저장(DAT-01): 다시 열면 메모와 교정이 남아 있다 ---
    send(Command::SetNote(5, "덕트 위, 다시 잴 것".to_owned()));
    let project_path = dir.0.join("줄 스캔.contomo");
    send(Command::Save(project_path.clone()));
    let saved = wait_for(&engine, |e| matches!(e, Event::Saved(_) | Event::Failed(_)));
    assert_eq!(saved.last(), Some(&Event::Saved(project_path.clone())));

    let project = contomo_io::open_project(&project_path).unwrap();
    assert_eq!(project.scans.len(), 8);
    assert_eq!(project.scans[5].note, "덕트 위, 다시 잴 것");
    assert_eq!(project.calibrations.len(), 1);
    assert_eq!(project.calibrations[0].calibration, found);
    assert!(project.calibrations[0].recorded_at_unix_s.is_some());
    assert!(project.scans.iter().all(|s| s.calibration == Some(0)));

    // 저장한 프로젝트를 열면 그 교정으로 시작한다
    send(Command::Open(project_path));
    let reopened = wait_for(&engine, |e| matches!(e, Event::Playback { .. }));
    assert!(
        reopened
            .iter()
            .any(|e| matches!(e, Event::Calibrated(r) if r.calibration == found))
    );
    let Some(Event::Loaded { scans, .. }) = reopened.first() else {
        panic!("{reopened:?}");
    };
    assert_eq!(scans[5].note, "덕트 위, 다시 잴 것");
}

#[test]
fn engine_reports_failures_instead_of_stopping() {
    let dir = TempDir::new("failures");
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();

    send(Command::Open(dir.0.join("없는 파일.contomo")));
    let failed = wait_for(&engine, |e| matches!(e, Event::Failed(_)));
    assert_eq!(failed.len(), 1);

    send(Command::Open(dir.0.join("그림.png")));
    let Some(Event::Failed(reason)) = wait_for(&engine, |e| matches!(e, Event::Failed(_))).pop()
    else {
        unreachable!();
    };
    assert!(reason.ko.contains(".contomo"), "{reason}");

    send(Command::Save(dir.0.join("빈.contomo")));
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));
    send(Command::CalibrateTwoThickness([
        (0, Meters::from_mm(300.0)),
        (1, Meters::from_mm(500.0)),
    ]));
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));

    // 데이터가 없을 때의 재생과 고르기는 아무 일도 일으키지 않는다
    send(Command::Play);
    send(Command::Select(3));
    assert!(
        engine
            .events
            .recv_timeout(Duration::from_millis(300))
            .is_err()
    );

    // 실패한 뒤에도 정상 파일은 열린다
    let csv = write_line_csv(&dir);
    send(Command::Open(csv));
    wait_for(&engine, |e| matches!(e, Event::Loaded { .. }));
}
