//! 포락선에서 두께 판독까지(PRC-04).
//!
//! 한 위치의 측정은 두 걸음이다. 먼저 포락선에서 저면 에코 후보와 신뢰도 값을 얻고
//! ([`candidate`]), 그다음 이웃 위치의 후보와 견줘 두께 또는 "판독 불가"를 낸다
//! ([`read_line`]).

use contomo_core::{Calibration, Hertz, Meters, Scan, Seconds};

use crate::echo::{Echo, find_echo};
use crate::preprocess::{PreprocessError, PreprocessParams, Preprocessor};
use crate::reliability::{EchoQuality, ReliabilityLimits, Unreadable, assess, judge, neighbor_gap};
use crate::thickness::thickness_from_echo;

/// 두께 산출 조건
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThicknessParams {
    /// 불감대. 영점 시간에서 이만큼 지난 뒤부터 저면 에코를 찾는다.
    pub dead_time: Seconds,
    /// 한 에코가 차지하는 시간의 절반
    pub echo_guard: Seconds,
    /// 연속성을 볼 때 양옆으로 견주는 위치의 수
    pub neighbors: usize,
    pub limits: ReliabilityLimits,
}

impl Default for ThicknessParams {
    fn default() -> Self {
        Self {
            dead_time: Seconds::new(150.0e-6),
            echo_guard: Seconds::new(40.0e-6),
            neighbors: 3,
            limits: ReliabilityLimits::default(),
        }
    }
}

/// 저면 에코 후보와 그 신뢰도 값
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub echo: Echo,
    pub quality: EchoQuality,
}

/// 판독 결과
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading {
    Thickness(Meters),
    Unreadable(Unreadable),
}

impl Reading {
    pub fn thickness(self) -> Option<Meters> {
        match self {
            Self::Thickness(d) => Some(d),
            Self::Unreadable(_) => None,
        }
    }
}

/// 포락선에서 저면 에코 후보를 찾는다. 탐색 구간이 기록 밖이면 `None`이다.
pub fn candidate(
    envelope: &[f64],
    sample_rate: Hertz,
    calibration: &Calibration,
    params: &ThicknessParams,
) -> Option<Candidate> {
    let zero = calibration.zero_time();
    let echo = find_echo(envelope, sample_rate, zero, params.dead_time)?;
    let quality = assess(
        envelope,
        sample_rate,
        zero,
        params.dead_time,
        &echo,
        params.echo_guard,
    );
    Some(Candidate { echo, quality })
}

/// 위치 순서대로 놓인 후보들을 판독한다. 이웃한 위치끼리 에코 시각을 견준다.
pub fn read_line(
    candidates: &[Option<Candidate>],
    calibration: &Calibration,
    half_spacing: Meters,
    params: &ThicknessParams,
) -> Vec<Reading> {
    let times: Vec<Option<Seconds>> = candidates.iter().map(|c| c.map(|c| c.echo.time)).collect();
    candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            let Some(candidate) = candidate else {
                return Reading::Unreadable(Unreadable::NoEcho);
            };
            if candidate.echo.amplitude < params.limits.min_amplitude {
                return Reading::Unreadable(Unreadable::NoEcho);
            }
            let gap = neighbor_gap(&times, index, params.neighbors);
            match judge(&candidate.quality, gap, &params.limits) {
                Ok(()) => Reading::Thickness(thickness_from_echo(
                    candidate.echo.time,
                    calibration,
                    half_spacing,
                )),
                Err(reason) => Reading::Unreadable(reason),
            }
        })
        .collect()
}

/// 이웃이 없는 측정 하나를 판독한다. 연속성은 보지 않는다.
pub fn read_single(
    candidate: Option<&Candidate>,
    calibration: &Calibration,
    half_spacing: Meters,
    params: &ThicknessParams,
) -> Reading {
    read_line(&[candidate.copied()], calibration, half_spacing, params)[0]
}

/// 스캔 하나의 에코 후보와 판독
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanReading {
    pub candidate: Option<Candidate>,
    pub reading: Reading,
}

/// 같은 줄에 놓인 스캔인가. Y 좌표와 탐촉자 방향, 파형의 모양이 같으면 한 줄로 본다.
fn same_line(a: &Scan, b: &Scan) -> bool {
    let shape = |s: &Scan| (s.frame.n_samples(), s.frame.sample_rate());
    match (a.placement, b.placement) {
        (Some(p), Some(q)) => {
            p.y == q.y && p.rotation_deg == q.rotation_deg && shape(a) == shape(b)
        }
        _ => false,
    }
}

/// 스캔의 첫 쌍에서 탐촉자 간격의 절반을 얻는다.
pub fn half_spacing_of(scan: &Scan) -> Meters {
    scan.geometry
        .pair_list()
        .first()
        .and_then(|pair| scan.geometry.half_spacing(*pair))
        .unwrap_or(Meters::ZERO)
}

