//! 장치 흉내 서버(CLI-02)와 측정 기록, 작업 폴더 복구(DAT-03).

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use contomo_core::{ProjectInfo, Scan};
use contomo_device::{
    AcqMode, Device, DeviceError, Endpoint, LinkDevice, SerialLink, SimProbe, SimScene, SimServer,
    serve_port,
};
use contomo_io::WorkDir;

/// 다시 연결해 보는 횟수(DEV-06)
const RECONNECT_ATTEMPTS: u32 = 3;
const RECONNECT_WAIT: Duration = Duration::from_secs(1);

/// 시뮬레이터의 프레임을 TCP로 내보낸다. 멈추라고 할 때까지 돈다.
///
/// `disconnect_every`를 주면 그 간격으로 연결을 끊는다. 연결 복구를 시험할 때 쓴다.
pub fn sim_server(
    listen: &str,
    probe: SimProbe,
    rate_hz: f64,
    disconnect_every: Option<Duration>,
) -> Result<bool, String> {
    let server = SimServer::bind(listen, probe, SimScene::default(), rate_hz)
        .map_err(|e| format!("{listen}: {e}"))?;
    let addr = server.local_addr().map_err(|e| e.to_string())?;
    println!("장치 흉내 서버가 {addr}에서 기다린다. 초당 {rate_hz}프레임");
    if let Some(every) = disconnect_every {
        let faults = server.faults();
        std::thread::Builder::new()
            .name("contomo-fault".to_owned())
            .spawn(move || {
                loop {
                    std::thread::sleep(every);
                    faults.disconnect_after_frames.store(1, Ordering::SeqCst);
                }
            })
            .map_err(|e| e.to_string())?;
    }
    server.serve();
    Ok(true)
}

/// 시뮬레이터의 프레임을 직렬 포트로 내보낸다(DEV-05). 멈추라고 할 때까지 돈다.
///
/// 가상 직렬 포트 한 쌍(Windows의 com0com, Linux의 `socat` 등)의 한쪽을 주고, 다른 쪽에
/// `record --connect`나 화면 프로그램으로 연결한다.
pub fn sim_serial(port: &str, probe: SimProbe, rate_hz: f64) -> Result<bool, String> {
    let Endpoint::Serial { port, baud } = Endpoint::parse(&format!("serial:{port}")) else {
        return Err(format!("{port}는 직렬 포트가 아니다"));
    };
    let link = SerialLink::open(&port, baud).map_err(|e| format!("{port}: {e}"))?;
    let handle = serve_port(Box::new(link), probe, SimScene::default(), rate_hz)
        .map_err(|e| format!("{port}: {e}"))?;
    println!("장치 흉내 서버가 직렬 포트 {port}({baud} bps)에서 기다린다. 초당 {rate_hz}프레임");
    // 핸들을 버리면 서버가 멈춘다. 프로그램을 끝낼 때까지 쥐고 있는다.
    loop {
        std::thread::sleep(Duration::from_secs(3600));
        let _ = handle.frames_sent();
    }
}

/// 장치에 연결해 받는 프레임을 작업 폴더에 기록한다.
///
/// 프레임을 받으면 `recv <번호>`를, 디스크에 내려쓴 뒤에 `saved <번호>`를 적는다. 연결이
/// 끊기면 세 번까지 다시 연결한다. 프레임 누락이 없고 끊긴 연결이 모두 복구됐으면 참이다.
pub fn record(
    connect: &str,
    work: &Path,
    frames: Option<u64>,
    seconds: Option<f64>,
    keep_every: u64,
) -> Result<bool, String> {
    if keep_every == 0 {
        return Err("--keep-every는 1 이상이어야 한다".to_owned());
    }
    let mut device = LinkDevice::connect(connect).map_err(|e| format!("{connect}: {e}"))?;
    let geometry = device.info().geometry.clone();
    let info = ProjectInfo {
        name: format!("{} 기록", device.info().model),
        ..ProjectInfo::default()
    };
    let mut store = WorkDir::create(work, &info).map_err(|e| e.to_string())?;
    println!(
        "{}에 연결했다. {}쌍 × {}표본",
        device.info().model,
        geometry.pair_count(),
        device.info().n_samples
    );
    device
        .start(AcqMode::Continuous)
        .map_err(|e| e.to_string())?;

    let started = Instant::now();
    let mut received = 0u64;
    let mut lost_links = 0u32;
    let done = |received: u64| {
        frames.is_some_and(|limit| received >= limit)
            || seconds.is_some_and(|limit| started.elapsed().as_secs_f64() >= limit)
    };
    while !done(received) {
        match device.next_frame(Duration::from_millis(500)) {
            Ok(frame) => {
                let seq = frame.seq();
                received += 1;
                println!("recv {seq}");
                if seq % keep_every == 0 {
                    let scan = Scan {
                        label: format!("프레임 {seq:06}"),
                        frame,
                        geometry: geometry.clone(),
                        placement: None,
                        note: String::new(),
                        calibration: None,
                    };
                    store.append_scan(&scan).map_err(|e| e.to_string())?;
                    println!("saved {seq}");
                }
            }
            Err(DeviceError::Timeout) => {}
            Err(DeviceError::Disconnected(reason)) => {
                lost_links += 1;
                println!("lost {reason}");
                let attempt = device
                    .recover(RECONNECT_ATTEMPTS, RECONNECT_WAIT)
                    .map_err(|e| format!("{RECONNECT_ATTEMPTS}번 다시 연결했으나 실패했다: {e}"))?;
                println!("reconnected {attempt}");
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    // 서버가 먼저 끊었어도 기록은 끝났다
    let _ = device.stop();
    let stats = device.stats();
    println!(
        "받은 프레임 {received}, 저장한 스캔 {}, 누락 {}, 버린 메시지 {}, 끊김 {lost_links}, 복구 {}. {:.1}초",
        store.scan_count(),
        stats.dropped_frames,
        stats.rejected_messages,
        stats.reconnects,
        started.elapsed().as_secs_f64()
    );
    Ok(stats.dropped_frames == 0 && stats.reconnects == lost_links)
}

/// 작업 폴더에서 프로젝트를 복구해 파일로 저장한다.
pub fn recover(work: &Path, output: &Path) -> Result<bool, String> {
    let recovered =
        contomo_io::recover_work(work).map_err(|e| format!("{}: {e}", work.display()))?;
    contomo_io::save_project(output, &recovered.project).map_err(|e| e.to_string())?;
    println!(
        "스캔 {}개를 복구해 {}에 저장했다. 쓰다 만 스캔 {}개는 버렸다",
        recovered.project.scans.len(),
        output.display(),
        recovered.incomplete
    );
    Ok(true)
}
