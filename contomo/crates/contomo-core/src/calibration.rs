//! 음속과 영점 시간의 교정값(설계 문서 6.4절).

use crate::units::{Meters, MetersPerSecond, Seconds};

/// 받아들이는 음속의 범위(CAL-01)
pub const VELOCITY_MIN: MetersPerSecond = MetersPerSecond::new(1000.0);
pub const VELOCITY_MAX: MetersPerSecond = MetersPerSecond::new(4000.0);

/// 받아들이는 영점 시간의 크기. 이보다 크면 입력이나 계산이 잘못된 것으로 본다.
pub const ZERO_TIME_LIMIT: Seconds = Seconds::new(1.0e-3);

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum CalibrationError {
    #[error("음속 {0} m/s가 1,000–4,000 m/s 범위를 벗어난다")]
    VelocityOutOfRange(f64),
    #[error("영점 시간 {0} µs가 ±1,000 µs 범위를 벗어난다")]
    ZeroTimeOutOfRange(f64),
    #[error("기준 두께는 0보다 커야 한다")]
    BadReferenceThickness,
    #[error("두 기준점의 경로 길이 또는 에코 시각이 같아 음속을 구할 수 없다")]
    DegenerateReferences,
    #[error("에코가 영점 시간보다 늦지 않아 음속을 구할 수 없다")]
    EchoBeforeZeroTime,
}

impl crate::Explain for CalibrationError {
    fn english(&self) -> String {
        match self {
            Self::VelocityOutOfRange(v) => {
                format!("The velocity {v} m/s is outside the range 1,000–4,000 m/s.")
            }
            Self::ZeroTimeOutOfRange(t) => {
                format!("The zero time {t} µs is outside the range ±1,000 µs.")
            }
            Self::BadReferenceThickness => {
                "The reference thickness must be greater than 0.".to_string()
            }
            Self::DegenerateReferences => "The velocity cannot be found because the two references have the same path length or echo time.".to_string(),
            Self::EchoBeforeZeroTime => "The velocity cannot be found because the echo does not come after the zero time.".to_string(),
        }
    }
}

/// 두께를 아는 한 곳에서 잰 값
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThicknessReference {
    /// 기준 두께
    pub thickness: Meters,
    /// 저면 에코의 시각. 표본 0번을 기준으로 한다.
    pub echo_time: Seconds,
}

/// 교정값을 구한 방법
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalibrationMethod {
    /// 값을 직접 넣었다
    Manual,
    /// 두께를 아는 두 곳에서 구했다
    TwoThickness {
        references: [ThicknessReference; 2],
        /// 계산에 쓴 탐촉자 간격의 절반
        half_spacing: Meters,
    },
    /// 두께를 아는 한 곳에서 영점 시간을 고정하고 음속만 구했다(CAL-05)
    OneThickness {
        reference: ThicknessReference,
        /// 계산에 쓴 탐촉자 간격의 절반
        half_spacing: Meters,
    },
    /// 표면 직접파의 도달 시각에서 자동으로 구했다(CAL-03)
    SurfaceWave {
        /// 간격–시각 직선에서 벗어난 정도(제곱평균제곱근)
        residual: Seconds,
        /// 직선을 맞추는 데 쓴 쌍의 수
        pairs_used: u32,
    },
}

/// 교정값. 범위 검사를 통과한 값만 만들어진다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    velocity: MetersPerSecond,
    zero_time: Seconds,
    method: CalibrationMethod,
}

impl Calibration {
    pub fn new(
        velocity: MetersPerSecond,
        zero_time: Seconds,
        method: CalibrationMethod,
    ) -> Result<Self, CalibrationError> {
        // NaN은 어느 구간에도 들지 않으므로 함께 걸러진다
        if !(VELOCITY_MIN.value()..=VELOCITY_MAX.value()).contains(&velocity.value()) {
            return Err(CalibrationError::VelocityOutOfRange(velocity.value()));
        }
        let limit = ZERO_TIME_LIMIT.value();
        if !(-limit..=limit).contains(&zero_time.value()) {
            return Err(CalibrationError::ZeroTimeOutOfRange(zero_time.as_micros()));
        }
        Ok(Self {
            velocity,
            zero_time,
            method,
        })
    }

    /// 교정하기 전에 쓰는 임시값. 음속 2,700 m/s, 영점 시간 0이다.
    pub const fn nominal() -> Self {
        Self {
            velocity: MetersPerSecond::new(2700.0),
            zero_time: Seconds::ZERO,
            method: CalibrationMethod::Manual,
        }
    }

    /// 수동 입력(CAL-01)
    pub fn manual(velocity: MetersPerSecond, zero_time: Seconds) -> Result<Self, CalibrationError> {
        Self::new(velocity, zero_time, CalibrationMethod::Manual)
    }

    pub fn velocity(&self) -> MetersPerSecond {
        self.velocity
    }

    pub fn zero_time(&self) -> Seconds {
        self.zero_time
    }

    pub fn method(&self) -> CalibrationMethod {
        self.method
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cal_01_manual_accepts_only_1000_to_4000_m_per_s() {
        let t0 = Seconds::from_micros(29.0);
        for ok in [1000.0, 2758.0, 4000.0] {
            let cal = Calibration::manual(MetersPerSecond::new(ok), t0).unwrap();
            assert_eq!(cal.velocity().value(), ok);
            assert_eq!(cal.zero_time(), t0);
            assert_eq!(cal.method(), CalibrationMethod::Manual);
        }
        for bad in [999.9, 4000.1, 0.0, -2700.0, f64::NAN, f64::INFINITY] {
            let result = Calibration::manual(MetersPerSecond::new(bad), t0);
            assert!(
                matches!(result, Err(CalibrationError::VelocityOutOfRange(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn cal_01_nominal_is_inside_the_accepted_range() {
        let nominal = Calibration::nominal();
        assert_eq!(
            Calibration::manual(nominal.velocity(), nominal.zero_time()),
            Ok(nominal)
        );
    }

    #[test]
    fn cal_01_manual_rejects_absurd_zero_time() {
        let v = MetersPerSecond::new(2700.0);
        assert!(Calibration::manual(v, Seconds::from_micros(-5.0)).is_ok());
        for bad in [1500.0, -1500.0, f64::NAN] {
            let result = Calibration::manual(v, Seconds::from_micros(bad));
            assert!(
                matches!(result, Err(CalibrationError::ZeroTimeOutOfRange(_))),
                "{bad}"
            );
        }
    }
}
