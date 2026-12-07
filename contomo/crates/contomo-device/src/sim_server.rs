//! 장치 흉내 서버(CLI-02). 시뮬레이터의 프레임을 프로토콜대로 내보낸다.
//!
//! TCP로는 한 번에 한 연결만 받는다([`SimServer`]). 직렬 포트나 메모리 통로 하나에서도
//! 돌린다([`serve_port`]). 시험에서 장애를 넣을 수 있다([`Faults`]).

use std::io::ErrorKind;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::protocol::{
    Message, NackCode, ProtocolError, Reply, Request, WireHealth, WireInfo, split_frame,
};
use crate::transport::{Framing, Transport, Unframer, frame};
use crate::{AcquisitionParams, Device, DeviceError, SimDevice, SimProbe, SimScene};

/// 넣을 장애. 값은 남은 횟수이고 쓸 때마다 하나씩 준다.
#[derive(Debug, Default)]
pub struct Faults {
    /// 프레임을 이만큼 보낸 뒤 연결을 끊는다. 0이면 끊지 않는다.
    pub disconnect_after_frames: AtomicU64,
    /// 다음 파형 패킷 몇 개의 비트 하나를 뒤집는다.
    pub corrupt_packets: AtomicU64,
    /// 다음 파형 패킷 몇 개를 보내지 않는다.
    pub omit_packets: AtomicU64,
    /// 다음 연결 몇 번을 받자마자 끊는다.
    pub refuse_connections: AtomicU64,
}

/// 남은 횟수가 있으면 하나 줄이고 참을 돌려준다.
fn take(counter: &AtomicU64) -> bool {
    counter
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
        .is_ok()
}

/// 횟수를 하나 줄여 0이 되면 참을 돌려준다.
fn countdown(counter: &AtomicU64) -> bool {
    counter.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)) == Ok(1)
}

/// 흉내 장치 하나. 통로 하나 위에서 요청에 답하고 프레임을 보낸다.
struct Runner {
    device: SimDevice,
    rate_hz: f64,
    faults: Arc<Faults>,
    stop: Arc<AtomicBool>,
    sent: Arc<AtomicU64>,
}

fn check_rate(rate_hz: f64) -> std::io::Result<()> {
    if rate_hz.is_finite() && rate_hz > 0.0 {
        Ok(())
    } else {
        Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!("프레임 속도 {rate_hz}는 쓸 수 없다"),
        ))
    }
}

impl Runner {
    fn new(probe: SimProbe, scene: SimScene, rate_hz: f64) -> std::io::Result<Self> {
        check_rate(rate_hz)?;
        Ok(Self {
            device: SimDevice::new(probe, scene),
            rate_hz,
            faults: Arc::new(Faults::default()),
            stop: Arc::new(AtomicBool::new(false)),
            sent: Arc::new(AtomicU64::new(0)),
        })
    }

    fn reply(&mut self, request: &Request, streaming: &mut Option<bool>) -> Reply {
        match request {
            Request::GetInfo => Reply::Info(WireInfo::from(self.device.info())),
            Request::SetParams(params) => {
                match self.device.configure(&AcquisitionParams::from(params)) {
                    Ok(()) => Reply::Ack,
                    Err(DeviceError::OutOfRange(_)) => Reply::Nack(NackCode::OutOfRange),
                    Err(_) => Reply::Nack(NackCode::Hardware),
                }
            }
            Request::Start { continuous } => {
                *streaming = Some(*continuous);
                Reply::Ack
            }
            Request::Stop => {
                *streaming = None;
                Reply::Ack
            }
            Request::GetHealth => match self.device.health() {
                Ok(health) => Reply::Health(WireHealth::from(health)),
                Err(_) => Reply::Nack(NackCode::Hardware),
            },
            Request::SelfTest => Reply::SelfTest { passed: true },
        }
    }

