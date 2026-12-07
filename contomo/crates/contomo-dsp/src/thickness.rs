//! 탐촉자 한 쌍의 두께 산출과 두 두께 교정(PRC-04, CAL-02).
//!
//! 저면 에코의 왕복 시간 `t`와 음속 `Cs`, 탐촉자 간격의 절반 `a`에서
//! 두께는 `d = sqrt((Cs·t/2)² − a²)`이다.

use contomo_core::{
    Calibration, CalibrationError, CalibrationMethod, Meters, MetersPerSecond, Seconds,
    ThicknessReference,
};

/// 에코 시각에서 두께를 구한다. 에코가 영점 시간보다 이르면 0이다.
pub fn thickness_from_echo(
    echo_time: Seconds,
    calibration: &Calibration,
    half_spacing: Meters,
) -> Meters {
    let travel = echo_time - calibration.zero_time();
    if travel.value() <= 0.0 {
        return Meters::ZERO;
    }
    let half_path = (calibration.velocity() * travel).value() / 2.0;
    let a = half_spacing.value();
    Meters::new((half_path * half_path - a * a).max(0.0).sqrt())
}

/// 두께에서 에코 시각을 구한다. [`thickness_from_echo`]의 역이다.
pub fn echo_time_for(
    thickness: Meters,
    calibration: &Calibration,
    half_spacing: Meters,
) -> Seconds {
    calibration.zero_time() + round_trip_path(thickness, half_spacing) / calibration.velocity()
}

/// 불감대 때문에 잴 수 없는 가장 얇은 두께. 화면에 불감대와 함께 보여 준다.
pub fn min_measurable_thickness(
    dead_time: Seconds,
    calibration: &Calibration,
    half_spacing: Meters,
) -> Meters {
    thickness_from_echo(
        calibration.zero_time() + dead_time,
        calibration,
        half_spacing,
    )
}

/// 송신 소자에서 저면을 거쳐 수신 소자까지의 경로 길이
fn round_trip_path(thickness: Meters, half_spacing: Meters) -> Meters {
    Meters::new(2.0 * thickness.value().hypot(half_spacing.value()))
}

/// 두 두께 교정(CAL-02). 두께를 아는 두 곳의 에코 시각에서 음속과 영점 시간을 함께 구한다.
pub fn calibrate_two_thickness(
    references: [ThicknessReference; 2],
    half_spacing: Meters,
) -> Result<Calibration, CalibrationError> {
    let [first, second] = references;
    let positive = |r: &ThicknessReference| r.thickness.is_finite() && r.thickness.value() > 0.0;
    if !(positive(&first) && positive(&second)) {
        return Err(CalibrationError::BadReferenceThickness);
    }
    let path_gap = round_trip_path(first.thickness, half_spacing)
        - round_trip_path(second.thickness, half_spacing);
    let time_gap = first.echo_time - second.echo_time;
    if path_gap.value() == 0.0 || time_gap.value() == 0.0 || !time_gap.is_finite() {
        return Err(CalibrationError::DegenerateReferences);
    }
    let velocity: MetersPerSecond = path_gap / time_gap;
    if !(velocity.is_finite() && velocity.value() > 0.0) {
        return Err(CalibrationError::VelocityOutOfRange(velocity.value()));
    }
    let zero_time = first.echo_time - round_trip_path(first.thickness, half_spacing) / velocity;
    Calibration::new(
        velocity,
        zero_time,
        CalibrationMethod::TwoThickness {
            references,
            half_spacing,
        },
    )
}

