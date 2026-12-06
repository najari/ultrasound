//! 공개 데이터 회귀 시험(AT-01).
//!
//! BAM의 계단형 콘크리트 시편 Pk266(doi:10.7910/DVN/NUU0WZ, CC0 1.0)을 횡파로 잰
//! 30줄을 처리한다. 한 줄에서 두 두께 교정을 하고, 나머지 줄의 모든 A-스캔에서 두께를
//! 구해 기준 두께와 견준다. 기준값과 구간 나눔은 `validation/validate_bam_pk266.py`와 같다.

use std::path::{Path, PathBuf};

use contomo_core::{Calibration, Hertz, Meters, Scan, Seconds, ThicknessReference};
use contomo_dsp::{
    Candidate, PreprocessParams, Preprocessor, Reading, ThicknessParams, Unreadable,
    calibrate_two_thickness, candidate, find_echo, read_line, thickness_from_echo,
};

/// 시편의 길이(X)와 폭(Y)[mm]
const LENGTH_X: f64 = 2000.0;
const WIDTH_Y: f64 = 800.0;
/// 계단 경계의 X[mm]
const STEP_EDGES: [f64; 3] = [500.0, 1000.0, 1500.0];
/// 계단별 기준 두께[mm](Maack 외 2023, Table 4)
pub const STEP_THICKNESS: [f64; 4] = [569.9, 448.2, 329.8, 210.3];
/// 덕트 중심의 X[mm]
const DUCTS_X: [f64; 4] = [250.0, 750.0, 1250.0, 1750.0];
/// 덕트, 계단 경계, 시편의 끝과 측면에서 이 거리 안은 따로 센다[mm]
const ZONE_HALF_WIDTH: f64 = 70.0;
/// 이보다 크게 틀리면 다른 피크를 고른 것으로 본다[mm]
pub const GROSS_TOL: f64 = 20.0;
/// 교정에 쓰는 줄(Y = 400 mm, Rot00)
const CAL_LINE: u32 = 41;
/// 쓰는 줄 번호: 6, 11, …, 76
const Y_LINES: [u32; 15] = [6, 11, 16, 21, 26, 31, 36, 41, 46, 51, 56, 61, 66, 71, 76];
/// PRD 2절의 "틀린 두께의 차단" 목표. 처음 정한 값이며 2단계에서 확정한다.
const MIN_BLOCKED: f64 = 0.90;
const MAX_FALSE_BLOCK: f64 = 0.10;

/// AT-01의 통과 기준
const VELOCITY_TARGET: (f64, f64) = (2758.0, 20.0);
const ZERO_TIME_TARGET_US: (f64, f64) = (29.0, 2.0);
const MIN_HIT_RATE: f64 = 0.95;
const MAX_MAE_MM: f64 = 7.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// 평탄부
    Clear,
    /// 덕트 위
    Duct,
    /// 계단 경계와 시편의 끝
    Edge,
    /// 측면 가장자리
    Side,
}

impl Zone {
    const ALL: [Self; 4] = [Self::Clear, Self::Duct, Self::Edge, Self::Side];

    fn name(self) -> &'static str {
        match self {
            Self::Clear => "평탄부",
            Self::Duct => "덕트 위",
            Self::Edge => "계단 경계·끝",
            Self::Side => "측면 가장자리",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Duct => "duct",
            Self::Edge => "edge",
            Self::Side => "side",
        }
    }
}

/// X 위치가 속한 계단(0–3)
pub fn step_of(x_mm: f64) -> usize {
    STEP_EDGES.iter().filter(|edge| x_mm >= **edge).count()
}

/// 모든 경계에 같은 기준(70 mm 이내)을 적용한다.
pub fn zone_of(x_mm: f64, y_mm: f64) -> Zone {
    let near = |points: &[f64], v: f64| points.iter().any(|p| (v - p).abs() <= ZONE_HALF_WIDTH);
    if y_mm.min(WIDTH_Y - y_mm) <= ZONE_HALF_WIDTH {
        Zone::Side
    } else if near(&DUCTS_X, x_mm) {
        Zone::Duct
    } else if near(&STEP_EDGES, x_mm) || near(&[0.0, LENGTH_X], x_mm) {
        Zone::Edge
    } else {
        Zone::Clear
    }
}

