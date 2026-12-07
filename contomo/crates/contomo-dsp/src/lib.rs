//! 신호처리, 교정, 두께 산출.

#![forbid(unsafe_code)]

pub mod annotate;
pub mod array;
pub mod autocal;
pub mod echo;
pub mod gather;
pub mod health;
pub mod measure;
pub mod preprocess;
pub mod reliability;
pub mod thickness;
pub mod volume_thickness;

pub use annotate::{Measure, measure_shape, snap_to_peak};
pub use array::{
    ArrayError, DirectMute, FrameParams, mute_direct, preprocess_frame, reconstruct_cpu,
};
pub use autocal::{
    AutoCalError, SurfaceWaveFit, SurfaceWaveParams, calibrate_surface_wave, fit_surface_wave,
};
pub use echo::{Echo, find_echo, peak_between, peak_in};
pub use gather::{Gather, GatherTrace, common_source_gather};
pub use health::{ElementLevels, WEAK_ELEMENT_DB, element_levels};
pub use measure::{
    Candidate, Reading, ScanReading, ThicknessParams, candidate, half_spacing_of, read_line,
    read_scans, read_single,
};
pub use preprocess::{
    PreprocessError, PreprocessParams, Preprocessor, SurfaceMute, Trace, band_gain,
};
pub use reliability::{EchoQuality, ReliabilityLimits, Unreadable, assess, judge, neighbor_gap};
pub use thickness::{
    calibrate_one_thickness, calibrate_two_thickness, echo_time_for, min_measurable_thickness,
    thickness_from_echo,
};
pub use volume_thickness::{ColumnReading, ThicknessMap, VolumeThicknessParams, thickness_map};
