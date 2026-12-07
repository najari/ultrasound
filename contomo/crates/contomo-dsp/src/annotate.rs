//! 판독 도구의 측정값(설계 문서 9.1절).
//!
//! 표식의 모양과 볼륨에서 수치를 구한다. 점은 위치와 진폭, 거리는 길이와 축 성분, 상자는
//! 크기와 최댓값 위치와 진폭 가중 중심, 곡선은 길이다.

use contomo_core::{AnnotationShape, Meters, Position, Volume};

/// 표식 하나에서 구한 값
#[derive(Clone, Debug, PartialEq)]
pub enum Measure {
    Point {
        position: Position,
        /// 볼륨의 최댓값에 대한 진폭[dB]
        amplitude_db: f32,
    },
    Distance {
        length: Meters,
        /// 축마다의 차이(둘째 점 − 첫째 점)
        components: [Meters; 3],
    },
    Box {
        /// 축마다의 크기
        size: [Meters; 3],
        /// 상자 안에서 가장 큰 값이 있는 복셀의 중심
        peak: Position,
        peak_db: f32,
        /// 값을 무게로 한 중심. 상자 안의 값이 모두 0이면 상자의 가운데다.
        centroid: Position,
    },
    Curve {
        length: Meters,
        points: usize,
    },
}

fn db(value: f32, max: f32) -> f32 {
    20.0 * (value.max(1.0e-12) / max.max(1.0e-12)).log10()
}

/// 좌표에 가장 가까운 복셀의 값[dB]
fn amplitude_at(volume: &Volume, at: Position) -> f32 {
    let [ix, iy, iz] = volume.grid().nearest(at);
    db(volume.at(ix, iy, iz), volume.max())
}

/// 표식의 측정값을 구한다.
pub fn measure_shape(shape: &AnnotationShape, volume: &Volume) -> Measure {
    match shape {
        AnnotationShape::Point(position) => Measure::Point {
            position: *position,
            amplitude_db: amplitude_at(volume, *position),
        },
        AnnotationShape::Distance(a, b) => Measure::Distance {
            length: shape.length().unwrap_or(Meters::ZERO),
            components: [b.x - a.x, b.y - a.y, b.z - a.z],
        },
        AnnotationShape::Curve(points) => Measure::Curve {
            length: shape.length().unwrap_or(Meters::ZERO),
            points: points.len(),
        },
        AnnotationShape::Box { min, max } => {
            let grid = volume.grid();
            let (lo, hi) = (grid.nearest(*min), grid.nearest(*max));
            let (mut peak, mut peak_value) = (lo, f32::MIN);
            let (mut sum, mut weighted) = (0.0f64, [0.0f64; 3]);
            for iz in lo[2]..=hi[2] {
                for iy in lo[1]..=hi[1] {
                    for ix in lo[0]..=hi[0] {
                        let value = volume.at(ix, iy, iz);
                        if value > peak_value {
                            (peak, peak_value) = ([ix, iy, iz], value);
                        }
                        let p = grid.position(ix, iy, iz);
                        let w = f64::from(value.max(0.0));
                        sum += w;
                        weighted[0] += w * p.x.value();
                        weighted[1] += w * p.y.value();
                        weighted[2] += w * p.z.value();
                    }
                }
            }
            let centroid = if sum > 0.0 {
                Position {
                    x: Meters::new(weighted[0] / sum),
                    y: Meters::new(weighted[1] / sum),
                    z: Meters::new(weighted[2] / sum),
                }
            } else {
                shape.anchor()
            };
            Measure::Box {
                size: [max.x - min.x, max.y - min.y, max.z - min.z],
                peak: grid.position(peak[0], peak[1], peak[2]),
                peak_db: db(peak_value, volume.max()),
                centroid,
            }
        }
    }
}

/// 좌표 둘레 `reach`복셀 안에서 가장 큰 값이 있는 복셀의 중심. 점을 찍을 때 반사체의
/// 봉우리에 맞추는 데 쓴다.
pub fn snap_to_peak(volume: &Volume, at: Position, reach: u32) -> Position {
    let grid = volume.grid();
    let c = grid.nearest(at);
    let span = |center: u32, n: u32| center.saturating_sub(reach)..=(center + reach).min(n - 1);
    let (mut best, mut best_value) = (c, f32::MIN);
    for iz in span(c[2], grid.nz()) {
        for iy in span(c[1], grid.ny()) {
            for ix in span(c[0], grid.nx()) {
                let value = volume.at(ix, iy, iz);
                if value > best_value {
                    (best, best_value) = ([ix, iy, iz], value);
                }
            }
        }
    }
    grid.position(best[0], best[1], best[2])
}

#[cfg(test)]
mod tests {
    use contomo_core::VolumeGrid;

    use super::*;

    fn mm(value: f64) -> Meters {
        Meters::from_mm(value)
    }

    fn at(x: f64, y: f64, z: f64) -> Position {
        Position {
            x: mm(x),
            y: mm(y),
            z: mm(z),
        }
    }

