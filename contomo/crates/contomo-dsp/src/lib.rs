//! 신호처리, 교정, 두께 산출.

#![forbid(unsafe_code)]

pub mod echo;
pub mod measure;
pub mod preprocess;
pub mod reliability;
pub mod thickness;

pub use echo::{Echo, find_echo, peak_between, peak_in};
pub use measure::{
    Candidate, Reading, ScanReading, ThicknessParams, candidate, half_spacing_of, read_line,
    read_scans, read_single,
};
pub use preprocess::{
    PreprocessError, PreprocessParams, Preprocessor, SurfaceMute, Trace, band_gain,
};
pub use reliability::{EchoQuality, ReliabilityLimits, Unreadable, assess, judge, neighbor_gap};
pub use thickness::{
    calibrate_two_thickness, echo_time_for, min_measurable_thickness, thickness_from_echo,
};
