//! 3D 뷰(요구사항 UI-07, 설계 문서 8.2절).
//!
//! 볼륨을 `R32Float` 3D 텍스처로 올리고, 화면을 덮는 삼각형 하나를 그리면서 프래그먼트
//! 셰이더가 시선을 따라 복셀 크기의 절반 간격으로 읽는다. 결과는 화면 밖 `Rgba8Unorm`
//! 텍스처에 그리며, 앱이 그 텍스처를 egui에 등록해 띄운다. 이 크레이트는 egui를 모른다.
//!
//! 좌표는 재구성 격자와 같다. X가 배열의 긴 방향, Y가 짧은 방향, Z가 깊이이고 단위는
//! m다. 화면에서는 측정면(Z가 가장 작은 면)이 위에 오고 깊이가 아래로 간다.
//!
//! 쓰는 순서는 이렇다.
//!
//! 1. [`VolumeRenderer::new`]에 장치와 큐를 넘긴다.
//! 2. [`VolumeRenderer::upload`]나 [`VolumeRenderer::upload_volume`]으로 볼륨을 올린다.
//! 3. [`OrbitCamera::reset`]으로 카메라를 볼륨에 맞춘다.
//! 4. [`VolumeRenderer::resize`]로 그림 크기를 정하고 [`VolumeRenderer::render`]로 그린다.
//! 5. [`VolumeRenderer::target_view`]를 egui에 등록해 띄운다.

mod camera;
mod colormap;
mod display;
mod overlay;
mod renderer;

pub use camera::{DEFAULT_FOV_Y_RAD, OrbitCamera, ViewPreset};
pub use colormap::Colormap;
pub use display::{
    DisplayVolume, MAX_DISPLAY_SIDE, MAX_DISPLAY_VOXELS, display_factor, display_volume,
};
pub use renderer::{Sampling, TARGET_FORMAT, VolumeRenderer, optional_features};

/// 3D 뷰에서 날 수 있는 오류
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum RenderError {
    #[error("볼륨의 크기는 0일 수 없다")]
    EmptyVolume,
    #[error("복셀 크기 {0} m는 쓸 수 없다")]
    BadVoxel(f32),
    #[error("볼륨의 원점 좌표가 유한한 수가 아니다")]
    BadOrigin,
    #[error("복셀이 {actual}개인데 격자는 {expected}개다")]
    DataLength { expected: usize, actual: usize },
    #[error(
        "볼륨 {dims:?}이 이 장치가 받는 3D 텍스처의 한 변 {max_side}를 넘는다. display_volume으로 줄여서 올린다"
    )]
    VolumeTooLarge { dims: [u32; 3], max_side: u32 },
    #[error("GPU 작업을 기다리다 실패했다: {0}")]
    Wait(String),
    #[error("그림을 읽어 오지 못했다: {0}")]
    Readback(String),
}