/// A-스캔 하나의 결과
#[derive(Clone, Debug)]
pub struct Row {
    pub rotation_deg: f32,
    pub y_index: u32,
    pub x_mm: f64,
    pub y_mm: f64,
    pub zone: Zone,
    pub step: usize,
    /// 신뢰도 판정과 무관하게 에코 후보에서 구한 두께
    pub estimate_mm: f64,
    pub candidate: Candidate,
    pub reading: Reading,
}

impl Row {
    fn error_mm(&self) -> f64 {
        self.estimate_mm - STEP_THICKNESS[self.step]
    }
}

/// 한 묶음의 통계
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub count: usize,
    /// 오차가 ±20 mm 안인 비율
    pub hit_rate: f64,
    /// 적중한 것의 평균 절대오차[mm]
    pub mae_mm: f64,
    /// 적중한 것의 오차 중앙값[mm]
    pub bias_mm: f64,
}

pub fn stats(errors: &[f64]) -> Option<Stats> {
    if errors.is_empty() {
        return None;
    }
    let mut hits: Vec<f64> = errors
        .iter()
        .copied()
        .filter(|e| e.abs() <= GROSS_TOL)
        .collect();
    hits.sort_by(f64::total_cmp);
    let (mae_mm, bias_mm) = if hits.is_empty() {
        (f64::NAN, f64::NAN)
    } else {
        (
            hits.iter().map(|e| e.abs()).sum::<f64>() / hits.len() as f64,
            median_of_sorted(&hits),
        )
    };
    Some(Stats {
        count: errors.len(),
        hit_rate: hits.len() as f64 / errors.len() as f64,
        mae_mm,
        bias_mm,
    })
}

fn median_of_sorted(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    }
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    Some(median_of_sorted(&values))
}

/// 가져온 줄 하나
struct Line {
    rotation_deg: f32,
    y_index: u32,
    scans: Vec<Scan>,
}

/// 스캔 하나의 포락선
fn envelope(pre: &mut Preprocessor, scan: &Scan) -> Result<Vec<f64>, String> {
    let raw = scan
        .frame
        .pair(0)
        .ok_or_else(|| format!("{}: 파형이 없다", scan.label))?;
    pre.process(raw)
        .map(|t| t.envelope())
        .map_err(|e| format!("{}: {e}", scan.label))
}

fn position_mm(scan: &Scan) -> Result<(f64, f64), String> {
    scan.placement
        .map(|p| (p.x.as_mm(), p.y.as_mm()))
        .ok_or_else(|| format!("{}: 위치가 없다", scan.label))
}

/// 회귀 시험의 결과
pub struct Report {
    pub calibration: Calibration,
    /// 교정 줄의 계단별 에코 시각 중앙값
    pub step_echo_times: [Seconds; 4],
    pub rows: Vec<Row>,
    pub scan_count: usize,
    pub params: ThicknessParams,
}

impl Report {
    fn errors(&self, rotation_deg: f32, zone: Zone) -> Vec<f64> {
        self.rows
            .iter()
            .filter(|r| r.rotation_deg == rotation_deg && r.zone == zone)
            .map(Row::error_mm)
            .collect()
    }

