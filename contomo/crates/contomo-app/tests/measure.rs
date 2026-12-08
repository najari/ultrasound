//! 3단계의 엔진 시험: TCP 장치, 측정 저장, 연결 복구, 남은 작업의 복구. 장애를 넣어 본다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use contomo_app::engine::{self, Command, EngineHandle, EngineOptions, Event, LinkState};
use contomo_app::storage::DiskState;
use contomo_core::{CalibrationMethod, ProjectInfo, Scan};
use contomo_device::{ServerHandle, SimDevice, SimProbe, SimScene, SimServer};
use contomo_io::WorkDir;

const WAIT: Duration = Duration::from_secs(60);

/// 시험이 끝나면 지우는 임시 폴더
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("contomo-measure-{tag}-{}", std::process::id()));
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
///
/// 다른 일이 계속 와도 정한 시간이 지나면 실패한다.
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

fn engine_in(work: &Path) -> EngineHandle {
    let options = EngineOptions {
        work_root: Some(work.to_owned()),
        reconnect_wait: Duration::from_millis(30),
        ..EngineOptions::default()
    };
    engine::spawn_with(options, || {}).unwrap()
}

fn server(probe: SimProbe, rate_hz: f64) -> ServerHandle {
    SimServer::bind("127.0.0.1:0", probe, SimScene::default(), rate_hz)
        .unwrap()
        .spawn()
        .unwrap()
}

fn connect(engine: &EngineHandle, server: &ServerHandle) {
    let address = server.address();
    engine.commands.send(Command::Connect(address)).unwrap();
    let seen = wait_for(engine, |e| matches!(e, Event::Playback { .. }));
    assert!(
        seen.iter().any(|e| matches!(e, Event::Connected { .. })),
        "{seen:?}"
    );
}

fn stored(event: &Event) -> Option<usize> {
    match event {
        Event::Stored { scans } => Some(*scans),
        _ => None,
    }
}

/// 작업 폴더 `root` 아래에 남은 작업 폴더의 수
fn sessions(root: &Path) -> usize {
    contomo_io::work_sessions(root).len()
}

#[test]
fn dev_04_a_tcp_device_drives_the_live_screen() {
    let dir = TempDir::new("tcp");
    let server = server(SimProbe::Matrix4x8, 10.0);
    let engine = engine_in(&dir.0);
    let address = server.address();
    engine
        .commands
        .send(Command::Connect(address.clone()))
        .unwrap();
    let seen = wait_for(&engine, |e| matches!(e, Event::Playback { .. }));
    let connected = seen
        .iter()
        .find_map(|e| match e {
            Event::Connected {
                address,
                model,
                n_pairs,
                ..
            } => Some((address.clone(), model.clone(), *n_pairs)),
            _ => None,
        })
        .unwrap();
    assert_eq!(connected.0, address);
    assert_eq!(connected.2, 496);
    assert!(!connected.1.is_empty());

    engine.commands.send(Command::Play).unwrap();
    // 재구성한 볼륨이 세 번 온다. 두께가 300 mm 근처로 나온다.
    let mut volumes = 0;
    let seen = wait_for(&engine, |e| {
        volumes += usize::from(matches!(e, Event::Volume(_)));
        volumes >= 3
    });
    let view = seen
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Volume(v) => Some(v.clone()),
            _ => None,
        })
        .unwrap();
    let thickness = view.map.median().unwrap().as_mm();
    assert!((thickness - 300.0).abs() < 10.0, "{thickness:.1} mm");
    engine.commands.send(Command::Pause).unwrap();

    // 없는 주소는 오류로 알린다. 앞의 연결은 그대로다.
    engine
        .commands
        .send(Command::Connect("127.0.0.1:1".to_owned()))
        .unwrap();
    let seen = wait_for(&engine, |e| matches!(e, Event::Failed(_)));
    assert!(
        matches!(seen.last(), Some(Event::Failed(reason)) if reason.ko.contains("127.0.0.1:1"))
    );
}