/// `Wait`와 `Readback`에 든 글은 wgpu가 만든 문장이어서 그대로 쓴다.
impl contomo_core::Explain for RenderError {
    fn english(&self) -> String {
        match self {
            Self::EmptyVolume => "The volume size cannot be 0.".to_string(),
            Self::BadVoxel(size) => format!("The voxel size {size} m cannot be used."),
            Self::BadOrigin => "The volume origin coordinates are not finite numbers.".to_string(),
            Self::DataLength { expected, actual } => {
                format!("There are {actual} voxels, but the grid has {expected}.")
            }
            Self::VolumeTooLarge { dims, max_side } => format!(
                "The volume {dims:?} exceeds this device's 3D texture side limit of {max_side}. Reduce it with display_volume before uploading."
            ),
            Self::Wait(reason) => format!("Failed while waiting for the GPU task: {reason}"),
            Self::Readback(reason) => format!("Could not read back the image: {reason}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use contomo_core::{Explain, has_hangul};

    use super::RenderError;

    /// 렌더링 크레이트의 모든 오류가 영어 문장을 낸다.
    #[test]
    fn nfr_11_every_render_error_has_an_english_sentence() {
        let errors = [
            RenderError::EmptyVolume,
            RenderError::BadVoxel(0.0),
            RenderError::BadOrigin,
            RenderError::DataLength {
                expected: 8,
                actual: 7,
            },
            RenderError::VolumeTooLarge {
                dims: [4096, 2, 2],
                max_side: 2048,
            },
            RenderError::Wait("timeout".to_owned()),
            RenderError::Readback("unmapped".to_owned()),
        ];
        for error in &errors {
            let english = error.english();
            assert!(!english.is_empty(), "{error}");
            assert!(!has_hangul(&english), "{english}");
            assert!(has_hangul(&error.to_string()), "{error}");
        }
        assert_eq!(
            RenderError::BadOrigin.to_string(),
            "볼륨의 원점 좌표가 유한한 수가 아니다"
        );
    }
}

/// 표시 방식
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayMode {
    /// 최대 강도 투영. 시선 위에서 가장 큰 값을 색으로 바꾼다. 볼륨을 지나는 화소는
    /// 값이 작아도 색상표의 바닥 색으로 칠한다.
    #[default]
    Mip,
    /// 등가면. 시선이 [`ViewParams::threshold`]를 처음 넘는 자리를 면으로 그리고, 값의
    /// 기울기에서 구한 법선으로 음영을 준다. 넘지 않는 화소는 배경이다.
    Isosurface,
    /// 앞에서 뒤로 불투명도를 쌓는다. [`ViewParams::opacity`]로 짙기를 정한다.
    Composite,
}

/// 좌표축
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    pub(crate) fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }
}

/// 절단면에서 잘라 내는 쪽
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipSide {
    /// 좌표가 절단면보다 작은 쪽을 잘라 낸다. Z축이면 측정면에서 절단면까지가 사라진다.
    Negative,
    /// 좌표가 절단면보다 큰 쪽을 잘라 낸다.
    Positive,
}

/// 절단면. 축에 수직인 평면이다.
///
/// `clip` 쪽의 볼륨은 그리지 않는다. 잘라 낸 쪽에서 보면 절단면에 그 자리의 단면이
/// 색상표로 불투명하게 보인다. 남긴 쪽에서 보면 단면은 보이지 않고 남은 볼륨만 보인다.
/// 절단면의 테두리는 어느 쪽에서나 선으로 보인다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CutPlane {
    pub axis: Axis,
    /// 축 위의 위치[m]. 볼륨 밖이면 볼륨의 면으로 당긴다.
    pub position_m: f32,
    pub clip: ClipSide,
}

impl CutPlane {
    /// 카메라가 있는 쪽을 잘라 내는 절단면. 단면이 카메라를 향한다.
    pub fn facing(axis: Axis, position_m: f32, camera: &OrbitCamera) -> Self {
        let eye = camera.eye_m()[axis.index()];
        Self {
            axis,
            position_m,
            clip: if eye < position_m {
                ClipSide::Negative
            } else {
                ClipSide::Positive
            },
        }
    }
}

/// 한 번 그리는 데 쓰는 표시 조건
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewParams {
    pub mode: DisplayMode,
    pub colormap: Colormap,
    /// 디지털 이득[dB]. 값의 dB에 더한다.
    pub gain_db: f32,
    /// 표시 범위[dB]. 기준값에서 이만큼 아래가 색상표의 바닥이다. 1보다 작으면 1로 본다.
    pub range_db: f32,
    /// 0 dB로 삼는 기준 진폭. 보통 볼륨의 최댓값이다.
    ///
    /// 값 `v`의 표시 수준은 `(20·log10(v / max_value) + gain_db + range_db) / range_db`를
    /// 0–1로 자른 것이다. 0이 색상표의 바닥, 1이 끝이다. 단면 뷰의 계산과 같다.
    pub max_value: f32,
    /// 등가면의 문턱. 표시 수준(0–1)으로 적는다. 0.5이고 범위가 40 dB이면 이득을 더한
    /// 값이 −20 dB인 면이다.
    pub threshold: f32,
    /// 누적 표시의 불투명도(0–1). 표시 수준이 1인 복셀 하나를 지날 때의 불투명도다.
    /// 수준이 `l`인 복셀은 `opacity · l²`이다.
    pub opacity: f32,
    pub cut: Option<CutPlane>,
    /// 단면 뷰와 맞물린 커서의 위치[m]. 이 점을 지나며 축에 나란한 세 선을 볼륨 상자
    /// 안에 긋는다.
    pub cursor_m: Option<[f32; 3]>,
    /// 볼륨 상자의 모서리를 그린다. 측정면의 네 모서리는 더 밝다.
    pub show_box: bool,
    /// 배경색. 색상표와 같이 화면에 그대로 나가는 0–255의 값이다.
    pub background: [u8; 3],
}

impl Default for ViewParams {
    fn default() -> Self {
        Self {
            mode: DisplayMode::default(),
            colormap: Colormap::default(),
            gain_db: 0.0,
            range_db: 40.0,
            max_value: 1.0,
            threshold: 0.5,
            opacity: 0.3,
            cut: None,
            cursor_m: None,
            show_box: true,
            background: [18, 20, 26],
        }
    }
}
