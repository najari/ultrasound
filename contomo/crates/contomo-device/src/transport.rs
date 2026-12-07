//! 장치와 바이트를 주고받는 통로(TCP, 직렬, 메모리)와 그 위의 메시지 틀.
//!
//! TCP는 길이를 앞에 붙인 틀을, 직렬은 COBS 틀을 쓴다(protocol.md 2절). 그 위의 요청과
//! 답, 파형 패킷은 같다.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use crate::protocol::{Decoder, Message, ProtocolError, SerialDecoder, encode, encode_serial};

/// 바이트를 주고받는 통로
pub trait Transport: Send {
    /// 온 바이트를 읽는다. `timeout`까지 아무것도 오지 않으면 `ErrorKind::TimedOut`이다.
    /// `Ok(0)`은 상대가 연결을 닫은 것이다.
    fn read_for(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize>;
    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()>;
}

impl Transport for TcpStream {
    fn read_for(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
        self.set_read_timeout(Some(timeout.max(Duration::from_millis(1))))?;
        match self.read(buf) {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                Err(std::io::Error::from(ErrorKind::TimedOut))
            }
            other => other,
        }
    }

    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.write_all(bytes)
    }
}

/// 직렬 포트(USB CDC 포함)
pub struct SerialLink(serial2::SerialPort);

/// 직렬 연결의 기본 속도. USB CDC는 이 값을 쓰지 않는다.
pub const DEFAULT_BAUD: u32 = 921_600;

impl SerialLink {
    /// `COM3`이나 `/dev/ttyACM0` 같은 포트를 연다.
    pub fn open(port: &str, baud: u32) -> std::io::Result<Self> {
        let mut port = serial2::SerialPort::open(port, baud)?;
        port.set_write_timeout(Duration::from_secs(3))?;
        Ok(Self(port))
    }

    /// 이 컴퓨터의 직렬 포트 목록
    pub fn ports() -> Vec<String> {
        serial2::SerialPort::available_ports()
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }
}

impl Transport for SerialLink {
    fn read_for(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
        self.0
            .set_read_timeout(timeout.max(Duration::from_millis(1)))?;
        match self.0.read(buf) {
            // 직렬에는 닫힘이 없다. 0바이트는 기다린 시간이 지난 것이다.
            Ok(0) => Err(std::io::Error::from(ErrorKind::TimedOut)),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                Err(std::io::Error::from(ErrorKind::TimedOut))
            }
            other => other,
        }
    }

    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.write_all(bytes)
    }
}

/// 메모리 안의 통로 한 끝. [`memory_pair`]로 두 끝을 만든다. 가상 직렬 포트가 없는
/// 장비에서 직렬 틀을 시험하는 데 쓴다.
pub struct MemoryPort {
    rx: Receiver<Vec<u8>>,
    tx: Sender<Vec<u8>>,
    pending: Vec<u8>,
}

/// 서로 이어진 메모리 통로의 두 끝
pub fn memory_pair() -> (MemoryPort, MemoryPort) {
    let (a_tx, b_rx) = channel();
    let (b_tx, a_rx) = channel();
    (
        MemoryPort {
            rx: a_rx,
            tx: a_tx,
            pending: Vec::new(),
        },
        MemoryPort {
            rx: b_rx,
            tx: b_tx,
            pending: Vec::new(),
        },
    )
}

impl Transport for MemoryPort {
    fn read_for(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
        if self.pending.is_empty() {
            match self.rx.recv_timeout(timeout) {
                Ok(bytes) => self.pending = bytes,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(std::io::Error::from(ErrorKind::TimedOut));
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
            }
        }
        let n = buf.len().min(self.pending.len());
        buf[..n].copy_from_slice(&self.pending[..n]);
        self.pending.drain(..n);
        Ok(n)
    }

    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.tx
            .send(bytes.to_vec())
            .map_err(|_| std::io::Error::from(ErrorKind::BrokenPipe))
    }
}

/// 메시지 틀
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    /// 길이 + 내용 + CRC(TCP)
    Length,
    /// COBS(내용 + CRC) + 0x00(직렬)
    Cobs,
}

/// 틀에 맞는 복호기
pub(crate) enum Unframer {
    Length(Decoder),
    Cobs(SerialDecoder),
}

impl Unframer {
    pub(crate) fn new(framing: Framing) -> Self {
        match framing {
            Framing::Length => Self::Length(Decoder::default()),
            Framing::Cobs => Self::Cobs(SerialDecoder::default()),
        }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        match self {
            Self::Length(d) => d.push(bytes),
            Self::Cobs(d) => d.push(bytes),
        }
    }

    pub(crate) fn next_message(&mut self) -> Result<Option<Message>, ProtocolError> {
        match self {
            Self::Length(d) => d.next_message(),
            Self::Cobs(d) => d.next_message(),
        }
    }

    pub(crate) fn rejected(&self) -> u64 {
        match self {
            Self::Length(d) => d.rejected(),
            Self::Cobs(d) => d.rejected(),
        }
    }
}

/// 메시지를 틀에 맞춰 바이트로 만든다.
pub(crate) fn frame(framing: Framing, message: &Message) -> Result<Vec<u8>, ProtocolError> {
    match framing {
        Framing::Length => encode(message),
        Framing::Cobs => encode_serial(message),
    }
}
