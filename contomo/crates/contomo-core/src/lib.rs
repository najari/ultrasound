//! 자료형과 단위. 입출력이 없고 다른 워크스페이스 크레이트에 의존하지 않는다.

#![forbid(unsafe_code)]

pub mod annotation;
pub mod calibration;
pub mod frame;
pub mod geometry;
pub mod map;
pub mod message;
pub mod project;
pub mod units;
pub mod volume;

pub use annotation::{Annotation, AnnotationKind, AnnotationShape, AnnotationTarget};
pub use calibration::{Calibration, CalibrationError, CalibrationMethod, ThicknessReference};
pub use frame::{AnalyticFrame, FrameError, RawFrame};
pub use geometry::{Element, Pair, PairSet, Position, ProbeGeometry, WaveMode};
pub use map::{MAX_CELLS_PER_SIDE, MapError, ScanMap};
pub use message::{Explain, Message, has_hangul};
pub use project::{CalibrationRecord, Project, ProjectError, ProjectInfo, Scan, ScanPlacement};
pub use units::{Hertz, Meters, MetersPerSecond, Seconds};
pub use volume::{Volume, VolumeError, VolumeGrid};