    /// AT-01의 항목별 판정. `(설명, 통과 여부)`의 목록이다.
    pub fn checks(&self) -> Vec<(String, bool)> {
        let velocity = self.calibration.velocity().value();
        let zero_us = self.calibration.zero_time().as_micros();
        let mut checks = vec![
            (
                format!(
                    "음속 {velocity:.0} m/s (기준 {:.0} ± {:.0})",
                    VELOCITY_TARGET.0, VELOCITY_TARGET.1
                ),
                (velocity - VELOCITY_TARGET.0).abs() <= VELOCITY_TARGET.1,
            ),
            (
                format!(
                    "영점 시간 {zero_us:.1} µs (기준 {:.0} ± {:.0})",
                    ZERO_TIME_TARGET_US.0, ZERO_TIME_TARGET_US.1
                ),
                (zero_us - ZERO_TIME_TARGET_US.0).abs() <= ZERO_TIME_TARGET_US.1,
            ),
        ];
        for rotation in [0.0f32, 90.0] {
            let name = format!("Rot{rotation:02.0} 평탄부");
            match stats(&self.errors(rotation, Zone::Clear)) {
                None => checks.push((format!("{name}: 데이터가 없다"), false)),
                Some(s) => {
                    checks.push((
                        format!(
                            "{name} ±{GROSS_TOL:.0} mm 이내 {:.1} % (기준 {:.0} % 이상)",
                            100.0 * s.hit_rate,
                            100.0 * MIN_HIT_RATE
                        ),
                        s.hit_rate >= MIN_HIT_RATE,
                    ));
                    checks.push((
                        format!(
                            "{name} 평균 절대오차 {:.1} mm (기준 {MAX_MAE_MM:.0} mm 이하)",
                            s.mae_mm
                        ),
                        s.mae_mm <= MAX_MAE_MM,
                    ));
                }
            }
        }
        checks
    }

    pub fn passed(&self) -> bool {
        self.checks().iter().all(|(_, ok)| *ok)
    }

    /// 신뢰도 판정이 틀린 값을 얼마나 막았는지. `(막은 비율, 맞는 값을 잘못 막은 비율)`
    /// 이며 해당하는 값이 없으면 `None`이다.
    pub fn blocking(&self, select: impl Fn(&Row) -> bool) -> (Option<f64>, Option<f64>) {
        let share = |wrong: bool| {
            let group: Vec<&Row> = self
                .rows
                .iter()
                .filter(|r| select(r) && (r.error_mm().abs() > GROSS_TOL) == wrong)
                .collect();
            let blocked = group
                .iter()
                .filter(|r| matches!(r.reading, Reading::Unreadable(_)))
                .count();
            (!group.is_empty()).then(|| blocked as f64 / group.len() as f64)
        };
        (share(true), share(false))
    }

    pub fn print(&self) {
        let percent = |v: Option<f64>| v.map_or("—".to_owned(), |v| format!("{:.1}%", 100.0 * v));
        println!(
            "A-스캔 {}개, 교정 줄 Rot00 Y{CAL_LINE:03}, 불감대 {:.0} µs",
            self.scan_count,
            self.params.dead_time.as_micros()
        );
        let times: Vec<String> = self
            .step_echo_times
            .iter()
            .map(|t| format!("{:.1}", t.as_micros()))
            .collect();
        println!("교정 줄의 계단별 에코 시각[µs]: {}", times.join(", "));
        println!(
            "두 두께 교정(계단 1과 4): 음속 {:.1} m/s, 영점 시간 {:.2} µs",
            self.calibration.velocity().value(),
            self.calibration.zero_time().as_micros()
        );

        println!(
            "\n교정 줄을 뺀 줄의 결과. 적중은 오차 ±{GROSS_TOL:.0} mm 이내, 편향과 평균 절대오차는 적중한 것만."
        );
        println!(
            "차단은 틀린 값 가운데 판독 불가로 표시한 비율, 오차단은 맞는 값 가운데 판독 불가로 표시한 비율."
        );
        println!(
            "{:<8}{:<16}{:>7}{:>10}{:>10}{:>14}{:>10}{:>10}",
            "방향", "구간", "개수", "적중률", "편향", "평균절대오차", "차단", "오차단"
        );
        for rotation in [0.0f32, 90.0] {
            for zone in Zone::ALL {
                if let Some(s) = stats(&self.errors(rotation, zone)) {
                    let (blocked, false_block) =
                        self.blocking(|r| r.rotation_deg == rotation && r.zone == zone);
                    println!(
                        "{:<8}{:<16}{:>7}{:>9.1}%{:>8.1}mm{:>12.1}mm{:>10}{:>10}",
                        format!("Rot{rotation:02.0}"),
                        zone.name(),
                        s.count,
                        100.0 * s.hit_rate,
                        s.bias_mm,
                        s.mae_mm,
                        percent(blocked),
                        percent(false_block)
                    );
                }
            }
        }

        let (blocked, false_block) = self.blocking(|_| true);
        let met = blocked.is_some_and(|v| v >= MIN_BLOCKED)
            && false_block.is_some_and(|v| v <= MAX_FALSE_BLOCK);
        println!(
            "\n틀린 두께의 차단(전체 구간): 차단 {}, 오차단 {}. 잠정 목표는 차단 {:.0}% 이상, 오차단 {:.0}% 이하 → {}",
            percent(blocked),
            percent(false_block),
            100.0 * MIN_BLOCKED,
            100.0 * MAX_FALSE_BLOCK,
            if met { "도달" } else { "미달" }
        );
        println!(
            "이 지표는 PRD 2절에서 2단계에 확정하기로 한 값이며 AT-01의 판정에는 넣지 않는다."
        );

        println!("\nAT-01 판정");
        for (text, ok) in self.checks() {
            println!("  [{}] {text}", if ok { "통과" } else { "실패" });
        }
        println!("\n결과: {}", if self.passed() { "통과" } else { "실패" });
    }

