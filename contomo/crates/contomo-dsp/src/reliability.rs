//! 저면 에코 후보의 신뢰도(PRC-04, 설계 문서 6.5절).
//!
//! 포락선의 최댓값만 고르면 틀린 값에 아무 표시가 없다. 후보마다 아래 값을 계산해
//! 믿기 어려우면 두께 대신 "판독 불가"를 낸다.
//!
//! - 대비: 피크와 탐색 구간 중앙값의 비
//! - 경쟁 피크: 피크에서 떨어진 곳에 있는 두 번째로 큰 값과 피크의 비
//! - 다중 반사: 왕복 시간의 두 배 자리에 있는 값과 피크의 비
//! - 연속성: 이웃한 측정 위치의 에코 시각과의 차이

use contomo_core::{Hertz, Seconds};

use crate::echo::Echo;

/// 에코 후보 하나에서 잰 값
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EchoQuality {
    /// 피크와 탐색 구간 중앙값의 비[dB]
    pub contrast_db: f64,
    /// 가장 큰 경쟁 피크와 피크의 비(0–1). 1에 가까우면 어느 쪽이 저면인지 알 수 없다.
    pub rival_ratio: f64,
    /// 두 번째 저면 반사 자리의 값과 피크의 비. 그 자리가 기록 밖이면 `None`이다.
    pub multiple_ratio: Option<f64>,
    /// 피크가 양옆보다 큰 봉우리인가. 탐색 구간의 처음이나 끝에 걸린 최댓값은 봉우리가
    /// 아니라 다른 신호의 비탈이며, 그 구간에 에코가 없다는 뜻이다.
    pub is_local_peak: bool,
}

/// 에코 후보의 신뢰도 값을 계산한다.
///
/// `guard`는 한 에코가 차지하는 시간의 절반이다. 피크에서 이보다 가까운 값은 같은
/// 에코로 보고 경쟁 피크에서 뺀다.
pub fn assess(
    envelope: &[f64],
    sample_rate: Hertz,
    zero_time: Seconds,
    dead_time: Seconds,
    echo: &Echo,
    guard: Seconds,
) -> EchoQuality {
    let n = envelope.len();
    let start = (((zero_time + dead_time) * sample_rate).max(0.0).floor() as usize).min(n);
    let guard_samples = (guard * sample_rate).max(1.0).round() as usize;
    let lo = echo.index.saturating_sub(guard_samples).max(start);
    let hi = (echo.index + guard_samples + 1).min(n);
    let peak = echo.amplitude.max(f64::MIN_POSITIVE);

    let mut search: Vec<f64> = envelope[start..].to_vec();
    search.sort_by(f64::total_cmp);
    let median = if search.is_empty() {
        0.0
    } else {
        search[search.len() / 2]
    };
    let contrast_db = 20.0 * (peak / median.max(f64::MIN_POSITIVE)).log10();

    let max_of = |range: &[f64]| range.iter().copied().fold(0.0, f64::max);
    let rival = max_of(&envelope[start..lo]).max(max_of(&envelope[hi..]));

    // 두 번째 반사는 저면까지 한 번 더 다녀온 시각에 온다
    let second = zero_time + (echo.time - zero_time) * 2.0;
    let center = (second * sample_rate).round();
    let multiple_ratio = (center >= 0.0 && (center as usize) + guard_samples < n).then(|| {
        let center = center as usize;
        max_of(&envelope[center.saturating_sub(guard_samples)..=center + guard_samples]) / peak
    });

    let k = echo.index;
    let is_local_peak =
        k > start && k + 1 < n && envelope[k - 1] <= envelope[k] && envelope[k] >= envelope[k + 1];

    EchoQuality {
        contrast_db,
        rival_ratio: rival / peak,
        multiple_ratio,
        is_local_peak,
    }
}

