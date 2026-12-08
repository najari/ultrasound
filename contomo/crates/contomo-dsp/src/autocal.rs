//! 표면 직접파로 하는 자동 교정(CAL-03, 설계 문서 6.4절).
//!
//! 소자 사이를 측정면을 따라 가는 직접파는 간격이 `d`인 쌍에 `t = t0 + d / Cs`에 도달한다.
//! 간격이 다른 쌍들에서 도달 시각을 구해 직선을 맞추면 기울기의 역수가 음속, 절편이
//! 영점 시간이다. 직선에서 벗어난 정도(잔차)가 크면 표면 균열이나 접촉 불량을 의심하고
//! 교정값을 내지 않는다.

use contomo_core::{
    AnalyticFrame, Calibration, CalibrationError, CalibrationMethod, Explain, Meters,
    MetersPerSecond, ProbeGeometry, Seconds,
};

/// 자동 교정의 조건
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceWaveParams {
    /// 이보다 먼 쌍은 쓰지 않는다. 멀수록 직접파가 약해 저면 에코와 헷갈린다.
    pub max_spacing: Meters,
    /// 잔차가 이보다 크면 교정값을 내지 않는다.
    pub max_residual: Seconds,
    /// 직선을 맞추는 데 필요한 서로 다른 간격의 수
    pub min_spacings: usize,
}

impl Default for SurfaceWaveParams {
    fn default() -> Self {
        Self {
            max_spacing: Meters::new(0.100),
            max_residual: Seconds::new(3.0e-6),
            min_spacings: 3,
        }
    }
}

/// 직선 맞춤의 결과
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceWaveFit {
    pub velocity: MetersPerSecond,
    pub zero_time: Seconds,
    /// 직선에서 벗어난 정도(제곱평균제곱근)
    pub residual: Seconds,
    pub pairs_used: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum AutoCalError {
    #[error("프레임은 {frame}쌍인데 배열 기하는 {geometry}쌍이다")]
    PairCountMismatch { frame: u32, geometry: usize },
    #[error("간격이 서로 다른 쌍이 {found}가지뿐이다. 자동 교정에는 {needed}가지가 필요하다")]
    TooFewSpacings { found: usize, needed: usize },
    #[error(
        "직접파의 도달 시각이 직선에서 {residual_us:.1} µs 벗어난다(한계 {limit_us:.1} µs). 표면 균열이나 접촉 불량일 수 있다"
    )]
    ResidualTooLarge {
        residual_us: f64,
        limit_us: f64,
        fit: SurfaceWaveFit,
    },
    #[error(transparent)]
    OutOfRange(#[from] CalibrationError),
}

impl Explain for AutoCalError {
    fn english(&self) -> String {
        match self {
            Self::PairCountMismatch { frame, geometry } => {
                format!("The frame has {frame} pairs, but the array geometry has {geometry}.")
            }
            Self::TooFewSpacings { found, needed } => format!(
                "Only {found} distinct pair spacings were found. Automatic calibration needs {needed}."
            ),
            Self::ResidualTooLarge {
                residual_us,
                limit_us,
                ..
            } => format!(
                "The direct-wave arrival times deviate from a straight line by {residual_us:.1} µs (limit {limit_us:.1} µs). There may be a surface crack or poor contact."
            ),
            Self::OutOfRange(error) => error.english(),
        }
    }
}