#[test]
fn ui_05_a_frame_is_saved_with_its_calibration_and_packed_into_a_project() {
    let dir = TempDir::new("save");
    let work = dir.0.join("work");
    let engine = engine_in(&work);
    engine
        .commands
        .send(Command::UseSimulator(SimProbe::Linear12))
        .unwrap();
    wait_for(&engine, |e| matches!(e, Event::Playback { .. }));

    // 아직 받은 프레임이 없으면 저장할 것이 없다
    engine.commands.send(Command::SaveFrame).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));

    // 시작, 정지, 저장
    engine.commands.send(Command::Play).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Volume(_)));
    engine.commands.send(Command::Pause).unwrap();
    engine.commands.send(Command::SaveFrame).unwrap();
    let seen = wait_for(&engine, |e| stored(e).is_some());
    assert_eq!(seen.last().and_then(stored), Some(1));
    engine.commands.send(Command::SaveFrame).unwrap();
    let seen = wait_for(&engine, |e| stored(e).is_some());
    assert_eq!(seen.last().and_then(stored), Some(2));
    // 저장한 것은 작업 폴더에 풀려 있다
    assert_eq!(sessions(&work), 1);

    let file = dir.0.join("pier.contomo");
    engine.commands.send(Command::Save(file.clone())).unwrap();
    let seen = wait_for(&engine, |e| stored(e) == Some(0));
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Saved(p) if *p == file))
    );
    assert_eq!(sessions(&work), 0);

    let project = contomo_io::open_project(&file).unwrap();
    assert_eq!(project.scans.len(), 2);
    // 같은 프레임을 두 번 저장했다. 교정은 하나를 같이 쓴다.
    assert_eq!(project.scans[0].frame, project.scans[1].frame);
    assert_eq!(project.scans[0].frame.n_pairs(), 66);
    assert_eq!(project.calibrations.len(), 1);
    assert_eq!(project.scans[1].calibration, Some(0));
    // 화면에 보이던 자동 교정값이 붙어 있다
    assert!(matches!(
        project.calibrations[0].calibration.method(),
        CalibrationMethod::SurfaceWave { .. }
    ));
    let velocity = project.calibrations[0].calibration.velocity().value();
    assert!((velocity - 2700.0).abs() < 27.0, "{velocity}");

    // 묶은 뒤에는 저장할 스캔이 없다
    engine
        .commands
        .send(Command::Save(dir.0.join("again.contomo")))
        .unwrap();
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));
}

