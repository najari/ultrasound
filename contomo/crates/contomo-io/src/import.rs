//! 줄 스캔 데이터 가져오기(DAT-02).
//!
//! 한 파일이 탐촉자 한 쌍으로 한 줄을 따라 잰 A-스캔 묶음이다. 행이 위치, 열이 표본이다.
//! BAM의 공개 데이터셋 Pk266(doi:10.7910/DVN/NUU0WZ, CC0 1.0)이 이 모양이다.

use std::path::{Path, PathBuf};

use contomo_core::{
    Explain, Hertz, Message, Meters, ProbeGeometry, RawFrame, Scan, ScanPlacement, WaveMode,
};

use crate::npy;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {source}")]
    Npy {
        path: PathBuf,
        source: npy::NpyError,
    },
    #[error("{path}: {line}번째 줄 {column}번째 값 \"{text}\"는 16 bit 정수로 옮길 수 없다")]
    BadValue {
        path: PathBuf,
        line: usize,
        column: usize,
        text: String,
    },
    #[error("{path}: {line}번째 줄은 값이 {found}개인데 앞줄은 {expected}개다")]
    RaggedRow {
        path: PathBuf,
        line: usize,
        found: usize,
        expected: usize,
    },
    #[error("{path}: 데이터가 없다")]
    Empty { path: PathBuf },
    #[error("{path}: 파일 이름에서 Pk266의 줄 번호와 방향을 읽지 못했다")]
    NotPk266Name { path: PathBuf },
    #[error("{path}: 확장자가 csv도 npy도 아니다")]
    UnknownExtension { path: PathBuf },
    #[error("{path}: {reason}")]
    Invalid { path: PathBuf, reason: Message },
}

impl Explain for ImportError {
    fn english(&self) -> String {
        match self {
            Self::Io { path, source } => format!("{}: {}", path.display(), source.english()),
            Self::Npy { path, source } => format!("{}: {}", path.display(), source.english()),
            Self::BadValue {
                path,
                line,
                column,
                text,
            } => format!(
                "{}: value {column} \"{text}\" on line {line} cannot be converted to a 16-bit integer.",
                path.display()
            ),
            Self::RaggedRow {
                path,
                line,
                found,
                expected,
            } => format!(
                "{}: line {line} has {found} values, but the line before has {expected}.",
                path.display()
            ),
            Self::Empty { path } => format!("{}: there is no data.", path.display()),
            Self::NotPk266Name { path } => format!(
                "{}: could not read the Pk266 line number and direction from the file name.",
                path.display()
            ),
            Self::UnknownExtension { path } => {
                format!("{}: the extension is neither csv nor npy.", path.display())
            }
            Self::Invalid { path, reason } => format!("{}: {}", path.display(), reason.en),
        }
    }
}

/// 줄 스캔을 가져올 때 파일이 알려 주지 않는 조건
#[derive(Clone, Debug, PartialEq)]
pub struct LineLayout {
    pub sample_rate: Hertz,
    /// 이웃한 측정 위치 사이의 간격. 행 번호에 곱해 X 좌표를 만든다.
    pub pitch: Meters,
    /// 이 줄의 Y 좌표
    pub y: Meters,
    /// 탐촉자의 방향
    pub rotation_deg: f32,
    pub geometry: ProbeGeometry,
    /// 스캔 이름의 앞부분. 뒤에 X 위치가 붙는다.
    pub label: String,
}

/// 값이 모두 0인 행은 재지 않은 자리로 보고 건너뛴다. 행 번호는 그대로 X 좌표가 된다.
fn rows_to_scans(
    path: &Path,
    n_samples: usize,
    rows: impl Iterator<Item = Vec<i16>>,
    layout: &LineLayout,
) -> Result<Vec<Scan>, ImportError> {
    let n_samples = u32::try_from(n_samples).map_err(|_| ImportError::Invalid {
        path: path.to_owned(),
        reason: Message::new("표본 수가 너무 많다", "there are too many samples"),
    })?;
    let mut scans = Vec::new();
    for (row, samples) in rows.enumerate() {
        if samples.iter().all(|&s| s == 0) {
            continue;
        }
        let x = layout.pitch * row as f64;
        let frame =
            RawFrame::new(row as u64, 1, n_samples, layout.sample_rate, samples).map_err(|e| {
                ImportError::Invalid {
                    path: path.to_owned(),
                    reason: Message::of(&e),
                }
            })?;
        scans.push(Scan {
            label: format!("{} X{:04.0}", layout.label, x.as_mm()),
            frame,
            geometry: layout.geometry.clone(),
            placement: Some(ScanPlacement {
                x,
                y: layout.y,
                rotation_deg: layout.rotation_deg,
            }),
            note: String::new(),
            calibration: None,
        });
    }
    if scans.is_empty() {
        return Err(ImportError::Empty {
            path: path.to_owned(),
        });
    }
    Ok(scans)
}

