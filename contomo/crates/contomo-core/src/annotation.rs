//! 주석(설계 문서 9.1절). 판독한 결과를 볼륨 안의 표식으로 남긴다.
//!
//! 표식은 좌표로 저장한다. 깊이는 음속과 영점 시간으로 구한 값이므로, 표식을 찍을 때의
//! 교정을 함께 남겨 두고 교정이 바뀌면 그 비율로 깊이를 옮긴다.

use crate::calibration::Calibration;
use crate::geometry::Position;
use crate::units::Meters;

/// 판독한 것의 종류
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnnotationKind {
    Rebar,
    Duct,
    Void,
    Delamination,
    BackWall,
    #[default]
    Other,
}

impl AnnotationKind {
    pub const ALL: [Self; 6] = [
        Self::Rebar,
        Self::Duct,
        Self::Void,
        Self::Delamination,
        Self::BackWall,
        Self::Other,
    ];
}

/// 표식의 모양. 좌표는 표식이 붙은 볼륨의 좌표계다.
#[derive(Clone, Debug, PartialEq)]
pub enum AnnotationShape {
    /// 한 점
    Point(Position),
    /// 두 점 사이의 거리
    Distance(Position, Position),
    /// 축에 나란한 상자. `min`의 세 좌표가 `max`보다 크지 않다.
    Box { min: Position, max: Position },
    /// 여러 점을 이은 선. 덕트나 철근의 경로를 나타낸다. 점은 둘 이상이다.
    Curve(Vec<Position>),
}

fn distance(a: Position, b: Position) -> Meters {
    let (dx, dy, dz) = (
        (b.x - a.x).value(),
        (b.y - a.y).value(),
        (b.z - a.z).value(),
    );
    Meters::new((dx * dx + dy * dy + dz * dz).sqrt())
}

impl AnnotationShape {
    /// 두 모서리로 상자를 만든다. 어느 모서리를 주어도 된다.
    pub fn boxed(a: Position, b: Position) -> Self {
        let low = |p: Meters, q: Meters| if p.value() <= q.value() { p } else { q };
        let high = |p: Meters, q: Meters| if p.value() >= q.value() { p } else { q };
        Self::Box {
            min: Position {
                x: low(a.x, b.x),
                y: low(a.y, b.y),
                z: low(a.z, b.z),
            },
            max: Position {
                x: high(a.x, b.x),
                y: high(a.y, b.y),
                z: high(a.z, b.z),
            },
        }
    }

    /// 모양을 이루는 점들
    pub fn points(&self) -> Vec<Position> {
        match self {
            Self::Point(p) => vec![*p],
            Self::Distance(a, b) => vec![*a, *b],
            Self::Box { min, max } => vec![*min, *max],
            Self::Curve(points) => points.clone(),
        }
    }

    /// 모든 점에 같은 변환을 한 모양
    pub fn map_points(&self, f: impl Fn(Position) -> Position) -> Self {
        match self {
            Self::Point(p) => Self::Point(f(*p)),
            Self::Distance(a, b) => Self::Distance(f(*a), f(*b)),
            Self::Box { min, max } => Self::boxed(f(*min), f(*max)),
            Self::Curve(points) => Self::Curve(points.iter().map(|p| f(*p)).collect()),
        }
    }

    /// 길이. 거리는 두 점 사이, 곡선은 마디를 따라 잰 길이다. 점과 상자에는 없다.
    pub fn length(&self) -> Option<Meters> {
        match self {
            Self::Distance(a, b) => Some(distance(*a, *b)),
            Self::Curve(points) => Some(
                points
                    .windows(2)
                    .map(|pair| distance(pair[0], pair[1]))
                    .fold(Meters::ZERO, |sum, d| sum + d),
            ),
            Self::Point(_) | Self::Box { .. } => None,
        }
    }

    /// 표식을 대표하는 한 점. 목록에서 표식을 고르면 커서가 이리로 간다.
    pub fn anchor(&self) -> Position {
        let points = self.points();
        let n = points.len().max(1) as f64;
        let sum = points.iter().fold([0.0f64; 3], |s, p| {
            [s[0] + p.x.value(), s[1] + p.y.value(), s[2] + p.z.value()]
        });
        Position {
            x: Meters::new(sum[0] / n),
            y: Meters::new(sum[1] / n),
            z: Meters::new(sum[2] / n),
        }
    }
}

/// 표식이 붙은 데이터
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationTarget {
    /// 스캔 하나를 재구성한 볼륨. 좌표는 탐촉자 기준이다.
    Scan(usize),
    /// 맵의 합성 볼륨. 좌표는 시편 기준이다.
    Map(usize),
}

/// 주석 하나
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub kind: AnnotationKind,
    pub shape: AnnotationShape,
    pub note: String,
    pub target: AnnotationTarget,
    /// 표식을 찍을 때 쓰던 교정
    pub placed_with: Calibration,
}