/// 한 두께 교정(CAL-05). 영점 시간을 고정하고, 두께를 아는 한 곳의 에코 시각에서 음속만
/// 구한다. 영점 시간은 앞서 구한 교정(두 두께, 표면파)이나 수동 입력의 값을 쓴다.
pub fn calibrate_one_thickness(
    reference: ThicknessReference,
    zero_time: Seconds,
    half_spacing: Meters,
) -> Result<Calibration, CalibrationError> {
    if !(reference.thickness.is_finite() && reference.thickness.value() > 0.0) {
        return Err(CalibrationError::BadReferenceThickness);
    }
    let travel = reference.echo_time - zero_time;
    if !(travel.is_finite() && travel.value() > 0.0) {
        return Err(CalibrationError::EchoBeforeZeroTime);
    }
    let velocity: MetersPerSecond = round_trip_path(reference.thickness, half_spacing) / travel;
    Calibration::new(
        velocity,
        zero_time,
        CalibrationMethod::OneThickness {
            reference,
            half_spacing,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cal_05_one_thickness_gives_the_two_thickness_velocity_when_the_zero_time_is_given() {
        let truth = cal(2758.0, 29.2);
        for a_mm in [0.0, 25.0] {
            let a = Meters::from_mm(a_mm);
            let reference = |d_mm: f64, jitter_us: f64| {
                let thickness = Meters::from_mm(d_mm);
                ThicknessReference {
                    thickness,
                    echo_time: echo_time_for(thickness, &truth, a)
                        + Seconds::from_micros(jitter_us),
                }
            };
            // 두 두께 교정으로 영점 시간과 음속을 구한다. 에코 시각에 흔들림을 넣는다.
            let two = calibrate_two_thickness([reference(569.9, 0.4), reference(210.3, -0.3)], a)
                .unwrap();
            // 그 영점 시간을 주고, 두께를 아는 다른 한 곳에서 음속만 구한다
            for (d_mm, jitter) in [(569.9, 0.4), (210.3, -0.3), (400.0, 0.5), (800.0, -0.5)] {
                let one =
                    calibrate_one_thickness(reference(d_mm, jitter), two.zero_time(), a).unwrap();
                let gap = (one.velocity().value() - two.velocity().value()).abs();
                assert!(gap <= 20.0, "{d_mm} mm: {gap:.1} m/s");
                assert_eq!(one.zero_time(), two.zero_time());
                assert!(matches!(
                    one.method(),
                    CalibrationMethod::OneThickness { .. }
                ));
            }
            // 흔들림이 없으면 참값과 같다
            let exact =
                calibrate_one_thickness(reference(400.0, 0.0), truth.zero_time(), a).unwrap();
            assert!((exact.velocity().value() - 2758.0).abs() < 1e-6);
        }
    }

    #[test]
    fn cal_05_one_thickness_rejects_unusable_input() {
        let r = |d_mm: f64, t_us: f64| ThicknessReference {
            thickness: Meters::from_mm(d_mm),
            echo_time: Seconds::from_micros(t_us),
        };
        let t0 = Seconds::from_micros(30.0);
        assert_eq!(
            calibrate_one_thickness(r(0.0, 300.0), t0, Meters::ZERO),
            Err(CalibrationError::BadReferenceThickness)
        );
        assert_eq!(
            calibrate_one_thickness(r(300.0, 30.0), t0, Meters::ZERO),
            Err(CalibrationError::EchoBeforeZeroTime)
        );
        // 300 mm에 왕복 20 µs → 30,000 m/s
        assert!(matches!(
            calibrate_one_thickness(r(300.0, 50.0), t0, Meters::ZERO),
            Err(CalibrationError::VelocityOutOfRange(_))
        ));
    }

    fn cal(v: f64, t0_us: f64) -> Calibration {
        Calibration::manual(MetersPerSecond::new(v), Seconds::from_micros(t0_us)).unwrap()
    }

    #[test]
    fn prc_04_thickness_follows_the_path_formula() {
        // 음속 2,758 m/s, 영점 29.2 µs, 에코 442.5 µs → 왕복 413.3 µs → 569.9 mm
        let c = cal(2758.0, 29.2);
        let d = thickness_from_echo(Seconds::from_micros(442.47), &c, Meters::ZERO);
        assert!((d.as_mm() - 569.9).abs() < 0.1, "{}", d.as_mm());

        // 탐촉자 간격이 있으면 같은 시각에서 두께가 줄어든다
        let with_gap = thickness_from_echo(Seconds::from_micros(442.47), &c, Meters::from_mm(25.0));
        assert!((with_gap.as_mm() - (569.9f64.powi(2) - 625.0).sqrt()).abs() < 0.1);

        // 영점 시간보다 이른 에코는 0
        assert_eq!(
            thickness_from_echo(Seconds::from_micros(10.0), &c, Meters::ZERO),
            Meters::ZERO
        );
    }

    #[test]
    fn prc_04_echo_time_is_the_inverse_of_thickness() {
        let c = cal(2700.0, 16.0);
        for (d_mm, a_mm) in [(210.3, 0.0), (448.2, 25.0), (1000.0, 60.0)] {
            let a = Meters::from_mm(a_mm);
            let t = echo_time_for(Meters::from_mm(d_mm), &c, a);
            let back = thickness_from_echo(t, &c, a);
            assert!((back.as_mm() - d_mm).abs() < 1e-9);
        }
    }

    #[test]
    fn prc_04_min_thickness_matches_the_design_example() {
        // 설계 문서 6.5절: 불감대 150 µs, 음속 2,758 m/s면 약 207 mm
        let d = min_measurable_thickness(
            Seconds::from_micros(150.0),
            &cal(2758.0, 29.2),
            Meters::ZERO,
        );
        assert!((d.as_mm() - 206.85).abs() < 0.01, "{}", d.as_mm());
    }

    #[test]
    fn cal_02_two_thickness_recovers_velocity_and_zero_time() {
        let truth = cal(2758.0, 29.2);
        for a_mm in [0.0, 25.0] {
            let a = Meters::from_mm(a_mm);
            let reference = |d_mm: f64| {
                let thickness = Meters::from_mm(d_mm);
                ThicknessReference {
                    thickness,
                    echo_time: echo_time_for(thickness, &truth, a),
                }
            };
            let refs = [reference(569.9), reference(210.3)];
            let found = calibrate_two_thickness(refs, a).unwrap();
            assert!((found.velocity().value() - 2758.0).abs() < 1e-6);
            assert!((found.zero_time().as_micros() - 29.2).abs() < 1e-6);
            assert_eq!(
                found.method(),
                CalibrationMethod::TwoThickness {
                    references: refs,
                    half_spacing: a
                }
            );
            // 순서를 바꿔도 같은 값
            let swapped = calibrate_two_thickness([refs[1], refs[0]], a).unwrap();
            assert!((swapped.velocity().value() - 2758.0).abs() < 1e-6);
        }
    }

    #[test]
    fn cal_02_two_thickness_rejects_unusable_references() {
        let r = |d_mm: f64, t_us: f64| ThicknessReference {
            thickness: Meters::from_mm(d_mm),
            echo_time: Seconds::from_micros(t_us),
        };
        assert_eq!(
            calibrate_two_thickness([r(300.0, 250.0), r(300.0, 250.0)], Meters::ZERO),
            Err(CalibrationError::DegenerateReferences)
        );
        assert_eq!(
            calibrate_two_thickness([r(0.0, 250.0), r(300.0, 250.0)], Meters::ZERO),
            Err(CalibrationError::BadReferenceThickness)
        );
        // 더 두꺼운 쪽의 에코가 더 이르면 음속이 음수가 된다
        assert!(matches!(
            calibrate_two_thickness([r(500.0, 200.0), r(300.0, 300.0)], Meters::ZERO),
            Err(CalibrationError::VelocityOutOfRange(_))
        ));
        // 범위를 벗어난 음속(두께 차 200 mm에 시간 차 10 µs → 40,000 m/s)
        assert!(matches!(
            calibrate_two_thickness([r(500.0, 310.0), r(300.0, 300.0)], Meters::ZERO),
            Err(CalibrationError::VelocityOutOfRange(_))
        ));
    }
}