/// 여러 스캔에서 두께를 구한다.
///
/// 위치가 있는 스캔은 놓인 순서대로 줄을 이뤄 이웃끼리 견주고, 위치가 없는 스캔은
/// 하나씩 판독한다. 쌍이 여럿인 스캔은 첫 쌍만 쓴다. `band`는 스캔마다의 전처리
/// 조건을 정한다.
pub fn read_scans(
    scans: &[Scan],
    band: impl Fn(&Scan) -> PreprocessParams,
    calibration: &Calibration,
    params: &ThicknessParams,
) -> Result<Vec<ScanReading>, PreprocessError> {
    let mut out = Vec::with_capacity(scans.len());
    let mut start = 0;
    while start < scans.len() {
        let mut end = start + 1;
        while end < scans.len() && same_line(&scans[end - 1], &scans[end]) {
            end += 1;
        }
        let line = &scans[start..end];
        let first = &line[0];
        let mut pre = Preprocessor::new(
            first.frame.n_samples() as usize,
            first.frame.sample_rate(),
            &band(first),
        )?;

        let mut candidates = Vec::with_capacity(line.len());
        for scan in line {
            let raw = scan.frame.pair(0).unwrap_or(&[]);
            let envelope = pre.process(raw)?.envelope();
            candidates.push(candidate(
                &envelope,
                scan.frame.sample_rate(),
                calibration,
                params,
            ));
        }
        let readings = read_line(&candidates, calibration, half_spacing_of(first), params);
        out.extend(
            candidates
                .into_iter()
                .zip(readings)
                .map(|(candidate, reading)| ScanReading { candidate, reading }),
        );
        start = end;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use contomo_core::MetersPerSecond;

    use super::*;
    use crate::thickness::echo_time_for;

    const FS: Hertz = Hertz::new(2.0e6);

    fn cal() -> Calibration {
        Calibration::manual(MetersPerSecond::new(2758.0), Seconds::from_micros(29.2)).unwrap()
    }

    /// 바닥값 20 위에 가우스 봉우리를 얹은 포락선. 봉우리는 `(시각[µs], 높이)`이고 높이 1이
    /// 표본값 1,000이다.
    fn envelope(peaks: &[(f64, f64)]) -> Vec<f64> {
        (0..4000)
            .map(|i| {
                let t_us = i as f64 / 2.0;
                20.0 + peaks
                    .iter()
                    .map(|(at, h)| 1000.0 * h * (-0.5 * ((t_us - at) / 8.0).powi(2)).exp())
                    .sum::<f64>()
            })
            .collect()
    }

    fn echo_us(thickness_mm: f64) -> f64 {
        echo_time_for(Meters::from_mm(thickness_mm), &cal(), Meters::ZERO).as_micros()
    }

    #[test]
    fn prc_04_clean_echo_reads_as_thickness() {
        let params = ThicknessParams::default();
        // 앞의 큰 봉우리는 송신 누설이다. 불감대 안이어서 무시된다.
        let env = envelope(&[(40.0, 50.0), (echo_us(448.2), 1.0)]);
        let c = candidate(&env, FS, &cal(), &params).unwrap();
        let reading = read_single(Some(&c), &cal(), Meters::ZERO, &params);
        let d = reading.thickness().unwrap();
        assert!((d.as_mm() - 448.2).abs() < 0.5, "{}", d.as_mm());
    }

    #[test]
    fn prc_04_two_similar_echoes_are_unreadable() {
        let params = ThicknessParams::default();
        let env = envelope(&[(echo_us(250.0), 1.0), (echo_us(448.2), 0.9)]);
        let c = candidate(&env, FS, &cal(), &params).unwrap();
        assert_eq!(
            read_single(Some(&c), &cal(), Meters::ZERO, &params),
            Reading::Unreadable(Unreadable::Ambiguous)
        );
    }

    #[test]
    fn prc_04_faint_echo_is_unreadable() {
        let params = ThicknessParams::default();
        // 바닥값 20 위의 50짜리 봉우리: 대비 약 11 dB
        let env = envelope(&[(echo_us(448.2), 0.05)]);
        let c = candidate(&env, FS, &cal(), &params).unwrap();
        assert_eq!(
            read_single(Some(&c), &cal(), Meters::ZERO, &params),
            Reading::Unreadable(Unreadable::LowContrast)
        );
    }

    #[test]
    fn prc_04_a_jump_between_neighbors_is_unreadable() {
        let params = ThicknessParams::default();
        let at = |mm: f64| candidate(&envelope(&[(echo_us(mm), 1.0)]), FS, &cal(), &params);
        // 다섯 자리 가운데 한 자리만 다른 깊이를 골랐다
        let line = [at(448.2), at(448.5), at(300.0), at(448.0), at(447.8)];
        let readings = read_line(&line, &cal(), Meters::ZERO, &params);
        assert_eq!(readings[2], Reading::Unreadable(Unreadable::Discontinuous));
        for i in [0, 1, 3, 4] {
            let d = readings[i].thickness().unwrap();
            assert!((d.as_mm() - 448.2).abs() < 1.0, "{i}: {}", d.as_mm());
        }
        // 혼자 재면 연속성을 볼 수 없어 값이 나온다
        let alone = read_single(line[2].as_ref(), &cal(), Meters::ZERO, &params);
        assert!((alone.thickness().unwrap().as_mm() - 300.0).abs() < 0.5);
    }

    #[test]
    fn prc_04_a_silent_record_has_no_echo() {
        let params = ThicknessParams::default();
        // 신호가 전혀 없으면 계산 오차 크기의 값만 남는다. 그 속의 최댓값은 에코가 아니다.
        let env: Vec<f64> = (0..4000)
            .map(|i| 1.0e-9 * (1.0 + (i as f64 * 0.37).sin().abs() * 50.0))
            .collect();
        let c = candidate(&env, FS, &cal(), &params).unwrap();
        assert!(c.quality.contrast_db > 0.0);
        assert_eq!(
            read_single(Some(&c), &cal(), Meters::ZERO, &params),
            Reading::Unreadable(Unreadable::NoEcho)
        );
    }

    #[test]
    fn prc_04_no_echo_when_the_search_starts_after_the_record() {
        let params = ThicknessParams {
            dead_time: Seconds::from_micros(5000.0),
            ..ThicknessParams::default()
        };
        let env = envelope(&[(400.0, 1.0)]);
        assert_eq!(candidate(&env, FS, &cal(), &params), None);
        assert_eq!(
            read_single(None, &cal(), Meters::ZERO, &params),
            Reading::Unreadable(Unreadable::NoEcho)
        );
    }
}