fn parse_value(text: &str) -> Option<i16> {
    let text = text.trim();
    if let Ok(v) = text.parse::<i16>() {
        return Some(v);
    }
    // "-12.0"처럼 실수로 적힌 정수
    let v: f64 = text.parse().ok()?;
    let in_range = v >= f64::from(i16::MIN) && v <= f64::from(i16::MAX);
    (v.fract() == 0.0 && in_range).then_some(v as i16)
}

/// 쉼표로 나눈 CSV를 읽는다. 행이 측정 위치, 열이 표본이다.
pub fn import_line_csv(path: &Path, layout: &LineLayout) -> Result<Vec<Scan>, ImportError> {
    let text = std::fs::read_to_string(path).map_err(|source| ImportError::Io {
        path: path.to_owned(),
        source,
    })?;
    let mut rows: Vec<Vec<i16>> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut row = Vec::with_capacity(rows.first().map_or(0, Vec::len));
        for (column, field) in line.split(',').enumerate() {
            row.push(parse_value(field).ok_or_else(|| ImportError::BadValue {
                path: path.to_owned(),
                line: index + 1,
                column: column + 1,
                text: field.trim().chars().take(24).collect(),
            })?);
        }
        if let Some(first) = rows.first()
            && first.len() != row.len()
        {
            return Err(ImportError::RaggedRow {
                path: path.to_owned(),
                line: index + 1,
                found: row.len(),
                expected: first.len(),
            });
        }
        rows.push(row);
    }
    let n_samples = rows.first().map_or(0, Vec::len);
    rows_to_scans(path, n_samples, rows.into_iter(), layout)
}

/// 2차원 npy 배열을 읽는다. 행이 측정 위치, 열이 표본이다.
pub fn import_line_npy(path: &Path, layout: &LineLayout) -> Result<Vec<Scan>, ImportError> {
    let npy_error = |source| ImportError::Npy {
        path: path.to_owned(),
        source,
    };
    let bytes = std::fs::read(path).map_err(|source| ImportError::Io {
        path: path.to_owned(),
        source,
    })?;
    let array = npy::read(bytes.as_slice()).map_err(npy_error)?;
    let cols = array.cols;
    let samples = array.into_i16().map_err(npy_error)?;
    if cols == 0 {
        return Err(ImportError::Empty {
            path: path.to_owned(),
        });
    }
    let rows = samples.chunks_exact(cols).map(<[i16]>::to_vec);
    rows_to_scans(path, cols, rows, layout)
}

/// 확장자를 보고 CSV나 npy로 읽는다.
pub fn import_line(path: &Path, layout: &LineLayout) -> Result<Vec<Scan>, ImportError> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("csv") => import_line_csv(path, layout),
        Some("npy") => import_line_npy(path, layout),
        _ => Err(ImportError::UnknownExtension {
            path: path.to_owned(),
        }),
    }
}

/// Pk266 데이터셋의 수집 조건(Maack 외 2023)
pub mod pk266 {
    use super::*;

    /// 표본화 주파수
    pub const SAMPLE_RATE: Hertz = Hertz::new(2.0e6);
    /// 측정 격자의 간격[mm]
    pub const PITCH_MM: f64 = 10.0;
    /// 탐촉자의 공칭 중심 주파수
    pub const NOMINAL_FREQ: Hertz = Hertz::new(50.0e3);

    /// 파일 이름에서 읽은 줄의 정보
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct LineName {
        /// 1부터 세는 Y 방향 줄 번호
        pub y_index: u32,
        /// 탐촉자의 방향. 0 또는 90
        pub rotation_deg: f32,
    }

