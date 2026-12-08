//! 전처리(PRC-01, 설계 문서 6.1절의 1–3번).
//!
//! 1. 직류 성분을 빼고 포화한 표본을 센다.
//! 2. FFT 한 번으로 대역통과와 해석 신호 변환을 한다. 위상 지연이 없다.
//! 3. 표면 직접파가 도달하는 앞 구간을 줄인다.
//!
//! 대역통과의 이득은 버터워스 대역통과 필터를 앞뒤로 한 번씩 통과시킨 것(영위상
//! 필터링)과 같은 크기 응답이다. `order`차 원형 필터를 쌍일차 변환한 디지털 필터의
//! 크기 제곱을 닫힌 식으로 계산한다.
//!
//! ```text
//! G(f) = 1 / (1 + ((Ω² − Ω₁Ω₂) / ((Ω₂ − Ω₁) Ω))^(2·order)),   Ω = tan(π f / fs)
//! ```
//!
//! 순환 겹침을 막으려고 신호 길이의 두 배 이상인 2의 거듭제곱 길이로 0을 채워 변환한다.
//! 같은 정의를 NumPy와 SciPy로 계산하는 기준 구현이 `tools/make_reference_vectors.py`다.

use std::sync::Arc;

use contomo_core::{Hertz, Seconds};
use rustfft::num_complex::Complex64;
use rustfft::{Fft, FftPlanner};

/// 표면 직접파 억제. `end`까지는 0, 그 뒤 `taper` 동안 코사인 곡선으로 1까지 올린다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceMute {
    pub end: Seconds,
    pub taper: Seconds,
}

/// 전처리 조건
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreprocessParams {
    pub band_low: Hertz,
    pub band_high: Hertz,
    /// 버터워스 원형 필터의 차수
    pub order: u32,
    pub surface_mute: Option<SurfaceMute>,
}