/// 포락선에서 직접파의 도달 시각을 찾는다. 탐색 구간의 첫 번째 큰 봉우리다.
fn first_arrival(envelope: &[f64], sample_rate: f64, spacing: f64) -> Option<f64> {
    // 음속 범위 1,000–4,000 m/s에서 직접파가 올 수 있는 구간에 영점 시간 여유를 더한다
    let lo = (spacing / 4000.0 * sample_rate).floor() as usize;
    let hi = (((spacing / 1000.0) + 100.0e-6) * sample_rate).ceil() as usize;
    let hi = hi.min(envelope.len().saturating_sub(1));
    if lo + 2 >= hi {
        return None;
    }
    let window = &envelope[lo..hi];
    let top = window.iter().copied().fold(0.0, f64::max);
    if top <= 0.0 {
        return None;
    }
    // 가장 큰 값의 5분의 1을 넘는 첫 봉우리. 직접파는 어느 에코보다 먼저 오므로, 뒤에
    // 더 큰 에코가 있어도 먼저 온 것을 고른다.
    let k = (lo + 1..hi).find(|&k| {
        envelope[k] >= 0.2 * top && envelope[k - 1] <= envelope[k] && envelope[k] >= envelope[k + 1]
    })?;
    let (y0, y1, y2) = (envelope[k - 1], envelope[k], envelope[k + 1]);
    let curvature = y0 - 2.0 * y1 + y2;
    let shift = if curvature < 0.0 {
        (0.5 * (y0 - y2) / curvature).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    Some((k as f64 + shift) / sample_rate)
}

/// 직접파의 도달 시각에 직선을 맞춘다. 잔차가 커도 결과를 돌려준다.
pub fn fit_surface_wave(
    frame: &AnalyticFrame,
    geometry: &ProbeGeometry,
    params: &SurfaceWaveParams,
) -> Result<SurfaceWaveFit, AutoCalError> {
    if frame.n_pairs() as usize != geometry.pair_count() {
        return Err(AutoCalError::PairCountMismatch {
            frame: frame.n_pairs(),
            geometry: geometry.pair_count(),
        });
    }
    let fs = frame.sample_rate().value();
    let mut points: Vec<(f64, f64)> = Vec::new();
    for (index, pair) in geometry.pair_list().iter().enumerate() {
        let Some(half) = geometry.half_spacing(*pair) else {
            continue;
        };
        let spacing = 2.0 * half.value();
        if spacing <= 0.0 || spacing > params.max_spacing.value() {
            continue;
        }
        let Some(envelope) = frame.envelope(index as u32) else {
            continue;
        };
        if let Some(time) = first_arrival(&envelope, fs, spacing) {
            points.push((spacing, time));
        }
    }

    // 서로 다른 간격이 충분해야 기울기를 구할 수 있다. 0.1 mm 안이면 같은 간격으로 본다.
    let mut spacings: Vec<i64> = points
        .iter()
        .map(|(d, _)| (d * 1.0e4).round() as i64)
        .collect();
    spacings.sort_unstable();
    spacings.dedup();
    if spacings.len() < params.min_spacings {
        return Err(AutoCalError::TooFewSpacings {
            found: spacings.len(),
            needed: params.min_spacings,
        });
    }

    // 최소제곱 직선 t = a + b·d
    let n = points.len() as f64;
    let mean_d = points.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_t = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sdd: f64 = points.iter().map(|p| (p.0 - mean_d).powi(2)).sum();
    let sdt: f64 = points.iter().map(|p| (p.0 - mean_d) * (p.1 - mean_t)).sum();
    let slope = sdt / sdd;
    let intercept = mean_t - slope * mean_d;
    let residual = (points
        .iter()
        .map(|(d, t)| (t - intercept - slope * d).powi(2))
        .sum::<f64>()
        / n)
        .sqrt();
    Ok(SurfaceWaveFit {
        velocity: MetersPerSecond::new(1.0 / slope),
        zero_time: Seconds::new(intercept),
        residual: Seconds::new(residual),
        pairs_used: points.len() as u32,
    })
}

/// 자동 교정(CAL-03). 잔차가 한계를 넘거나 값이 범위를 벗어나면 교정값을 내지 않는다.
/// 부르는 쪽은 그때 앞의 교정값을 그대로 쓰고 경고를 띄운다.
pub fn calibrate_surface_wave(
    frame: &AnalyticFrame,
    geometry: &ProbeGeometry,
    params: &SurfaceWaveParams,
) -> Result<Calibration, AutoCalError> {
    let fit = fit_surface_wave(frame, geometry, params)?;
    if fit.residual > params.max_residual || !fit.residual.is_finite() {
        return Err(AutoCalError::ResidualTooLarge {
            residual_us: fit.residual.as_micros(),
            limit_us: params.max_residual.as_micros(),
            fit,
        });
    }
    Ok(Calibration::new(
        fit.velocity,
        fit.zero_time,
        CalibrationMethod::SurfaceWave {
            residual: fit.residual,
            pairs_used: fit.pairs_used,
        },
    )?)
}

#[cfg(test)]
mod tests {
    use contomo_core::{Hertz, WaveMode};

    use super::*;

    const FS: f64 = 1.0e6;
    const N: usize = 1024;

    /// 신호 처리 크레이트의 모든 오류가 영어 문장을 낸다.
    #[test]
    fn nfr_11_every_dsp_error_has_an_english_sentence() {
        use contomo_core::{FrameError, VolumeError, has_hangul};

        use crate::array::ArrayError;
        use crate::preprocess::PreprocessError;

        let fit = SurfaceWaveFit {
            velocity: MetersPerSecond::new(3000.0),
            zero_time: Seconds::new(0.0),
            residual: Seconds::new(5.0e-6),
            pairs_used: 10,
        };
        let preprocess = [
            PreprocessError::EmptySignal,
            PreprocessError::BadBand {
                low: 10.0,
                high: 9.0e6,
                nyquist: 5.0e5,
            },
            PreprocessError::BadOrder,
            PreprocessError::BadMute,
            PreprocessError::LengthMismatch {
                expected: 4,
                actual: 3,
            },
        ];
        let mut errors: Vec<Box<dyn Explain>> = Vec::new();
        for error in preprocess {
            errors.push(Box::new(error));
            errors.push(Box::new(ArrayError::Preprocess(error)));
        }
        errors.extend([
            Box::new(ArrayError::Frame(FrameError::Empty)) as Box<dyn Explain>,
            Box::new(ArrayError::Volume(VolumeError::EmptyGrid)),
            Box::new(ArrayError::PairCountMismatch {
                frame: 2,
                geometry: 3,
            }),
            Box::new(AutoCalError::PairCountMismatch {
                frame: 2,
                geometry: 3,
            }),
            Box::new(AutoCalError::TooFewSpacings {
                found: 1,
                needed: 3,
            }),
            Box::new(AutoCalError::ResidualTooLarge {
                residual_us: 5.0,
                limit_us: 3.0,
                fit,
            }),
            Box::new(AutoCalError::OutOfRange(
                CalibrationError::VelocityOutOfRange(9000.0),
            )),
        ]);
        for error in &errors {
            let english = error.english();
            assert!(!english.is_empty(), "{error}");
            assert!(!has_hangul(&english), "{english}");
            assert!(has_hangul(&error.to_string()), "{error}");
        }
        let error = AutoCalError::TooFewSpacings {
            found: 1,
            needed: 3,
        };
        assert_eq!(
            error.to_string(),
            "간격이 서로 다른 쌍이 1가지뿐이다. 자동 교정에는 3가지가 필요하다"
        );
    }

    fn matrix() -> ProbeGeometry {
        let pitch = Meters::from_mm(30.0);
        ProbeGeometry::matrix(8, 4, pitch, pitch, WaveMode::Shear, Hertz::from_khz(50.0)).unwrap()
    }

    /// 쌍마다 직접파 하나(간격 30 mm에서 높이 1, 100 mm에서 0.3)와 그 뒤의 더 큰 에코 하나가
    /// 든 해석 신호 프레임.
    /// `delay`는 쌍 번호에 따라 직접파를 늦추는 시간[s]이다.
    fn frame(
        geometry: &ProbeGeometry,
        velocity: f64,
        zero: f64,
        delay: impl Fn(usize) -> f64,
    ) -> AnalyticFrame {
        let mut iq = Vec::new();
        for (index, pair) in geometry.pair_list().iter().enumerate() {
            let spacing = 2.0 * geometry.half_spacing(*pair).unwrap().value();
            let direct = zero + spacing / velocity + delay(index);
            let echo = zero + 0.6 / velocity;
            iq.extend((0..N).map(|i| {
                let t = i as f64 / FS;
                let bump =
                    |at: f64, height: f64| height * (-0.5 * ((t - at) * 50.0e3).powi(2)).exp();
                [(bump(direct, 0.03 / spacing) + bump(echo, 1.2)) as f32, 0.0]
            }));
        }
        AnalyticFrame::new(geometry.pair_count() as u32, N as u32, Hertz::new(FS), iq).unwrap()
    }

    #[test]
    fn cal_03_recovers_velocity_and_zero_time_from_direct_waves() {
        let geometry = matrix();
        for velocity in [2000.0, 2700.0, 3400.0] {
            let f = frame(&geometry, velocity, 16.0e-6, |_| 0.0);
            let cal = calibrate_surface_wave(&f, &geometry, &SurfaceWaveParams::default()).unwrap();
            let error = (cal.velocity().value() - velocity).abs() / velocity;
            assert!(error < 0.01, "{velocity}: {}", cal.velocity().value());
            assert!((cal.zero_time().as_micros() - 16.0).abs() < 1.0);
            let CalibrationMethod::SurfaceWave {
                residual,
                pairs_used,
            } = cal.method()
            else {
                panic!("방법이 표면파가 아니다");
            };
            assert!(residual.as_micros() < 0.5, "{}", residual.as_micros());
            // 간격 100 mm 이하의 쌍만 쓴다
            assert!(pairs_used > 50 && pairs_used < 496, "{pairs_used}");
        }
    }

    #[test]
    fn cal_03_large_residual_gives_no_calibration() {
        let geometry = matrix();
        // 쌍의 3분의 1에서 직접파가 14 µs 늦는다(균열을 돌아가는 경로)
        let f = frame(&geometry, 2700.0, 16.0e-6, |i| {
            if i % 3 == 0 { 14.0e-6 } else { 0.0 }
        });
        let result = calibrate_surface_wave(&f, &geometry, &SurfaceWaveParams::default());
        let Err(AutoCalError::ResidualTooLarge {
            residual_us,
            limit_us,
            ..
        }) = result
        else {
            panic!("잔차 오류가 나야 한다: {result:?}");
        };
        assert!(residual_us > limit_us && limit_us == 3.0, "{residual_us}");
    }

    #[test]
    fn cal_03_needs_several_different_spacings() {
        let pair = ProbeGeometry::single_pair(
            Meters::from_mm(30.0),
            WaveMode::Shear,
            Hertz::from_khz(50.0),
        );
        let f = frame(&pair, 2700.0, 16.0e-6, |_| 0.0);
        assert_eq!(
            calibrate_surface_wave(&f, &pair, &SurfaceWaveParams::default()),
            Err(AutoCalError::TooFewSpacings {
                found: 1,
                needed: 3
            })
        );
    }

    #[test]
    fn cal_03_velocity_outside_the_range_is_refused() {
        let geometry = matrix();
        let f = frame(&geometry, 4400.0, 16.0e-6, |_| 0.0);
        assert!(matches!(
            calibrate_surface_wave(&f, &geometry, &SurfaceWaveParams::default()),
            Err(AutoCalError::OutOfRange(
                CalibrationError::VelocityOutOfRange(_)
            )) | Err(AutoCalError::ResidualTooLarge { .. })
        ));
    }
}