impl Annotation {
    /// 지금의 교정에서의 모양. 가로 좌표는 그대로이고 깊이만 바뀐다.
    ///
    /// 깊이 z의 반사체는 시각 t = t0 + 2z / c에 보인 것이다. 교정이 (c, t0)에서 (c′, t0′)로
    /// 바뀌면 같은 시각의 깊이는 z′ = c′ · (2z / c + t0 − t0′) / 2다. 송신과 수신이 떨어져
    /// 있는 데서 오는 차이는 무시한다.
    pub fn shape_under(&self, now: &Calibration) -> AnnotationShape {
        if !self.moved_under(now) {
            return self.shape.clone();
        }
        let (c0, t0) = (
            self.placed_with.velocity().value(),
            self.placed_with.zero_time().value(),
        );
        let (c1, t1) = (now.velocity().value(), now.zero_time().value());
        self.shape.map_points(|p| Position {
            z: Meters::new((0.5 * c1 * (2.0 * p.z.value() / c0 + t0 - t1)).max(0.0)),
            ..p
        })
    }

    /// 표식을 찍은 뒤에 교정이 바뀌어 깊이가 달라졌는가
    pub fn moved_under(&self, now: &Calibration) -> bool {
        let velocity = (now.velocity().value() - self.placed_with.velocity().value()).abs();
        let zero = (now.zero_time().value() - self.placed_with.zero_time().value()).abs();
        velocity > 1.0e-6 || zero > 1.0e-12
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::{MetersPerSecond, Seconds};

    fn at(x: f64, y: f64, z: f64) -> Position {
        Position {
            x: Meters::from_mm(x),
            y: Meters::from_mm(y),
            z: Meters::from_mm(z),
        }
    }

    fn calibration(velocity: f64, zero_us: f64) -> Calibration {
        Calibration::manual(
            MetersPerSecond::new(velocity),
            Seconds::from_micros(zero_us),
        )
        .unwrap()
    }

    #[test]
    fn ui_09_shapes_report_their_points_and_lengths() {
        let point = AnnotationShape::Point(at(1.0, 2.0, 3.0));
        assert_eq!(point.points(), vec![at(1.0, 2.0, 3.0)]);
        assert_eq!(point.length(), None);

        // 3-4-5 삼각형
        let line = AnnotationShape::Distance(at(0.0, 0.0, 100.0), at(30.0, 40.0, 100.0));
        assert!((line.length().unwrap().as_mm() - 50.0).abs() < 1e-9);

        // 어느 모서리를 주어도 같은 상자가 된다
        let a = AnnotationShape::boxed(at(10.0, 50.0, 200.0), at(-10.0, 20.0, 100.0));
        let b = AnnotationShape::boxed(at(-10.0, 20.0, 100.0), at(10.0, 50.0, 200.0));
        assert_eq!(a, b);
        assert_eq!(
            a.points(),
            vec![at(-10.0, 20.0, 100.0), at(10.0, 50.0, 200.0)]
        );
        assert_eq!(a.length(), None);
        let center = a.anchor();
        assert!((center.x.as_mm()).abs() < 1e-9 && (center.z.as_mm() - 150.0).abs() < 1e-9);

        // 곡선의 길이는 마디를 따라 잰다
        let curve = AnnotationShape::Curve(vec![
            at(0.0, 0.0, 100.0),
            at(30.0, 40.0, 100.0),
            at(30.0, 40.0, 160.0),
        ]);
        assert!((curve.length().unwrap().as_mm() - 110.0).abs() < 1e-9);
        assert_eq!(curve.points().len(), 3);
    }

    #[test]
    fn ui_09_recalibrating_moves_the_depth_and_flags_the_annotation() {
        let note = Annotation {
            kind: AnnotationKind::Rebar,
            shape: AnnotationShape::Distance(at(10.0, 5.0, 100.0), at(50.0, 5.0, 200.0)),
            note: "철근".to_owned(),
            target: AnnotationTarget::Scan(0),
            placed_with: calibration(2700.0, 16.0),
        };
        // 교정이 그대로면 그대로다
        assert!(!note.moved_under(&calibration(2700.0, 16.0)));
        assert_eq!(note.shape_under(&calibration(2700.0, 16.0)), note.shape);

        // 음속이 10 % 빨라지면 깊이도 10 % 깊어진다. 가로 좌표는 그대로다.
        let faster = calibration(2970.0, 16.0);
        assert!(note.moved_under(&faster));
        let AnnotationShape::Distance(a, b) = note.shape_under(&faster) else {
            panic!("모양이 바뀌었다");
        };
        assert!((a.z.as_mm() - 110.0).abs() < 1e-6 && (b.z.as_mm() - 220.0).abs() < 1e-6);
        assert_eq!(
            (a.x, a.y, b.x),
            (
                Meters::from_mm(10.0),
                Meters::from_mm(5.0),
                Meters::from_mm(50.0)
            )
        );

        // 영점 시간이 10 µs 늦어지면 그 시간만큼 얕아진다: 2,700 m/s × 10 µs / 2 = 13.5 mm
        let later = calibration(2700.0, 26.0);
        assert!(note.moved_under(&later));
        let AnnotationShape::Distance(a, _) = note.shape_under(&later) else {
            panic!("모양이 바뀌었다");
        };
        assert!((a.z.as_mm() - 86.5).abs() < 1e-6, "{}", a.z.as_mm());
        // 측정면 위로 올라가지는 않는다
        let shallow = Annotation {
            shape: AnnotationShape::Point(at(0.0, 0.0, 5.0)),
            ..note
        };
        let AnnotationShape::Point(p) = shallow.shape_under(&later) else {
            panic!("모양이 바뀌었다");
        };
        assert_eq!(p.z, Meters::ZERO);
    }
}
