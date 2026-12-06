//! TCP 장치와 장치 흉내 서버(DEV-04, DEV-06, CLI-02). 장애를 넣어 본다.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use contomo_core::Meters;
use contomo_device::{
    AcqMode, AcquisitionParams, Device, DeviceError, ServerHandle, SimProbe, SimScene, SimServer,
    TcpDevice,
};

fn server(probe: SimProbe, rate_hz: f64) -> ServerHandle {
    SimServer::bind("127.0.0.1:0", probe, SimScene::default(), rate_hz)
        .unwrap()
        .spawn()
        .unwrap()
}

fn connect(server: &ServerHandle) -> TcpDevice {
    TcpDevice::connect(&server.addr.to_string()).unwrap()
}

/// 프레임 `count`개를 받는다. 하나에 2초까지 기다린다.
fn take(device: &mut TcpDevice, count: usize) -> Vec<u64> {
    (0..count)
        .map(|_| device.next_frame(Duration::from_secs(2)).unwrap().seq())
        .collect()
}

#[test]
fn dev_04_32_element_frames_arrive_at_five_per_second_or_more() {
    let server = server(SimProbe::Matrix4x8, 10.0);
    let mut device = connect(&server);
    assert_eq!(device.info().geometry.pair_count(), 496);
    assert_eq!(device.info().geometry.elements().len(), 32);
    device.configure(&AcquisitionParams::default()).unwrap();
    device.start(AcqMode::Continuous).unwrap();

    // 첫 프레임이 온 뒤부터 3초 동안 센다
    let first = device.next_frame(Duration::from_secs(5)).unwrap();
    assert_eq!(first.n_pairs(), 496);
    assert_eq!(first.n_samples(), device.info().n_samples);
    assert!(first.samples().iter().any(|&s| s != 0));
    let started = Instant::now();
    let mut seqs = vec![first.seq()];
    while started.elapsed() < Duration::from_secs(3) {
        seqs.push(device.next_frame(Duration::from_secs(2)).unwrap().seq());
    }
    let per_second = (seqs.len() - 1) as f64 / started.elapsed().as_secs_f64();
    println!("32소자 프레임 초당 {per_second:.1}개");
    assert!(per_second >= 5.0, "초당 {per_second:.1}개");
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    assert_eq!(device.stats().dropped_frames, 0);
    assert_eq!(device.stats().rejected_messages, 0);
    device.stop().unwrap();
    assert_eq!(
        device.next_frame(Duration::from_millis(10)),
        Err(DeviceError::NotStarted)
    );
}

#[test]
fn dev_04_requests_are_answered_while_frames_stream() {
    let server = server(SimProbe::SinglePair, 50.0);
    let mut device = connect(&server);
    assert_eq!(device.info().geometry.pair_count(), 1);
    device.start(AcqMode::Continuous).unwrap();
    take(&mut device, 3);

    // 수집 중에 조건을 바꾸고 상태를 묻는다. 그사이의 프레임은 잃지 않는다.
    let quieter = AcquisitionParams {
        gain_db: 20.0,
        ..AcquisitionParams::default()
    };
    device.configure(&quieter).unwrap();
    device.health().unwrap();
    let seqs = take(&mut device, 5);
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    assert_eq!(device.stats().dropped_frames, 0);

    // 범위를 벗어난 조건은 보내기 전에 거절한다
    let too_deep = AcquisitionParams {
        depth_range: Meters::new(9.0),
        ..AcquisitionParams::default()
    };
    assert_eq!(
        device.configure(&too_deep),
        Err(DeviceError::OutOfRange("깊이 범위"))
    );
    // 범위의 끝값은 받는다
    let limits = device.info().limits;
    let edge = AcquisitionParams {
        depth_range: limits.depth_range.1,
        tgc_delay: limits.tgc_delay.1,
        tgc_slope_db_per_us: limits.tgc_slope_db_per_us.1,
        ..AcquisitionParams::default()
    };
    device.configure(&edge).unwrap();

    // 한 프레임만 받는 수집
    device.stop().unwrap();
    device.start(AcqMode::Single).unwrap();
    device.next_frame(Duration::from_secs(2)).unwrap();
    assert_eq!(
        device.next_frame(Duration::from_millis(100)),
        Err(DeviceError::NotStarted)
    );
}

