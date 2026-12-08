//! 장치 통신 프로토콜의 부호화와 복호화(DEV-03, 설계 문서 4.4절).
//!
//! 명세는 `docs/protocol.md`다. 펌웨어 담당과 합의한 것이 아니라 PC 쪽과 장치 흉내
//! 서버(CLI-02)가 함께 쓰는 초안이다.
//!
//! TCP에서 메시지 하나는 `길이(4바이트) | 내용 | CRC-32(4바이트)`다. 길이는 내용과 CRC를
//! 합친 바이트 수이고, CRC는 내용에 건다. 내용의 첫 네 바이트가 종류를 가린다.
//!
//! - `CTCM`: 제어 메시지. 다음 한 바이트가 요청(0)인지 응답(1)인지를 가리고, 나머지는
//!   serde 자료형을 postcard로 직렬화한 것이다.
//! - `CTWF`: 파형 패킷. 송신 한 번에 모든 수신 채널이 받은 파형이다.

// 두 언어 문장. 이 모듈의 `Message`는 프로토콜 메시지다.
use contomo_core::Message as Text;
use contomo_core::{
    Element, Explain, Hertz, Meters, Pair, PairSet, Position, ProbeGeometry, RawFrame, Seconds,
    WaveMode,
};
use serde::{Deserialize, Serialize};

use crate::{AcquisitionLimits, AcquisitionParams, DeviceInfo, Health};

/// 이 구현이 쓰는 프로토콜 버전
pub const PROTOCOL_VERSION: Version = Version { major: 1, minor: 0 };
/// 파형 패킷의 형식 버전
pub const WAVE_VERSION: u16 = 1;
const MAGIC_CONTROL: [u8; 4] = *b"CTCM";
const MAGIC_WAVE: [u8; 4] = *b"CTWF";
/// 파형 패킷 머리말의 길이. 식별 4바이트를 포함한다.
const WAVE_HEADER: usize = 38;
/// 메시지 하나의 최대 길이. 이보다 긴 길이 접두는 깨진 것으로 본다.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ProtocolError {
    #[error("메시지의 CRC가 맞지 않는다")]
    BadCrc,
    #[error("메시지의 종류를 알 수 없다")]
    BadMagic,
    #[error("메시지 길이 {0}바이트는 받을 수 없다")]
    BadLength(usize),
    #[error("메시지의 내용을 해석하지 못했다: {0}")]
    Malformed(Text),
    #[error(
        "장치의 프로토콜 주 버전 {found}이 이 프로그램의 {supported}와 다르다. 펌웨어를 갱신해야 한다"
    )]
    VersionMismatch { found: u16, supported: u16 },
    #[error("파형 패킷이 배열 기하와 맞지 않는다: {0}")]
    UnexpectedPacket(Text),
}

impl Explain for ProtocolError {
    fn english(&self) -> String {
        match self {
            Self::BadCrc => "The message CRC does not match.".to_string(),
            Self::BadMagic => "The message type is unknown.".to_string(),
            Self::BadLength(length) => {
                format!("A message length of {length} bytes cannot be accepted.")
            }
            Self::Malformed(reason) => {
                format!("Could not interpret the message content: {}", reason.en)
            }
            Self::VersionMismatch { found, supported } => format!(
                "The device's major protocol version {found} differs from this program's {supported}. Update the firmware."
            ),
            Self::UnexpectedPacket(reason) => format!(
                "The waveform packet does not match the array geometry: {}",
                reason.en
            ),
        }
    }
}

/// postcard가 만든 오류. 그 문장을 두 언어에 그대로 쓴다.
fn malformed(e: postcard::Error) -> ProtocolError {
    ProtocolError::Malformed(Text::same(e.to_string()))
}

/// PC가 장치에 보내는 요청
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Request {
    GetInfo,
    SetParams(WireParams),
    Start { continuous: bool },
    Stop,
    GetHealth,
    SelfTest,
}

