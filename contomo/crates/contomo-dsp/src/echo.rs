//! 포락선에서 에코 피크를 찾는다. 저면 에코 검출과 게이트(UI-02)가 같은 함수를 쓴다.

use contomo_core::{Hertz, Seconds};

/// 찾은 피크
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Echo {
    /// 피크의 시각. 표본 0번이 기준이며 표본 사이를 포물선으로 보간한 값이다.
    pub time: Seconds,
    /// 피크 표본의 포락선 값
    pub amplitude: f64,
    /// 피크 표본의 번호
    pub index: usize,
}

/// 표본 번호 구간 `[start, end)`에서 가장 큰 포락선 값을 찾는다.
///
/// 구간이 비었거나 포락선 밖이면 `None`이다.
pub fn peak_in(envelope: &[f64], sample_rate: Hertz, start: usize, end: usize) -> Option<Echo> {
    let end = end.min(envelope.len());
    if start >= end {
        return None;
    }
    let (offset, &amplitude) = envelope[start..end]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    let index = start + offset;

    // 피크와 양옆 표본을 지나는 포물선의 꼭짓점
    let mut position = index as f64;
    if index > 0 && index + 1 < envelope.len() {
        let (y0, y1, y2) = (envelope[index - 1], envelope[index], envelope[index + 1]);
        let curvature = y0 - 2.0 * y1 + y2;
        if curvature < 0.0 {
            // 탐색 구간의 끝에 걸린 피크는 꼭짓점이 멀리 나갈 수 있어 반 표본으로 제한한다
            position += (0.5 * (y0 - y2) / curvature).clamp(-0.5, 0.5);
        }
    }
    Some(Echo {
        time: Seconds::new(position / sample_rate.value()),
        amplitude,
        index,
    })
}

/// 시각 구간 `[start, end)`에서 가장 큰 포락선 값을 찾는다.
pub fn peak_between(
    envelope: &[f64],
    sample_rate: Hertz,
    start: Seconds,
    end: Seconds,
) -> Option<Echo> {
    let index_of = |t: Seconds| (t * sample_rate).max(0.0).floor() as usize;
    peak_in(envelope, sample_rate, index_of(start), index_of(end))
}

/// 영점 시간과 불감대가 지난 뒤의 가장 큰 피크. 저면 에코의 후보다.
pub fn find_echo(
    envelope: &[f64],
    sample_rate: Hertz,
    zero_time: Seconds,
    dead_time: Seconds,
) -> Option<Echo> {
    let start = ((zero_time + dead_time) * sample_rate).max(0.0).floor() as usize;
    peak_in(envelope, sample_rate, start, envelope.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: Hertz = Hertz::new(2.0e6);

    /// 중심이 `center`번 표본(실수)인 가우스 봉우리
    fn bump(n: usize, center: f64, height: f64) -> Vec<f64> {
        (0..n)
            .map(|i| height * (-0.5 * ((i as f64 - center) / 12.0).powi(2)).exp())
            .collect()
    }

    #[test]
    fn echo_interpolates_between_samples() {
        let env = bump(1000, 400.3, 5.0);
        let echo = find_echo(&env, FS, Seconds::ZERO, Seconds::ZERO).unwrap();
        assert_eq!(echo.index, 400);
        assert!(((echo.time * FS) - 400.3).abs() < 0.01);
        assert!((echo.amplitude - env[400]).abs() < 1e-12);
    }

    #[test]
    fn echo_skips_the_dead_zone() {
        // 앞의 큰 봉우리는 송신 누설, 뒤의 작은 봉우리가 저면 에코다
        let env: Vec<f64> = bump(2000, 60.0, 100.0)
            .iter()
            .zip(bump(2000, 900.0, 3.0))
            .map(|(a, b)| a + b)
            .collect();
        let all = find_echo(&env, FS, Seconds::ZERO, Seconds::ZERO).unwrap();
        assert_eq!(all.index, 60);
        let after = find_echo(
            &env,
            FS,
            Seconds::from_micros(29.0),
            Seconds::from_micros(150.0),
        )
        .unwrap();
        assert_eq!(after.index, 900);
    }

    #[test]
    fn echo_returns_none_outside_the_record() {
        let env = bump(100, 50.0, 1.0);
        assert_eq!(
            find_echo(&env, FS, Seconds::ZERO, Seconds::from_micros(60.0)),
            None
        );
        assert_eq!(peak_in(&env, FS, 10, 10), None);
        assert_eq!(peak_in(&[], FS, 0, 10), None);
    }

    #[test]
    fn ui_02_gate_peak_is_limited_to_the_gate() {
        let env: Vec<f64> = bump(2000, 300.0, 8.0)
            .iter()
            .zip(bump(2000, 1200.0, 5.0))
            .map(|(a, b)| a + b)
            .collect();
        let gate = |a: f64, b: f64| {
            peak_between(&env, FS, Seconds::from_micros(a), Seconds::from_micros(b)).unwrap()
        };
        let first = gate(100.0, 200.0);
        let second = gate(500.0, 700.0);
        assert_eq!((first.index, second.index), (300, 1200));
        let difference = second.time - first.time;
        assert!((difference.as_micros() - 450.0).abs() < 0.01);
    }
}