#[test]
fn dev_06_a_dropped_connection_is_recovered_and_frames_continue() {
    let server = server(SimProbe::Linear12, 40.0);
    let mut device = connect(&server);
    let quieter = AcquisitionParams {
        gain_db: 30.0,
        ..AcquisitionParams::default()
    };
    device.configure(&quieter).unwrap();
    device.start(AcqMode::Continuous).unwrap();

    let mut seqs = Vec::new();
    for round in 1..=3u32 {
        // 서버가 프레임 다섯 개를 더 보내고 연결을 끊는다
        server
            .faults
            .disconnect_after_frames
            .store(5, Ordering::SeqCst);
        let lost = loop {
            match device.next_frame(Duration::from_secs(2)) {
                Ok(frame) => seqs.push(frame.seq()),
                Err(e) => break e,
            }
        };
        assert!(matches!(lost, DeviceError::Disconnected(_)), "{lost:?}");
        // 처음 두 번의 시도는 받자마자 끊긴다. 세 번째에 붙는다.
        server.faults.refuse_connections.store(2, Ordering::SeqCst);
        let attempt = device.recover(3, Duration::from_millis(20)).unwrap();
        assert_eq!(attempt, 3);
        assert_eq!(device.stats().reconnects, round);
        // 수집 조건과 수집 상태가 돌아와 프레임이 이어진다
        seqs.extend(take(&mut device, 3));
    }
    // 내보내는 프레임 번호는 다시 연결해도 이어진다
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    assert_eq!(seqs[0], 0);
    assert_eq!(device.stats().dropped_frames, 0);

    // 세 번 안에 붙지 못하면 오류로 끝난다
    server
        .faults
        .disconnect_after_frames
        .store(1, Ordering::SeqCst);
    while device.next_frame(Duration::from_secs(2)).is_ok() {}
    server.faults.refuse_connections.store(3, Ordering::SeqCst);
    assert!(matches!(
        device.recover(3, Duration::from_millis(20)),
        Err(DeviceError::Disconnected(_))
    ));
    // 그 뒤에 다시 해 보면 붙는다
    device.reconnect().unwrap();
    take(&mut device, 2);
}

#[test]
fn dev_06_corrupt_and_missing_packets_drop_the_frame_and_are_counted() {
    let server = server(SimProbe::Linear12, 40.0);
    let mut device = connect(&server);
    device.start(AcqMode::Continuous).unwrap();
    take(&mut device, 2);

    // CRC가 틀린 패킷 하나: 그 프레임을 버리고 다음 프레임부터 계속 받는다
    server.faults.corrupt_packets.store(1, Ordering::SeqCst);
    take(&mut device, 6);
    let stats = device.stats();
    assert_eq!(stats.rejected_messages, 1);
    assert_eq!(stats.dropped_frames, 1);

    // 송신 하나가 빠진 프레임
    server.faults.omit_packets.store(1, Ordering::SeqCst);
    take(&mut device, 6);
    let stats = device.stats();
    assert_eq!(stats.rejected_messages, 1);
    assert_eq!(stats.dropped_frames, 2);
    assert_eq!(stats.reconnects, 0);

    // 서버가 보낸 수 = 받은 수 + 버린 수 + 아직 오는 중인 것
    let received = 2 + 6 + 6;
    assert!(server.frames_sent() >= received + 2);
}

#[test]
fn dev_04_connecting_to_nothing_fails_without_hanging() {
    // 닫힌 포트
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let started = Instant::now();
    assert!(matches!(
        TcpDevice::connect(&format!("127.0.0.1:{port}")),
        Err(DeviceError::Disconnected(_))
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(matches!(
        TcpDevice::connect("주소가 아니다"),
        Err(DeviceError::Disconnected(_))
    ));
}
