//! 탐촉자 배열 기하(설계 문서 4.2절).
//!
//! 배열 형태를 코드에 고정하지 않고 소자 좌표와 송수신 쌍 목록으로 다룬다.

use crate::units::{Hertz, Meters};

/// 측정면 위의 좌표. X가 배열의 긴 방향, Y가 짧은 방향, Z가 깊이다.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Position {
    pub x: Meters,
    pub y: Meters,
    pub z: Meters,
}

impl Position {
    pub fn distance_to(self, other: Self) -> Meters {
        let (dx, dy, dz) = (
            (self.x - other.x).value(),
            (self.y - other.y).value(),
            (self.z - other.z).value(),
        );
        Meters::new((dx * dx + dy * dy + dz * dz).sqrt())
    }
}

/// 소자 하나
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Element {
    pub position: Position,
}

/// 쓰는 파의 종류
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveMode {
    /// 횡파(SH)
    Shear,
    /// 종파
    Longitudinal,
}

/// 송신 소자와 수신 소자의 번호
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub tx: u16,
    pub rx: u16,
}

/// 수집하는 송수신 쌍의 집합
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairSet {
    /// 모든 송신과 수신의 조합. 같은 소자로 쏘고 받는 것도 넣는다.
    FullMatrix,
    /// 서로 다른 두 소자의 조합
    UpperTriangle,
    /// 정해진 쌍만
    Fixed(Vec<Pair>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GeometryError {
    #[error("소자가 둘보다 적다")]
    TooFewElements,
    #[error("쌍 ({tx}, {rx})이 소자 수 {elements}를 벗어난다")]
    PairOutOfRange { tx: u16, rx: u16, elements: usize },
    #[error("쌍이 하나도 없다")]
    NoPairs,
}

impl crate::Explain for GeometryError {
    fn english(&self) -> String {
        match self {
            Self::TooFewElements => "There are fewer than two elements.".to_string(),
            Self::PairOutOfRange { tx, rx, elements } => {
                format!("The pair ({tx}, {rx}) is outside the {elements} elements.")
            }
            Self::NoPairs => "There are no pairs.".to_string(),
        }
    }
}

/// 탐촉자 배열 기하
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeGeometry {
    elements: Vec<Element>,
    pairs: PairSet,
    wave: WaveMode,
    nominal_freq: Hertz,
}

impl ProbeGeometry {
    pub fn new(
        elements: Vec<Element>,
        pairs: PairSet,
        wave: WaveMode,
        nominal_freq: Hertz,
    ) -> Result<Self, GeometryError> {
        if elements.len() < 2 {
            return Err(GeometryError::TooFewElements);
        }
        if let PairSet::Fixed(list) = &pairs {
            if list.is_empty() {
                return Err(GeometryError::NoPairs);
            }
            for p in list {
                if usize::from(p.tx.max(p.rx)) >= elements.len() {
                    return Err(GeometryError::PairOutOfRange {
                        tx: p.tx,
                        rx: p.rx,
                        elements: elements.len(),
                    });
                }
            }
        }
        Ok(Self {
            elements,
            pairs,
            wave,
            nominal_freq,
        })
    }

    /// 송신 하나, 수신 하나인 탐촉자 한 쌍. 두 소자를 X축 위에 간격만큼 떼어 놓는다.
    pub fn single_pair(spacing: Meters, wave: WaveMode, nominal_freq: Hertz) -> Self {
        let half = spacing / 2.0;
        let at = |x: Meters| Element {
            position: Position {
                x,
                ..Position::default()
            },
        };
        Self {
            elements: vec![at(-half), at(half)],
            pairs: PairSet::Fixed(vec![Pair { tx: 0, rx: 1 }]),
            wave,
            nominal_freq,
        }
    }

    /// X축 위에 같은 간격으로 놓인 선형 어레이. 서로 다른 두 소자의 조합을 쓴다.
    pub fn linear(
        count: u16,
        pitch: Meters,
        wave: WaveMode,
        nominal_freq: Hertz,
    ) -> Result<Self, GeometryError> {
        Self::matrix(count, 1, pitch, pitch, wave, nominal_freq)
    }

    /// 가로 `cols`, 세로 `rows`의 행렬 어레이. 가운데가 원점이고, 소자 번호는 Y가 작은
    /// 줄부터 X가 작은 순서다. 서로 다른 두 소자의 조합을 쓴다.
    pub fn matrix(
        cols: u16,
        rows: u16,
        pitch_x: Meters,
        pitch_y: Meters,
        wave: WaveMode,
        nominal_freq: Hertz,
    ) -> Result<Self, GeometryError> {
        let centered =
            |i: u16, n: u16, pitch: Meters| pitch * (f64::from(i) - 0.5 * (f64::from(n) - 1.0));
        let elements = (0..rows)
            .flat_map(|row| {
                (0..cols).map(move |col| Element {
                    position: Position {
                        x: centered(col, cols, pitch_x),
                        y: centered(row, rows, pitch_y),
                        z: Meters::ZERO,
                    },
                })
            })
            .collect();
        Self::new(elements, PairSet::UpperTriangle, wave, nominal_freq)
    }

    pub fn elements(&self) -> &[Element] {
        &self.elements
    }

    pub fn pair_set(&self) -> &PairSet {
        &self.pairs
    }

    pub fn wave(&self) -> WaveMode {
        self.wave
    }

    pub fn nominal_freq(&self) -> Hertz {
        self.nominal_freq
    }

    /// 수집 순서대로 늘어놓은 쌍 목록. 프레임의 쌍 번호가 이 목록의 색인이다.
    pub fn pair_list(&self) -> Vec<Pair> {
        let n = self.elements.len() as u16;
        match &self.pairs {
            PairSet::Fixed(list) => list.clone(),
            PairSet::UpperTriangle => (0..n)
                .flat_map(|tx| ((tx + 1)..n).map(move |rx| Pair { tx, rx }))
                .collect(),
            PairSet::FullMatrix => (0..n)
                .flat_map(|tx| (0..n).map(move |rx| Pair { tx, rx }))
                .collect(),
        }
    }

    pub fn pair_count(&self) -> usize {
        let n = self.elements.len();
        match &self.pairs {
            PairSet::Fixed(list) => list.len(),
            PairSet::UpperTriangle => n * (n - 1) / 2,
            PairSet::FullMatrix => n * n,
        }
    }

    /// 두 소자 사이 거리의 절반. 두께 계산식의 `a`다.
    pub fn half_spacing(&self, pair: Pair) -> Option<Meters> {
        let tx = self.elements.get(usize::from(pair.tx))?;
        let rx = self.elements.get(usize::from(pair.rx))?;
        Some(tx.position.distance_to(rx.position) / 2.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(n: u16) -> Vec<Element> {
        (0..n)
            .map(|i| Element {
                position: Position {
                    x: Meters::from_mm(30.0 * f64::from(i)),
                    ..Position::default()
                },
            })
            .collect()
    }

    #[test]
    fn geometry_single_pair_has_one_pair_and_half_spacing() {
        let g = ProbeGeometry::single_pair(
            Meters::from_mm(50.0),
            WaveMode::Shear,
            Hertz::from_khz(50.0),
        );
        assert_eq!(g.pair_count(), 1);
        let pair = g.pair_list()[0];
        let half = g.half_spacing(pair).unwrap();
        assert!((half.as_mm() - 25.0).abs() < 1e-9);
    }

    #[test]
    fn geometry_pair_counts_match_the_design_table() {
        let freq = Hertz::from_khz(50.0);
        // 설계 문서 4.3절: 선형 12소자의 상삼각은 66쌍, 32소자는 496쌍, 전체 행렬은 1,024쌍
        let twelve =
            ProbeGeometry::new(line(12), PairSet::UpperTriangle, WaveMode::Shear, freq).unwrap();
        assert_eq!(twelve.pair_count(), 66);
        assert_eq!(twelve.pair_list().len(), 66);
        let upper =
            ProbeGeometry::new(line(32), PairSet::UpperTriangle, WaveMode::Shear, freq).unwrap();
        assert_eq!(upper.pair_list().len(), 496);
        let full =
            ProbeGeometry::new(line(32), PairSet::FullMatrix, WaveMode::Shear, freq).unwrap();
        assert_eq!(full.pair_list().len(), full.pair_count());
        assert_eq!(full.pair_count(), 1024);
    }

    #[test]
    fn dev_01_matrix_array_is_centered_and_numbered_row_by_row() {
        let pitch = Meters::from_mm(30.0);
        let g = ProbeGeometry::matrix(8, 4, pitch, pitch, WaveMode::Shear, Hertz::from_khz(50.0))
            .unwrap();
        assert_eq!(g.elements().len(), 32);
        assert_eq!(g.pair_count(), 496);
        let first = g.elements()[0].position;
        let last = g.elements()[31].position;
        assert!((first.x.as_mm() + 105.0).abs() < 1e-9 && (first.y.as_mm() + 45.0).abs() < 1e-9);
        assert!((last.x.as_mm() - 105.0).abs() < 1e-9 && (last.y.as_mm() - 45.0).abs() < 1e-9);
        // 1번 소자는 0번의 X 방향 이웃이다
        let half = g.half_spacing(Pair { tx: 0, rx: 1 }).unwrap();
        assert!((half.as_mm() - 15.0).abs() < 1e-9);

        let line =
            ProbeGeometry::linear(12, pitch, WaveMode::Shear, Hertz::from_khz(50.0)).unwrap();
        assert_eq!(line.pair_count(), 66);
        assert!(line.elements().iter().all(|e| e.position.y == Meters::ZERO));
        assert!((line.elements()[0].position.x.as_mm() + 165.0).abs() < 1e-9);
    }

    #[test]
    fn geometry_rejects_pairs_outside_the_array() {
        let bad = ProbeGeometry::new(
            line(2),
            PairSet::Fixed(vec![Pair { tx: 0, rx: 2 }]),
            WaveMode::Shear,
            Hertz::from_khz(50.0),
        );
        assert_eq!(
            bad,
            Err(GeometryError::PairOutOfRange {
                tx: 0,
                rx: 2,
                elements: 2
            })
        );
        assert_eq!(
            ProbeGeometry::new(
                line(1),
                PairSet::UpperTriangle,
                WaveMode::Shear,
                Hertz::from_khz(50.0)
            ),
            Err(GeometryError::TooFewElements)
        );
    }
}
