//! 프로젝트와 스캔(설계 문서 5.1절).
//!
//! 원시 파형이 원본이고, 측정값은 교정과 처리 조건으로 언제든 다시 만든다.

use crate::annotation::{Annotation, AnnotationTarget};
use crate::calibration::Calibration;
use crate::frame::RawFrame;
use crate::geometry::ProbeGeometry;
use crate::map::ScanMap;
use crate::units::Meters;

/// 프로젝트의 설명 정보
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectInfo {
    pub name: String,
    /// 구조물
    pub structure: String,
    /// 검사자
    pub inspector: String,
    pub note: String,
}

/// 측정면 위에서 탐촉자를 댄 자리
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanPlacement {
    pub x: Meters,
    pub y: Meters,
    /// 탐촉자의 방향. 측정면의 X축에서 잰 각도다.
    pub rotation_deg: f32,
}

/// 교정 기록(CAL-04). 교정값과 함께 구한 자리와 시각을 남긴다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationRecord {
    pub calibration: Calibration,
    /// 교정할 때 탐촉자를 댄 자리. 모르면 `None`이다.
    pub placement: Option<ScanPlacement>,
    /// 교정한 시각. 1970-01-01 00:00:00 UTC부터의 초다. 모르면 `None`이다.
    pub recorded_at_unix_s: Option<u64>,
}

impl CalibrationRecord {
    /// 자리와 시각이 없는 기록
    pub fn bare(calibration: Calibration) -> Self {
        Self {
            calibration,
            placement: None,
            recorded_at_unix_s: None,
        }
    }
}

/// 한 위치에서의 측정
#[derive(Clone, Debug, PartialEq)]
pub struct Scan {
    pub label: String,
    pub frame: RawFrame,
    pub geometry: ProbeGeometry,
    /// 탐촉자를 댄 자리. 모르면 `None`이다.
    pub placement: Option<ScanPlacement>,
    pub note: String,
    /// 이 스캔이 쓰는 교정. [`Project::calibrations`]의 색인이다.
    pub calibration: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProjectError {
    #[error("스캔 {scan}이 없는 교정 {calibration}을 가리킨다")]
    DanglingCalibration { scan: usize, calibration: usize },
    #[error("스캔 {scan}의 프레임은 {frame}쌍인데 배열 기하는 {geometry}쌍이다")]
    PairCountMismatch {
        scan: usize,
        frame: u32,
        geometry: usize,
    },
    #[error("맵 {map}의 칸이 없는 스캔 {scan}을 가리킨다")]
    DanglingCell { map: usize, scan: usize },
    #[error("맵 {map}의 칸이 가리키는 스캔 {scan}에 탐촉자를 댄 자리가 없다")]
    CellWithoutPlacement { map: usize, scan: usize },
    #[error("주석 {annotation}이 없는 스캔이나 맵을 가리킨다")]
    DanglingAnnotation { annotation: usize },
}

/// 프로젝트
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub info: ProjectInfo,
    pub calibrations: Vec<CalibrationRecord>,
    pub scans: Vec<Scan>,
    /// 격자 스캔. 칸이 [`Project::scans`]의 스캔을 가리킨다.
    pub maps: Vec<ScanMap>,
    /// 판독한 결과. 스캔이나 맵의 볼륨에 붙는다.
    pub annotations: Vec<Annotation>,
}

impl Project {
    /// 스캔과 교정, 배열 기하가 서로 맞는지 확인한다. 저장하기 전과 연 뒤에 부른다.
    pub fn validate(&self) -> Result<(), ProjectError> {
        for (index, scan) in self.scans.iter().enumerate() {
            if let Some(calibration) = scan.calibration
                && calibration >= self.calibrations.len()
            {
                return Err(ProjectError::DanglingCalibration {
                    scan: index,
                    calibration,
                });
            }
            let geometry = scan.geometry.pair_count();
            if scan.frame.n_pairs() as usize != geometry {
                return Err(ProjectError::PairCountMismatch {
                    scan: index,
                    frame: scan.frame.n_pairs(),
                    geometry,
                });
            }
        }
        for (map, grid) in self.maps.iter().enumerate() {
            for scan in grid.cells().iter().flatten().copied() {
                match self.scans.get(scan) {
                    None => return Err(ProjectError::DanglingCell { map, scan }),
                    // 자리를 모르는 스캔은 합성 볼륨에 넣을 수 없다
                    Some(found) if found.placement.is_none() => {
                        return Err(ProjectError::CellWithoutPlacement { map, scan });
                    }
                    Some(_) => {}
                }
            }
        }
        for (annotation, note) in self.annotations.iter().enumerate() {
            let exists = match note.target {
                AnnotationTarget::Scan(scan) => scan < self.scans.len(),
                AnnotationTarget::Map(map) => map < self.maps.len(),
            };
            if !exists {
                return Err(ProjectError::DanglingAnnotation { annotation });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::WaveMode;
    use crate::units::{Hertz, MetersPerSecond, Seconds};

    fn scan(calibration: Option<usize>, n_pairs: u32) -> Scan {
        Scan {
            label: "시험".to_owned(),
            frame: RawFrame::new(
                0,
                n_pairs,
                4,
                Hertz::new(2e6),
                vec![0; n_pairs as usize * 4],
            )
            .unwrap(),
            geometry: ProbeGeometry::single_pair(
                Meters::ZERO,
                WaveMode::Shear,
                Hertz::from_khz(50.0),
            ),
            placement: None,
            note: String::new(),
            calibration,
        }
    }

    #[test]
    fn project_validate_catches_dangling_calibration_and_pair_mismatch() {
        let cal = Calibration::manual(MetersPerSecond::new(2700.0), Seconds::ZERO).unwrap();
        let good = Project {
            calibrations: vec![CalibrationRecord::bare(cal)],
            scans: vec![scan(Some(0), 1), scan(None, 1)],
            ..Project::default()
        };
        assert_eq!(good.validate(), Ok(()));

        let dangling = Project {
            scans: vec![scan(Some(0), 1)],
            ..Project::default()
        };
        assert_eq!(
            dangling.validate(),
            Err(ProjectError::DanglingCalibration {
                scan: 0,
                calibration: 0
            })
        );

        let mismatch = Project {
            scans: vec![scan(None, 2)],
            ..Project::default()
        };
        assert_eq!(
            mismatch.validate(),
            Err(ProjectError::PairCountMismatch {
                scan: 0,
                frame: 2,
                geometry: 1
            })
        );
    }
}