impl PreprocessParams {
    /// 중심 주파수의 0.5–1.5배를 통과시키는 기본 조건(설계 문서 6.1절)
    pub fn around(center: Hertz) -> Self {
        Self {
            band_low: center * 0.5,
            band_high: center * 1.5,
            order: 4,
            surface_mute: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum PreprocessError {
    #[error("신호가 비어 있다")]
    EmptySignal,
    #[error("통과 대역 {low}–{high} Hz가 0과 나이퀴스트 주파수 {nyquist} Hz 사이에 있지 않다")]
    BadBand { low: f64, high: f64, nyquist: f64 },
    #[error("필터 차수는 1 이상이어야 한다")]
    BadOrder,
    #[error("표면파 억제 구간이 음수다")]
    BadMute,
    #[error("표본이 {actual}개인데 {expected}개로 준비한 전처리기다")]
    LengthMismatch { expected: usize, actual: usize },
}

impl contomo_core::Explain for PreprocessError {
    fn english(&self) -> String {
        match self {
            Self::EmptySignal => "The signal is empty.".to_string(),
            Self::BadBand { low, high, nyquist } => format!(
                "The passband {low}–{high} Hz is not between 0 and the Nyquist frequency {nyquist} Hz."
            ),
            Self::BadOrder => "The filter order must be at least 1.".to_string(),
            Self::BadMute => "The surface-wave mute interval is negative.".to_string(),
            Self::LengthMismatch { expected, actual } => format!(
                "There are {actual} samples, but the preprocessor was prepared for {expected}."
            ),
        }
    }
}

/// 전처리한 파형 하나
#[derive(Clone, Debug, PartialEq)]
pub struct Trace {
    sample_rate: Hertz,
    analytic: Vec<Complex64>,
    saturated: usize,
}

impl Trace {
    pub fn sample_rate(&self) -> Hertz {
        self.sample_rate
    }

    /// 해석 신호. 실수부가 대역통과한 파형이다.
    pub fn analytic(&self) -> &[Complex64] {
        &self.analytic
    }

    /// 포락선(해석 신호의 크기)
    pub fn envelope(&self) -> Vec<f64> {
        self.analytic.iter().map(|c| c.norm()).collect()
    }

    /// 포화한 표본의 수. 0이 아니면 이득이 너무 크다.
    pub fn saturated_samples(&self) -> usize {
        self.saturated
    }

    pub fn len(&self) -> usize {
        self.analytic.len()
    }

    pub fn is_empty(&self) -> bool {
        self.analytic.is_empty()
    }

    /// 표본 번호의 시각
    pub fn time_of(&self, index: f64) -> Seconds {
        Seconds::new(index / self.sample_rate.value())
    }
}

/// 버터워스 대역통과의 영위상 이득 `G(f)`
pub fn band_gain(f: Hertz, sample_rate: Hertz, params: &PreprocessParams) -> f64 {
    let warp = |x: Hertz| (std::f64::consts::PI * (x / sample_rate)).tan();
    let (w, w1, w2) = (warp(f), warp(params.band_low), warp(params.band_high));
    if w <= 0.0 || !w.is_finite() {
        return 0.0;
    }
    let ratio = (w * w - w1 * w2) / ((w2 - w1) * w);
    1.0 / (1.0 + ratio.powi(2 * params.order as i32))
}

/// 길이와 조건이 정해진 전처리기. FFT 계획과 이득 표를 한 번만 만든다.
pub struct Preprocessor {
    n: usize,
    sample_rate: Hertz,
    /// 주파수 칸마다 곱하는 값. 해석 신호 변환과 역변환의 1/M을 함께 담는다.
    gain: Vec<f64>,
    /// 표본마다 곱하는 표면파 억제 창
    mute: Option<Vec<f64>>,
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
    buffer: Vec<Complex64>,
    scratch: Vec<Complex64>,
}

impl Preprocessor {
    pub fn new(
        n_samples: usize,
        sample_rate: Hertz,
        params: &PreprocessParams,
    ) -> Result<Self, PreprocessError> {
        if n_samples == 0 {
            return Err(PreprocessError::EmptySignal);
        }
        let nyquist = sample_rate / 2.0;
        let band_ok = params.band_low.value() > 0.0
            && params.band_low < params.band_high
            && params.band_high < nyquist;
        if !band_ok {
            return Err(PreprocessError::BadBand {
                low: params.band_low.value(),
                high: params.band_high.value(),
                nyquist: nyquist.value(),
            });
        }
        if params.order == 0 {
            return Err(PreprocessError::BadOrder);
        }

        let m = (2 * n_samples).next_power_of_two();
        let mut gain = vec![0.0; m];
        for (k, g) in gain.iter_mut().enumerate().take(m / 2).skip(1) {
            let f = sample_rate * (k as f64 / m as f64);
            // 양의 주파수만 두 배로 남기면 해석 신호가 된다
            *g = 2.0 * band_gain(f, sample_rate, params) / m as f64;
        }

        let mute = match params.surface_mute {
            None => None,
            Some(mute) => {
                if mute.end.value() < 0.0 || mute.taper.value() < 0.0 {
                    return Err(PreprocessError::BadMute);
                }
                let window = (0..n_samples)
                    .map(|i| {
                        let t = i as f64 / sample_rate.value() - mute.end.value();
                        if t <= 0.0 {
                            0.0
                        } else if t < mute.taper.value() {
                            0.5 * (1.0 - (std::f64::consts::PI * t / mute.taper.value()).cos())
                        } else {
                            1.0
                        }
                    })
                    .collect();
                Some(window)
            }
        };

        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(m);
        let inverse = planner.plan_fft_inverse(m);
        let scratch_len = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        Ok(Self {
            n: n_samples,
            sample_rate,
            gain,
            mute,
            forward,
            inverse,
            buffer: vec![Complex64::ZERO; m],
            scratch: vec![Complex64::ZERO; scratch_len],
        })
    }

    pub fn n_samples(&self) -> usize {
        self.n
    }

    pub fn sample_rate(&self) -> Hertz {
        self.sample_rate
    }

    /// 원시 파형 하나를 전처리한다.
    pub fn process(&mut self, raw: &[i16]) -> Result<Trace, PreprocessError> {
        if raw.len() != self.n {
            return Err(PreprocessError::LengthMismatch {
                expected: self.n,
                actual: raw.len(),
            });
        }
        let saturated = raw
            .iter()
            .filter(|&&s| s == i16::MAX || s == i16::MIN)
            .count();
        let mean = raw.iter().map(|&s| f64::from(s)).sum::<f64>() / self.n as f64;

        for (slot, &s) in self.buffer.iter_mut().zip(raw) {
            *slot = Complex64::new(f64::from(s) - mean, 0.0);
        }
        self.buffer[self.n..].fill(Complex64::ZERO);

        self.forward
            .process_with_scratch(&mut self.buffer, &mut self.scratch);
        for (bin, g) in self.buffer.iter_mut().zip(&self.gain) {
            *bin *= *g;
        }
        self.inverse
            .process_with_scratch(&mut self.buffer, &mut self.scratch);

        let mut analytic = self.buffer[..self.n].to_vec();
        if let Some(window) = &self.mute {
            for (c, w) in analytic.iter_mut().zip(window) {
                *c *= *w;
            }
        }
        Ok(Trace {
            sample_rate: self.sample_rate,
            analytic,
            saturated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: Hertz = Hertz::new(2.0e6);

    fn tone(n: usize, f: f64, amplitude: f64, offset: f64) -> Vec<i16> {
        (0..n)
            .map(|i| {
                let t = i as f64 / FS.value();
                (offset + amplitude * (std::f64::consts::TAU * f * t).sin()).round() as i16
            })
            .collect()
    }

    #[test]
    fn prc_01_band_gain_is_one_at_center_and_half_at_the_edges() {
        let p = PreprocessParams::around(Hertz::from_khz(50.0));
        // 쌍일차 변환의 중심은 두 경계의 (왜곡된) 기하 평균이다
        let center = Hertz::new(43_300.0);
        assert!(band_gain(center, FS, &p) > 0.999);
        assert!((band_gain(p.band_low, FS, &p) - 0.5).abs() < 1e-9);
        assert!((band_gain(p.band_high, FS, &p) - 0.5).abs() < 1e-9);
        assert!(band_gain(Hertz::from_khz(5.0), FS, &p) < 1e-6);
        assert!(band_gain(Hertz::from_khz(400.0), FS, &p) < 1e-6);
        assert_eq!(band_gain(Hertz::ZERO, FS, &p), 0.0);
    }

    #[test]
    fn prc_01_removes_dc_and_keeps_an_in_band_tone() {
        let n = 4000;
        let raw = tone(n, 50e3, 1000.0, 300.0);
        let mut pre =
            Preprocessor::new(n, FS, &PreprocessParams::around(Hertz::from_khz(50.0))).unwrap();
        let trace = pre.process(&raw).unwrap();
        assert_eq!(trace.len(), n);
        assert_eq!(trace.saturated_samples(), 0);

        // 가장자리를 뺀 가운데에서 포락선은 진폭과 같고, 실수부는 직류가 빠진 원래 파형이다
        let env = trace.envelope();
        for i in 1000..3000 {
            assert!((env[i] - 1000.0).abs() < 5.0, "{i}: {}", env[i]);
            let expected = f64::from(raw[i]) - 300.0;
            assert!((trace.analytic()[i].re - expected).abs() < 5.0, "{i}");
        }
    }

    #[test]
    fn prc_01_rejects_out_of_band_tones() {
        let n = 4000;
        let mut pre =
            Preprocessor::new(n, FS, &PreprocessParams::around(Hertz::from_khz(50.0))).unwrap();
        for f in [5e3, 300e3] {
            let env = pre.process(&tone(n, f, 1000.0, 0.0)).unwrap().envelope();
            let peak = env[1000..3000].iter().copied().fold(0.0, f64::max);
            assert!(peak < 5.0, "{f} Hz: {peak}");
        }
    }

    #[test]
    fn prc_01_counts_saturated_samples() {
        let mut raw = tone(512, 50e3, 100.0, 0.0);
        raw[10] = i16::MAX;
        raw[11] = i16::MIN;
        let mut pre =
            Preprocessor::new(512, FS, &PreprocessParams::around(Hertz::from_khz(50.0))).unwrap();
        assert_eq!(pre.process(&raw).unwrap().saturated_samples(), 2);
    }

    #[test]
    fn prc_01_surface_mute_zeroes_the_start_and_leaves_the_rest() {
        let n = 4000;
        let raw = tone(n, 50e3, 1000.0, 0.0);
        let base = PreprocessParams::around(Hertz::from_khz(50.0));
        let muted = PreprocessParams {
            surface_mute: Some(SurfaceMute {
                end: Seconds::from_micros(100.0),
                taper: Seconds::from_micros(50.0),
            }),
            ..base
        };
        let plain = Preprocessor::new(n, FS, &base)
            .unwrap()
            .process(&raw)
            .unwrap();
        let cut = Preprocessor::new(n, FS, &muted)
            .unwrap()
            .process(&raw)
            .unwrap();
        // 100 µs = 표본 200번까지 0, 150 µs = 표본 300번부터 그대로
        assert!(cut.analytic()[..=200].iter().all(|c| c.norm() == 0.0));
        let half = cut.analytic()[250].norm() / plain.analytic()[250].norm();
        assert!((half - 0.5).abs() < 1e-9);
        assert_eq!(&cut.analytic()[300..], &plain.analytic()[300..]);
    }

    #[test]
    fn prc_01_rejects_bad_conditions() {
        let good = PreprocessParams::around(Hertz::from_khz(50.0));
        assert!(matches!(
            Preprocessor::new(0, FS, &good),
            Err(PreprocessError::EmptySignal)
        ));
        let above_nyquist = PreprocessParams {
            band_high: Hertz::new(1.0e6),
            ..good
        };
        assert!(matches!(
            Preprocessor::new(64, FS, &above_nyquist),
            Err(PreprocessError::BadBand { .. })
        ));
        let mut pre = Preprocessor::new(64, FS, &good).unwrap();
        assert_eq!(
            pre.process(&[0; 63]),
            Err(PreprocessError::LengthMismatch {
                expected: 64,
                actual: 63
            })
        );
    }
}