/// 이웃한 측정 위치들의 에코 시각 중앙값과의 차이.
///
/// `times[index]`를 양옆 `half_window`개씩의 값과 견준다. 자기 자신과 에코가 없는
/// 자리(`None`)는 뺀다. 견줄 이웃이 둘보다 적으면 `None`이다. 줄 스캔처럼 위치 순서대로
/// 놓인 측정에 쓴다.
pub fn neighbor_gap(
    times: &[Option<Seconds>],
    index: usize,
    half_window: usize,
) -> Option<Seconds> {
    let own = (*times.get(index)?)?;
    let lo = index.saturating_sub(half_window);
    let hi = (index + half_window + 1).min(times.len());
    let mut others: Vec<f64> = (lo..hi)
        .filter(|i| *i != index)
        .filter_map(|i| times[i].map(Seconds::value))
        .collect();
    if others.len() < 2 {
        return None;
    }
    others.sort_by(f64::total_cmp);
    let n = others.len();
    let median = if n % 2 == 1 {
        others[n / 2]
    } else {
        0.5 * (others[n / 2 - 1] + others[n / 2])
    };
    Some(Seconds::new((own.value() - median).abs()))
}

/// 판독 불가로 보는 한계값.
///
/// 기본값은 BAM Pk266 공개 데이터의 분포를 보고 정했다. 같은 데이터로 잰 성능이므로
/// 다른 구조물에서는 달라질 수 있다. 근거는 `docs/phase1.md`에 있다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReliabilityLimits {
    /// 피크의 포락선 값이 이보다 작으면 에코가 없는 것으로 본다. 단위는 표본값(16 bit)이다.
    /// 신호가 전혀 들어오지 않을 때 계산 오차 속의 최댓값을 에코로 읽지 않기 위한 값이다.
    pub min_amplitude: f64,
    /// 대비가 이보다 낮으면 판독 불가
    pub min_contrast_db: f64,
    /// 경쟁 피크의 비가 이보다 크면 판독 불가
    pub max_rival_ratio: f64,
    /// 이웃 위치와의 에코 시각 차가 이보다 크면 판독 불가
    pub max_neighbor_gap: Seconds,
}

impl Default for ReliabilityLimits {
    fn default() -> Self {
        Self {
            min_amplitude: 4.0,
            min_contrast_db: 15.0,
            max_rival_ratio: 0.8,
            max_neighbor_gap: Seconds::new(10.0e-6),
        }
    }
}

/// 두께를 내지 않는 이유
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// 탐색 구간에 에코가 없다
    NoEcho,
    /// 에코가 배경과 구분되지 않는다
    LowContrast,
    /// 비슷한 크기의 에코가 또 있다
    Ambiguous,
    /// 이웃한 위치의 값과 맞지 않는다
    Discontinuous,
}