    /// `Pk266_Shear_X001-X201_Y041_Rot00.csv` 같은 이름을 읽는다.
    pub fn parse_name(path: &Path) -> Option<LineName> {
        let stem = path.file_stem()?.to_str()?;
        let mut parts = stem.split('_');
        if parts.next()? != "Pk266" || parts.next()? != "Shear" {
            return None;
        }
        parts.next()?;
        let y_index = parts.next()?.strip_prefix('Y')?.parse().ok()?;
        let rotation_deg = match parts.next()? {
            "Rot00" => 0.0,
            "Rot90" => 90.0,
            _ => return None,
        };
        Some(LineName {
            y_index,
            rotation_deg,
        })
    }

    /// Pk266의 횡파 줄 하나를 가져온다.
    ///
    /// 송신과 수신 소자의 간격은 공개된 자료에서 찾지 못했다. `probe_spacing`으로 받으며,
    /// 0과 50 mm 사이에서는 두께 결과가 약 0.1 mm 달라진다(Python 검증 결과).
    pub fn import(path: &Path, probe_spacing: Meters) -> Result<Vec<Scan>, ImportError> {
        let name = parse_name(path).ok_or_else(|| ImportError::NotPk266Name {
            path: path.to_owned(),
        })?;
        let rotation = if name.rotation_deg == 0.0 {
            "Rot00"
        } else {
            "Rot90"
        };
        let layout = LineLayout {
            sample_rate: SAMPLE_RATE,
            pitch: Meters::from_mm(PITCH_MM),
            y: Meters::from_mm(PITCH_MM * f64::from(name.y_index.saturating_sub(1))),
            rotation_deg: name.rotation_deg,
            geometry: ProbeGeometry::single_pair(probe_spacing, WaveMode::Shear, NOMINAL_FREQ),
            label: format!("Pk266 Y{:03} {rotation}", name.y_index),
        };
        import_line(path, &layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 입출력 크레이트의 모든 오류가 영어 문장을 낸다.
    #[test]
    fn nfr_11_every_io_error_has_an_english_sentence() {
        use contomo_core::{FrameError, has_hangul};

        use crate::mira::MiraError;
        use crate::npy::NpyError;
        use crate::project::ProjectFileError;
        use crate::report::ReportError;

        let path = || PathBuf::from("a/b.csv");
        let io = || std::io::Error::other("disk full");
        let json = || serde_json::from_str::<u8>("x").unwrap_err();
        let npy_errors = || {
            vec![
                NpyError::NotNpy,
                NpyError::UnsupportedVersion(9, 0),
                NpyError::BadHeader(Message::new("머리말이 너무 길다", "the header is too long")),
                NpyError::UnsupportedType("<c8".to_owned()),
                NpyError::FortranOrder,
                NpyError::UnsupportedRank(3),
                NpyError::Truncated { rows: 2, cols: 3 },
                NpyError::NotAnInt16(1.5e9),
                NpyError::Io(io()),
            ]
        };
        let mut errors: Vec<Box<dyn Explain>> = vec![
            Box::new(ImportError::Io {
                path: path(),
                source: io(),
            }),
            Box::new(ImportError::BadValue {
                path: path(),
                line: 2,
                column: 3,
                text: "abc".to_owned(),
            }),
            Box::new(ImportError::RaggedRow {
                path: path(),
                line: 4,
                found: 3,
                expected: 5,
            }),
            Box::new(ImportError::Empty { path: path() }),
            Box::new(ImportError::NotPk266Name { path: path() }),
            Box::new(ImportError::UnknownExtension { path: path() }),
            Box::new(ImportError::Invalid {
                path: path(),
                reason: Message::of(&FrameError::Empty),
            }),
            Box::new(MiraError::Io {
                path: path(),
                source: io(),
            }),
            Box::new(MiraError::NotAFolder { path: path() }),
            Box::new(MiraError::MissingFile { path: path() }),
            Box::new(MiraError::NoRawData { path: path() }),
            Box::new(MiraError::NotText { path: path() }),
            Box::new(MiraError::MissingVersion {
                path: path(),
                supported: "1.1".to_owned(),
            }),
            Box::new(MiraError::UnsupportedVersion {
                path: path(),
                found: "2.0".to_owned(),
                supported: "1.1".to_owned(),
            }),
            Box::new(MiraError::BadParamLine {
                path: path(),
                line: 3,
                text: "loose words".to_owned(),
            }),
            Box::new(MiraError::UnexpectedUnit {
                path: path(),
                line: 7,
                name: "velocity".to_owned(),
                found: "in/mus".to_owned(),
                expected: "m/s",
            }),
            Box::new(MiraError::DuplicateParam {
                path: path(),
                line: 8,
                name: "gain".to_owned(),
            }),
            Box::new(MiraError::MissingFrequency { path: path() }),
            Box::new(MiraError::ConfigJson {
                path: path(),
                source: json(),
            }),
            Box::new(MiraError::BadRawSize {
                path: path(),
                bytes: 12,
            }),
            Box::new(MiraError::BadVelocitySize {
                path: path(),
                bytes: 12,
            }),
            Box::new(MiraError::UnsupportedInstrument {
                path: path(),
                waveforms: 120,
            }),
            Box::new(MiraError::BadAssumption {
                reason: Message::new("열 간격 값이 0이다", "the column pitch is 0"),
            }),
            Box::new(MiraError::Invalid {
                path: path(),
                reason: Message::of(&FrameError::Empty),
            }),
            Box::new(ProjectFileError::Io {
                path: path(),
                source: io(),
            }),
            Box::new(ProjectFileError::Zip(zip::result::ZipError::FileNotFound)),
            Box::new(ProjectFileError::Json {
                entry: "manifest.json".to_owned(),
                source: json(),
            }),
            Box::new(ProjectFileError::NotAProject),
            Box::new(ProjectFileError::NewerFormat {
                found: 9,
                supported: 5,
            }),
            Box::new(ProjectFileError::Invalid {
                entry: "scans/0001/raw.npy".to_owned(),
                reason: Message::new("스캔 번호는 1부터다", "scan numbers start at 1"),
            }),
            Box::new(ReportError::Font(Message::new(
                "글꼴의 단위(unitsPerEm)가 0이다",
                "the font's unitsPerEm is 0",
            ))),
            Box::new(ReportError::FontSubset(Message::same("bad table"))),
            Box::new(ReportError::Figure {
                number: 1,
                title: "B-scan".to_owned(),
                width: 4,
                height: 4,
                len: 3,
            }),
            Box::new(ReportError::Page {
                width_mm: 10.0,
                height_mm: 10.0,
                margin_mm: 20.0,
            }),
            Box::new(ReportError::Io {
                path: path(),
                source: io(),
            }),
        ];
        for expected in ["수", "0 이상의 정수", "true나 false", "글"] {
            errors.push(Box::new(MiraError::BadParamValue {
                path: path(),
                line: 2,
                name: "gain".to_owned(),
                value: "x".to_owned(),
                expected,
            }));
        }
        for error in npy_errors() {
            errors.push(Box::new(ImportError::Npy {
                path: path(),
                source: error,
            }));
        }
        for error in npy_errors() {
            errors.push(Box::new(ProjectFileError::Npy {
                entry: "scans/0001/raw.npy".to_owned(),
                source: error,
            }));
        }
        errors.extend(
            npy_errors()
                .into_iter()
                .map(|error| Box::new(error) as Box<dyn Explain>),
        );
        for error in &errors {
            let english = error.english();
            assert!(!english.is_empty(), "{error}");
            assert!(!has_hangul(&english), "{english}");
        }
        assert_eq!(
            ImportError::Empty { path: path() }.to_string(),
            format!("{}: 데이터가 없다", path().display())
        );
        assert_eq!(
            ProjectFileError::Invalid {
                entry: "map.json".to_owned(),
                reason: Message::new("스캔 번호는 1부터다", "scan numbers start at 1"),
            }
            .to_string(),
            "map.json: 스캔 번호는 1부터다"
        );
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("contomo-import-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, name: &str, content: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, content).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dat_02_pk266_name_gives_line_and_rotation() {
        let name = pk266::parse_name(Path::new("data/Pk266_Shear_X001-X201_Y041_Rot00.csv"));
        assert_eq!(
            name,
            Some(pk266::LineName {
                y_index: 41,
                rotation_deg: 0.0
            })
        );
        let name = pk266::parse_name(Path::new("Pk266_Shear_X001-X201_Y006_Rot90.csv")).unwrap();
        assert_eq!((name.y_index, name.rotation_deg), (6, 90.0));
        assert_eq!(pk266::parse_name(Path::new("X-values.csv")), None);
        assert_eq!(
            pk266::parse_name(Path::new("Pk266_Shear_X001-X201_Y006_Rot45.csv")),
            None
        );
    }

    #[test]
    fn dat_02_pk266_csv_skips_unmeasured_rows_and_keeps_positions() {
        let dir = TempDir::new("csv");
        // 첫 행과 끝 행은 재지 않은 자리(모두 0)다
        let csv = "0.0,0.0,0.0,0.0\n1.0,-2.0,3.0,-22605.0\n0,0,0,0\n5,6,7,8\n0.0,0.0,0.0,0.0\n";
        let path = dir.write("Pk266_Shear_X001-X201_Y041_Rot90.csv", csv.as_bytes());
        let scans = pk266::import(&path, Meters::ZERO).unwrap();

        assert_eq!(scans.len(), 2);
        assert_eq!(scans[0].frame.samples(), &[1, -2, 3, -22605]);
        assert_eq!(scans[1].frame.samples(), &[5, 6, 7, 8]);
        assert_eq!(scans[0].frame.sample_rate(), pk266::SAMPLE_RATE);
        assert_eq!(scans[0].label, "Pk266 Y041 Rot90 X0010");

        let place = scans[1].placement.unwrap();
        assert!((place.x.as_mm() - 30.0).abs() < 1e-9);
        assert!((place.y.as_mm() - 400.0).abs() < 1e-9);
        assert_eq!(place.rotation_deg, 90.0);
        assert_eq!(scans[0].geometry.pair_count(), 1);
    }

    #[test]
    fn dat_02_csv_reports_the_place_of_a_bad_value() {
        let dir = TempDir::new("bad");
        let layout = LineLayout {
            sample_rate: Hertz::new(1e6),
            pitch: Meters::from_mm(10.0),
            y: Meters::ZERO,
            rotation_deg: 0.0,
            geometry: ProbeGeometry::single_pair(
                Meters::ZERO,
                WaveMode::Shear,
                Hertz::from_khz(50.0),
            ),
            label: "줄".to_owned(),
        };
        let path = dir.write("a.csv", b"1,2,3\n4,5.5,6\n");
        assert!(matches!(
            import_line(&path, &layout),
            Err(ImportError::BadValue {
                line: 2,
                column: 2,
                ..
            })
        ));
        let path = dir.write("b.csv", b"1,2,3\n4,5\n");
        assert!(matches!(
            import_line(&path, &layout),
            Err(ImportError::RaggedRow {
                line: 2,
                found: 2,
                expected: 3,
                ..
            })
        ));
        let path = dir.write("c.csv", b"0,0\n0,0\n");
        assert!(matches!(
            import_line(&path, &layout),
            Err(ImportError::Empty { .. })
        ));
        let path = dir.write("d.txt", b"1,2\n");
        assert!(matches!(
            import_line(&path, &layout),
            Err(ImportError::UnknownExtension { .. })
        ));
    }

    #[test]
    fn dat_02_npy_line_gives_the_same_scans_as_csv() {
        let dir = TempDir::new("npy");
        let layout = LineLayout {
            sample_rate: Hertz::new(2e6),
            pitch: Meters::from_mm(10.0),
            y: Meters::from_mm(50.0),
            rotation_deg: 0.0,
            geometry: ProbeGeometry::single_pair(
                Meters::ZERO,
                WaveMode::Shear,
                Hertz::from_khz(50.0),
            ),
            label: "줄".to_owned(),
        };
        let csv = dir.write("line.csv", b"0,0,0\n1,-2,3\n4,5,-6\n");
        let mut bytes = Vec::new();
        npy::write_i16_2d(&mut bytes, 3, 3, &[0, 0, 0, 1, -2, 3, 4, 5, -6]).unwrap();
        let npy_path = dir.write("line.npy", &bytes);

        let from_csv = import_line(&csv, &layout).unwrap();
        let from_npy = import_line(&npy_path, &layout).unwrap();
        assert_eq!(from_csv.len(), 2);
        assert_eq!(from_csv, from_npy);
    }
}