#[test]
fn dev_06_recording_survives_three_disconnects_then_gives_up_cleanly() {
    let dir = TempDir::new("links");
    let work = dir.0.join("work");
    let server = server(SimProbe::Linear12, 25.0);
    let engine = engine_in(&work);
    connect(&engine, &server);
    engine.commands.send(Command::Record(true)).unwrap();
    engine.commands.send(Command::Play).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Recording(true)));

    // 연결 통계는 다른 일들 사이에 섞여 온다. 마지막 것을 기억해 둔다.
    let stats = std::cell::Cell::new(None);
    let note = |seen: &[Event]| {
        for event in seen {
            if let Event::LinkStats(s) = event {
                stats.set(Some(*s));
            }
        }
    };
    let mut count = 0;
    for round in 1..=3u32 {
        // 스캔이 다섯 개 더 저장되면 서버가 연결을 끊는다
        let target = count + 5;
        note(&wait_for(&engine, |e| {
            stored(e).is_some_and(|n| n >= target)
        }));
        // 이번에는 round번째 시도에 붙게 한다
        server
            .faults
            .refuse_connections
            .store(u64::from(round - 1), Ordering::SeqCst);
        server
            .faults
            .disconnect_after_frames
            .store(1, Ordering::SeqCst);
        let seen = wait_for(&engine, |e| {
            matches!(e, Event::Link(LinkState::Restored { .. }))
        });
        note(&seen);
        assert!(
            seen.iter()
                .any(|e| matches!(e, Event::Link(LinkState::Lost(_))))
        );
        assert!(
            matches!(seen.last(), Some(Event::Link(LinkState::Restored { attempt })) if *attempt == round)
        );
        // 다시 연결한 뒤에도 측정과 저장이 이어진다
        let seen = wait_for(&engine, |e| stored(e).is_some());
        note(&seen);
        count = seen.last().and_then(stored).unwrap();
    }
    if stats.get().is_none_or(|s| s.reconnects < 3) {
        note(&wait_for(
            &engine,
            |e| matches!(e, Event::LinkStats(s) if s.reconnects == 3),
        ));
    }
    let link = stats.get().unwrap();
    assert_eq!((link.reconnects, link.dropped_frames), (3, 0));
    // 세 번 안에 붙지 못하면 측정이 멈추고 그 사실을 알린다
    server.faults.refuse_connections.store(3, Ordering::SeqCst);
    server
        .faults
        .disconnect_after_frames
        .store(1, Ordering::SeqCst);
    let seen = wait_for(&engine, |e| {
        matches!(e, Event::Playback { playing: false, .. })
    });
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Link(LinkState::GaveUp(_))))
    );
    // 그동안 저장된 스캔의 수
    let saved = seen.iter().filter_map(stored).next_back().unwrap_or(count);

    // 끊기기 전에 받은 프레임은 모두 저장돼 있다. 번호가 하나도 빠지지 않는다.
    engine.commands.send(Command::Record(false)).unwrap();
    let file = dir.0.join("recorded.contomo");
    engine.commands.send(Command::Save(file.clone())).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Saved(_)));
    let project = contomo_io::open_project(&file).unwrap();
    assert!(
        project.scans.len() >= saved,
        "{} / {saved}",
        project.scans.len()
    );
    let seqs: Vec<u64> = project.scans.iter().map(|s| s.frame.seq()).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    // 연속 저장에서는 가까운 교정값을 하나로 쓴다
    assert!(
        project.calibrations.len() <= 3,
        "{}",
        project.calibrations.len()
    );

    // 다시 시작하면 다시 연결해서 측정한다
    engine.commands.send(Command::Play).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Volume(_)));
}

/// 프레임 `count`개를 가진 작업 폴더를 만든다. 닫지 않고 둔다.
fn leftover(dir: &Path, count: usize) -> Vec<Scan> {
    let mut device = SimDevice::new(SimProbe::Linear12, SimScene::default());
    let geometry = contomo_device::Device::info(&device).geometry.clone();
    let mut work = WorkDir::create(dir, &ProjectInfo::default()).unwrap();
    (0..count)
        .map(|n| {
            let scan = Scan {
                label: format!("측정 {n}"),
                frame: device.synthesize().unwrap(),
                geometry: geometry.clone(),
                placement: None,
                note: String::new(),
                calibration: None,
            };
            work.append_scan(&scan).unwrap();
            scan
        })
        .collect()
}

#[test]
fn dat_03_work_left_by_a_crash_is_moved_to_a_project_file_on_the_next_start() {
    let dir = TempDir::new("crash");
    let work = dir.0.join("work");
    // 앞선 실행이 죽으면서 남긴 작업 폴더. 넷째 스캔은 쓰다 말았다.
    let scans = leftover(&work.join("crashed"), 3);
    std::fs::create_dir(work.join("crashed").join("scans").join("0004")).unwrap();
    // 다른 프로그램이 지금 쓰고 있는 작업 폴더. 잠겨 있다.
    leftover(&work.join("busy"), 2);
    let lock = std::fs::File::create(work.join("busy").join("lock")).unwrap();
    lock.try_lock().unwrap();

    let engine = engine_in(&work);
    let seen = wait_for(&engine, |e| matches!(e, Event::Recovered { .. }));
    let Some(Event::Recovered {
        path,
        scans: count,
        incomplete,
    }) = seen.last()
    else {
        panic!("복구 알림이 아니다");
    };
    assert_eq!((*count, *incomplete), (3, 1));
    assert_eq!(contomo_io::open_project(path).unwrap().scans, scans);
    // 옮긴 폴더는 지우고, 남이 쓰는 폴더는 건드리지 않는다
    assert!(!work.join("crashed").exists());
    assert!(
        work.join("busy")
            .join("scans")
            .join("0002")
            .join("meta.json")
            .is_file()
    );
    assert!(
        engine
            .events
            .recv_timeout(Duration::from_millis(300))
            .is_err()
    );

    // 저장하지 않고 창을 닫아도 잃지 않는다. 다음에 볼 수 있게 파일로 옮겨 둔다.
    engine
        .commands
        .send(Command::UseSimulator(SimProbe::SinglePair))
        .unwrap();
    engine.commands.send(Command::Play).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Trace(_)));
    engine.commands.send(Command::SaveFrame).unwrap();
    wait_for(&engine, |e| stored(e) == Some(1));
    let before = std::fs::read_dir(work.join("recovered")).unwrap().count();
    drop(engine);
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_dir(work.join("recovered")).unwrap().count() == before {
        assert!(Instant::now() < deadline, "닫을 때 파일로 옮기지 않았다");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(lock);
}

