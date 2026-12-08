//! 프로토콜로 연결한 장치: TCP(DEV-04)와 직렬(DEV-05), 연결 복구(DEV-06).

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use contomo_core::RawFrame;
// 두 언어 문장. 이 모듈의 `Message`는 프로토콜 메시지다.
use contomo_core::Message as Text;

use crate::protocol::{
    FrameAssembler, Message, NackCode, ProtocolError, Reply, Request, WavePacket, WireParams,
};
use crate::transport::{DEFAULT_BAUD, Framing, SerialLink, Transport, Unframer, frame};
use crate::{AcqMode, AcquisitionParams, Device, DeviceError, DeviceInfo, Health};

/// 연결을 맺을 때 기다리는 시간
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// 요청의 답을 기다리는 시간
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// 연결의 통계(DEV-06)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkStats {
    /// 빠진 프레임. 프레임 번호가 건너뛴 만큼 센다.
    pub dropped_frames: u64,
    /// CRC가 틀렸거나 해석하지 못해 버린 메시지
    pub rejected_messages: u64,
    /// 다시 연결한 횟수
    pub reconnects: u32,
}

fn disconnected(e: std::io::Error) -> DeviceError {
    DeviceError::Disconnected(Text::of(&e))
}

/// 장치가 있는 곳
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// `주소:포트`
    Tcp(String),
    /// 직렬 포트(`COM3`, `/dev/ttyACM0`)와 속도
    Serial { port: String, baud: u32 },
}

impl Endpoint {
    /// 화면이나 명령줄에 적은 주소를 읽는다.
    ///
    /// `COM3`, `/dev/ttyACM0`, `serial:이름`은 직렬 포트다. 뒤에 `@속도`를 붙일 수 있다
    /// (`COM3@115200`). 나머지는 TCP 주소로 본다.
    pub fn parse(address: &str) -> Self {
        let address = address.trim();
        let serial = |text: &str| {
            let (port, baud) = match text.rsplit_once('@') {
                Some((port, baud)) => match baud.trim().parse() {
                    Ok(baud) => (port, baud),
                    Err(_) => (text, DEFAULT_BAUD),
                },
                None => (text, DEFAULT_BAUD),
            };
            Self::Serial {
                port: port.trim().to_owned(),
                baud,
            }
        };
        if let Some(rest) = address.strip_prefix("serial:") {
            return serial(rest);
        }
        let upper = address.to_ascii_uppercase();
        let com = upper
            .strip_prefix("COM")
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        if com || address.starts_with("/dev/") || address.starts_with(r"\\.\") {
            return serial(address);
        }
        Self::Tcp(address.to_owned())
    }

    fn open(&self) -> Result<Link, DeviceError> {
        match self {
            Self::Tcp(addr) => {
                let mut last = DeviceError::Disconnected(Text::new(
                    format!("주소 {addr}를 찾지 못했다"),
                    format!("could not find the address {addr}"),
                ));
                for target in addr.to_socket_addrs().map_err(disconnected)? {
                    match TcpStream::connect_timeout(&target, CONNECT_TIMEOUT) {
                        Ok(stream) => {
                            stream.set_nodelay(true).map_err(disconnected)?;
                            stream
                                .set_write_timeout(Some(REPLY_TIMEOUT))
                                .map_err(disconnected)?;
                            return Ok(Link::new(Box::new(stream), Framing::Length));
                        }
                        Err(e) => last = disconnected(e),
                    }
                }
                Err(last)
            }
            Self::Serial { port, baud } => {
                let opened = SerialLink::open(port, *baud)
                    .map_err(|e| DeviceError::Disconnected(Text::prefixed(port, &Text::of(&e))))?;
                let mut link = Link::new(Box::new(opened), Framing::Cobs);
                // 받는 쪽 버퍼에 남은 반쪽 메시지를 끊는다(protocol.md 2절)
                link.transport.send(&[0]).map_err(disconnected)?;
                Ok(link)
            }
        }
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tcp(addr) => f.write_str(addr),
            Self::Serial { port, baud } => write!(f, "{port}@{baud}"),
        }
    }
}

