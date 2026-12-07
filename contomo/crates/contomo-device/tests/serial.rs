//! 직렬 장치 연결(DEV-05). 이 개발 장비에는 가상 직렬 포트가 없어, 직렬 틀(COBS)을 쓰는
//! 장치 흉내 서버와 장치를 메모리 통로로 잇는다. 운영체제의 직렬 포트를 여는 부분
//! ([`SerialLink`])만 이 시험이 지나지 않는다.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::Ordering;
use std::time::Duration;

use contomo_device::{
    AcqMode, AcquisitionParams, Device, DeviceError, Framing, LinkDevice, SerialLink, ServerHandle,
    SimProbe, SimScene, memory_pair, serve_port,
};

fn serial_device(probe: SimProbe, rate_hz: f64) -> (ServerHandle, LinkDevice) {
    let (device_end, server_end) = memory_pair();
    let server = serve_port(Box::new(server_end), probe, SimScene::default(), rate_hz).unwrap();
    let device = LinkDevice::over(Box::new(device_end), Framing::Cobs).unwrap();
    (server, device)
}

#[test]
fn dev_05_a_single_pair_device_sends_frames_over_the_serial_framing() {
    let (server, mut device) = serial_device(SimProbe::SinglePair, 50.0);
    assert_eq!(device.info().geometry.pair_count(), 1);
    assert_eq!(device.address(), "memory");
    device.configure(&AcquisitionParams::default()).unwrap();
    device.start(AcqMode::Continuous).unwrap();

    let frames: Vec<_> = (0..20)
        .map(|_| device.next_frame(Duration::from_secs(2)).unwrap())
        .collect();
    assert!(frames.iter().all(|f| f.n_pairs() == 1));
    assert!(
        frames
            .iter()
            .all(|f| f.n_samples() == device.info().n_samples)
    );
    assert!(frames[0].samples().iter().any(|&s| s != 0));
    let seqs: Vec<u64> = frames.iter().map(|f| f.seq()).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");

    // 수집 중에 상태를 묻고 조건을 바꿔도 프레임을 잃지 않는다
    let health = device.health().unwrap();
    assert!(health.battery_percent.is_some());
    device
        .configure(&AcquisitionParams {
            gain_db: 20.0,
            ..AcquisitionParams::default()
        })
        .unwrap();
    for _ in 0..5 {
        device.next_frame(Duration::from_secs(2)).unwrap();
    }
    assert_eq!(device.stats().dropped_frames, 0);
    assert_eq!(device.stats().rejected_messages, 0);
    device.stop().unwrap();
    assert!(server.frames_sent() >= 25);
}

#[test]
fn dev_05_a_corrupt_serial_packet_costs_one_frame_and_the_stream_goes_on() {
    let (server, mut device) = serial_device(SimProbe::Linear12, 40.0);
    device.start(AcqMode::Continuous).unwrap();
    device.next_frame(Duration::from_secs(2)).unwrap();
    server.faults.corrupt_packets.store(1, Ordering::SeqCst);
    let mut seqs = Vec::new();
    for _ in 0..10 {
        seqs.push(device.next_frame(Duration::from_secs(2)).unwrap().seq());
    }
    let stats = device.stats();
    assert!(stats.rejected_messages >= 1, "{stats:?}");
    assert_eq!(stats.dropped_frames, 1, "{stats:?}");
    // 내보내는 번호는 잃은 프레임을 건너뛰지 않고 이어진다
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
}

#[test]
fn dev_05_a_serial_device_cannot_reconnect_a_memory_pipe_and_says_so() {
    let (server, mut device) = serial_device(SimProbe::SinglePair, 50.0);
    device.start(AcqMode::Continuous).unwrap();
    device.next_frame(Duration::from_secs(2)).unwrap();
    drop(server);
    // 서버 쪽 끝이 닫히면 끊김으로 알린다
    let lost = (0..50)
        .map(|_| device.next_frame(Duration::from_millis(200)))
        .find(|r| matches!(r, Err(DeviceError::Disconnected(_))));
    assert!(lost.is_some());
    assert!(matches!(
        device.reconnect(),
        Err(DeviceError::Disconnected(_))
    ));
}

#[test]
fn dev_05_opening_a_missing_serial_port_fails_quickly() {
    let missing = if cfg!(windows) {
        "COM250"
    } else {
        "/dev/ttyCONTOMO-없는-포트"
    };
    assert!(SerialLink::open(missing, 921_600).is_err());
    let started = std::time::Instant::now();
    assert!(matches!(
        LinkDevice::connect(missing),
        Err(DeviceError::Disconnected(_))
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
    // 목록을 읽어도 실패하지 않는다. 이 장비에서 몇 개가 나오는지는 장비마다 다르다.
    println!("직렬 포트 {:?}", SerialLink::ports());
}
