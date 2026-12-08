//! 프로젝트 파일 저장과 열기(DAT-01, 설계 문서 5.2절).
//!
//! 프로젝트 파일은 압축하지 않은 ZIP 하나다. 안에 JSON 메타데이터와 NumPy 배열이
//! 들어 있어 Python의 `numpy.load`로 그대로 열린다. 형식의 명세는 `docs/file-format.md`다.
//!
//! ```text
//! manifest.json            형식 버전, 프로젝트 정보, 교정과 스캔 목록
//! calibration/0001.json    음속, 영점 시간, 방법
//! scans/0001/meta.json     프레임 조건, 배열 기하, 위치
//! scans/0001/raw.npy       int16 [쌍, 표본]
//! ```

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use contomo_core::{
    Annotation, AnnotationKind, AnnotationShape, AnnotationTarget, Calibration, CalibrationMethod,
    CalibrationRecord, Element, Explain, Hertz, Message, Meters, MetersPerSecond, Pair, PairSet,
    Position, ProbeGeometry, Project, ProjectInfo, RawFrame, Scan, ScanMap, ScanPlacement, Seconds,
    ThicknessReference, WaveMode,
};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::npy;

/// 이 프로그램이 쓰는 형식 버전
pub const FORMAT_VERSION: u32 = 5;
/// `manifest.json`의 `format` 값
pub const FORMAT_NAME: &str = "contomo-project";

pub mod workdir;

#[derive(Debug, thiserror::Error)]
pub enum ProjectFileError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("ZIP을 다루지 못했다: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("{entry}: JSON을 해석하지 못했다: {source}")]
    Json {
        entry: String,
        source: serde_json::Error,
    },
    #[error("{entry}: {source}")]
    Npy {
        entry: String,
        source: npy::NpyError,
    },
    #[error("ConTomo 프로젝트 파일이 아니다")]
    NotAProject,
    #[error(
        "이 파일의 형식 버전 {found}은 이 프로그램이 아는 버전 {supported}보다 새롭다. 프로그램을 갱신해야 한다"
    )]
    NewerFormat { found: u32, supported: u32 },
    #[error("{entry}: {reason}")]
    Invalid { entry: String, reason: Message },
}