/// 통로 하나와 그 위의 메시지 복호기
struct Link {
    transport: Box<dyn Transport>,
    framing: Framing,
    decoder: Unframer,
    buffer: Vec<u8>,
}

impl Link {
    fn new(transport: Box<dyn Transport>, framing: Framing) -> Self {
        Self {
            transport,
            framing,
            decoder: Unframer::new(framing),
            buffer: vec![0; 256 * 1024],
        }
    }

    fn send(&mut self, request: &Request) -> Result<(), DeviceError> {
        let bytes = frame(self.framing, &Message::Request(request.clone()))
            .map_err(|e| DeviceError::Protocol(Text::of(&e)))?;
        self.transport.send(&bytes).map_err(disconnected)
    }

    /// 메시지 하나를 기다린다. 그때까지 오지 않으면 `Ok(None)`이다.
    ///
    /// CRC가 틀렸거나 해석하지 못한 메시지는 버리고 다음 것을 읽는다. 버린 횟수는
    /// 복호기가 센다.
    fn receive(&mut self, deadline: Instant) -> Result<Option<Message>, DeviceError> {
        loop {
            match self.decoder.next_message() {
                Ok(Some(message)) => return Ok(Some(message)),
                Ok(None) => {}
                // TCP에서 길이가 깨지면 메시지의 경계를 다시 찾을 수 없다. 직렬은 다음
                // 0x00부터 다시 읽는다.
                Err(e @ ProtocolError::BadLength(_)) if self.framing == Framing::Length => {
                    return Err(DeviceError::Disconnected(Text::of(&e)));
                }
                Err(_) => continue,
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            match self.transport.read_for(&mut self.buffer, remaining) {
                Ok(0) => {
                    return Err(DeviceError::Disconnected(Text::new(
                        "장치가 연결을 닫았다",
                        "the device closed the connection",
                    )));
                }
                Ok(n) => self.decoder.push(&self.buffer[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Ok(None);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(disconnected(e)),
            }
        }
    }
}

/// 프로토콜(`protocol` 모듈)대로 TCP나 직렬로 연결한 장치
pub struct LinkDevice {
    /// 다시 연결할 곳. 메모리 통로로 만든 장치에는 없다.
    endpoint: Option<Endpoint>,
    link: Link,
    info: DeviceInfo,
    assembler: FrameAssembler,
    /// 답을 기다리는 동안 다 모인 프레임
    ready: VecDeque<RawFrame>,
    params: Option<AcquisitionParams>,
    mode: Option<AcqMode>,
    /// 이 연결에서 다음에 올 프레임 번호
    expected: u64,
    /// 다음에 내보낼 프레임 번호. 다시 연결해도 이어진다.
    next_seq: u64,
    stats: LinkStats,
    /// 앞선 연결들과 조립기가 버린 메시지의 수
    rejected_before: u64,
}

impl LinkDevice {
    /// 주소([`Endpoint::parse`])로 연결하고 장치 정보를 받는다. 프로토콜의 주 버전이
    /// 다르면 거부한다.
    pub fn connect(address: &str) -> Result<Self, DeviceError> {
        Self::open(Endpoint::parse(address))
    }

    pub fn open(endpoint: Endpoint) -> Result<Self, DeviceError> {
        let link = endpoint.open()?;
        Self::start_on(link, Some(endpoint))
    }

    /// 이미 연 통로 위에서 장치를 쓴다. 끊기면 다시 연결하지 못한다.
    pub fn over(transport: Box<dyn Transport>, framing: Framing) -> Result<Self, DeviceError> {
        Self::start_on(Link::new(transport, framing), None)
    }

    fn start_on(mut link: Link, endpoint: Option<Endpoint>) -> Result<Self, DeviceError> {
        let info = Self::ask_info(&mut link)?;
        let assembler = FrameAssembler::new(&info.geometry, info.n_samples, info.sample_rate);
        Ok(Self {
            endpoint,
            link,
            info,
            assembler,
            ready: VecDeque::new(),
            params: None,
            mode: None,
            expected: 0,
            next_seq: 0,
            stats: LinkStats::default(),
            rejected_before: 0,
        })
    }

    fn ask_info(link: &mut Link) -> Result<DeviceInfo, DeviceError> {
        link.send(&Request::GetInfo)?;
        let deadline = Instant::now() + REPLY_TIMEOUT;
        loop {
            match link.receive(deadline)? {
                Some(Message::Reply(Reply::Info(info))) => {
                    return info
                        .into_device_info()
                        .map_err(|e| DeviceError::Protocol(Text::of(&e)));
                }
                Some(_) => {}
                None => return Err(DeviceError::Timeout),
            }
        }
    }

    /// 연결한 곳. 메모리 통로면 "memory"다.
    pub fn address(&self) -> String {
        self.endpoint
            .as_ref()
            .map_or_else(|| "memory".to_owned(), ToString::to_string)
    }

    pub fn endpoint(&self) -> Option<&Endpoint> {
        self.endpoint.as_ref()
    }

    pub fn stats(&self) -> LinkStats {
        LinkStats {
            rejected_messages: self.rejected_before + self.link.decoder.rejected(),
            ..self.stats
        }
    }

    /// 파형 패킷 하나를 조립기에 넣고, 프레임이 다 모이면 줄에 세운다.
    fn on_wave(&mut self, packet: &WavePacket) {
        match self.assembler.push(packet) {
            Ok(Some(frame)) => {
                let seq = frame.seq();
                if seq > self.expected {
                    self.stats.dropped_frames += seq - self.expected;
                }
                self.expected = seq + 1;
                self.ready.push_back(frame.with_seq(self.next_seq));
                self.next_seq += 1;
            }
            Ok(None) => {}
            Err(_) => self.rejected_before += 1,
        }
    }

    /// 요청을 보내고 답을 기다린다. 그사이에 온 파형은 프레임으로 모아 둔다.
    fn request(&mut self, request: &Request) -> Result<Reply, DeviceError> {
        self.link.send(request)?;
        let deadline = Instant::now() + REPLY_TIMEOUT;
        loop {
            match self.link.receive(deadline)? {
                Some(Message::Reply(reply)) => return Ok(reply),
                Some(Message::Wave(packet)) => self.on_wave(&packet),
                Some(Message::Request(_)) => {}
                None => return Err(DeviceError::Timeout),
            }
        }
    }

    fn expect_ack(&mut self, request: &Request) -> Result<(), DeviceError> {
        match self.request(request)? {
            Reply::Ack => Ok(()),
            Reply::Nack(NackCode::OutOfRange) => Err(DeviceError::OutOfRange("수집 조건")),
            Reply::Nack(NackCode::Busy) => Err(DeviceError::Refused("수집 중에는 할 수 없다")),
            Reply::Nack(NackCode::Hardware) => Err(DeviceError::Refused("하드웨어 오류")),
            Reply::Nack(NackCode::Unsupported) => Err(DeviceError::Refused("모르는 요청")),
            other => Err(DeviceError::Protocol(Text::new(
                format!("Ack를 기다렸는데 {other:?}가 왔다"),
                format!("expected Ack but received {other:?}"),
            ))),
        }
    }

    /// 같은 곳으로 다시 연결하고 수집 조건과 수집 상태를 되돌린다.
    ///
    /// 다시 연결한 장치의 배열 기하나 표본 수가 앞의 것과 다르면 거부한다.
    pub fn reconnect(&mut self) -> Result<(), DeviceError> {
        let Some(endpoint) = &self.endpoint else {
            return Err(DeviceError::Disconnected(Text::new(
                "다시 연결할 곳을 모른다",
                "there is no address to reconnect to",
            )));
        };
        let mut link = endpoint.open()?;
        let info = Self::ask_info(&mut link)?;
        if info.geometry != self.info.geometry || info.n_samples != self.info.n_samples {
            return Err(DeviceError::Protocol(Text::new(
                "다시 연결한 장치가 앞의 장치와 다르다",
                "the reconnected device differs from the previous one",
            )));
        }
        self.rejected_before += self.link.decoder.rejected();
        self.link = link;
        self.assembler.reset();
        self.expected = 0;
        if let Some(params) = self.params {
            self.expect_ack(&Request::SetParams(WireParams::from(&params)))?;
        }
        if let Some(mode) = self.mode {
            self.expect_ack(&Request::Start {
                continuous: mode == AcqMode::Continuous,
            })?;
        }
        self.stats.reconnects += 1;
        Ok(())
    }

    /// `attempts`번까지 다시 연결해 본다. 성공하면 몇 번째에 됐는지 돌려준다(DEV-06).
    pub fn recover(&mut self, attempts: u32, wait: Duration) -> Result<u32, DeviceError> {
        let mut last = DeviceError::Disconnected(Text::new(
            "다시 연결하지 않았다",
            "no reconnection was attempted",
        ));
        for attempt in 1..=attempts {
            std::thread::sleep(wait);
            match self.reconnect() {
                Ok(()) => return Ok(attempt),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

impl Device for LinkDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn configure(&mut self, params: &AcquisitionParams) -> Result<(), DeviceError> {
        self.info.limits.check(params)?;
        self.expect_ack(&Request::SetParams(WireParams::from(params)))?;
        self.params = Some(*params);
        Ok(())
    }

    fn start(&mut self, mode: AcqMode) -> Result<(), DeviceError> {
        self.ready.clear();
        self.assembler.reset();
        self.expected = 0;
        self.expect_ack(&Request::Start {
            continuous: mode == AcqMode::Continuous,
        })?;
        self.mode = Some(mode);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.mode = None;
        self.expect_ack(&Request::Stop)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<RawFrame, DeviceError> {
        if self.mode.is_none() {
            return Err(DeviceError::NotStarted);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(frame) = self.ready.pop_front() {
                if self.mode == Some(AcqMode::Single) {
                    self.mode = None;
                }
                return Ok(frame);
            }
            match self.link.receive(deadline)? {
                Some(Message::Wave(packet)) => self.on_wave(&packet),
                Some(_) => {}
                None => return Err(DeviceError::Timeout),
            }
        }
    }

    fn health(&mut self) -> Result<Health, DeviceError> {
        match self.request(&Request::GetHealth)? {
            Reply::Health(health) => Ok(health.into()),
            other => Err(DeviceError::Protocol(Text::new(
                format!("Health를 기다렸는데 {other:?}가 왔다"),
                format!("expected Health but received {other:?}"),
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_05_serial_and_tcp_addresses_are_told_apart() {
        let serial = |port: &str, baud| Endpoint::Serial {
            port: port.to_owned(),
            baud,
        };
        assert_eq!(Endpoint::parse("COM3"), serial("COM3", DEFAULT_BAUD));
        assert_eq!(Endpoint::parse(" com12@115200 "), serial("com12", 115_200));
        assert_eq!(
            Endpoint::parse("/dev/ttyACM0"),
            serial("/dev/ttyACM0", DEFAULT_BAUD)
        );
        assert_eq!(
            Endpoint::parse("serial:ttyUSB0@9600"),
            serial("ttyUSB0", 9600)
        );
        assert_eq!(
            Endpoint::parse("192.168.0.10:7342"),
            Endpoint::Tcp("192.168.0.10:7342".to_owned())
        );
        assert_eq!(
            Endpoint::parse("computer:7342"),
            Endpoint::Tcp("computer:7342".to_owned())
        );
        assert_eq!(serial("COM3", 921_600).to_string(), "COM3@921600");
    }
}
