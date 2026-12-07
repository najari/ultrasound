//! 장치 추상화와 파일 재생(설계 문서 4.1절).
//!
//! 모든 데이터 원천은 [`Device`] 트레이트 하나로 다룬다. 저장한 프레임을 수집 속도에
//! 맞춰 내보내는 [`ReplayDevice`]와 가상 시편에서 파형을 합성하는 [`SimDevice`]가 있다.
//! [LinkDevice]는 프로토콜(protocol 모듈)대로 TCP나 직렬로 연결하고, [SimServer]는
//! 시뮬레이터를 그 프로토콜로 내보내는 장치 흉내 서버다.

#![forbid(unsafe_code)]

mod link;
pub mod protocol;
mod replay;
mod sim;
mod sim_server;
pub mod transport;

use std::time::Duration;

use contomo_core::{Hertz, Meters, ProbeGeometry, RawFrame, Seconds};

pub use link::{Endpoint, LinkDevice, LinkStats};
pub use replay::ReplayDevice;
pub use sim::{Reflector, SimDevice, SimProbe, SimScene, SurfaceCrack};
pub use sim_server::{Faults, ServerHandle, SimServer, serve_port};
pub use transport::{Framing, MemoryPort, SerialLink, Transport, memory_pair};

/// 장치가 알려 주는 정보
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub model: String,
    pub firmware: String,
    pub geometry: ProbeGeometry,
    pub sample_rate: Hertz,
    /// 쌍마다의 표본 수
    pub n_samples: u32,
    /// 장치가 받는 수집 조건의 범위
    pub limits: AcquisitionLimits,
}

/// 장치에 보내는 수집 조건(설계 문서 7.2절의 "장치에 전송" 항목)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AcquisitionParams {
    /// 동작 주파수
    pub frequency: Hertz,
    /// 송신 반주기 수
    pub half_cycles: f32,
    /// 아날로그 이득
    pub gain_db: f32,
    /// 아날로그 시간이득보정의 기울기[dB/µs]
    pub tgc_slope_db_per_us: f32,
    /// 시간이득보정을 시작하는 시각
    pub tgc_delay: Seconds,
    /// 평균 횟수
    pub averages: u16,
    /// 깊이 범위
    pub depth_range: Meters,
}

impl Default for AcquisitionParams {
    fn default() -> Self {
        Self {
            frequency: Hertz::new(50.0e3),
            half_cycles: 1.0,
            gain_db: 40.0,
            tgc_slope_db_per_us: 0.0,
            tgc_delay: Seconds::ZERO,
            averages: 8,
            depth_range: Meters::new(1.0),
        }
    }
}

/// 장치가 받는 수집 조건의 범위. 기본값은 설계 문서 7.2절의 범위다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AcquisitionLimits {
    pub frequency: (Hertz, Hertz),
    pub half_cycles: (f32, f32),
    pub gain_db: (f32, f32),
    pub tgc_slope_db_per_us: (f32, f32),
    pub tgc_delay: (Seconds, Seconds),
    pub averages: (u16, u16),
    pub depth_range: (Meters, Meters),
}

impl Default for AcquisitionLimits {
    fn default() -> Self {
        Self {
            frequency: (Hertz::new(10.0e3), Hertz::new(100.0e3)),
            half_cycles: (0.5, 4.0),
            gain_db: (0.0, 80.0),
            tgc_slope_db_per_us: (0.0, 0.10),
            tgc_delay: (Seconds::ZERO, Seconds::new(500.0e-6)),
            averages: (1, 64),
            depth_range: (Meters::new(0.5), Meters::new(2.7)),
        }
    }
}