impl Explain for ProjectFileError {
    fn english(&self) -> String {
        match self {
            Self::Io { path, source } => format!("{}: {}", path.display(), source.english()),
            Self::Zip(error) => format!("Could not handle the ZIP archive: {error}"),
            Self::Json { entry, source } => {
                format!("{entry}: could not interpret the JSON: {source}")
            }
            Self::Npy { entry, source } => format!("{entry}: {}", source.english()),
            Self::NotAProject => "This is not a ConTomo project file.".to_string(),
            Self::NewerFormat { found, supported } => format!(
                "The format version {found} of this file is newer than version {supported} known to this program. Update the program."
            ),
            Self::Invalid { entry, reason } => format!("{entry}: {}", reason.en),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    format_version: u32,
    /// 파일을 쓴 프로그램의 버전
    created_with: String,
    project: InfoDto,
    /// 교정 파일의 경로
    calibrations: Vec<String>,
    /// 스캔 폴더의 경로
    scans: Vec<String>,
    /// 맵 폴더의 경로. 형식 버전 3에서 생겼다.
    #[serde(default)]
    maps: Vec<String>,
}

/// `maps/NNNN/map.json`. 형식 버전 3에서 생겼다.
#[derive(Serialize, Deserialize)]
struct MapDto {
    name: String,
    /// 칸 (0, 0)의 가운데 `[x, y]`
    origin_m: [f64; 2],
    /// 칸 간격 `[x, y]`
    step_m: [f64; 2],
    cols: u32,
    rows: u32,
    /// 칸마다의 스캔 번호. `scans/0001`이 1이고 재지 않은 칸은 null이다. 순서는 `[행][열]`이다.
    cells: Vec<Option<u32>>,
}

/// `annotations.json`. 형식 버전 4에서 생겼다.
#[derive(Serialize, Deserialize)]
struct AnnotationsDto {
    annotations: Vec<AnnotationDto>,
}

#[derive(Serialize, Deserialize)]
struct AnnotationDto {
    kind: KindDto,
    note: String,
    target: TargetDto,
    /// 표식을 찍을 때 쓰던 교정
    placed_with: PlacedDto,
    shape: ShapeDto,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum KindDto {
    Rebar,
    Duct,
    Void,
    Delamination,
    BackWall,
    Other,
}

/// 표식이 붙은 데이터. 번호는 1부터다(`scans/0001`, `maps/0001`).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TargetDto {
    Scan(u32),
    Map(u32),
}

#[derive(Serialize, Deserialize)]
struct PlacedDto {
    velocity_m_per_s: f64,
    zero_time_s: f64,
}

/// 좌표는 `[x, y, z]`다.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ShapeDto {
    Point { at_m: [f64; 3] },
    Distance { from_m: [f64; 3], to_m: [f64; 3] },
    Box { min_m: [f64; 3], max_m: [f64; 3] },
    Curve { points_m: Vec<[f64; 3]> },
}

fn point_to_dto(p: Position) -> [f64; 3] {
    [p.x.value(), p.y.value(), p.z.value()]
}

fn point_from_dto(p: [f64; 3]) -> Position {
    Position {
        x: Meters::new(p[0]),
        y: Meters::new(p[1]),
        z: Meters::new(p[2]),
    }
}

fn annotation_to_dto(note: &Annotation) -> AnnotationDto {
    AnnotationDto {
        kind: match note.kind {
            AnnotationKind::Rebar => KindDto::Rebar,
            AnnotationKind::Duct => KindDto::Duct,
            AnnotationKind::Void => KindDto::Void,
            AnnotationKind::Delamination => KindDto::Delamination,
            AnnotationKind::BackWall => KindDto::BackWall,
            AnnotationKind::Other => KindDto::Other,
        },
        note: note.note.clone(),
        target: match note.target {
            AnnotationTarget::Scan(index) => TargetDto::Scan(index as u32 + 1),
            AnnotationTarget::Map(index) => TargetDto::Map(index as u32 + 1),
        },
        placed_with: PlacedDto {
            velocity_m_per_s: note.placed_with.velocity().value(),
            zero_time_s: note.placed_with.zero_time().value(),
        },
        shape: match &note.shape {
            AnnotationShape::Point(p) => ShapeDto::Point {
                at_m: point_to_dto(*p),
            },
            AnnotationShape::Distance(a, b) => ShapeDto::Distance {
                from_m: point_to_dto(*a),
                to_m: point_to_dto(*b),
            },
            AnnotationShape::Box { min, max } => ShapeDto::Box {
                min_m: point_to_dto(*min),
                max_m: point_to_dto(*max),
            },
            AnnotationShape::Curve(points) => ShapeDto::Curve {
                points_m: points.iter().map(|p| point_to_dto(*p)).collect(),
            },
        },
    }
}

fn annotation_from_dto(dto: AnnotationDto, entry: &str) -> Result<Annotation, ProjectFileError> {
    let number = |n: u32| {
        n.checked_sub(1).map(|index| index as usize).ok_or_else(|| {
            invalid(
                entry,
                "스캔과 맵의 번호는 1부터다",
                "scan and map numbers start at 1",
            )
        })
    };
    let coordinates: Vec<f64> = match &dto.shape {
        ShapeDto::Point { at_m } => at_m.to_vec(),
        ShapeDto::Distance { from_m, to_m } => [from_m.as_slice(), to_m.as_slice()].concat(),
        ShapeDto::Box { min_m, max_m } => [min_m.as_slice(), max_m.as_slice()].concat(),
        ShapeDto::Curve { points_m } => points_m.iter().flatten().copied().collect(),
    };
    if coordinates.iter().any(|c| !c.is_finite()) {
        return Err(invalid(
            entry,
            "표식의 좌표가 유한한 수가 아니다",
            "the annotation coordinates are not finite numbers",
        ));
    }
    let shape = match dto.shape {
        ShapeDto::Point { at_m } => AnnotationShape::Point(point_from_dto(at_m)),
        ShapeDto::Distance { from_m, to_m } => {
            AnnotationShape::Distance(point_from_dto(from_m), point_from_dto(to_m))
        }
        ShapeDto::Box { min_m, max_m } => {
            AnnotationShape::boxed(point_from_dto(min_m), point_from_dto(max_m))
        }
        ShapeDto::Curve { points_m } => {
            if points_m.len() < 2 {
                return Err(invalid(
                    entry,
                    "곡선의 점은 둘 이상이어야 한다",
                    "a curve needs at least two points",
                ));
            }
            AnnotationShape::Curve(points_m.into_iter().map(point_from_dto).collect())
        }
    };
    Ok(Annotation {
        kind: match dto.kind {
            KindDto::Rebar => AnnotationKind::Rebar,
            KindDto::Duct => AnnotationKind::Duct,
            KindDto::Void => AnnotationKind::Void,
            KindDto::Delamination => AnnotationKind::Delamination,
            KindDto::BackWall => AnnotationKind::BackWall,
            KindDto::Other => AnnotationKind::Other,
        },
        shape,
        note: dto.note,
        target: match dto.target {
            TargetDto::Scan(n) => AnnotationTarget::Scan(number(n)?),
            TargetDto::Map(n) => AnnotationTarget::Map(number(n)?),
        },
        placed_with: Calibration::manual(
            MetersPerSecond::new(dto.placed_with.velocity_m_per_s),
            Seconds::new(dto.placed_with.zero_time_s),
        )
        .map_err(|e| invalid_by(entry, &e))?,
    })
}

/// 주석을 담는 항목의 이름
const ANNOTATIONS: &str = "annotations.json";

fn map_to_dto(map: &ScanMap) -> MapDto {
    MapDto {
        name: map.name().to_owned(),
        origin_m: [map.origin().0.value(), map.origin().1.value()],
        step_m: [map.step().0.value(), map.step().1.value()],
        cols: map.cols(),
        rows: map.rows(),
        cells: map
            .cells()
            .iter()
            .map(|cell| cell.map(|scan| scan as u32 + 1))
            .collect(),
    }
}

fn map_from_dto(dto: MapDto, entry: &str) -> Result<ScanMap, ProjectFileError> {
    let mut cells = Vec::with_capacity(dto.cells.len());
    for cell in dto.cells {
        cells.push(match cell {
            None => None,
            Some(0) => {
                return Err(invalid(
                    entry,
                    "스캔 번호는 1부터다",
                    "scan numbers start at 1",
                ));
            }
            Some(number) => Some(number as usize - 1),
        });
    }
    ScanMap::new(
        dto.name,
        (Meters::new(dto.origin_m[0]), Meters::new(dto.origin_m[1])),
        (Meters::new(dto.step_m[0]), Meters::new(dto.step_m[1])),
        dto.cols,
        dto.rows,
    )
    .and_then(|map| map.with_cells(cells))
    .map_err(|e| invalid_by(entry, &e))
}

#[derive(Serialize, Deserialize)]
struct InfoDto {
    name: String,
    structure: String,
    inspector: String,
    note: String,
}

#[derive(Serialize, Deserialize)]
struct CalibrationDto {
    velocity_m_per_s: f64,
    zero_time_s: f64,
    method: MethodDto,
    /// 교정할 때 탐촉자를 댄 자리. 형식 버전 2에서 생겼다.
    #[serde(default)]
    placement: Option<PlacementDto>,
    /// 교정한 시각(1970-01-01 UTC부터의 초). 형식 버전 2에서 생겼다.
    #[serde(default)]
    recorded_at_unix_s: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum MethodDto {
    Manual,
    TwoThickness {
        references: [ReferenceDto; 2],
        half_spacing_m: f64,
    },
    /// 형식 버전 2에서 생겼다.
    SurfaceWave {
        residual_s: f64,
        pairs_used: u32,
    },
    /// 형식 버전 5에서 생겼다. 영점 시간은 주어진 값이다.
    OneThickness {
        reference: ReferenceDto,
        half_spacing_m: f64,
    },
}

#[derive(Serialize, Deserialize)]
struct ReferenceDto {
    thickness_m: f64,
    echo_time_s: f64,
}

#[derive(Serialize, Deserialize)]
struct ScanDto {
    label: String,
    note: String,
    /// 교정 번호. `calibration/0001.json`이 1이다.
    calibration: Option<u32>,
    placement: Option<PlacementDto>,
    frame: FrameDto,
    geometry: GeometryDto,
}

#[derive(Serialize, Deserialize)]
struct PlacementDto {
    x_m: f64,
    y_m: f64,
    rotation_deg: f32,
}

#[derive(Serialize, Deserialize)]
struct FrameDto {
    seq: u64,
    n_pairs: u32,
    n_samples: u32,
    sample_rate_hz: f64,
    trigger_delay_s: f64,
    gain_db: f32,
}

#[derive(Serialize, Deserialize)]
struct GeometryDto {
    wave: WaveDto,
    nominal_freq_hz: f64,
    /// 소자 좌표 `[x, y, z]`
    elements_m: Vec<[f64; 3]>,
    pairs: PairsDto,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum WaveDto {
    Shear,
    Longitudinal,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum PairsDto {
    FullMatrix,
    UpperTriangle,
    /// `[송신, 수신]`의 목록
    Fixed {
        list: Vec<[u16; 2]>,
    },
}

fn calibration_to_dto(record: &CalibrationRecord) -> CalibrationDto {
    let c = &record.calibration;
    CalibrationDto {
        placement: record.placement.map(|p| PlacementDto {
            x_m: p.x.value(),
            y_m: p.y.value(),
            rotation_deg: p.rotation_deg,
        }),
        recorded_at_unix_s: record.recorded_at_unix_s,
        velocity_m_per_s: c.velocity().value(),
        zero_time_s: c.zero_time().value(),
        method: match c.method() {
            CalibrationMethod::Manual => MethodDto::Manual,
            CalibrationMethod::TwoThickness {
                references,
                half_spacing,
            } => MethodDto::TwoThickness {
                references: references.map(|r| ReferenceDto {
                    thickness_m: r.thickness.value(),
                    echo_time_s: r.echo_time.value(),
                }),
                half_spacing_m: half_spacing.value(),
            },
            CalibrationMethod::SurfaceWave {
                residual,
                pairs_used,
            } => MethodDto::SurfaceWave {
                residual_s: residual.value(),
                pairs_used,
            },
            CalibrationMethod::OneThickness {
                reference,
                half_spacing,
            } => MethodDto::OneThickness {
                reference: ReferenceDto {
                    thickness_m: reference.thickness.value(),
                    echo_time_s: reference.echo_time.value(),
                },
                half_spacing_m: half_spacing.value(),
            },
        },
    }
}

fn calibration_from_dto(
    dto: CalibrationDto,
    entry: &str,
) -> Result<CalibrationRecord, ProjectFileError> {
    let method = match dto.method {
        MethodDto::Manual => CalibrationMethod::Manual,
        MethodDto::TwoThickness {
            references,
            half_spacing_m,
        } => CalibrationMethod::TwoThickness {
            references: references.map(|r| ThicknessReference {
                thickness: Meters::new(r.thickness_m),
                echo_time: Seconds::new(r.echo_time_s),
            }),
            half_spacing: Meters::new(half_spacing_m),
        },
        MethodDto::SurfaceWave {
            residual_s,
            pairs_used,
        } => CalibrationMethod::SurfaceWave {
            residual: Seconds::new(residual_s),
            pairs_used,
        },
        MethodDto::OneThickness {
            reference,
            half_spacing_m,
        } => CalibrationMethod::OneThickness {
            reference: ThicknessReference {
                thickness: Meters::new(reference.thickness_m),
                echo_time: Seconds::new(reference.echo_time_s),
            },
            half_spacing: Meters::new(half_spacing_m),
        },
    };
    let calibration = Calibration::new(
        MetersPerSecond::new(dto.velocity_m_per_s),
        Seconds::new(dto.zero_time_s),
        method,
    )
    .map_err(|e| invalid_by(entry, &e))?;
    Ok(CalibrationRecord {
        calibration,
        placement: dto.placement.map(|p| ScanPlacement {
            x: Meters::new(p.x_m),
            y: Meters::new(p.y_m),
            rotation_deg: p.rotation_deg,
        }),
        recorded_at_unix_s: dto.recorded_at_unix_s,
    })
}

fn scan_to_dto(scan: &Scan) -> ScanDto {
    let g = &scan.geometry;
    ScanDto {
        label: scan.label.clone(),
        note: scan.note.clone(),
        calibration: scan.calibration.map(|i| i as u32 + 1),
        placement: scan.placement.map(|p| PlacementDto {
            x_m: p.x.value(),
            y_m: p.y.value(),
            rotation_deg: p.rotation_deg,
        }),
        frame: FrameDto {
            seq: scan.frame.seq(),
            n_pairs: scan.frame.n_pairs(),
            n_samples: scan.frame.n_samples(),
            sample_rate_hz: scan.frame.sample_rate().value(),
            trigger_delay_s: scan.frame.trigger_delay().value(),
            gain_db: scan.frame.gain_db(),
        },
        geometry: GeometryDto {
            wave: match g.wave() {
                WaveMode::Shear => WaveDto::Shear,
                WaveMode::Longitudinal => WaveDto::Longitudinal,
            },
            nominal_freq_hz: g.nominal_freq().value(),
            elements_m: g
                .elements()
                .iter()
                .map(|e| {
                    [
                        e.position.x.value(),
                        e.position.y.value(),
                        e.position.z.value(),
                    ]
                })
                .collect(),
            pairs: match g.pair_set() {
                PairSet::FullMatrix => PairsDto::FullMatrix,
                PairSet::UpperTriangle => PairsDto::UpperTriangle,
                PairSet::Fixed(list) => PairsDto::Fixed {
                    list: list.iter().map(|p| [p.tx, p.rx]).collect(),
                },
            },
        },
    }
}

fn scan_from_dto(dto: ScanDto, samples: Vec<i16>, entry: &str) -> Result<Scan, ProjectFileError> {
    let frame = RawFrame::new(
        dto.frame.seq,
        dto.frame.n_pairs,
        dto.frame.n_samples,
        Hertz::new(dto.frame.sample_rate_hz),
        samples,
    )
    .map_err(|e| invalid_by(entry, &e))?
    .with_trigger_delay(Seconds::new(dto.frame.trigger_delay_s))
    .with_gain_db(dto.frame.gain_db);

    let elements = dto
        .geometry
        .elements_m
        .iter()
        .map(|&[x, y, z]| Element {
            position: Position {
                x: Meters::new(x),
                y: Meters::new(y),
                z: Meters::new(z),
            },
        })
        .collect();
    let pairs = match dto.geometry.pairs {
        PairsDto::FullMatrix => PairSet::FullMatrix,
        PairsDto::UpperTriangle => PairSet::UpperTriangle,
        PairsDto::Fixed { list } => {
            PairSet::Fixed(list.iter().map(|&[tx, rx]| Pair { tx, rx }).collect())
        }
    };
    let wave = match dto.geometry.wave {
        WaveDto::Shear => WaveMode::Shear,
        WaveDto::Longitudinal => WaveMode::Longitudinal,
    };
    let geometry = ProbeGeometry::new(
        elements,
        pairs,
        wave,
        Hertz::new(dto.geometry.nominal_freq_hz),
    )
    .map_err(|e| invalid_by(entry, &e))?;

    let calibration = match dto.calibration {
        None => None,
        Some(0) => {
            return Err(invalid(
                entry,
                "교정 번호는 1부터 센다",
                "calibration numbers start at 1",
            ));
        }
        Some(n) => Some(n as usize - 1),
    };
    Ok(Scan {
        label: dto.label,
        frame,
        geometry,
        placement: dto.placement.map(|p| ScanPlacement {
            x: Meters::new(p.x_m),
            y: Meters::new(p.y_m),
            rotation_deg: p.rotation_deg,
        }),
        note: dto.note,
        calibration,
    })
}

/// 항목의 내용이 잘못됐다는 오류. 까닭을 한국어와 영어로 적는다.
fn invalid(entry: &str, ko: impl Into<String>, en: impl Into<String>) -> ProjectFileError {
    ProjectFileError::Invalid {
        entry: entry.to_owned(),
        reason: Message::new(ko, en),
    }
}

/// 항목의 내용이 잘못됐다는 오류. 까닭은 다른 오류의 두 문장이다.
fn invalid_by(entry: &str, error: &impl Explain) -> ProjectFileError {
    ProjectFileError::Invalid {
        entry: entry.to_owned(),
        reason: Message::of(error),
    }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> ProjectFileError + '_ {
    move |source| ProjectFileError::Io {
        path: path.to_owned(),
        source,
    }
}

fn to_json<T: Serialize>(value: &T, entry: &str) -> Result<Vec<u8>, ProjectFileError> {
    serde_json::to_vec_pretty(value).map_err(|source| ProjectFileError::Json {
        entry: entry.to_owned(),
        source,
    })
}

/// 프로젝트를 ZIP으로 쓴다.
fn write_archive(
    out: impl Write + std::io::Seek,
    project: &Project,
) -> Result<(), ProjectFileError> {
    project
        .validate()
        .map_err(|e| invalid_by("manifest.json", &e))?;
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(out);
    let zip_io = |source: std::io::Error| ProjectFileError::Io {
        path: PathBuf::from("(zip)"),
        source,
    };

    let calibrations: Vec<String> = (1..=project.calibrations.len())
        .map(|n| format!("calibration/{n:04}.json"))
        .collect();
    let scans: Vec<String> = (1..=project.scans.len())
        .map(|n| format!("scans/{n:04}"))
        .collect();
    let maps: Vec<String> = (1..=project.maps.len())
        .map(|n| format!("maps/{n:04}"))
        .collect();
    let manifest = Manifest {
        format: FORMAT_NAME.to_owned(),
        format_version: FORMAT_VERSION,
        created_with: format!("contomo {}", env!("CARGO_PKG_VERSION")),
        project: InfoDto {
            name: project.info.name.clone(),
            structure: project.info.structure.clone(),
            inspector: project.info.inspector.clone(),
            note: project.info.note.clone(),
        },
        calibrations: calibrations.clone(),
        scans: scans.clone(),
        maps: maps.clone(),
    };
    zip.start_file("manifest.json", stored)?;
    zip.write_all(&to_json(&manifest, "manifest.json")?)
        .map_err(zip_io)?;

    for (entry, calibration) in calibrations.iter().zip(&project.calibrations) {
        zip.start_file(entry.as_str(), stored)?;
        zip.write_all(&to_json(&calibration_to_dto(calibration), entry)?)
            .map_err(zip_io)?;
    }
    for (dir, scan) in scans.iter().zip(&project.scans) {
        let meta = format!("{dir}/meta.json");
        zip.start_file(meta.as_str(), stored)?;
        zip.write_all(&to_json(&scan_to_dto(scan), &meta)?)
            .map_err(zip_io)?;

        let raw = format!("{dir}/raw.npy");
        zip.start_file(raw.as_str(), stored)?;
        npy::write_i16_2d(
            &mut zip,
            scan.frame.n_pairs() as usize,
            scan.frame.n_samples() as usize,
            scan.frame.samples(),
        )
        .map_err(|source| ProjectFileError::Npy { entry: raw, source })?;
    }
    for (dir, map) in maps.iter().zip(&project.maps) {
        let entry = format!("{dir}/map.json");
        zip.start_file(entry.as_str(), stored)?;
        zip.write_all(&to_json(&map_to_dto(map), &entry)?)
            .map_err(zip_io)?;
    }
    // 주석이 없으면 항목을 만들지 않는다
    if !project.annotations.is_empty() {
        let dto = AnnotationsDto {
            annotations: project.annotations.iter().map(annotation_to_dto).collect(),
        };
        zip.start_file(ANNOTATIONS, stored)?;
        zip.write_all(&to_json(&dto, ANNOTATIONS)?)
            .map_err(zip_io)?;
    }
    zip.finish()?;
    Ok(())
}

/// 프로젝트를 파일로 저장한다.
///
/// 임시 파일에 다 쓰고 디스크에 내린 뒤 이름을 바꾼다. 쓰는 도중에 멈춰도 원래 있던
/// 파일은 그대로 남는다.
pub fn save_project(path: &Path, project: &Project) -> Result<(), ProjectFileError> {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);

    let written = (|| {
        let file = File::create(&partial).map_err(io_error(&partial))?;
        let mut out = BufWriter::new(file);
        write_archive(&mut out, project)?;
        let file = out
            .into_inner()
            .map_err(|e| e.into_error())
            .map_err(io_error(&partial))?;
        file.sync_all().map_err(io_error(&partial))
    })();
    if let Err(error) = written {
        // 쓰다 만 임시 파일은 남기지 않는다. 지우지 못해도 원래 오류를 알리는 것이 먼저다.
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    std::fs::rename(&partial, path).map_err(io_error(path))
}

fn read_entry<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    entry: &str,
) -> Result<Vec<u8>, ProjectFileError> {
    let mut file = zip.by_name(entry).map_err(|e| match e {
        zip::result::ZipError::FileNotFound => invalid(
            entry,
            "파일 안에 이 항목이 없다",
            "this entry is missing from the file",
        ),
        other => ProjectFileError::Zip(other),
    })?;
    let mut bytes = Vec::with_capacity(file.size() as usize);
    file.read_to_end(&mut bytes)
        .map_err(|source| ProjectFileError::Io {
            path: PathBuf::from(entry),
            source,
        })?;
    Ok(bytes)
}

fn from_json<T: for<'de> Deserialize<'de>>(
    bytes: &[u8],
    entry: &str,
) -> Result<T, ProjectFileError> {
    serde_json::from_slice(bytes).map_err(|source| ProjectFileError::Json {
        entry: entry.to_owned(),
        source,
    })
}

/// `manifest.json`을 해석한다. 버전을 먼저 본다. 더 새로운 형식은 나머지 구조가
/// 달라졌을 수 있다.
fn parse_manifest(bytes: &[u8]) -> Result<Manifest, ProjectFileError> {
    #[derive(Deserialize)]
    struct Version {
        format: String,
        format_version: u32,
    }
    let version: Version = from_json(bytes, "manifest.json")?;
    if version.format != FORMAT_NAME {
        return Err(ProjectFileError::NotAProject);
    }
    if version.format_version > FORMAT_VERSION {
        return Err(ProjectFileError::NewerFormat {
            found: version.format_version,
            supported: FORMAT_VERSION,
        });
    }
    from_json(bytes, "manifest.json")
}

/// 스캔 폴더 `dir`의 `meta.json`과 `raw.npy`의 내용에서 스캔을 만든다.
fn scan_from_bytes(meta: &[u8], raw: &[u8], dir: &str) -> Result<Scan, ProjectFileError> {
    let meta_entry = format!("{dir}/meta.json");
    let raw_entry = format!("{dir}/raw.npy");
    let dto: ScanDto = from_json(meta, &meta_entry)?;
    let array = npy::read(raw).map_err(|source| ProjectFileError::Npy {
        entry: raw_entry.clone(),
        source,
    })?;
    if (array.rows, array.cols) != (dto.frame.n_pairs as usize, dto.frame.n_samples as usize) {
        let (rows, cols) = (array.rows, array.cols);
        let (pairs, samples) = (dto.frame.n_pairs, dto.frame.n_samples);
        return Err(invalid(
            &raw_entry,
            format!("배열이 {rows} × {cols}인데 meta.json은 {pairs} × {samples}이다"),
            format!("the array is {rows} × {cols}, but meta.json says {pairs} × {samples}"),
        ));
    }
    let npy::NpyData::I16(samples) = array.data else {
        return Err(invalid(
            &raw_entry,
            "원시 파형은 <i2 배열이어야 한다",
            "the raw waveforms must be an <i2 array",
        ));
    };
    scan_from_dto(dto, samples, &meta_entry)
}

/// ZIP에서 프로젝트를 읽는다.
fn read_archive(input: impl Read + std::io::Seek) -> Result<Project, ProjectFileError> {
    let mut zip = ZipArchive::new(input).map_err(|_| ProjectFileError::NotAProject)?;
    let manifest = match zip.by_name("manifest.json") {
        Err(_) => return Err(ProjectFileError::NotAProject),
        Ok(mut file) => {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .map_err(|source| ProjectFileError::Io {
                    path: PathBuf::from("manifest.json"),
                    source,
                })?;
            bytes
        }
    };
    let manifest = parse_manifest(&manifest)?;

    let mut calibrations = Vec::with_capacity(manifest.calibrations.len());
    for entry in &manifest.calibrations {
        let dto: CalibrationDto = from_json(&read_entry(&mut zip, entry)?, entry)?;
        calibrations.push(calibration_from_dto(dto, entry)?);
    }
    let mut scans = Vec::with_capacity(manifest.scans.len());
    for dir in &manifest.scans {
        let meta = read_entry(&mut zip, &format!("{dir}/meta.json"))?;
        let raw = read_entry(&mut zip, &format!("{dir}/raw.npy"))?;
        scans.push(scan_from_bytes(&meta, &raw, dir)?);
    }
    let mut maps = Vec::with_capacity(manifest.maps.len());
    for dir in &manifest.maps {
        let entry = format!("{dir}/map.json");
        let dto: MapDto = from_json(&read_entry(&mut zip, &entry)?, &entry)?;
        maps.push(map_from_dto(dto, &entry)?);
    }
    // 주석은 버전 4부터 있다. 항목이 없으면 주석이 없는 것이다.
    let mut annotations = Vec::new();
    if zip.index_for_name(ANNOTATIONS).is_some() {
        let dto: AnnotationsDto = from_json(&read_entry(&mut zip, ANNOTATIONS)?, ANNOTATIONS)?;
        for note in dto.annotations {
            annotations.push(annotation_from_dto(note, ANNOTATIONS)?);
        }
    }

    let project = Project {
        info: ProjectInfo {
            name: manifest.project.name,
            structure: manifest.project.structure,
            inspector: manifest.project.inspector,
            note: manifest.project.note,
        },
        calibrations,
        scans,
        maps,
        annotations,
    };
    project
        .validate()
        .map_err(|e| invalid_by("manifest.json", &e))?;
    Ok(project)
}

/// 프로젝트 파일을 연다.
pub fn open_project(path: &Path) -> Result<Project, ProjectFileError> {
    let file = File::open(path).map_err(io_error(path))?;
    read_archive(BufReader::new(file))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// 값이 서로 다른 스캔 둘과 교정 둘을 가진 프로젝트
    fn sample_project() -> Project {
        let two = CalibrationMethod::TwoThickness {
            references: [
                ThicknessReference {
                    thickness: Meters::from_mm(569.9),
                    echo_time: Seconds::from_micros(442.5),
                },
                ThicknessReference {
                    thickness: Meters::from_mm(210.3),
                    echo_time: Seconds::from_micros(181.7),
                },
            ],
            half_spacing: Meters::from_mm(25.0),
        };
        let calibrations = vec![
            CalibrationRecord::bare(
                Calibration::manual(MetersPerSecond::new(2700.0), Seconds::ZERO).unwrap(),
            ),
            CalibrationRecord {
                calibration: Calibration::new(
                    MetersPerSecond::new(2758.0),
                    Seconds::from_micros(29.2),
                    two,
                )
                .unwrap(),
                placement: Some(ScanPlacement {
                    x: Meters::from_mm(120.0),
                    y: Meters::from_mm(400.0),
                    rotation_deg: 0.0,
                }),
                recorded_at_unix_s: Some(1_796_515_200),
            },
            CalibrationRecord::bare(
                Calibration::new(
                    MetersPerSecond::new(2691.0),
                    Seconds::from_micros(15.9),
                    CalibrationMethod::SurfaceWave {
                        residual: Seconds::from_micros(0.4),
                        pairs_used: 172,
                    },
                )
                .unwrap(),
            ),
            // 형식 버전 5: 한 두께 교정
            CalibrationRecord::bare(
                Calibration::new(
                    MetersPerSecond::new(2734.5),
                    Seconds::from_micros(29.2),
                    CalibrationMethod::OneThickness {
                        reference: ThicknessReference {
                            thickness: Meters::from_mm(448.2),
                            echo_time: Seconds::from_micros(357.0),
                        },
                        half_spacing: Meters::from_mm(25.0),
                    },
                )
                .unwrap(),
            ),
        ];

        let single = Scan {
            label: "한 쌍 0001".to_owned(),
            frame: RawFrame::new(
                3,
                1,
                6,
                Hertz::new(2e6),
                vec![0, 1, -1, i16::MAX, i16::MIN, -22605],
            )
            .unwrap()
            .with_trigger_delay(Seconds::from_micros(1.5))
            .with_gain_db(40.0),
            geometry: ProbeGeometry::single_pair(
                Meters::from_mm(50.0),
                WaveMode::Shear,
                Hertz::from_khz(50.0),
            ),
            placement: Some(ScanPlacement {
                x: Meters::from_mm(120.0),
                y: Meters::from_mm(400.0),
                rotation_deg: 90.0,
            }),
            note: "덕트 위, 메모에 한글".to_owned(),
            calibration: Some(1),
        };
        let elements = (0..3)
            .map(|i| Element {
                position: Position {
                    x: Meters::from_mm(30.0 * f64::from(i)),
                    y: Meters::from_mm(-5.0),
                    z: Meters::ZERO,
                },
            })
            .collect();
        let array = Scan {
            label: "어레이".to_owned(),
            frame: RawFrame::new(4, 3, 2, Hertz::new(1e6), vec![10, 20, 30, 40, 50, 60]).unwrap(),
            geometry: ProbeGeometry::new(
                elements,
                PairSet::UpperTriangle,
                WaveMode::Longitudinal,
                Hertz::from_khz(100.0),
            )
            .unwrap(),
            placement: None,
            note: String::new(),
            calibration: None,
        };
        Project {
            info: ProjectInfo {
                name: "교각 3".to_owned(),
                structure: "시험 구조물".to_owned(),
                inspector: "검사자".to_owned(),
                note: "비고".to_owned(),
            },
            calibrations,
            scans: vec![single, array],
            // 2 × 2칸 가운데 한 칸만 쟀다
            maps: vec![
                ScanMap::new(
                    "북면",
                    (Meters::from_mm(120.0), Meters::from_mm(400.0)),
                    (Meters::from_mm(200.0), Meters::from_mm(100.0)),
                    2,
                    2,
                )
                .unwrap()
                .with_cells(vec![Some(0), None, None, None])
                .unwrap(),
            ],
            annotations: vec![
                Annotation {
                    kind: AnnotationKind::Rebar,
                    shape: AnnotationShape::Point(Position {
                        x: Meters::from_mm(60.0),
                        y: Meters::from_mm(10.0),
                        z: Meters::from_mm(150.0),
                    }),
                    note: "상부 철근, 피복 150".to_owned(),
                    target: AnnotationTarget::Scan(1),
                    placed_with: Calibration::manual(
                        MetersPerSecond::new(2758.0),
                        Seconds::from_micros(29.2),
                    )
                    .unwrap(),
                },
                Annotation {
                    kind: AnnotationKind::Duct,
                    shape: AnnotationShape::Curve(vec![
                        Position {
                            x: Meters::from_mm(0.0),
                            y: Meters::from_mm(0.0),
                            z: Meters::from_mm(210.0),
                        },
                        Position {
                            x: Meters::from_mm(400.0),
                            y: Meters::from_mm(20.0),
                            z: Meters::from_mm(230.0),
                        },
                        Position {
                            x: Meters::from_mm(800.0),
                            y: Meters::from_mm(40.0),
                            z: Meters::from_mm(215.0),
                        },
                    ]),
                    note: String::new(),
                    target: AnnotationTarget::Map(0),
                    placed_with: Calibration::manual(MetersPerSecond::new(2700.0), Seconds::ZERO)
                        .unwrap(),
                },
                Annotation {
                    kind: AnnotationKind::Void,
                    shape: AnnotationShape::boxed(
                        Position {
                            x: Meters::from_mm(-20.0),
                            y: Meters::from_mm(-10.0),
                            z: Meters::from_mm(90.0),
                        },
                        Position {
                            x: Meters::from_mm(30.0),
                            y: Meters::from_mm(15.0),
                            z: Meters::from_mm(140.0),
                        },
                    ),
                    note: "공극 의심".to_owned(),
                    target: AnnotationTarget::Scan(0),
                    placed_with: Calibration::manual(MetersPerSecond::new(2700.0), Seconds::ZERO)
                        .unwrap(),
                },
                Annotation {
                    kind: AnnotationKind::Other,
                    shape: AnnotationShape::Distance(
                        Position::default(),
                        Position {
                            x: Meters::from_mm(30.0),
                            y: Meters::from_mm(40.0),
                            z: Meters::ZERO,
                        },
                    ),
                    note: String::new(),
                    target: AnnotationTarget::Scan(0),
                    placed_with: Calibration::manual(MetersPerSecond::new(2700.0), Seconds::ZERO)
                        .unwrap(),
                },
            ],
        }
    }

    fn archive(project: &Project) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        write_archive(&mut bytes, project).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn dat_01_project_round_trip_keeps_everything() {
        let project = sample_project();
        let reopened = read_archive(Cursor::new(archive(&project))).unwrap();
        // 원시 파형은 비트 단위로, 나머지 값도 그대로 돌아온다
        assert_eq!(
            reopened.scans[0].frame.samples(),
            project.scans[0].frame.samples()
        );
        assert_eq!(reopened, project);
    }

    #[test]
    fn dat_01_project_file_is_an_uncompressed_zip_with_the_documented_entries() {
        let bytes = archive(&sample_project());
        let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "annotations.json",
                "calibration/0001.json",
                "calibration/0002.json",
                "calibration/0003.json",
                "calibration/0004.json",
                "manifest.json",
                "maps/0001/map.json",
                "scans/0001/meta.json",
                "scans/0001/raw.npy",
                "scans/0002/meta.json",
                "scans/0002/raw.npy",
            ]
        );
        for index in 0..zip.len() {
            assert_eq!(
                zip.by_index(index).unwrap().compression(),
                CompressionMethod::Stored
            );
        }
    }