    /// 연결 하나를 끝까지 돌본다. 상대가 닫거나 멈추라고 할 때까지다.
    fn session(&mut self, port: &mut dyn Transport, framing: Framing) -> std::io::Result<()> {
        let geometry = self.device.info().geometry.clone();
        let period = Duration::from_secs_f64(1.0 / self.rate_hz);
        let opened = Instant::now();
        let mut decoder = Unframer::new(framing);
        let mut buffer = vec![0u8; 4096];
        // 수집 중이면 Some. 값은 연속 수집인지다.
        let mut streaming: Option<bool> = None;
        let mut seq = 0u32;
        let mut due = Instant::now();

        while !self.stop.load(Ordering::SeqCst) {
            let wait = match streaming {
                Some(_) => due
                    .saturating_duration_since(Instant::now())
                    .clamp(Duration::from_millis(1), Duration::from_millis(20)),
                None => Duration::from_millis(50),
            };
            match port.read_for(&mut buffer, wait) {
                Ok(0) => return Ok(()),
                Ok(n) => decoder.push(&buffer[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e),
            }
            loop {
                match decoder.next_message() {
                    Ok(Some(Message::Request(request))) => {
                        let was_streaming = streaming.is_some();
                        let reply = self.reply(&request, &mut streaming);
                        if streaming.is_some() && !was_streaming {
                            seq = 0;
                            due = Instant::now();
                        }
                        let bytes = frame(framing, &Message::Reply(reply))
                            .map_err(std::io::Error::other)?;
                        port.send(&bytes)?;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(ProtocolError::BadLength(_)) if framing == Framing::Length => {
                        return Ok(());
                    }
                    Err(_) => {}
                }
            }

            let Some(continuous) = streaming else {
                continue;
            };
            if Instant::now() < due {
                continue;
            }
            let synthesized = self.device.synthesize().map_err(std::io::Error::other)?;
            let timestamp_us = opened.elapsed().as_micros() as u64;
            for mut packet in split_frame(&synthesized, &geometry, timestamp_us) {
                packet.frame_seq = seq;
                if take(&self.faults.omit_packets) {
                    continue;
                }
                let mut bytes =
                    frame(framing, &Message::Wave(packet)).map_err(std::io::Error::other)?;
                if take(&self.faults.corrupt_packets) {
                    // 직렬 틀의 끝(0x00)은 건드리지 않는다
                    let middle = 4 + (bytes.len() - 5) / 2;
                    bytes[middle] ^= 0x10;
                }
                port.send(&bytes)?;
            }
            seq = seq.wrapping_add(1);
            self.sent.fetch_add(1, Ordering::SeqCst);
            if countdown(&self.faults.disconnect_after_frames) {
                return Ok(());
            }
            if !continuous {
                streaming = None;
            }
            // 밀렸으면 따라잡으려 하지 않고 지금부터 다시 센다
            due += period;
            if Instant::now() > due + period {
                due = Instant::now();
            }
        }
        Ok(())
    }
}

pub struct SimServer {
    listener: TcpListener,
    runner: Runner,
}

/// 따로 띄운 서버. 버리면 서버가 멈춘다.
pub struct ServerHandle {
    /// TCP 서버의 주소. 직렬 포트나 메모리 통로에서 돌면 `None`이다.
    pub addr: Option<SocketAddr>,
    pub faults: Arc<Faults>,
    stop: Arc<AtomicBool>,
    sent: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl ServerHandle {
    /// 지금까지 보낸 프레임의 수
    pub fn frames_sent(&self) -> u64 {
        self.sent.load(Ordering::SeqCst)
    }

    /// TCP 서버의 주소. TCP 서버가 아니면 빈 문자열이다.
    pub fn address(&self) -> String {
        self.addr.map(|a| a.to_string()).unwrap_or_default()
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// 직렬 포트나 메모리 통로 하나에서 흉내 장치를 돌린다(DEV-05). 직렬 틀(COBS)을 쓴다.
/// 상대가 통로를 닫거나 핸들을 버리면 멈춘다.
pub fn serve_port(
    mut port: Box<dyn Transport>,
    probe: SimProbe,
    scene: SimScene,
    rate_hz: f64,
) -> std::io::Result<ServerHandle> {
    let mut runner = Runner::new(probe, scene, rate_hz)?;
    let (faults, stop, sent) = (
        Arc::clone(&runner.faults),
        Arc::clone(&runner.stop),
        Arc::clone(&runner.sent),
    );
    let thread = std::thread::Builder::new()
        .name("contomo-sim-port".to_owned())
        .spawn(move || {
            while !runner.stop.load(Ordering::SeqCst) {
                // 상대가 닫으면 끝낸다. 읽기나 쓰기가 실패하면 잠시 쉬고 다시 읽는다.
                match runner.session(port.as_mut(), Framing::Cobs) {
                    Ok(()) => return,
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        })?;
    Ok(ServerHandle {
        addr: None,
        faults,
        stop,
        sent,
        thread: Some(thread),
    })
}

impl SimServer {
    /// `addr`에서 연결을 기다린다. 포트를 0으로 주면 빈 포트를 고른다.
    pub fn bind(
        addr: &str,
        probe: SimProbe,
        scene: SimScene,
        rate_hz: f64,
    ) -> std::io::Result<Self> {
        let runner = Runner::new(probe, scene, rate_hz)?;
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener, runner })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn faults(&self) -> Arc<Faults> {
        Arc::clone(&self.runner.faults)
    }

    /// 스레드를 띄워 서버를 돌린다.
    pub fn spawn(self) -> std::io::Result<ServerHandle> {
        let addr = self.local_addr()?;
        let runner = &self.runner;
        let (faults, stop, sent) = (
            Arc::clone(&runner.faults),
            Arc::clone(&runner.stop),
            Arc::clone(&runner.sent),
        );
        let thread = std::thread::Builder::new()
            .name("contomo-sim-server".to_owned())
            .spawn(move || self.serve())?;
        Ok(ServerHandle {
            addr: Some(addr),
            faults,
            stop,
            sent,
            thread: Some(thread),
        })
    }

    /// 멈추라고 할 때까지 연결을 받는다. 연결 하나가 끝나면 다음 연결을 기다린다.
    pub fn serve(mut self) {
        while !self.runner.stop.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if take(&self.runner.faults.refuse_connections) {
                        continue;
                    }
                    // 연결이 끊긴 것은 서버의 오류가 아니다. 다음 연결을 기다린다.
                    let _ = self.session(stream);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    fn session(&mut self, mut stream: TcpStream) -> std::io::Result<()> {
        // 기다리지 않는 소켓에서 받은 연결은 그 성질을 물려받을 수 있다
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        self.runner.session(&mut stream, Framing::Length)
    }
}
