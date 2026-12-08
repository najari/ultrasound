//! 원시 프레임. 한 번의 수집에서 모든 송수신 쌍이 받은 파형이다(설계 문서 5.1절).
//!
//! 원시 프레임은 만든 뒤 고치지 않는다.

use crate::units::{Hertz, Seconds};

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum FrameError {
    #[error("쌍 수와 표본 수는 0일 수 없다")]
    Empty,
    #[error("표본이 {actual}개인데 쌍 {pairs} × 표본 {samples} = {expected}개여야 한다")]
    LengthMismatch {
        pairs: u32,
        samples: u32,
        expected: usize,
        actual: usize,
    },
    #[error("표본화 주파수 {0} Hz는 쓸 수 없다")]
    BadSampleRate(f64),
}

impl crate::Explain for FrameError {
    fn english(&self) -> String {
        match self {
            Self::Empty => "The number of pairs and samples cannot be 0.".to_string(),
            Self::LengthMismatch {
                pairs,
                samples,
                expected,
                actual,
            } => format!(
                "There are {actual} samples, but there should be {pairs} pairs × {samples} samples = {expected}."
            ),
            Self::BadSampleRate(rate) => format!("The sampling rate {rate} Hz cannot be used."),
        }
    }
}

/// 원시 프레임. 파형은 `[쌍, 표본]` 순서의 16 bit 정수다.
#[derive(Clone, Debug, PartialEq)]
pub struct RawFrame {
    seq: u64,
    n_pairs: u32,
    n_samples: u32,
    sample_rate: Hertz,
    trigger_delay: Seconds,
    gain_db: f32,
    samples: Vec<i16>,
}

impl RawFrame {
    pub fn new(
        seq: u64,
        n_pairs: u32,
        n_samples: u32,
        sample_rate: Hertz,
        samples: Vec<i16>,
    ) -> Result<Self, FrameError> {
        if n_pairs == 0 || n_samples == 0 {
            return Err(FrameError::Empty);
        }
        let expected = n_pairs as usize * n_samples as usize;
        if samples.len() != expected {
            return Err(FrameError::LengthMismatch {
                pairs: n_pairs,
                samples: n_samples,
                expected,
                actual: samples.len(),
            });
        }
        if !(sample_rate.is_finite() && sample_rate.value() > 0.0) {
            return Err(FrameError::BadSampleRate(sample_rate.value()));
        }
        Ok(Self {
            seq,
            n_pairs,
            n_samples,
            sample_rate,
            trigger_delay: Seconds::ZERO,
            gain_db: 0.0,
            samples,
        })
    }

    /// 송신 트리거부터 첫 표본까지의 지연을 붙인다.
    pub fn with_trigger_delay(mut self, delay: Seconds) -> Self {
        self.trigger_delay = delay;
        self
    }

    /// 수집할 때 적용한 아날로그 이득을 붙인다.
    pub fn with_gain_db(mut self, gain_db: f32) -> Self {
        self.gain_db = gain_db;
        self
    }

    /// 번호만 바꾼 사본. 파일 재생이 순번을 다시 매길 때 쓴다.
    pub fn with_seq(mut self, seq: u64) -> Self {
        self.seq = seq;
        self
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn n_pairs(&self) -> u32 {
        self.n_pairs
    }

    pub fn n_samples(&self) -> u32 {
        self.n_samples
    }

    pub fn sample_rate(&self) -> Hertz {
        self.sample_rate
    }

    pub fn trigger_delay(&self) -> Seconds {
        self.trigger_delay
    }

    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// 모든 쌍의 표본. `[쌍, 표본]` 순서다.
    pub fn samples(&self) -> &[i16] {
        &self.samples
    }

    /// 쌍 하나의 파형
    pub fn pair(&self, index: u32) -> Option<&[i16]> {
        if index >= self.n_pairs {
            return None;
        }
        let start = index as usize * self.n_samples as usize;
        self.samples.get(start..start + self.n_samples as usize)
    }

    /// 기록한 시간의 길이
    pub fn duration(&self) -> Seconds {
        Seconds::new(f64::from(self.n_samples) / self.sample_rate.value())
    }
}

/// 전처리한 프레임. 쌍마다의 해석 신호이며 재구성의 입력이다.
///
/// 값은 `[쌍, 표본]` 순서의 `[실수부, 허수부]`다.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalyticFrame {
    n_pairs: u32,
    n_samples: u32,
    sample_rate: Hertz,
    iq: Vec<[f32; 2]>,
    saturated: usize,
}

