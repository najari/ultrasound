//! 장치 추상화와 파일 재생(설계 문서 4.1절).
//!
//! 모든 데이터 원천은 [`Device`] 트레이트 하나로 다룬다. 1단계에는 저장한 프레임을
//! 수집 속도에 맞춰 내보내는 [`ReplayDevice`]만 있다. 시뮬레이터는 2단계, 실제 장치
//! 연결은 3단계와 5단계에서 넣는다.

#![forbid(unsafe_code)]

mod replay;

use std::time::Duration;

use contomo_core::{Hertz, Meters, ProbeGeometry, RawFrame};

pub use replay::ReplayDevice;

/// 장치가 알려 주는 정보
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub model: String,
    pub firmware: String,
    pub geometry: ProbeGeometry,
    pub sample_rate: Hertz,
    /// 쌍마다의 표본 수
    pub n_samples: u32,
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
            averages: 8,
            depth_range: Meters::new(1.0),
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