#[test]
fn nfr_06_saving_is_warned_about_and_then_blocked_as_the_disk_fills() {
    let mb = 1024 * 1024;
    for (free, state, saved) in [
        (300 * mb, DiskState::Low, true),
        (50 * mb, DiskState::Full, false),
    ] {
        let dir = TempDir::new(&format!("disk-{}", free / mb));
        let options = EngineOptions {
            work_root: Some(dir.0.join("work")),
            free_space: Some(free),
            ..EngineOptions::default()
        };
        let engine = engine::spawn_with(options, || {}).unwrap();
        engine
            .commands
            .send(Command::UseSimulator(SimProbe::SinglePair))
            .unwrap();
        engine.commands.send(Command::Record(true)).unwrap();
        engine.commands.send(Command::Play).unwrap();
        let seen = wait_for(&engine, |e| {
            stored(e).is_some() || matches!(e, Event::Failed(_))
        });
        assert!(seen.contains(&Event::Disk(state)), "{seen:?}");
        if saved {
            assert_eq!(seen.last().and_then(stored), Some(1));
        } else {
            // 저장을 막고 연속 저장을 끈다. 이유와 할 일을 알린다.
            assert!(
                matches!(seen.last(), Some(Event::Failed(reason)) if reason.ko.contains("100 MB"))
            );
            assert!(seen.contains(&Event::Recording(false)));
            assert_eq!(sessions(&dir.0.join("work")), 0);
        }
    }

    // 작업 폴더를 정하지 않은 엔진은 저장을 거절한다
    let engine = engine::spawn(|| {}).unwrap();
    engine
        .commands
        .send(Command::UseSimulator(SimProbe::SinglePair))
        .unwrap();
    engine.commands.send(Command::Play).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Trace(_)));
    engine.commands.send(Command::SaveFrame).unwrap();
    wait_for(&engine, |e| matches!(e, Event::Failed(_)));
}

#[test]
fn dev_07_a_switched_off_element_is_reported_with_battery_and_temperature() {
    let engine = engine::spawn(|| {}).unwrap();
    let send = |command: Command| engine.commands.send(command).unwrap();
    send(Command::UseSimulator(SimProbe::Matrix4x8));
    // 시뮬레이터에서 소자 하나(번호 5)를 끈다
    send(Command::SetScene(Box::new(SimScene {
        dead_elements: vec![5],
        ..SimScene::default()
    })));
    send(Command::Play);
    let seen = wait_for(&engine, |e| matches!(e, Event::Elements(_)));
    let Some(Event::Elements(status)) = seen.last() else {
        unreachable!();
    };
    // 배열 그림에 쓸 자리와 수준이 소자마다 온다. 끈 소자만 약하다.
    assert_eq!(status.positions.len(), 32);
    assert_eq!(status.levels.level_db.len(), 32);
    assert_eq!(status.levels.weak_elements(), vec![5]);
    // 배터리와 온도도 온다
    let seen = wait_for(&engine, |e| matches!(e, Event::Health(_)));
    assert!(
        matches!(seen.last(), Some(Event::Health(health)) if health.battery_percent.is_some() && health.temperature_c.is_some())
    );

    // 다시 켜면 약한 소자가 없다
    send(Command::SetScene(Box::default()));
    wait_for(
        &engine,
        |e| matches!(e, Event::Elements(status) if status.levels.weak_elements().is_empty()),
    );
}
