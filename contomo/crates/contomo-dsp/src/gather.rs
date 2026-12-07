//! 전체 파형 모아 보기(UI-12). 송신 소자 하나가 쏜 파를 모든 소자가 받은 파형이다.
//!
//! 쌍 목록이 위 삼각(송신 < 수신)이면 `tx`가 수신인 쌍도 쓴다. 송신과 수신을 바꾼 쌍은 같은
//! 경로를 지나므로 같은 파형으로 본다.

use contomo_core::{Meters, ProbeGeometry, RawFrame, Seconds};

use crate::preprocess::{PreprocessParams, Preprocessor};

/// 소자 하나가 받은 파형
#[derive(Clone, Debug, PartialEq)]
pub struct GatherTrace {
    /// 소자 번호(0부터)
    pub element: u16,
    pub x: Meters,
    pub y: Meters,
    /// 대역통과한 파형을 `points`개로 줄인 것. 구간마다 절댓값이 가장 큰 표본을 남긴다.
    /// 송신 소자 자신이거나 그 쌍을 재지 않았으면 `None`이다.
    pub samples: Option<Vec<f32>>,
}

/// 송신 소자 하나의 모아 보기
#[derive(Clone, Debug, PartialEq)]
pub struct Gather {
    pub tx: u16,
    /// 파형 하나의 길이
    pub duration: Seconds,
    /// 소자 순서대로
    pub traces: Vec<GatherTrace>,
    /// 모든 파형의 절댓값 최대. 같은 눈금으로 그리는 데 쓴다.
    pub peak: f32,
}

impl Gather {
    /// 파형이 있는 소자의 수
    pub fn shown(&self) -> usize {
        self.traces.iter().filter(|t| t.samples.is_some()).count()
    }
}

/// 구간마다 절댓값이 가장 큰 표본을 남겨 `points`개로 줄인다.
fn decimate(values: &[f64], points: usize) -> Vec<f32> {
    if values.len() <= points || points == 0 {
        return values.iter().map(|&v| v as f32).collect();
    }
    (0..points)
        .map(|i| {
            let from = i * values.len() / points;
            let to = ((i + 1) * values.len() / points).max(from + 1);
            values[from..to]
                .iter()
                .copied()
                .max_by(|a, b| a.abs().total_cmp(&b.abs()))
                .unwrap_or(0.0) as f32
        })
        .collect()
}

/// 송신 소자 `tx`의 모아 보기를 만든다. `tx`가 배열에 없거나 프레임의 쌍 수가 기하와
/// 다르면 `None`이다.
pub fn common_source_gather(
    frame: &RawFrame,
    geometry: &ProbeGeometry,
    tx: u16,
    band: &PreprocessParams,
    points: usize,
) -> Option<Gather> {
    let elements = geometry.elements();
    let pairs = geometry.pair_list();
    if usize::from(tx) >= elements.len() || pairs.len() != frame.n_pairs() as usize {
        return None;
    }
    let n_samples = frame.n_samples() as usize;
    let mut pre = Preprocessor::new(n_samples, frame.sample_rate(), band).ok()?;
    let mut peak = 0.0f32;
    let traces = elements
        .iter()
        .enumerate()
        .map(|(index, element)| {
            let rx = index as u16;
            let samples = (rx != tx)
                .then(|| {
                    pairs
                        .iter()
                        .position(|p| (p.tx == tx && p.rx == rx) || (p.tx == rx && p.rx == tx))
                })
                .flatten()
                .and_then(|pair| frame.pair(pair as u32))
                .and_then(|raw| pre.process(raw).ok())
                .map(|trace| {
                    let filtered: Vec<f64> = trace.analytic().iter().map(|c| c.re).collect();
                    decimate(&filtered, points)
                });
            if let Some(values) = &samples {
                peak = values.iter().fold(peak, |m, v| m.max(v.abs()));
            }
            GatherTrace {
                element: rx,
                x: element.position.x,
                y: element.position.y,
                samples,
            }
        })
        .collect();
    Some(Gather {
        tx,
        duration: Seconds::new(n_samples as f64 / frame.sample_rate().value()),
        traces,
        peak,
    })
}

#[cfg(test)]
mod tests {
    use contomo_core::{Hertz, WaveMode};

    use super::*;

    fn matrix() -> ProbeGeometry {
        ProbeGeometry::matrix(
            8,
            4,
            Meters::from_mm(25.0),
            Meters::from_mm(25.0),
            WaveMode::Shear,
            Hertz::from_khz(50.0),
        )
        .unwrap()
    }

    fn band() -> PreprocessParams {
        PreprocessParams::around(Hertz::from_khz(50.0))
    }

    /// 쌍마다 송신과 수신 번호로 정한 진폭의 사인파
    fn frame(geometry: &ProbeGeometry) -> RawFrame {
        let pairs = geometry.pair_list();
        let n = 1024usize;
        let mut samples = Vec::with_capacity(pairs.len() * n);
        for pair in &pairs {
            let amplitude = 100.0 * f64::from(pair.tx + pair.rx + 1);
            samples.extend((0..n).map(|i| {
                let t = i as f64 / 1.0e6;
                (amplitude * (2.0 * std::f64::consts::PI * 50.0e3 * t).sin()) as i16
            }));
        }
        RawFrame::new(0, pairs.len() as u32, n as u32, Hertz::new(1.0e6), samples).unwrap()
    }

    #[test]
    fn ui_12_a_32_element_gather_has_one_trace_per_receiving_element() {
        let geometry = matrix();
        let gather = common_source_gather(&frame(&geometry), &geometry, 5, &band(), 200).unwrap();
        assert_eq!(gather.traces.len(), 32);
        assert_eq!(gather.shown(), 31);
        assert!(gather.traces[5].samples.is_none());
        assert!(
            gather
                .traces
                .iter()
                .filter_map(|t| t.samples.as_ref())
                .all(|s| s.len() == 200)
        );
        assert!((gather.duration.as_micros() - 1024.0).abs() < 1e-9);
        // 위 삼각 쌍에서 송신과 수신을 바꾼 쌍도 쓴다: 소자 2(2 < 5)와 소자 20(5 < 20)
        let level = |e: usize| {
            gather.traces[e]
                .samples
                .as_ref()
                .unwrap()
                .iter()
                .fold(0.0f32, |m, v| m.max(v.abs()))
        };
        assert!(level(20) > level(2) * 2.0, "{} {}", level(20), level(2));
        assert!(gather.peak >= level(31));
        // 자리는 소자의 자리다
        let e = &geometry.elements()[20];
        assert_eq!(
            (gather.traces[20].x, gather.traces[20].y),
            (e.position.x, e.position.y)
        );
    }

    #[test]
    fn ui_12_bad_transmitters_and_frames_give_nothing() {
        let geometry = matrix();
        let f = frame(&geometry);
        assert!(common_source_gather(&f, &geometry, 32, &band(), 200).is_none());
        let linear = ProbeGeometry::linear(
            12,
            Meters::from_mm(30.0),
            WaveMode::Shear,
            Hertz::from_khz(50.0),
        )
        .unwrap();
        assert!(common_source_gather(&f, &linear, 0, &band(), 200).is_none());
    }

    #[test]
    fn ui_12_decimation_keeps_the_largest_sample_of_each_slice() {
        let values = [0.0, 1.0, -3.0, 2.0, 0.5, 0.25];
        assert_eq!(decimate(&values, 2), vec![-3.0, 2.0]);
        assert_eq!(decimate(&values, 10).len(), 6);
    }
}
