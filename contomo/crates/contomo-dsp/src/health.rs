//! 소자별 신호 수준(DEV-07, 설계 문서 10.3절의 "소자 접촉 불량").
//!
//! 접촉이 나쁘거나 고장 난 소자는 그 소자가 낀 쌍의 파형이 모두 약하다. 쌍마다의 세기를
//! 소자별로 모아 다른 소자들과 견준다.

use contomo_core::{ProbeGeometry, RawFrame};

/// 중앙값보다 이만큼 약한 소자를 접촉 불량으로 본다[dB].
pub const WEAK_ELEMENT_DB: f32 = -12.0;

/// 소자마다의 신호 수준
#[derive(Clone, Debug, PartialEq)]
pub struct ElementLevels {
    /// 소자들의 중앙값에 대한 수준[dB]. 순서는 배열 기하의 소자 순서다.
    pub level_db: Vec<f32>,
    /// 수준이 [`WEAK_ELEMENT_DB`]보다 낮은가
    pub weak: Vec<bool>,
}

impl ElementLevels {
    /// 약한 소자의 번호(0부터)
    pub fn weak_elements(&self) -> Vec<usize> {
        self.weak
            .iter()
            .enumerate()
            .filter_map(|(index, weak)| weak.then_some(index))
            .collect()
    }
}

/// 프레임에서 소자별 신호 수준을 구한다. 소자가 셋보다 적으면 견줄 것이 없어 `None`이다.
///
/// 쌍마다 파형의 제곱 평균을 구하고, 소자마다 그 소자가 낀 쌍들의 값을 평균한다.
pub fn element_levels(frame: &RawFrame, geometry: &ProbeGeometry) -> Option<ElementLevels> {
    let count = geometry.elements().len();
    let pairs = geometry.pair_list();
    if count < 3 || pairs.len() != frame.n_pairs() as usize {
        return None;
    }
    let mut power = vec![0.0f64; count];
    let mut used = vec![0u32; count];
    for (index, pair) in pairs.iter().enumerate() {
        let samples = frame.pair(index as u32)?;
        let mean_square = samples
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum::<f64>()
            / samples.len().max(1) as f64;
        for element in [pair.tx, pair.rx] {
            power[usize::from(element)] += mean_square;
            used[usize::from(element)] += 1;
        }
    }
    let db: Vec<f64> = power
        .iter()
        .zip(&used)
        .map(|(&sum, &n)| 10.0 * (sum / f64::from(n.max(1))).max(1.0e-12).log10())
        .collect();
    let mut sorted = db.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    let level_db: Vec<f32> = db.iter().map(|&v| (v - median) as f32).collect();
    let weak = level_db.iter().map(|&v| v < WEAK_ELEMENT_DB).collect();
    Some(ElementLevels { level_db, weak })
}

#[cfg(test)]
mod tests {
    use contomo_core::{Hertz, Meters, WaveMode};

    use super::*;

    fn geometry() -> ProbeGeometry {
        ProbeGeometry::matrix(
            4,
            2,
            Meters::from_mm(30.0),
            Meters::from_mm(30.0),
            WaveMode::Shear,
            Hertz::from_khz(50.0),
        )
        .unwrap()
    }

    /// 쌍마다 진폭이 `amplitude(tx, rx)`인 사각파 프레임
    fn frame(geometry: &ProbeGeometry, amplitude: impl Fn(u16, u16) -> i16) -> RawFrame {
        let pairs = geometry.pair_list();
        let n = 64usize;
        let mut samples = Vec::with_capacity(pairs.len() * n);
        for pair in &pairs {
            let a = amplitude(pair.tx, pair.rx);
            samples.extend((0..n).map(|k| if k % 2 == 0 { a } else { -a }));
        }
        RawFrame::new(0, pairs.len() as u32, n as u32, Hertz::new(1.0e6), samples).unwrap()
    }

    #[test]
    fn dev_07_a_dead_element_stands_out_from_the_rest() {
        let geometry = geometry();
        // 소자 5가 낀 쌍은 잡음 수준이다
        let dead = 5u16;
        let made = frame(
            &geometry,
            |tx, rx| if tx == dead || rx == dead { 10 } else { 1000 },
        );
        let levels = element_levels(&made, &geometry).unwrap();
        assert_eq!(levels.level_db.len(), 8);
        assert_eq!(levels.weak_elements(), vec![5]);
        assert!(levels.level_db[5] < -30.0, "{:?}", levels.level_db);
        // 다른 소자는 죽은 소자와 쌍 하나를 같이 쓸 뿐이어서 거의 그대로다
        for (index, level) in levels.level_db.iter().enumerate() {
            if index != 5 {
                assert!(level.abs() < 1.0, "소자 {index}: {level}");
            }
        }
    }

    #[test]
    fn dev_07_even_arrays_and_small_differences_are_not_flagged() {
        let geometry = geometry();
        let even = element_levels(&frame(&geometry, |_, _| 500), &geometry).unwrap();
        assert!(even.weak_elements().is_empty());
        assert!(even.level_db.iter().all(|v| v.abs() < 1e-3));
        // 한 소자가 6 dB 약한 정도는 접촉 불량으로 보지 않는다
        let softer = frame(
            &geometry,
            |tx, rx| if tx == 2 || rx == 2 { 250 } else { 500 },
        );
        let levels = element_levels(&softer, &geometry).unwrap();
        assert!(levels.weak_elements().is_empty());
        assert!(levels.level_db[2] < -4.0);

        // 탐촉자 한 쌍은 견줄 소자가 없다
        let pair = ProbeGeometry::single_pair(
            Meters::from_mm(50.0),
            WaveMode::Shear,
            Hertz::from_khz(50.0),
        );
        let single = RawFrame::new(0, 1, 8, Hertz::new(1.0e6), vec![100; 8]).unwrap();
        assert_eq!(element_levels(&single, &pair), None);
        // 쌍 수가 기하와 맞지 않는 프레임
        assert_eq!(element_levels(&single, &geometry), None);
    }
}