/// 에코 후보를 믿을 수 있는지 판정한다. 이웃이 없으면 연속성은 보지 않는다.
pub fn judge(
    quality: &EchoQuality,
    neighbor_gap: Option<Seconds>,
    limits: &ReliabilityLimits,
) -> Result<(), Unreadable> {
    if !quality.is_local_peak {
        Err(Unreadable::NoEcho)
    } else if quality.contrast_db < limits.min_contrast_db {
        Err(Unreadable::LowContrast)
    } else if quality.rival_ratio > limits.max_rival_ratio {
        Err(Unreadable::Ambiguous)
    } else if neighbor_gap.is_some_and(|gap| gap > limits.max_neighbor_gap) {
        Err(Unreadable::Discontinuous)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::echo::find_echo;

    const FS: Hertz = Hertz::new(2.0e6);

    fn bumps(n: usize, peaks: &[(f64, f64)]) -> Vec<f64> {
        (0..n)
            .map(|i| {
                0.01 + peaks
                    .iter()
                    .map(|(center, height)| {
                        height * (-0.5 * ((i as f64 - center) / 15.0).powi(2)).exp()
                    })
                    .sum::<f64>()
            })
            .collect()
    }

    fn quality(env: &[f64]) -> EchoQuality {
        let echo = find_echo(env, FS, Seconds::ZERO, Seconds::ZERO).unwrap();
        assess(
            env,
            FS,
            Seconds::ZERO,
            Seconds::ZERO,
            &echo,
            Seconds::from_micros(40.0),
        )
    }

    #[test]
    fn prc_04_clean_echo_has_high_contrast_and_no_rival() {
        let q = quality(&bumps(4000, &[(800.0, 1.0)]));
        assert!(q.contrast_db > 35.0, "{}", q.contrast_db);
        assert!(q.rival_ratio < 0.05, "{}", q.rival_ratio);
        // 두 배 자리(표본 1600)에는 바닥값뿐이다
        assert!(q.multiple_ratio.unwrap() < 0.05);
    }

    #[test]
    fn prc_04_rival_and_multiple_are_measured_against_the_peak() {
        let q = quality(&bumps(4000, &[(800.0, 1.0), (1300.0, 0.8), (1600.0, 0.3)]));
        assert!((q.rival_ratio - 0.81).abs() < 0.02, "{}", q.rival_ratio);
        assert!((q.multiple_ratio.unwrap() - 0.31).abs() < 0.02);
    }

    #[test]
    fn prc_04_a_maximum_on_the_edge_of_the_search_is_not_a_peak() {
        let env = bumps(4000, &[(300.0, 1.0)]);
        assert!(quality(&env).is_local_peak);
        // 봉우리의 내리막에서 탐색을 시작하면 최댓값이 구간의 첫 표본에 걸린다
        let dead = Seconds::from_micros(160.0);
        let echo = find_echo(&env, FS, Seconds::ZERO, dead).unwrap();
        assert_eq!(echo.index, 320);
        let q = assess(
            &env,
            FS,
            Seconds::ZERO,
            dead,
            &echo,
            Seconds::from_micros(40.0),
        );
        assert!(!q.is_local_peak);
        // 기록의 마지막 표본에 걸린 최댓값도 마찬가지다
        let mut rising = bumps(4000, &[]);
        rising[3999] = 5.0;
        assert!(!quality(&rising).is_local_peak);
    }

    #[test]
    fn prc_04_multiple_is_unknown_when_it_falls_outside_the_record() {
        let q = quality(&bumps(4000, &[(2500.0, 1.0)]));
        assert_eq!(q.multiple_ratio, None);
    }

    #[test]
    fn prc_04_neighbor_gap_compares_with_the_median_of_neighbors() {
        let us = |v: &[f64]| -> Vec<Option<Seconds>> {
            v.iter().map(|x| Some(Seconds::from_micros(*x))).collect()
        };
        let times = us(&[440.0, 441.0, 300.0, 442.0, 443.0]);
        // 가운데 값만 튄다
        let gap = neighbor_gap(&times, 2, 2).unwrap();
        assert!((gap.as_micros() - 141.5).abs() < 1e-9);
        // 튀는 이웃 하나는 중앙값을 흔들지 못한다
        let gap = neighbor_gap(&times, 1, 2).unwrap();
        assert!((gap.as_micros() - 1.0).abs() < 1e-9);
        assert_eq!(neighbor_gap(&us(&[1.0, 2.0]), 0, 2), None);
        assert_eq!(neighbor_gap(&times, 9, 2), None);

        // 에코가 없는 자리는 이웃으로 세지 않고, 그 자리 자신의 값도 없다
        let mut holes = times.clone();
        holes[2] = None;
        assert_eq!(neighbor_gap(&holes, 2, 2), None);
        // 441을 남은 이웃 440과 442의 중앙값 441과 견준다
        let gap = neighbor_gap(&holes, 1, 2).unwrap();
        assert!(gap.as_micros().abs() < 1e-9);
    }

    #[test]
    fn prc_04_judge_gives_the_first_failing_reason() {
        let limits = ReliabilityLimits::default();
        let good = EchoQuality {
            contrast_db: 24.0,
            rival_ratio: 0.4,
            multiple_ratio: None,
            is_local_peak: true,
        };
        let near = Some(Seconds::from_micros(2.0));
        assert_eq!(judge(&good, near, &limits), Ok(()));
        assert_eq!(judge(&good, None, &limits), Ok(()));

        let faint = EchoQuality {
            contrast_db: 14.9,
            rival_ratio: 0.95,
            ..good
        };
        assert_eq!(judge(&faint, near, &limits), Err(Unreadable::LowContrast));
        let twin = EchoQuality {
            rival_ratio: 0.81,
            ..good
        };
        assert_eq!(judge(&twin, near, &limits), Err(Unreadable::Ambiguous));
        let far = Some(Seconds::from_micros(10.1));
        assert_eq!(judge(&good, far, &limits), Err(Unreadable::Discontinuous));
        let slope = EchoQuality {
            is_local_peak: false,
            ..good
        };
        assert_eq!(judge(&slope, near, &limits), Err(Unreadable::NoEcho));
    }
}
