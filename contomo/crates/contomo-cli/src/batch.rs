//! 프로젝트의 스캔을 한꺼번에 처리한다(CLI-01의 가져오기와 두께 산출).

use std::path::{Path, PathBuf};

use contomo_core::{Calibration, Meters, Project, ProjectInfo, Scan};
use contomo_dsp::{Candidate, PreprocessParams, Reading, ThicknessParams, Unreadable, read_scans};

/// Pk266의 CSV 파일들을 가져와 프로젝트 파일 하나로 저장한다. 가져온 스캔 수를 돌려준다.
pub fn import_pk266(
    inputs: &[PathBuf],
    output: &Path,
    probe_spacing: Meters,
) -> Result<usize, String> {
    let mut scans = Vec::new();
    for path in inputs {
        scans.extend(contomo_io::pk266::import(path, probe_spacing).map_err(|e| e.to_string())?);
    }
    let project = Project {
        info: ProjectInfo {
            name: "BAM Pk266".to_owned(),
            structure: "계단형 콘크리트 시편 Pk266".to_owned(),
            inspector: String::new(),
            note: "공개 데이터셋 doi:10.7910/DVN/NUU0WZ (CC0 1.0)에서 가져왔다".to_owned(),
        },
        calibrations: Vec::new(),
        scans,
        maps: Vec::new(),
        annotations: Vec::new(),
    };
    contomo_io::save_project(output, &project).map_err(|e| e.to_string())?;
    Ok(project.scans.len())
}

/// 스캔 하나의 두께 판독
pub struct ScanReading {
    pub label: String,
    pub x_mm: Option<f64>,
    pub y_mm: Option<f64>,
    pub candidate: Option<Candidate>,
    pub reading: Reading,
}