/// 장치의 응답
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Reply {
    Info(WireInfo),
    Ack,
    Nack(NackCode),
    Health(WireHealth),
    SelfTest { passed: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NackCode {
    /// 범위를 벗어난 값
    OutOfRange,
    /// 수집 중에는 할 수 없다
    Busy,
    /// 하드웨어 오류
    Hardware,
    /// 모르는 요청
    Unsupported,
}

/// 수집 조건의 전송 형식
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireParams {
    pub frequency_hz: f64,
    pub half_cycles: f32,
    pub gain_db: f32,
    pub tgc_slope_db_per_us: f32,
    pub tgc_delay_s: f64,
    pub averages: u16,
    pub depth_range_m: f64,
}

impl From<&AcquisitionParams> for WireParams {
    fn from(p: &AcquisitionParams) -> Self {
        Self {
            frequency_hz: p.frequency.value(),
            half_cycles: p.half_cycles,
            gain_db: p.gain_db,
            tgc_slope_db_per_us: p.tgc_slope_db_per_us,
            tgc_delay_s: p.tgc_delay.value(),
            averages: p.averages,
            depth_range_m: p.depth_range.value(),
        }
    }
}

impl From<&WireParams> for AcquisitionParams {
    fn from(p: &WireParams) -> Self {
        Self {
            frequency: Hertz::new(p.frequency_hz),
            half_cycles: p.half_cycles,
            gain_db: p.gain_db,
            tgc_slope_db_per_us: p.tgc_slope_db_per_us,
            tgc_delay: Seconds::new(p.tgc_delay_s),
            averages: p.averages,
            depth_range: Meters::new(p.depth_range_m),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WirePairs {
    FullMatrix,
    UpperTriangle,
    Fixed(Vec<[u16; 2]>),
}

/// 장치 정보의 전송 형식
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireInfo {
    pub protocol: Version,
    pub model: String,
    pub firmware: String,
    pub sample_rate_hz: u32,
    pub n_samples: u32,
    /// 0이면 횡파, 1이면 종파
    pub wave: u8,
    pub nominal_freq_hz: f64,
    pub elements_m: Vec<[f64; 3]>,
    pub pairs: WirePairs,
    /// 수집 조건의 아래 끝과 위 끝
    pub limits: (WireParams, WireParams),
}

impl From<&DeviceInfo> for WireInfo {
    fn from(info: &DeviceInfo) -> Self {
        let g = &info.geometry;
        let l = &info.limits;
        let limit = |low: bool| {
            let pick = |a: f64, b: f64| if low { a } else { b };
            WireParams {
                frequency_hz: pick(l.frequency.0.value(), l.frequency.1.value()),
                half_cycles: if low {
                    l.half_cycles.0
                } else {
                    l.half_cycles.1
                },
                gain_db: if low { l.gain_db.0 } else { l.gain_db.1 },
                tgc_slope_db_per_us: if low {
                    l.tgc_slope_db_per_us.0
                } else {
                    l.tgc_slope_db_per_us.1
                },
                tgc_delay_s: pick(l.tgc_delay.0.value(), l.tgc_delay.1.value()),
                averages: if low { l.averages.0 } else { l.averages.1 },
                depth_range_m: pick(l.depth_range.0.value(), l.depth_range.1.value()),
            }
        };
        Self {
            protocol: PROTOCOL_VERSION,
            model: info.model.clone(),
            firmware: info.firmware.clone(),
            sample_rate_hz: info.sample_rate.value() as u32,
            n_samples: info.n_samples,
            wave: u8::from(g.wave() == WaveMode::Longitudinal),
            nominal_freq_hz: g.nominal_freq().value(),
            elements_m: g
                .elements()
                .iter()
                .map(|e| {
                    [
                        e.position.x.value(),
                        e.position.y.value(),
                        e.position.z.value(),
                    ]
                })
                .collect(),
            pairs: match g.pair_set() {
                PairSet::FullMatrix => WirePairs::FullMatrix,
                PairSet::UpperTriangle => WirePairs::UpperTriangle,
                PairSet::Fixed(list) => {
                    WirePairs::Fixed(list.iter().map(|p| [p.tx, p.rx]).collect())
                }
            },
            limits: (limit(true), limit(false)),
        }
    }
}

impl WireInfo {
    /// 받은 정보를 장치 정보로 바꾼다. 주 버전이 다르면 연결을 거부한다.
    pub fn into_device_info(self) -> Result<DeviceInfo, ProtocolError> {
        if self.protocol.major != PROTOCOL_VERSION.major {
            return Err(ProtocolError::VersionMismatch {
                found: self.protocol.major,
                supported: PROTOCOL_VERSION.major,
            });
        }
        let elements = self
            .elements_m
            .iter()
            .map(|&[x, y, z]| Element {
                position: Position {
                    x: Meters::new(x),
                    y: Meters::new(y),
                    z: Meters::new(z),
                },
            })
            .collect();
        let pairs = match self.pairs {
            WirePairs::FullMatrix => PairSet::FullMatrix,
            WirePairs::UpperTriangle => PairSet::UpperTriangle,
            WirePairs::Fixed(list) => {
                PairSet::Fixed(list.iter().map(|&[tx, rx]| Pair { tx, rx }).collect())
            }
        };
        let wave = if self.wave == 0 {
            WaveMode::Shear
        } else {
            WaveMode::Longitudinal
        };
        let geometry = ProbeGeometry::new(elements, pairs, wave, Hertz::new(self.nominal_freq_hz))
            .map_err(|e| ProtocolError::Malformed(Text::of(&e)))?;
        let (lo, hi) = (
            AcquisitionParams::from(&self.limits.0),
            AcquisitionParams::from(&self.limits.1),
        );
        Ok(DeviceInfo {
            model: self.model,
            firmware: self.firmware,
            geometry,
            sample_rate: Hertz::new(f64::from(self.sample_rate_hz)),
            n_samples: self.n_samples,
            limits: AcquisitionLimits {
                frequency: (lo.frequency, hi.frequency),
                half_cycles: (lo.half_cycles, hi.half_cycles),
                gain_db: (lo.gain_db, hi.gain_db),
                tgc_slope_db_per_us: (lo.tgc_slope_db_per_us, hi.tgc_slope_db_per_us),
                tgc_delay: (lo.tgc_delay, hi.tgc_delay),
                averages: (lo.averages, hi.averages),
                depth_range: (lo.depth_range, hi.depth_range),
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireHealth {
    pub battery_percent: Option<f32>,
    pub temperature_c: Option<f32>,
}

impl From<Health> for WireHealth {
    fn from(h: Health) -> Self {
        Self {
            battery_percent: h.battery_percent,
            temperature_c: h.temperature_c,
        }
    }
}

impl From<WireHealth> for Health {
    fn from(h: WireHealth) -> Self {
        Self {
            battery_percent: h.battery_percent,
            temperature_c: h.temperature_c,
        }
    }
}

/// 파형 패킷. 한 소자를 쏘았을 때 그 소자가 송신인 쌍들의 수신 파형이다.
///
/// 채널의 순서는 배열 기하의 쌍 목록에서 송신이 `tx_index`인 쌍이 나오는 순서다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WavePacket {
    pub frame_seq: u32,
    pub tx_index: u16,
    /// 장치 시각[µs]
    pub timestamp_us: u64,
    pub n_rx: u16,
    pub n_samples: u32,
    pub sample_rate_hz: u32,
    /// 송신 트리거부터 첫 표본까지의 지연[ns]
    pub trigger_delay_ns: u32,
    /// 적용한 이득. 0.01 dB 단위
    pub gain_cdb: i16,
    /// 비트 0 포화, 비트 1 과열
    pub flags: u16,
    /// 채널 순, 채널 안에서는 시간 순
    pub samples: Vec<i16>,
}

/// 메시지 하나
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Request(Request),
    Reply(Reply),
    Wave(WavePacket),
}

/// CRC-32(IEEE 802.3, ZIP과 같은 것)
pub fn crc32(bytes: &[u8]) -> u32 {
    const fn table() -> [u32; 256] {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    }
    const TABLE: [u32; 256] = table();
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc = TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

fn wave_payload(p: &WavePacket) -> Vec<u8> {
    let mut out = Vec::with_capacity(WAVE_HEADER + p.samples.len() * 2);
    out.extend_from_slice(&MAGIC_WAVE);
    out.extend_from_slice(&WAVE_VERSION.to_le_bytes());
    out.extend_from_slice(&p.frame_seq.to_le_bytes());
    out.extend_from_slice(&p.tx_index.to_le_bytes());
    out.extend_from_slice(&p.timestamp_us.to_le_bytes());
    out.extend_from_slice(&p.n_rx.to_le_bytes());
    out.extend_from_slice(&p.n_samples.to_le_bytes());
    out.extend_from_slice(&p.sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&p.trigger_delay_ns.to_le_bytes());
    out.extend_from_slice(&p.gain_cdb.to_le_bytes());
    out.extend_from_slice(&p.flags.to_le_bytes());
    for s in &p.samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// 메시지의 내용(틀의 길이와 CRC를 뺀 것)을 만든다.
fn payload_of(message: &Message) -> Result<Vec<u8>, ProtocolError> {
    Ok(match message {
        Message::Wave(packet) => wave_payload(packet),
        Message::Request(request) => {
            let mut out = MAGIC_CONTROL.to_vec();
            out.push(0);
            out.extend(postcard::to_allocvec(request).map_err(malformed)?);
            out
        }
        Message::Reply(reply) => {
            let mut out = MAGIC_CONTROL.to_vec();
            out.push(1);
            out.extend(postcard::to_allocvec(reply).map_err(malformed)?);
            out
        }
    })
}

/// 메시지를 TCP로 보낼 바이트로 만든다(길이, 내용, CRC).
pub fn encode(message: &Message) -> Result<Vec<u8>, ProtocolError> {
    let payload = payload_of(message)?;
    let length = payload.len() + 4;
    if length > MAX_MESSAGE {
        return Err(ProtocolError::BadLength(length));
    }
    let mut out = Vec::with_capacity(4 + length);
    out.extend_from_slice(&(length as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    out.extend_from_slice(&crc32(&payload).to_le_bytes());
    Ok(out)
}

fn decode_wave(payload: &[u8]) -> Result<WavePacket, ProtocolError> {
    if payload.len() < WAVE_HEADER {
        return Err(ProtocolError::Malformed(Text::new(
            "파형 머리말이 짧다",
            "the waveform header is too short",
        )));
    }
    let u16_at = |at: usize| u16::from_le_bytes([payload[at], payload[at + 1]]);
    let u32_at = |at: usize| {
        u32::from_le_bytes([
            payload[at],
            payload[at + 1],
            payload[at + 2],
            payload[at + 3],
        ])
    };
    let version = u16_at(4);
    if version != WAVE_VERSION {
        return Err(ProtocolError::Malformed(Text::new(
            format!("파형 패킷 버전 {version}은 모른다"),
            format!("waveform packet version {version} is unknown"),
        )));
    }
    let mut timestamp = [0u8; 8];
    timestamp.copy_from_slice(&payload[12..20]);
    let (n_rx, n_samples) = (u16_at(20), u32_at(22));
    let body = &payload[WAVE_HEADER..];
    if body.len() as u64 != u64::from(n_rx) * u64::from(n_samples) * 2 {
        let bytes = body.len();
        return Err(ProtocolError::Malformed(Text::new(
            format!("표본이 {bytes}바이트인데 {n_rx}채널 × {n_samples}표본이라고 적혀 있다"),
            format!(
                "the samples are {bytes} bytes, but the header says {n_rx} channels × {n_samples} samples"
            ),
        )));
    }
    let (pairs, _) = body.as_chunks::<2>();
    Ok(WavePacket {
        frame_seq: u32_at(6),
        tx_index: u16_at(10),
        timestamp_us: u64::from_le_bytes(timestamp),
        n_rx,
        n_samples,
        sample_rate_hz: u32_at(26),
        trigger_delay_ns: u32_at(30),
        gain_cdb: i16::from_le_bytes([payload[34], payload[35]]),
        flags: u16_at(36),
        samples: pairs.iter().map(|b| i16::from_le_bytes(*b)).collect(),
    })
}

fn decode_payload(payload: &[u8]) -> Result<Message, ProtocolError> {
    match payload.get(..4) {
        Some(magic) if magic == MAGIC_WAVE => decode_wave(payload).map(Message::Wave),
        Some(magic) if magic == MAGIC_CONTROL => match payload.get(4) {
            Some(0) => postcard::from_bytes(&payload[5..])
                .map(Message::Request)
                .map_err(malformed),
            Some(1) => postcard::from_bytes(&payload[5..])
                .map(Message::Reply)
                .map_err(malformed),
            _ => Err(ProtocolError::BadMagic),
        },
        _ => Err(ProtocolError::BadMagic),
    }
}

/// 바이트 흐름에서 메시지를 꺼낸다. 받은 바이트를 [`Decoder::push`]로 넣고
/// [`Decoder::next_message`]를 `None`이 나올 때까지 부른다.
#[derive(Default)]
pub struct Decoder {
    buffer: Vec<u8>,
    /// CRC가 틀렸거나 해석하지 못해 버린 메시지의 수
    rejected: u64,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    pub fn rejected(&self) -> u64 {
        self.rejected
    }

    /// 메시지 하나를 꺼낸다. 아직 다 오지 않았으면 `Ok(None)`이다.
    ///
    /// CRC가 틀렸거나 내용이 깨진 메시지는 버리고 오류로 알린다. 길이를 알기 때문에
    /// 그다음 메시지부터 계속 읽을 수 있다. 길이 자체가 깨졌으면 흐름을 더 믿을 수 없다.
    pub fn next_message(&mut self) -> Result<Option<Message>, ProtocolError> {
        let Some(prefix) = self.buffer.get(..4) else {
            return Ok(None);
        };
        let length = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
        if !(8..=MAX_MESSAGE).contains(&length) {
            self.rejected += 1;
            self.buffer.clear();
            return Err(ProtocolError::BadLength(length));
        }
        if self.buffer.len() < 4 + length {
            return Ok(None);
        }
        let message: Vec<u8> = self.buffer.drain(..4 + length).collect();
        let (payload, crc) = message[4..].split_at(length - 4);
        let expected = u32::from_le_bytes([crc[0], crc[1], crc[2], crc[3]]);
        let decoded = if crc32(payload) == expected {
            decode_payload(payload)
        } else {
            Err(ProtocolError::BadCrc)
        };
        if decoded.is_err() {
            self.rejected += 1;
        }
        decoded.map(Some)
    }
}

/// 직렬 연결로 보낼 바이트로 만든다(protocol.md 2절). 내용과 CRC를 COBS로 부호화하고 0x00 한
/// 바이트로 끝낸다. 부호화한 바이트에는 끝의 0x00 말고는 0x00이 없다.
pub fn encode_serial(message: &Message) -> Result<Vec<u8>, ProtocolError> {
    let mut raw = payload_of(message)?;
    if raw.len() + 4 > MAX_MESSAGE {
        return Err(ProtocolError::BadLength(raw.len() + 4));
    }
    let crc = crc32(&raw);
    raw.extend_from_slice(&crc.to_le_bytes());
    let mut out = cobs_encode(&raw);
    out.push(0);
    Ok(out)
}

/// COBS 부호화. 0x00이 없는 바이트열로 바꾼다. 254바이트마다 1바이트가 는다.
fn cobs_encode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 254 + 2);
    let mut code_at = 0;
    out.push(0);
    let mut code = 1u8;
    for &byte in data {
        if byte == 0 {
            out[code_at] = code;
            code_at = out.len();
            out.push(0);
            code = 1;
            continue;
        }
        out.push(byte);
        code += 1;
        if code == 0xFF {
            out[code_at] = code;
            code_at = out.len();
            out.push(0);
            code = 1;
        }
    }
    out[code_at] = code;
    out
}

/// COBS 복호화. 틀이 깨졌으면 `None`이다.
fn cobs_decode(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    while at < data.len() {
        let code = usize::from(data[at]);
        if code == 0 {
            return None;
        }
        let end = at + code;
        if end > data.len() {
            return None;
        }
        out.extend_from_slice(&data[at + 1..end]);
        at = end;
        // 마지막 덩어리 뒤와 꽉 찬 덩어리(0xFF) 뒤에는 0x00이 없다
        if code != 0xFF && at < data.len() {
            out.push(0);
        }
    }
    Some(out)
}

/// 직렬 연결의 바이트 흐름에서 메시지를 꺼낸다. 0x00이 메시지의 끝이어서, 깨진 메시지를
/// 버린 뒤에도 다음 0x00부터 다시 읽는다.
#[derive(Default)]
pub struct SerialDecoder {
    buffer: Vec<u8>,
    /// CRC가 틀렸거나 해석하지 못해 버린 메시지의 수
    rejected: u64,
}

impl SerialDecoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    pub fn rejected(&self) -> u64 {
        self.rejected
    }

    /// 메시지 하나를 꺼낸다. 아직 끝(0x00)이 오지 않았으면 `Ok(None)`이다.
    ///
    /// 끝이 오지 않은 채로 최대 길이를 넘게 쌓이면 그때까지의 바이트를 버린다. 깨진 메시지는
    /// 버리고 오류로 알린다. 다음에 부르면 그다음 메시지를 읽는다.
    pub fn next_message(&mut self) -> Result<Option<Message>, ProtocolError> {
        loop {
            let Some(end) = self.buffer.iter().position(|&b| b == 0) else {
                // COBS는 254바이트마다 1바이트를 더한다
                let limit = MAX_MESSAGE + MAX_MESSAGE / 254 + 2;
                if self.buffer.len() > limit {
                    let length = self.buffer.len();
                    self.buffer.clear();
                    self.rejected += 1;
                    return Err(ProtocolError::BadLength(length));
                }
                return Ok(None);
            };
            let frame: Vec<u8> = self.buffer.drain(..=end).collect();
            let frame = &frame[..frame.len() - 1];
            // 빈 틀은 끝을 겹쳐 보낸 것이다. 건너뛴다.
            if frame.is_empty() {
                continue;
            }
            let decoded = match cobs_decode(frame) {
                None => Err(ProtocolError::Malformed(Text::new(
                    "COBS 틀이 깨졌다",
                    "the COBS frame is broken",
                ))),
                Some(raw) if raw.len() < 8 => Err(ProtocolError::BadLength(raw.len())),
                Some(raw) => {
                    let (payload, crc) = raw.split_at(raw.len() - 4);
                    let expected = u32::from_le_bytes([crc[0], crc[1], crc[2], crc[3]]);
                    if crc32(payload) == expected {
                        decode_payload(payload)
                    } else {
                        Err(ProtocolError::BadCrc)
                    }
                }
            };
            if decoded.is_err() {
                self.rejected += 1;
            }
            return decoded.map(Some);
        }
    }
}

/// 파형 패킷을 모아 프레임을 만든다(설계 문서 4.4절).///
/// 프레임 번호가 같은 패킷을 송신 소자별로 모은다. 빠진 송신이 있는 채로 다음 프레임의
/// 패킷이 오면 앞 프레임을 버리고 누락으로 센다(DEV-06).
pub struct FrameAssembler {
    /// 송신 소자마다, 그 소자가 송신인 쌍들의 프레임 안 번호
    by_tx: Vec<Vec<usize>>,
    n_pairs: usize,
    n_samples: u32,
    sample_rate: Hertz,
    partial: Option<Partial>,
    dropped: u64,
}

struct Partial {
    seq: u32,
    received: Vec<bool>,
    missing: usize,
    samples: Vec<i16>,
    gain_cdb: i16,
    trigger_delay_ns: u32,
}

impl FrameAssembler {
    pub fn new(geometry: &ProbeGeometry, n_samples: u32, sample_rate: Hertz) -> Self {
        let mut by_tx = vec![Vec::new(); geometry.elements().len()];
        for (index, pair) in geometry.pair_list().iter().enumerate() {
            by_tx[usize::from(pair.tx)].push(index);
        }
        Self {
            by_tx,
            n_pairs: geometry.pair_count(),
            n_samples,
            sample_rate,
            partial: None,
            dropped: 0,
        }
    }

    /// 버린 프레임의 수
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// 모으던 프레임을 버린다. 연결이 끊겼을 때 부른다. 버린 것이 있으면 누락으로 센다.
    pub fn reset(&mut self) {
        if self.partial.take().is_some() {
            self.dropped += 1;
        }
    }

    fn start(&self, packet: &WavePacket) -> Partial {
        Partial {
            seq: packet.frame_seq,
            received: vec![false; self.by_tx.len()],
            missing: self.by_tx.iter().filter(|pairs| !pairs.is_empty()).count(),
            samples: vec![0; self.n_pairs * self.n_samples as usize],
            gain_cdb: packet.gain_cdb,
            trigger_delay_ns: packet.trigger_delay_ns,
        }
    }

    /// 패킷 하나를 넣는다. 프레임이 다 모이면 그 프레임을 돌려준다.
    pub fn push(&mut self, packet: &WavePacket) -> Result<Option<RawFrame>, ProtocolError> {
        let unexpected =
            |ko: String, en: String| Err(ProtocolError::UnexpectedPacket(Text::new(ko, en)));
        let tx = usize::from(packet.tx_index);
        let Some(pairs) = self.by_tx.get(tx) else {
            return unexpected(
                format!("송신 소자 {tx}는 없다"),
                format!("there is no transmit element {tx}"),
            );
        };
        if usize::from(packet.n_rx) != pairs.len() || packet.n_samples != self.n_samples {
            let (got_rx, got_samples) = (packet.n_rx, packet.n_samples);
            let (want_rx, want_samples) = (pairs.len(), self.n_samples);
            return unexpected(
                format!(
                    "송신 {tx}: {got_rx}채널 × {got_samples}표본이 왔는데 {want_rx}채널 × {want_samples}표본이어야 한다"
                ),
                format!(
                    "transmit {tx}: received {got_rx} channels × {got_samples} samples, but expected {want_rx} channels × {want_samples} samples"
                ),
            );
        }
        // 다른 프레임의 패킷이 오면 모으던 프레임은 빠진 송신이 있는 것이다
        if self
            .partial
            .as_ref()
            .is_some_and(|p| p.seq != packet.frame_seq)
        {
            self.partial = None;
            self.dropped += 1;
        }
        let mut partial = match self.partial.take() {
            Some(partial) => partial,
            None => self.start(packet),
        };
        let n = self.n_samples as usize;
        if !partial.received[tx] && !pairs.is_empty() {
            for (channel, &pair) in pairs.iter().enumerate() {
                partial.samples[pair * n..(pair + 1) * n]
                    .copy_from_slice(&packet.samples[channel * n..(channel + 1) * n]);
            }
            partial.received[tx] = true;
            partial.missing -= 1;
        }
        if partial.missing > 0 {
            self.partial = Some(partial);
            return Ok(None);
        }
        RawFrame::new(
            u64::from(partial.seq),
            self.n_pairs as u32,
            self.n_samples,
            self.sample_rate,
            partial.samples,
        )
        .map(|frame| {
            Some(
                frame
                    .with_gain_db(f32::from(partial.gain_cdb) / 100.0)
                    .with_trigger_delay(Seconds::new(f64::from(partial.trigger_delay_ns) * 1e-9)),
            )
        })
        .map_err(|e| ProtocolError::Malformed(Text::of(&e)))
    }
}

/// 프레임 하나를 파형 패킷들로 나눈다. 장치 흉내 서버가 쓴다.
pub fn split_frame(
    frame: &RawFrame,
    geometry: &ProbeGeometry,
    timestamp_us: u64,
) -> Vec<WavePacket> {
    let n = frame.n_samples() as usize;
    let mut by_tx = vec![Vec::new(); geometry.elements().len()];
    for (index, pair) in geometry.pair_list().iter().enumerate() {
        by_tx[usize::from(pair.tx)].push(index);
    }
    by_tx
        .iter()
        .enumerate()
        .filter(|(_, pairs)| !pairs.is_empty())
        .map(|(tx, pairs)| {
            let mut samples = Vec::with_capacity(pairs.len() * n);
            for &pair in pairs {
                samples.extend_from_slice(&frame.samples()[pair * n..(pair + 1) * n]);
            }
            WavePacket {
                frame_seq: frame.seq() as u32,
                tx_index: tx as u16,
                timestamp_us,
                n_rx: pairs.len() as u16,
                n_samples: frame.n_samples(),
                sample_rate_hz: frame.sample_rate().value() as u32,
                trigger_delay_ns: (frame.trigger_delay().value() * 1e9).round() as u32,
                gain_cdb: (frame.gain_db() * 100.0).round() as i16,
                flags: 0,
                samples,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Device, SimDevice, SimProbe, SimScene};

    /// 실행할 때마다 같은 값이 나오는 난수
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn random_packet(rng: &mut Rng) -> WavePacket {
        let n_rx = (rng.next() % 5) as u16;
        let n_samples = (rng.next() % 40) as u32;
        WavePacket {
            frame_seq: rng.next() as u32,
            tx_index: rng.next() as u16,
            timestamp_us: rng.next(),
            n_rx,
            n_samples,
            sample_rate_hz: rng.next() as u32,
            trigger_delay_ns: rng.next() as u32,
            gain_cdb: rng.next() as i16,
            flags: rng.next() as u16,
            samples: (0..u32::from(n_rx) * n_samples)
                .map(|_| rng.next() as i16)
                .collect(),
        }
    }

    #[test]
    fn dev_03_crc32_matches_the_known_check_value() {
        // CRC-32/ISO-HDLC의 검사값
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn dev_03_ten_thousand_random_packets_round_trip() {
        let mut rng = Rng(0x00C0_FFEE_1234_5678);
        let packets: Vec<WavePacket> = (0..10_000).map(|_| random_packet(&mut rng)).collect();
        // 모두 이어 붙인 흐름을 들쭉날쭉한 크기로 잘라 넣는다
        let mut stream = Vec::new();
        for packet in &packets {
            stream.extend(encode(&Message::Wave(packet.clone())).unwrap());
        }
        let mut decoder = Decoder::default();
        let mut decoded = Vec::with_capacity(packets.len());
        let mut at = 0;
        while at < stream.len() {
            let take = (1 + rng.next() % 997) as usize;
            let end = (at + take).min(stream.len());
            decoder.push(&stream[at..end]);
            at = end;
            while let Some(message) = decoder.next_message().unwrap() {
                let Message::Wave(packet) = message else {
                    panic!("파형이 아닌 메시지가 나왔다");
                };
                decoded.push(packet);
            }
        }
        assert_eq!(decoded.len(), 10_000);
        assert!(decoded == packets);
        assert_eq!(decoder.rejected(), 0);
    }

    #[test]
    fn dev_03_every_packet_with_a_wrong_crc_is_rejected() {
        let mut rng = Rng(0xDEAD_BEEF_0BAD_F00D);
        let mut decoder = Decoder::default();
        for round in 0..10_000u32 {
            let packet = random_packet(&mut rng);
            let mut bytes = encode(&Message::Wave(packet)).unwrap();
            // 길이 접두 뒤의 한 비트를 뒤집는다. 내용이든 CRC든 걸려야 한다.
            let at = 4 + (rng.next() as usize) % (bytes.len() - 4);
            bytes[at] ^= 1 << (rng.next() % 8);
            decoder.push(&bytes);
            assert_eq!(
                decoder.next_message(),
                Err(ProtocolError::BadCrc),
                "{round}번째"
            );
            // 깨진 메시지를 버린 뒤에도 다음 메시지는 읽힌다
            let good = random_packet(&mut rng);
            decoder.push(&encode(&Message::Wave(good.clone())).unwrap());
            assert_eq!(decoder.next_message(), Ok(Some(Message::Wave(good))));
        }
        assert_eq!(decoder.rejected(), 10_000);
    }

    #[test]
    fn dev_03_control_messages_round_trip_and_bad_streams_are_refused() {
        let device = SimDevice::new(SimProbe::Matrix4x8, SimScene::default());
        let info = WireInfo::from(device.info());
        let messages = [
            Message::Request(Request::GetInfo),
            Message::Request(Request::SetParams(WireParams::from(
                &AcquisitionParams::default(),
            ))),
            Message::Request(Request::Start { continuous: true }),
            Message::Reply(Reply::Info(info.clone())),
            Message::Reply(Reply::Nack(NackCode::OutOfRange)),
            Message::Reply(Reply::Health(WireHealth {
                battery_percent: Some(87.5),
                temperature_c: None,
            })),
        ];
        let mut decoder = Decoder::default();
        for message in &messages {
            decoder.push(&encode(message).unwrap());
        }
        for message in &messages {
            assert_eq!(decoder.next_message().unwrap().as_ref(), Some(message));
        }
        assert_eq!(decoder.next_message(), Ok(None));

        // 장치 정보는 배열 기하와 범위까지 그대로 돌아온다
        let back = info.clone().into_device_info().unwrap();
        assert_eq!(back.geometry.pair_count(), 496);
        assert_eq!(back.n_samples, device.info().n_samples);
        assert_eq!(back.limits.averages, device.info().limits.averages);
        assert_eq!(back.model, device.info().model);

        // 주 버전이 다르면 연결을 거부한다
        let newer = WireInfo {
            protocol: Version { major: 2, minor: 0 },
            ..info
        };
        assert_eq!(
            newer.into_device_info(),
            Err(ProtocolError::VersionMismatch {
                found: 2,
                supported: 1
            })
        );

        // 모르는 종류와 터무니없는 길이
        let mut unknown = 12u32.to_le_bytes().to_vec();
        unknown.extend_from_slice(b"XXXXabcd");
        let crc = crc32(b"XXXXabcd");
        unknown.truncate(4 + 8);
        unknown.extend_from_slice(&crc.to_le_bytes());
        decoder.push(&unknown);
        assert_eq!(decoder.next_message(), Err(ProtocolError::BadMagic));
        decoder.push(&u32::MAX.to_le_bytes());
        assert!(matches!(
            decoder.next_message(),
            Err(ProtocolError::BadLength(_))
        ));
    }

    #[test]
    fn dev_03_frames_survive_splitting_and_assembly() {
        for probe in [
            SimProbe::SinglePair,
            SimProbe::Linear12,
            SimProbe::Matrix4x8,
        ] {
            let mut device = SimDevice::new(probe, SimScene::default());
            let geometry = device.info().geometry.clone();
            let frame = device.synthesize().unwrap();
            let packets = split_frame(&frame, &geometry, 123);
            // 상삼각 수집에서는 마지막 소자가 송신인 쌍이 없다
            let expected = geometry.elements().len() - 1;
            assert_eq!(packets.len(), expected, "{probe:?}");

            let mut assembler =
                FrameAssembler::new(&geometry, frame.n_samples(), frame.sample_rate());
            let mut done = None;
            for packet in &packets {
                assert!(done.is_none());
                done = assembler.push(packet).unwrap();
            }
            assert_eq!(done.as_ref(), Some(&frame), "{probe:?}");
            assert_eq!(assembler.dropped(), 0);
        }
    }

    #[test]
    fn dev_05_cobs_round_trips_the_edge_cases() {
        let cases: Vec<Vec<u8>> = vec![
            vec![],
            vec![0],
            vec![0, 0],
            vec![1, 0, 2],
            vec![7; 253],
            vec![7; 254],
            vec![7; 255],
            [vec![9; 254], vec![0], vec![9; 300]].concat(),
            (0..=255u8).cycle().take(2000).collect(),
        ];
        for data in cases {
            let encoded = cobs_encode(&data);
            assert!(!encoded.contains(&0), "{}바이트", data.len());
            assert!(encoded.len() <= data.len() + data.len() / 254 + 1);
            assert_eq!(
                cobs_decode(&encoded),
                Some(data.clone()),
                "{}바이트",
                data.len()
            );
        }
        // 덩어리 길이가 남은 바이트보다 길면 깨진 것이다
        assert_eq!(cobs_decode(&[5, 1, 2]), None);
        assert_eq!(cobs_decode(&[2, 1, 0, 1]), None);
    }

    #[test]
    fn dev_05_ten_thousand_random_packets_round_trip_over_a_serial_stream() {
        let mut rng = Rng(0x5E71_A100_0000_0001);
        let packets: Vec<WavePacket> = (0..10_000).map(|_| random_packet(&mut rng)).collect();
        let mut stream = Vec::new();
        for packet in &packets {
            let bytes = encode_serial(&Message::Wave(packet.clone())).unwrap();
            // 끝 말고는 0x00이 없다
            assert_eq!(bytes.iter().filter(|&&b| b == 0).count(), 1);
            assert_eq!(bytes.last(), Some(&0));
            stream.extend(bytes);
        }
        let mut decoder = SerialDecoder::default();
        let mut decoded = Vec::with_capacity(packets.len());
        let mut at = 0;
        while at < stream.len() {
            let end = (at + 1 + (rng.next() % 997) as usize).min(stream.len());
            decoder.push(&stream[at..end]);
            at = end;
            while let Some(message) = decoder.next_message().unwrap() {
                let Message::Wave(packet) = message else {
                    panic!("파형이 아닌 메시지가 나왔다");
                };
                decoded.push(packet);
            }
        }
        assert!(decoded == packets);
        assert_eq!(decoder.rejected(), 0);

        // 제어 메시지와 겹친 끝 바이트
        let mut decoder = SerialDecoder::default();
        let request = Message::Request(Request::Start { continuous: true });
        decoder.push(&[0, 0]);
        decoder.push(&encode_serial(&request).unwrap());
        assert_eq!(decoder.next_message(), Ok(Some(request)));
        assert_eq!(decoder.next_message(), Ok(None));
    }

    #[test]
    fn dev_05_a_corrupt_serial_message_is_dropped_and_the_next_one_is_read() {
        let mut rng = Rng(0xC0B5_0000_0000_0007);
        let mut decoder = SerialDecoder::default();
        for round in 0..10_000u32 {
            let mut bytes = encode_serial(&Message::Wave(random_packet(&mut rng))).unwrap();
            // 끝의 0x00 말고 한 바이트를 바꾼다. 0x00이 되면 메시지가 둘로 갈린다.
            let at = (rng.next() as usize) % (bytes.len() - 1);
            bytes[at] ^= (1 + rng.next() % 255) as u8;
            decoder.push(&bytes);
            let good = random_packet(&mut rng);
            decoder.push(&encode_serial(&Message::Wave(good.clone())).unwrap());
            // 깨진 메시지는 하나 이상의 오류가 되고, 틀린 메시지로 읽히지 않는다
            let mut errors = 0;
            loop {
                match decoder.next_message() {
                    Ok(Some(Message::Wave(packet))) => {
                        assert_eq!(packet, good, "{round}번째");
                        break;
                    }
                    Ok(other) => panic!("{round}번째: {other:?}"),
                    Err(_) => errors += 1,
                }
            }
            assert!(errors >= 1, "{round}번째");
        }
        assert!(decoder.rejected() >= 10_000);

        // 끝이 오지 않은 채로 너무 길게 쌓이면 버린다
        let mut decoder = SerialDecoder::default();
        decoder.push(&vec![1u8; MAX_MESSAGE + MAX_MESSAGE / 254 + 3]);
        assert!(matches!(
            decoder.next_message(),
            Err(ProtocolError::BadLength(_))
        ));
        assert_eq!(decoder.next_message(), Ok(None));
    }
    #[test]
    fn dev_06_a_frame_with_a_missing_transmit_is_dropped_and_counted() {
        let mut device = SimDevice::new(SimProbe::Linear12, SimScene::default());
        let geometry = device.info().geometry.clone();
        let first = device.synthesize().unwrap();
        let second = device.synthesize().unwrap();
        let mut assembler = FrameAssembler::new(&geometry, first.n_samples(), first.sample_rate());

        // 첫 프레임에서 송신 하나가 빠진다
        let mut lossy = split_frame(&first, &geometry, 0);
        lossy.remove(4);
        for packet in &lossy {
            assert_eq!(assembler.push(packet).unwrap(), None);
        }
        // 둘째 프레임은 온전하게 온다
        let mut done = None;
        for packet in &split_frame(&second, &geometry, 0) {
            done = assembler.push(packet).unwrap();
        }
        assert_eq!(done.as_ref(), Some(&second));
        assert_eq!(assembler.dropped(), 1);

        // 모양이 맞지 않는 패킷은 받지 않는다
        let mut wrong = split_frame(&first, &geometry, 0).remove(0);
        wrong.n_rx -= 1;
        wrong
            .samples
            .truncate(wrong.samples.len() - wrong.n_samples as usize);
        assert!(matches!(
            assembler.push(&wrong),
            Err(ProtocolError::UnexpectedPacket(_))
        ));
        // 연결이 끊겨 모으던 프레임을 버리면 그것도 누락이다
        assembler
            .push(&split_frame(&first, &geometry, 0)[0])
            .unwrap();
        assembler.reset();
        assert_eq!(assembler.dropped(), 2);
    }
}