    #[test]
    fn dat_01_save_and_open_on_disk_replaces_an_existing_file() {
        let dir = std::env::temp_dir().join(format!("contomo-io-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("교각 3.contomo");

        let mut project = sample_project();
        save_project(&path, &project).unwrap();
        assert_eq!(open_project(&path).unwrap(), project);

        project.info.note = "고친 비고".to_owned();
        project.scans.pop();
        project.maps.clear();
        project.annotations.clear();
        save_project(&path, &project).unwrap();
        assert_eq!(open_project(&path).unwrap(), project);

        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 1, "임시 파일이 남았다: {left:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dat_01_save_refuses_an_inconsistent_project() {
        let mut project = sample_project();
        project.scans[0].calibration = Some(9);
        let mut bytes = Cursor::new(Vec::new());
        assert!(matches!(
            write_archive(&mut bytes, &project),
            Err(ProjectFileError::Invalid { .. })
        ));
    }

    /// ZIP 안의 한 항목을 바꿔 쓴 사본을 만든다.
    fn rewrite(bytes: &[u8], entry: &str, edit: impl Fn(Vec<u8>) -> Vec<u8>) -> Vec<u8> {
        let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let mut out = ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..zip.len() {
            let mut file = zip.by_index(index).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut content = Vec::new();
            file.read_to_end(&mut content).unwrap();
            if name == entry {
                content = edit(content);
            }
            out.start_file(name, stored).unwrap();
            out.write_all(&content).unwrap();
        }
        out.finish().unwrap().into_inner()
    }

    #[test]
    fn dat_04_open_reads_format_version_1() {
        // 버전 1의 교정에는 자리와 시각이 없고 자동 교정도 없다. 맵도 없다.
        let mut project = sample_project();
        project.maps.clear();
        project.annotations.clear();
        project.calibrations.truncate(2);
        project.calibrations[1].placement = None;
        project.calibrations[1].recorded_at_unix_s = None;
        let strip = |content: Vec<u8>| {
            let mut value: serde_json::Value = serde_json::from_slice(&content).unwrap();
            let fields = value.as_object_mut().unwrap();
            assert!(fields.remove("placement").is_some());
            assert!(fields.remove("recorded_at_unix_s").is_some());
            serde_json::to_vec(&value).unwrap()
        };
        let mut bytes = rewrite(&archive(&project), "manifest.json", |content| {
            String::from_utf8(content)
                .unwrap()
                .replace("\"format_version\": 5", "\"format_version\": 1")
                .into_bytes()
        });
        bytes = rewrite(&bytes, "calibration/0001.json", strip);
        bytes = rewrite(&bytes, "calibration/0002.json", strip);
        assert_eq!(read_archive(Cursor::new(bytes)).unwrap(), project);
    }

    #[test]
    fn dat_04_open_reads_format_version_2() {
        // 버전 2의 manifest.json에는 맵 목록이 없다
        let mut project = sample_project();
        project.maps.clear();
        project.annotations.clear();
        let bytes = rewrite(&archive(&project), "manifest.json", |content| {
            let mut value: serde_json::Value = serde_json::from_slice(&content).unwrap();
            let fields = value.as_object_mut().unwrap();
            assert!(fields.remove("maps").is_some());
            fields.insert("format_version".to_owned(), 2.into());
            serde_json::to_vec(&value).unwrap()
        });
        assert_eq!(read_archive(Cursor::new(bytes)).unwrap(), project);
    }

    #[test]
    fn dat_04_open_refuses_a_newer_format() {
        let bytes = rewrite(&archive(&sample_project()), "manifest.json", |content| {
            String::from_utf8(content)
                .unwrap()
                .replace("\"format_version\": 5", "\"format_version\": 6")
                .into_bytes()
        });
        assert!(matches!(
            read_archive(Cursor::new(bytes)),
            Err(ProjectFileError::NewerFormat {
                found: 6,
                supported: 5
            })
        ));
    }

    #[test]
    fn dat_04_open_reads_format_version_3() {
        // 버전 3에는 주석이 없다
        let mut project = sample_project();
        project.annotations.clear();
        let bytes = rewrite(&archive(&project), "manifest.json", |content| {
            String::from_utf8(content)
                .unwrap()
                .replace("\"format_version\": 5", "\"format_version\": 3")
                .into_bytes()
        });
        assert_eq!(read_archive(Cursor::new(bytes)).unwrap(), project);
    }

    #[test]
    fn ui_09_bad_annotations_are_refused() {
        let edit = |from: &'static str, to: &'static str| {
            rewrite(
                &archive(&sample_project()),
                "annotations.json",
                move |content| {
                    let text = String::from_utf8(content).unwrap();
                    assert!(text.contains(from), "{from}");
                    text.replacen(from, to, 1).into_bytes()
                },
            )
        };
        // 없는 스캔을 가리키는 주석, 번호 0, 음속이 범위 밖인 교정
        for (from, to) in [
            ("\"scan\": 2", "\"scan\": 9"),
            ("\"map\": 1", "\"map\": 0"),
            ("\"velocity_m_per_s\": 2758.0", "\"velocity_m_per_s\": 12.0"),
        ] {
            assert!(
                matches!(
                    read_archive(Cursor::new(edit(from, to))),
                    Err(ProjectFileError::Invalid { .. })
                ),
                "{from}"
            );
        }
        // 저장할 때도 걸러진다
        let mut project = sample_project();
        project.annotations[0].target = AnnotationTarget::Map(3);
        let mut out = Cursor::new(Vec::new());
        assert!(matches!(
            write_archive(&mut out, &project),
            Err(ProjectFileError::Invalid { .. })
        ));
    }

    #[test]
    fn ui_08_a_map_must_point_at_scans_that_exist_and_have_a_placement() {
        // 없는 스캔을 가리키는 칸
        let bytes = rewrite(
            &archive(&sample_project()),
            "maps/0001/map.json",
            |content| {
                String::from_utf8(content)
                    .unwrap()
                    .replacen("1,", "9,", 1)
                    .into_bytes()
            },
        );
        assert!(matches!(
            read_archive(Cursor::new(bytes)),
            Err(ProjectFileError::Invalid { .. })
        ));
        // 자리를 모르는 스캔은 맵의 칸이 될 수 없다
        let mut project = sample_project();
        project.maps[0].set_cell(1, 0, Some(1)).unwrap();
        let mut out = Cursor::new(Vec::new());
        assert!(matches!(
            write_archive(&mut out, &project),
            Err(ProjectFileError::Invalid { .. })
        ));
        // 칸 수가 격자와 맞지 않는 파일
        let bytes = rewrite(
            &archive(&sample_project()),
            "maps/0001/map.json",
            |content| {
                String::from_utf8(content)
                    .unwrap()
                    .replace("\"cols\": 2", "\"cols\": 3")
                    .into_bytes()
            },
        );
        assert!(matches!(
            read_archive(Cursor::new(bytes)),
            Err(ProjectFileError::Invalid { .. })
        ));
    }

    #[test]
    fn dat_01_open_reports_what_is_wrong() {
        assert!(matches!(
            read_archive(Cursor::new(b"not a zip".to_vec())),
            Err(ProjectFileError::NotAProject)
        ));

        // 표본 하나가 모자란 원시 파형
        let short = rewrite(
            &archive(&sample_project()),
            "scans/0001/raw.npy",
            |mut c| {
                c.truncate(c.len() - 2);
                c
            },
        );
        assert!(matches!(
            read_archive(Cursor::new(short)),
            Err(ProjectFileError::Npy { entry, .. }) if entry == "scans/0001/raw.npy"
        ));

        // 범위를 벗어난 음속
        let fast = rewrite(&archive(&sample_project()), "calibration/0001.json", |c| {
            String::from_utf8(c)
                .unwrap()
                .replace("2700.0", "27000.0")
                .into_bytes()
        });
        assert!(matches!(
            read_archive(Cursor::new(fast)),
            Err(ProjectFileError::Invalid { entry, .. }) if entry == "calibration/0001.json"
        ));
    }
}