impl AnalyticFrame {
    pub fn new(
        n_pairs: u32,
        n_samples: u32,
        sample_rate: Hertz,
        iq: Vec<[f32; 2]>,
    ) -> Result<Self, FrameError> {
        if n_pairs == 0 || n_samples == 0 {
            return Err(FrameError::Empty);
        }
        let expected = n_pairs as usize * n_samples as usize;
        if iq.len() != expected {
            return Err(FrameError::LengthMismatch {
                pairs: n_pairs,
                samples: n_samples,
                expected,
                actual: iq.len(),
            });
        }
        if !(sample_rate.is_finite() && sample_rate.value() > 0.0) {
            return Err(FrameError::BadSampleRate(sample_rate.value()));
        }
        Ok(Self {
            n_pairs,
            n_samples,
            sample_rate,
            iq,
            saturated: 0,
        })
    }

    /// 원시 파형에서 센 포화 표본의 수를 붙인다.
    pub fn with_saturated(mut self, saturated: usize) -> Self {
        self.saturated = saturated;
        self
    }

    pub fn n_pairs(&self) -> u32 {
        self.n_pairs
    }

    pub fn n_samples(&self) -> u32 {
        self.n_samples
    }

    pub fn sample_rate(&self) -> Hertz {
        self.sample_rate
    }

    pub fn iq(&self) -> &[[f32; 2]] {
        &self.iq
    }

    /// 쌍 하나의 해석 신호를 고칠 수 있게 내준다. 표면파 억제처럼 표본마다 가중을 곱할 때 쓴다.
    pub fn pair_mut(&mut self, index: u32) -> Option<&mut [[f32; 2]]> {
        if index >= self.n_pairs {
            return None;
        }
        let start = index as usize * self.n_samples as usize;
        self.iq.get_mut(start..start + self.n_samples as usize)
    }

    pub fn saturated_samples(&self) -> usize {
        self.saturated
    }

    /// 쌍 하나의 해석 신호
    pub fn pair(&self, index: u32) -> Option<&[[f32; 2]]> {
        if index >= self.n_pairs {
            return None;
        }
        let start = index as usize * self.n_samples as usize;
        self.iq.get(start..start + self.n_samples as usize)
    }

    /// 쌍 하나의 포락선
    pub fn envelope(&self, index: u32) -> Option<Vec<f64>> {
        Some(
            self.pair(index)?
                .iter()
                .map(|[re, im]| f64::from(*re).hypot(f64::from(*im)))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_checks_its_shape() {
        let fs = Hertz::new(2e6);
        assert_eq!(
            RawFrame::new(0, 2, 3, fs, vec![0; 5]),
            Err(FrameError::LengthMismatch {
                pairs: 2,
                samples: 3,
                expected: 6,
                actual: 5
            })
        );
        assert_eq!(RawFrame::new(0, 0, 3, fs, vec![]), Err(FrameError::Empty));
        assert_eq!(
            RawFrame::new(0, 1, 1, Hertz::new(0.0), vec![0]),
            Err(FrameError::BadSampleRate(0.0))
        );
    }

    #[test]
    fn frame_gives_each_pair_its_own_slice() {
        let frame = RawFrame::new(7, 2, 3, Hertz::new(2e6), vec![1, 2, 3, 4, 5, 6]).unwrap();
        assert_eq!(frame.seq(), 7);
        assert_eq!(frame.pair(0), Some(&[1i16, 2, 3][..]));
        assert_eq!(frame.pair(1), Some(&[4i16, 5, 6][..]));
        assert_eq!(frame.pair(2), None);
        assert!((frame.duration().as_micros() - 1.5).abs() < 1e-9);
    }
}