    /// 20 × 10 × 30복셀(10 mm). 복셀 (12, 4, 15)이 1.0, (13, 4, 15)가 0.5, 나머지는 0.001이다.
    fn volume() -> Volume {
        let grid = VolumeGrid::new(20, 10, 30, mm(10.0), at(0.0, 0.0, 5.0)).unwrap();
        let mut data = vec![0.001f32; grid.voxel_count()];
        data[grid.index(12, 4, 15)] = 1.0;
        data[grid.index(13, 4, 15)] = 0.5;
        Volume::new(grid, data).unwrap()
    }

    #[test]
    fn ui_09_a_point_reads_its_position_and_amplitude() {
        let volume = volume();
        let peak = at(120.0, 40.0, 155.0);
        assert_eq!(
            measure_shape(&AnnotationShape::Point(peak), &volume),
            Measure::Point {
                position: peak,
                amplitude_db: 0.0
            }
        );
        let Measure::Point { amplitude_db, .. } =
            measure_shape(&AnnotationShape::Point(at(130.0, 40.0, 155.0)), &volume)
        else {
            panic!("점이 아니다");
        };
        assert!((amplitude_db + 6.02).abs() < 0.01, "{amplitude_db}");
        let Measure::Point { amplitude_db, .. } =
            measure_shape(&AnnotationShape::Point(at(20.0, 20.0, 55.0)), &volume)
        else {
            panic!("점이 아니다");
        };
        assert!((amplitude_db + 60.0).abs() < 0.01);

        // 봉우리에서 두 복셀 떨어진 곳을 찍어도 봉우리에 맞춘다
        assert_eq!(snap_to_peak(&volume, at(140.0, 55.0, 170.0), 3), peak);
        // 닿지 않는 곳에서는 둘레에서 가장 큰 값으로 간다(여기서는 모두 같아 제자리 근처다)
        let far = snap_to_peak(&volume, at(20.0, 20.0, 55.0), 2);
        assert!((far.x.as_mm() - 20.0).abs() <= 20.0);
        // 볼륨의 가장자리에서도 범위를 벗어나지 않는다
        snap_to_peak(&volume, at(0.0, 0.0, 5.0), 5);
        snap_to_peak(&volume, at(500.0, 500.0, 900.0), 5);
    }

    #[test]
    fn ui_09_a_distance_reads_its_length_and_components() {
        let shape = AnnotationShape::Distance(at(10.0, 20.0, 100.0), at(40.0, 60.0, 100.0));
        let Measure::Distance { length, components } = measure_shape(&shape, &volume()) else {
            panic!("거리가 아니다");
        };
        assert!((length.as_mm() - 50.0).abs() < 1e-9);
        let c: Vec<f64> = components.iter().map(|m| m.as_mm()).collect();
        assert!((c[0] - 30.0).abs() < 1e-9 && (c[1] - 40.0).abs() < 1e-9 && c[2].abs() < 1e-9);

        let curve = AnnotationShape::Curve(vec![
            at(0.0, 0.0, 100.0),
            at(30.0, 40.0, 100.0),
            at(30.0, 40.0, 130.0),
        ]);
        assert_eq!(
            measure_shape(&curve, &volume()),
            Measure::Curve {
                length: mm(80.0),
                points: 3
            }
        );
    }

    #[test]
    fn ui_09_a_box_reads_its_size_peak_and_weighted_centre() {
        let volume = volume();
        let shape = AnnotationShape::boxed(at(100.0, 20.0, 125.0), at(150.0, 60.0, 185.0));
        let Measure::Box {
            size,
            peak,
            peak_db,
            centroid,
        } = measure_shape(&shape, &volume)
        else {
            panic!("상자가 아니다");
        };
        let s: Vec<f64> = size.iter().map(|m| m.as_mm()).collect();
        assert!(
            (s[0] - 50.0).abs() < 1e-9 && (s[1] - 40.0).abs() < 1e-9 && (s[2] - 60.0).abs() < 1e-9
        );
        assert_eq!(peak, at(120.0, 40.0, 155.0));
        assert_eq!(peak_db, 0.0);
        // 중심은 값 1.0과 0.5인 두 복셀 사이, 큰 쪽에 가깝다
        assert!(
            centroid.x.as_mm() > 120.0 && centroid.x.as_mm() < 125.0,
            "{}",
            centroid.x.as_mm()
        );
        assert!(
            (centroid.y.as_mm() - 40.0).abs() < 1.0 && (centroid.z.as_mm() - 155.0).abs() < 1.0
        );

        // 반사체가 없는 상자의 최댓값은 바닥 수준이다
        let empty = AnnotationShape::boxed(at(10.0, 10.0, 25.0), at(30.0, 30.0, 45.0));
        let Measure::Box { peak_db, .. } = measure_shape(&empty, &volume) else {
            panic!("상자가 아니다");
        };
        assert!((peak_db + 60.0).abs() < 0.01);
    }
}