impl AcquisitionLimits {
    /// 조건을 범위 안으로 자른다.
    pub fn clamp(&self, p: &AcquisitionParams) -> AcquisitionParams {
        let hz = |v: Hertz, (lo, hi): (Hertz, Hertz)| {
            Hertz::new(v.value().clamp(lo.value(), hi.value()))
        };
        AcquisitionParams {
            frequency: hz(p.frequency, self.frequency),
            half_cycles: p.half_cycles.clamp(self.half_cycles.0, self.half_cycles.1),
            gain_db: p.gain_db.clamp(self.gain_db.0, self.gain_db.1),
            tgc_slope_db_per_us: p
                .tgc_slope_db_per_us
                .clamp(self.tgc_slope_db_per_us.0, self.tgc_slope_db_per_us.1),
            tgc_delay: Seconds::new(
                p.tgc_delay
                    .value()
                    .clamp(self.tgc_delay.0.value(), self.tgc_delay.1.value()),
            ),
            averages: p.averages.clamp(self.averages.0, self.averages.1),
            depth_range: Meters::new(
                p.depth_range
                    .value()
                    .clamp(self.depth_range.0.value(), self.depth_range.1.value()),
            ),
        }
    }

    /// 조건이 범위 안에 있는지 확인한다. 벗어난 항목이 있으면 그 이름을 담은 오류를 낸다.
    pub fn check(&self, p: &AcquisitionParams) -> Result<(), DeviceError> {
        let clamped = self.clamp(p);
        let items = [
            ("동작 주파수", p.frequency == clamped.frequency),
            ("송신 반주기 수", p.half_cycles == clamped.half_cycles),
            ("아날로그 이득", p.gain_db == clamped.gain_db),
            (
                "시간이득보정 기울기",
                p.tgc_slope_db_per_us == clamped.tgc_slope_db_per_us,
            ),
            ("시간이득보정 지연", p.tgc_delay == clamped.tgc_delay),
            ("평균 횟수", p.averages == clamped.averages),
            ("깊이 범위", p.depth_range == clamped.depth_range),
        ];
        match items.iter().find(|(_, ok)| !ok) {
            None => Ok(()),
            Some((name, _)) => Err(DeviceError::OutOfRange(name)),
        }
    }
}

/// 수집 방식
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcqMode {
    /// 한 프레임만
    Single,
    /// 멈출 때까지 계속
    Continuous,
}

/// 장치의 상태
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Health {
    pub battery_percent: Option<f32>,
    pub temperature_c: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeviceError {
    #[error("수집을 시작하지 않았다")]
    NotStarted,
    #[error("정한 시간 안에 프레임이 오지 않았다")]
    Timeout,
    #[error("재생할 프레임이 더 없다")]
    EndOfData,
    #[error("프레임이 하나도 없다")]
    Empty,
    #[error("프레임 {index}의 크기가 첫 프레임과 다르다")]
    MixedShapes { index: usize },
    #[error("프레임은 {frame}쌍인데 배열 기하는 {geometry}쌍이다")]
    PairCountMismatch { frame: u32, geometry: usize },
    #[error("이 장치는 {0}을(를) 바꿀 수 없다")]
    Unsupported(&'static str),
    #[error("재생 속도 {0}는 쓸 수 없다")]
    BadRate(String),
    #[error("{0}이(가) 장치가 받는 범위를 벗어난다")]
    OutOfRange(&'static str),
    #[error("장치 안에서 오류가 났다: {0}")]
    Internal(String),
    #[error("장치와의 연결이 끊겼다: {0}")]
    Disconnected(String),
    #[error("장치가 보낸 내용을 해석하지 못했다: {0}")]
    Protocol(String),
    #[error("장치가 요청을 거절했다: {0}")]
    Refused(&'static str),
}

/// 데이터 원천. 실제 장치, 시뮬레이터, 파일 재생이 같은 인터페이스를 쓴다.
pub trait Device: Send {
    /// 모델, 펌웨어 버전, 배열 기하, 지원 범위
    fn info(&self) -> &DeviceInfo;
    fn configure(&mut self, params: &AcquisitionParams) -> Result<(), DeviceError>;
    fn start(&mut self, mode: AcqMode) -> Result<(), DeviceError>;
    fn stop(&mut self) -> Result<(), DeviceError>;
    /// 한 프레임(모든 송수신 쌍의 파형)을 기다려 받는다.
    fn next_frame(&mut self, timeout: Duration) -> Result<RawFrame, DeviceError>;
    /// 배터리, 온도
    fn health(&mut self) -> Result<Health, DeviceError>;
}