/// MIRA 3D 측정 폴더를 프로젝트 파일로 만든다(DAT-05). 사람이 읽을 요약을 돌려준다.
///
/// 설명서에 없는 값(`assumptions`)은 호출한 쪽이 준 것이다. 요약에 그 값들을 가정으로 적는다.
pub fn import_mira(
    folder: &Path,
    output: &Path,
    assumptions: &contomo_io::MiraAssumptions,
) -> Result<String, String> {
    use std::fmt::Write as _;
    let measurement = contomo_io::mira::import_folder(folder, assumptions)
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut report = String::new();
    let settings = &measurement.settings;
    let _ = writeln!(
        report,
        "MIRA 3D 측정 폴더(형식 버전 {})에서 측정 {}개를 읽었다",
        measurement.version,
        measurement.records.len()
    );
    // 장비가 적어 둔 음속. 교정으로 바꾸지는 않는다. 영점 시간에 해당하는 값의 뜻이
    // 설명서에 없기 때문이다.
    if let Some(velocity) = settings.material_velocity {
        let _ = writeln!(report, "장비에 설정한 음속: {:.0} m/s", velocity.value());
    }
    if let Some(velocity) = settings.computed_velocity {
        let _ = writeln!(report, "장비가 구한 음속: {:.0} m/s", velocity.value());
    }
    let _ = writeln!(report, "설명서에 없어 가정한 것:");
    for line in measurement.assumed() {
        let _ = writeln!(report, "  - {line}");
    }
    let name = folder.file_name().map_or_else(
        || "MIRA 3D".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let project = Project {
        info: ProjectInfo {
            name,
            note: "A1040 MIRA 3D 측정 폴더에서 가져왔다. 교정은 가져오지 않았다".to_owned(),
            ..ProjectInfo::default()
        },
        scans: measurement.into_scans(),
        ..Project::default()
    };
    contomo_io::save_project(output, &project).map_err(|e| e.to_string())?;
    let _ = writeln!(
        report,
        "스캔 {}개를 {}에 저장했다. 음속과 영점 시간은 프로그램에서 다시 교정한다",
        project.scans.len(),
        output.display()
    );
    Ok(report)
}

/// 프로젝트의 모든 스캔에서 두께를 구한다. 통과 대역은 스캔의 공칭 주파수의 0.5–1.5배다.
pub fn thickness(
    project: &Project,
    calibration: &Calibration,
    params: &ThicknessParams,
) -> Result<Vec<ScanReading>, String> {
    let readings = read_scans(
        &project.scans,
        |scan: &Scan| PreprocessParams::around(scan.geometry.nominal_freq()),
        calibration,
        params,
    )
    .map_err(|e| e.to_string())?;
    Ok(project
        .scans
        .iter()
        .zip(readings)
        .map(|(scan, r)| ScanReading {
            label: scan.label.clone(),
            x_mm: scan.placement.map(|p| p.x.as_mm()),
            y_mm: scan.placement.map(|p| p.y.as_mm()),
            candidate: r.candidate,
            reading: r.reading,
        })
        .collect())
}
fn reading_text(reading: Reading) -> (String, &'static str) {
    match reading {
        Reading::Thickness(d) => (format!("{:.1}", d.as_mm()), ""),
        Reading::Unreadable(reason) => (
            String::new(),
            match reason {
                Unreadable::NoEcho => "no_echo",
                Unreadable::LowContrast => "low_contrast",
                Unreadable::Ambiguous => "ambiguous",
                Unreadable::Discontinuous => "discontinuous",
            },
        ),
    }
}

/// 판독 결과를 CSV 글로 만든다.
pub fn to_csv(readings: &[ScanReading]) -> String {
    let number = |v: Option<f64>| v.map_or(String::new(), |v| format!("{v:.0}"));
    let mut out =
        String::from("label,x_mm,y_mm,thickness_mm,unreadable,echo_time_us,contrast_db\n");
    for r in readings {
        let (thickness, reason) = reading_text(r.reading);
        let (echo, contrast) = r.candidate.map_or((String::new(), String::new()), |c| {
            (
                format!("{:.2}", c.echo.time.as_micros()),
                format!("{:.1}", c.quality.contrast_db),
            )
        });
        out.push_str(&format!(
            "{},{},{},{thickness},{reason},{echo},{contrast}\n",
            r.label,
            number(r.x_mm),
            number(r.y_mm)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use contomo_core::{
        Hertz, MetersPerSecond, ProbeGeometry, RawFrame, ScanPlacement, Seconds, WaveMode,
    };
    use contomo_dsp::echo_time_for;

    use super::*;

    const FS: f64 = 2.0e6;

    /// 두께 `thickness_mm`의 저면 에코가 든 스캔. `x_mm`가 없으면 위치가 없는 스캔이다.
    fn scan(cal: &Calibration, thickness_mm: f64, x_mm: Option<f64>) -> Scan {
        let at = echo_time_for(Meters::from_mm(thickness_mm), cal, Meters::ZERO).value();
        let samples = (0..4000)
            .map(|i| {
                let t = i as f64 / FS;
                let burst = |center: f64, amplitude: f64| {
                    amplitude
                        * (-0.5 * ((t - center) * 50e3).powi(2)).exp()
                        * (std::f64::consts::TAU * 50e3 * (t - center)).cos()
                };
                (burst(30e-6, 20000.0) + burst(at, 2000.0)).round() as i16
            })
            .collect();
        Scan {
            label: format!("시험 {thickness_mm}"),
            frame: RawFrame::new(0, 1, 4000, Hertz::new(FS), samples).unwrap(),
            geometry: ProbeGeometry::single_pair(
                Meters::ZERO,
                WaveMode::Shear,
                Hertz::from_khz(50.0),
            ),
            placement: x_mm.map(|x| ScanPlacement {
                x: Meters::from_mm(x),
                y: Meters::from_mm(400.0),
                rotation_deg: 0.0,
            }),
            note: String::new(),
            calibration: None,
        }
    }

    #[test]
    fn cli_01_thickness_reads_each_scan_and_flags_the_outlier() {
        let cal =
            Calibration::manual(MetersPerSecond::new(2758.0), Seconds::from_micros(29.2)).unwrap();
        let project = Project {
            scans: vec![
                scan(&cal, 448.2, Some(0.0)),
                scan(&cal, 448.2, Some(10.0)),
                scan(&cal, 300.0, Some(20.0)),
                scan(&cal, 448.2, Some(30.0)),
                scan(&cal, 448.2, Some(40.0)),
                // 위치가 없는 스캔은 이웃과 견주지 않는다
                scan(&cal, 300.0, None),
            ],
            ..Project::default()
        };
        let readings = thickness(&project, &cal, &ThicknessParams::default()).unwrap();
        assert_eq!(readings.len(), 6);
        for i in [0, 1, 3, 4] {
            let d = readings[i].reading.thickness().unwrap();
            assert!((d.as_mm() - 448.2).abs() < 1.0, "{i}: {}", d.as_mm());
        }
        assert_eq!(
            readings[2].reading,
            Reading::Unreadable(Unreadable::Discontinuous)
        );
        let alone = readings[5].reading.thickness().unwrap();
        assert!((alone.as_mm() - 300.0).abs() < 1.0);

        let csv = to_csv(&readings);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 7);
        assert!(
            lines[1].starts_with("시험 448.2,0,400,448."),
            "{}",
            lines[1]
        );
        assert!(lines[3].contains(",,discontinuous,"), "{}", lines[3]);
        assert!(lines[6].starts_with("시험 300,,,"), "{}", lines[6]);
    }

    #[test]
    fn dat_05_a_mira_folder_becomes_a_project_and_the_assumptions_are_reported() {
        use contomo_core::{Hertz, WaveMode};
        let dir = std::env::temp_dir().join(format!("contomo-cli-mira-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("wall-3");
        std::fs::create_dir_all(&folder).unwrap();
        // 설명서(26장)의 형식대로: params.txt와 선형 모드의 원시 데이터(파형 28개 × 4,096표본)
        std::fs::write(
            folder.join("params.txt"),
            "version : 1.1\nanalog gain [dB] : 10\noperating frequency [kHz] : 50\nmaterial velocity [m/s] : 2600\ncomputed velocity [m/s] : 2860\n",
        )
        .unwrap();
        let samples: Vec<i16> = (0..28 * 4096).map(|i| (i % 2001) as i16 - 1000).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        std::fs::write(folder.join("raw_data.bin"), bytes).unwrap();

        let assumptions = contomo_io::MiraAssumptions {
            sample_rate: Hertz::from_khz(1000.0),
            column_pitch: Meters::from_mm(30.0),
            row_pitch: Meters::from_mm(30.0),
            wave: WaveMode::Shear,
            element_order: contomo_io::MiraElementOrder::RowMajor,
        };
        let output = dir.join("wall-3.contomo");
        let report = import_mira(&folder, &output, &assumptions).unwrap();
        assert!(report.contains("형식 버전 1.1"), "{report}");
        assert!(report.contains("장비가 구한 음속: 2860 m/s"), "{report}");
        assert!(report.contains("설명서에 없어 가정한 것"), "{report}");

        let project = contomo_io::open_project(&output).unwrap();
        assert_eq!(project.scans.len(), 1);
        let scan = &project.scans[0];
        assert_eq!((scan.frame.n_pairs(), scan.frame.n_samples()), (28, 4096));
        assert_eq!(scan.frame.samples(), samples.as_slice());
        assert_eq!(scan.geometry.pair_count(), 28);
        // 교정은 가져오지 않는다
        assert_eq!(scan.calibration, None);
        assert!(project.calibrations.is_empty());

        // 모르는 형식 버전은 읽지 않고 알린다
        std::fs::write(
            folder.join("params.txt"),
            "version : 9.9\noperating frequency [kHz] : 50\n",
        )
        .unwrap();
        let refused = import_mira(&folder, &output, &assumptions).unwrap_err();
        assert!(refused.contains("9.9"), "{refused}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
