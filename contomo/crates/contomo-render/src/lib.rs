//! 볼륨과 단면 렌더링.
//!
//! [`view3d`]가 요구사항 UI-07의 3D 뷰다. [`spike`]는 0단계 기술 확인용 코드이며
//! 확인용 예제가 아직 쓰고 있어 남겨 둔다.

#![forbid(unsafe_code)]

pub mod spike;
pub mod view3d;

pub use view3d::{
    Axis, ClipSide, Colormap, CutPlane, DisplayMode, DisplayVolume, OrbitCamera, RenderError,
    Sampling, ViewParams, ViewPreset, VolumeRenderer, display_factor, display_volume,
    optional_features,
};