    /// 위치별 추정값을 CSV로 쓴다. 앞의 여덟 열은 Python 검증 스크립트의 것과 같다.
    pub fn write_csv(&self, path: &Path) -> Result<(), String> {
        let mut out = String::from(
            "rotation,y_index,x_mm,y_mm,zone,step,d_ref_mm,d_est_mm,contrast_db,rival_ratio,reading\n",
        );
        for r in &self.rows {
            let reading = match r.reading {
                Reading::Thickness(_) => "thickness",
                Reading::Unreadable(Unreadable::NoEcho) => "no_echo",
                Reading::Unreadable(Unreadable::LowContrast) => "low_contrast",
                Reading::Unreadable(Unreadable::Ambiguous) => "ambiguous",
                Reading::Unreadable(Unreadable::Discontinuous) => "discontinuous",
            };
            out.push_str(&format!(
                "Rot{:02.0},{},{:.0},{:.0},{},{},{},{:.2},{:.2},{:.4},{reading}\n",
                r.rotation_deg,
                r.y_index,
                r.x_mm,
                r.y_mm,
                r.zone.key(),
                r.step + 1,
                STEP_THICKNESS[r.step],
                r.estimate_mm,
                r.candidate.quality.contrast_db,
                r.candidate.quality.rival_ratio,
            ));
        }
        std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// 데이터 폴더의 30줄을 처리한다.
pub fn run(data_dir: &Path) -> Result<Report, String> {
    let mut lines = Vec::new();
    for rotation in ["Rot00", "Rot90"] {
        for y_index in Y_LINES {
            let path: PathBuf = data_dir.join(format!(
                "Pk266_Shear_X001-X201_Y{y_index:03}_{rotation}.csv"
            ));
            // 송신과 수신의 간격은 알려져 있지 않아 0으로 둔다
            let scans =
                contomo_io::pk266::import(&path, Meters::ZERO).map_err(|e| e.to_string())?;
            lines.push(Line {
                rotation_deg: if rotation == "Rot00" { 0.0 } else { 90.0 },
                y_index,
                scans,
            });
        }
    }
    let scan_count = lines.iter().map(|l| l.scans.len()).sum();
    let first = lines
        .first()
        .and_then(|l| l.scans.first())
        .ok_or("데이터가 없다")?;
    let sample_rate: Hertz = first.frame.sample_rate();
    let half_spacing = Meters::ZERO;
    let params = ThicknessParams::default();
    let band = PreprocessParams::around(contomo_io::pk266::NOMINAL_FREQ);
    let mut pre = Preprocessor::new(first.frame.n_samples() as usize, sample_rate, &band)
        .map_err(|e| e.to_string())?;

    // 교정: 교정 줄의 평탄부에서 계단별 에코 시각의 중앙값을 구한다.
    // 영점 시간을 아직 모르므로 표본 0번에서 불감대만큼 지난 뒤부터 찾는다.
    let cal_line = lines
        .iter()
        .find(|l| l.rotation_deg == 0.0 && l.y_index == CAL_LINE)
        .ok_or("교정 줄이 없다")?;
    let mut per_step: [Vec<f64>; 4] = Default::default();
    for scan in &cal_line.scans {
        let (x_mm, y_mm) = position_mm(scan)?;
        if zone_of(x_mm, y_mm) != Zone::Clear {
            continue;
        }
        let env = envelope(&mut pre, scan)?;
        if let Some(echo) = find_echo(&env, sample_rate, Seconds::ZERO, params.dead_time) {
            per_step[step_of(x_mm)].push(echo.time.value());
        }
    }
    let mut step_echo_times = [Seconds::ZERO; 4];
    for (slot, values) in step_echo_times.iter_mut().zip(per_step) {
        *slot = Seconds::new(median(values).ok_or("교정 줄에 평탄부 측정이 없는 계단이 있다")?);
    }
    let reference = |step: usize| ThicknessReference {
        thickness: Meters::from_mm(STEP_THICKNESS[step]),
        echo_time: step_echo_times[step],
    };
    let calibration = calibrate_two_thickness([reference(0), reference(3)], half_spacing)
        .map_err(|e| e.to_string())?;

    // 평가: 교정 줄을 뺀 모든 A-스캔. 신뢰도 판정은 같은 줄의 이웃 위치와 견준다.
    let mut rows = Vec::with_capacity(scan_count);
    for line in &lines {
        if line.rotation_deg == 0.0 && line.y_index == CAL_LINE {
            continue;
        }
        let mut candidates = Vec::with_capacity(line.scans.len());
        for scan in &line.scans {
            let env = envelope(&mut pre, scan)?;
            candidates.push(candidate(&env, sample_rate, &calibration, &params));
        }
        let readings = read_line(&candidates, &calibration, half_spacing, &params);
        for ((scan, found), reading) in line.scans.iter().zip(candidates).zip(readings) {
            let (x_mm, y_mm) = position_mm(scan)?;
            let found = found.ok_or_else(|| format!("{}: 탐색 구간이 비었다", scan.label))?;
            let estimate = thickness_from_echo(found.echo.time, &calibration, half_spacing);
            rows.push(Row {
                rotation_deg: line.rotation_deg,
                y_index: line.y_index,
                x_mm,
                y_mm,
                zone: zone_of(x_mm, y_mm),
                step: step_of(x_mm),
                estimate_mm: estimate.as_mm(),
                candidate: found,
                reading,
            });
        }
    }
    Ok(Report {
        calibration,
        step_echo_times,
        rows,
        scan_count,
        params,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_01_zones_follow_the_70_mm_rule() {
        assert_eq!(zone_of(120.0, 400.0), Zone::Clear);
        assert_eq!(zone_of(250.0, 400.0), Zone::Duct);
        assert_eq!(zone_of(320.0, 400.0), Zone::Duct);
        assert_eq!(zone_of(330.0, 400.0), Zone::Clear);
        assert_eq!(zone_of(500.0, 400.0), Zone::Edge);
        assert_eq!(zone_of(60.0, 400.0), Zone::Edge);
        assert_eq!(zone_of(1940.0, 400.0), Zone::Edge);
        // 측면이 다른 구간보다 먼저다
        assert_eq!(zone_of(250.0, 50.0), Zone::Side);
        assert_eq!(zone_of(120.0, 750.0), Zone::Side);
    }

    #[test]
    fn cli_01_steps_split_at_500_mm() {
        assert_eq!(step_of(0.0), 0);
        assert_eq!(step_of(499.0), 0);
        assert_eq!(step_of(500.0), 1);
        assert_eq!(step_of(1250.0), 2);
        assert_eq!(step_of(1990.0), 3);
    }

    #[test]
    fn cli_01_stats_count_hits_within_20_mm() {
        let s = stats(&[1.0, -3.0, 5.0, 30.0, -200.0]).unwrap();
        assert_eq!(s.count, 5);
        assert!((s.hit_rate - 0.6).abs() < 1e-12);
        assert!((s.mae_mm - 3.0).abs() < 1e-12);
        assert!((s.bias_mm - 1.0).abs() < 1e-12);
        assert_eq!(stats(&[]), None);
        assert!(stats(&[50.0]).unwrap().mae_mm.is_nan());
    }
}
