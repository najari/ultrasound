//! 볼륨 둘레를 도는 카메라.
//!
//! 깊이 축(Z)을 중심으로 돌고(`yaw`), 측정면 위로 올라간다(`pitch`). 카메라의 오른쪽은
//! 늘 X–Y 평면에 있어서 화면이 기울지 않고, 깊이는 화면 아래로 간다.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

use glam::Vec3;

/// 기본 세로 시야각[rad]
pub const DEFAULT_FOV_Y_RAD: f32 = 0.5;

/// 볼륨을 화면에 맞출 때 화면의 이만큼만 채운다
const FIT_FILL: f32 = 0.9;

/// 거리의 한계. [`OrbitCamera::fit_radius_m`]의 배수다.
const MIN_DISTANCE: f32 = 0.05;
const MAX_DISTANCE: f32 = 50.0;

/// 미리 정해 둔 보는 방향
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewPreset {
    /// 정면. +Y 쪽에서 −Y 방향으로 본다. 화면 오른쪽이 +X, 아래가 +Z다(B-스캔과 같다).
    Front,
    /// 위. 측정면 위에서 +Z 방향으로 내려다본다. 화면 오른쪽이 +X, 아래가 +Y다
    /// (C-스캔과 같다).
    Top,
    /// 옆. −X 쪽에서 +X 방향으로 본다. 화면 오른쪽이 +Y, 아래가 +Z다(D-스캔과 같다).
    Side,
    /// 비스듬히. +X, +Y 쪽의 측정면 위에서 본다.
    Isometric,
}

impl ViewPreset {
    pub const ALL: [Self; 4] = [Self::Front, Self::Top, Self::Side, Self::Isometric];

    /// (yaw, pitch)[rad]
    fn angles(self) -> (f32, f32) {
        match self {
            Self::Front => (0.0, 0.0),
            Self::Top => (0.0, FRAC_PI_2),
            Self::Side => (-FRAC_PI_2, 0.0),
            // 정육면체의 세 면이 같은 크기로 보이는 각도
            Self::Isometric => (FRAC_PI_4, 0.615_479_7),
        }
    }
}

/// 카메라의 위치와 세 방향. 모두 단위 벡터이고 서로 수직이다.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Basis {
    pub eye: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
}

/// 볼륨 둘레를 도는 카메라. 원근 투영이다.
///
/// 값만 담는다. 앱은 앞 프레임의 카메라와 견주어 다시 그릴지 정한다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    /// 바라보는 점[m]. 화면 가운데에 온다.
    pub target_m: [f32; 3],
    /// 깊이 축 둘레의 각[rad]. 0이면 카메라가 +Y 쪽에 있고, 커지면 +X 쪽으로 돈다.
    pub yaw_rad: f32,
    /// 측정면 위로 올라간 각[rad]. 0이면 옆에서, π/2이면 측정면 위에서 내려다본다.
    /// 범위는 −π/2–π/2다.
    pub pitch_rad: f32,
    /// 바라보는 점까지의 거리[m]
    pub distance_m: f32,
    /// 세로 시야각[rad]
    pub fov_y_rad: f32,
    /// 맞춰 둔 볼륨의 대각선 절반[m]. 거리의 한계를 이 값의 0.05–50배로 둔다.
    pub fit_radius_m: f32,
}

impl Default for OrbitCamera {
    /// 설계 문서의 기본 영역(400 × 200 × 1,000 mm)을 비스듬히 보는 카메라
    fn default() -> Self {
        let mut camera = Self {
            target_m: [0.0; 3],
            yaw_rad: 0.0,
            pitch_rad: 0.0,
            distance_m: 1.0,
            fov_y_rad: DEFAULT_FOV_Y_RAD,
            fit_radius_m: 1.0,
        };
        camera.reset([-0.2, -0.1, 0.0], [0.2, 0.1, 1.0], 4.0 / 3.0);
        camera
    }
}

impl OrbitCamera {
    /// 돌린다. `d_yaw`가 양수이면 카메라가 화면 오른쪽으로 가고(볼륨은 왼쪽으로 도는
    /// 것처럼 보인다), `d_pitch`가 양수이면 카메라가 화면 위쪽, 곧 측정면 위로 올라간다.
    ///
    /// 끌기에 맞추려면 포인터가 오른쪽으로 간 만큼 `d_yaw`를 줄이고, 아래로 간 만큼
    /// `d_pitch`를 늘린다.
    pub fn rotate(&mut self, d_yaw: f32, d_pitch: f32) {
        if !(d_yaw.is_finite() && d_pitch.is_finite()) {
            return;
        }
        // −π–π에 둔다. 계속 돌려도 값이 커지지 않는다
        self.yaw_rad = (self.yaw_rad + d_yaw + PI).rem_euclid(TAU) - PI;
        self.pitch_rad = (self.pitch_rad + d_pitch).clamp(-FRAC_PI_2, FRAC_PI_2);
    }

    /// 확대한다. `factor`가 1보다 크면 그 배율만큼 가까이 간다. 거리는
    /// [`fit_radius_m`](Self::fit_radius_m)의 0.05–50배로 자른다.
    pub fn zoom(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.distance_m = self.clamp_distance(self.distance_m / factor);
        }
    }

    /// 화면에 나란히 옮긴다. `dx`, `dy`는 포인터가 움직인 거리를 그림의 높이로 나눈
    /// 값이고, 오른쪽과 아래가 양수다. 바라보는 점과 같은 깊이에 있는 것이 포인터를
    /// 따라온다.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        if !(dx.is_finite() && dy.is_finite()) {
            return;
        }
        let basis = self.basis();
        let view_height = 2.0 * self.distance_m * self.tan_half_fov();
        let target =
            Vec3::from_array(self.target_m) + (basis.up * dy - basis.right * dx) * view_height;
        self.target_m = target.to_array();
    }

    /// 보는 방향만 바꾼다. 바라보는 점과 거리는 그대로다.
    pub fn set_preset(&mut self, preset: ViewPreset) {
        (self.yaw_rad, self.pitch_rad) = preset.angles();
    }

    /// 지금 방향에서 상자 전체가 그림에 들어오도록 바라보는 점과 거리를 맞춘다.
    /// `aspect`는 그림의 너비를 높이로 나눈 값이다. 상자의 가운데가 그림 가운데에 온다.
    pub fn frame(&mut self, min_m: [f32; 3], max_m: [f32; 3], aspect: f32) {
        let (a, b) = (Vec3::from_array(min_m), Vec3::from_array(max_m));
        if !(a.is_finite() && b.is_finite()) {
            return;
        }
        let (min, max) = (a.min(b), a.max(b));
        let center = 0.5 * (min + max);
        let half = 0.5 * (max - min);
        self.target_m = center.to_array();
        self.fit_radius_m = half.length().max(1.0e-6);

        let basis = self.basis();
        let tan_y = self.tan_half_fov() * FIT_FILL;
        let tan_x = tan_y * sane_aspect(aspect);
        let mut distance = 0.0f32;
        for corner in 0..8 {
            let sign = Vec3::new(
                if corner & 1 == 0 { -1.0 } else { 1.0 },
                if corner & 2 == 0 { -1.0 } else { 1.0 },
                if corner & 4 == 0 { -1.0 } else { 1.0 },
            );
            let offset = half * sign;
            let depth = offset.dot(basis.forward);
            distance = distance
                .max(offset.dot(basis.right).abs() / tan_x - depth)
                .max(offset.dot(basis.up).abs() / tan_y - depth);
        }
        self.distance_m = self.clamp_distance(distance);
    }

    /// 처음 상태로 돌린다. 비스듬히 보는 방향과 기본 시야각으로 상자 전체를 맞춘다.
    pub fn reset(&mut self, min_m: [f32; 3], max_m: [f32; 3], aspect: f32) {
        self.fov_y_rad = DEFAULT_FOV_Y_RAD;
        self.set_preset(ViewPreset::Isometric);
        self.frame(min_m, max_m, aspect);
    }

    /// 카메라의 위치[m]
    pub fn eye_m(&self) -> [f32; 3] {
        self.basis().eye.to_array()
    }

    /// 점이 그림의 어디에 오는지 구한다. 단위는 화소이고 왼쪽 위 모서리가 (0, 0),
    /// 오른쪽과 아래가 양수다. 화소 `(i, j)`의 가운데는 `(i + 0.5, j + 0.5)`다.
    /// 그림 밖의 점도 값을 돌려주며, 카메라 뒤의 점은 `None`이다.
    pub fn project(&self, point_m: [f32; 3], width: f32, height: f32) -> Option<[f32; 2]> {
        let basis = self.basis();
        let offset = Vec3::from_array(point_m) - basis.eye;
        let depth = offset.dot(basis.forward);
        if depth.is_nan() || depth <= 1.0e-6 {
            return None;
        }
        let tan_y = self.tan_half_fov();
        let tan_x = tan_y * sane_aspect(width / height);
        let x = offset.dot(basis.right) / (depth * tan_x);
        let y = offset.dot(basis.up) / (depth * tan_y);
        Some([(0.5 + 0.5 * x) * width, (0.5 - 0.5 * y) * height])
    }

    pub(crate) fn basis(&self) -> Basis {
        let (sin_yaw, cos_yaw) = self.yaw_rad.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch_rad.sin_cos();
        let forward = Vec3::new(-sin_yaw * cos_pitch, -cos_yaw * cos_pitch, sin_pitch);
        // 오른쪽을 X–Y 평면에 두면 위에서 내려다볼 때도 방향이 정해진다
        let right = Vec3::new(cos_yaw, -sin_yaw, 0.0);
        let up = right.cross(forward);
        Basis {
            eye: Vec3::from_array(self.target_m) - forward * self.distance_m,
            right,
            up,
            forward,
        }
    }

    pub(crate) fn tan_half_fov(&self) -> f32 {
        (0.5 * self.fov_y_rad.clamp(0.05, 2.5)).tan()
    }

    fn clamp_distance(&self, distance: f32) -> f32 {
        let radius = self.fit_radius_m.max(1.0e-6);
        distance.clamp(MIN_DISTANCE * radius, MAX_DISTANCE * radius)
    }
}

/// 그림의 가로세로비. 쓸 수 없는 값이면 1로 본다.
pub(crate) fn sane_aspect(aspect: f32) -> f32 {
    if aspect.is_finite() && aspect > 0.0 {
        aspect.clamp(1.0e-3, 1.0e3)
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: [f32; 3] = [-0.2, -0.1, 0.0];
    const MAX: [f32; 3] = [0.2, 0.1, 1.0];
    const CENTER: [f32; 3] = [0.0, 0.0, 0.5];
    const SIZE: (f32, f32) = (800.0, 600.0);

    fn framed(preset: ViewPreset) -> OrbitCamera {
        let mut camera = OrbitCamera::default();
        camera.set_preset(preset);
        camera.frame(MIN, MAX, SIZE.0 / SIZE.1);
        camera
    }

    fn pixel(camera: &OrbitCamera, p: [f32; 3]) -> [f32; 2] {
        camera.project(p, SIZE.0, SIZE.1).unwrap()
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1.0e-5
    }

    #[test]
    fn ui_07_presets_look_along_the_expected_axes() {
        let forward = |p| framed(p).basis().forward;
        assert!(near(forward(ViewPreset::Front), Vec3::NEG_Y));
        assert!(near(forward(ViewPreset::Top), Vec3::Z));
        assert!(near(forward(ViewPreset::Side), Vec3::X));
        let iso = forward(ViewPreset::Isometric);
        assert!(iso.x < -0.5 && iso.y < -0.5 && iso.z > 0.5);
    }

    #[test]
    fn ui_07_presets_put_axes_on_screen_like_the_slice_views() {
        // (방향, 화면 오른쪽으로 가는 축, 화면 아래로 가는 축)
        let cases = [
            (ViewPreset::Front, [0.1, 0.0, 0.0], [0.0, 0.0, 0.1]),
            (ViewPreset::Top, [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]),
            (ViewPreset::Side, [0.0, 0.1, 0.0], [0.0, 0.0, 0.1]),
        ];
        for (preset, right, down) in cases {
            let camera = framed(preset);
            let center = pixel(&camera, CENTER);
            let add = |d: [f32; 3]| [CENTER[0] + d[0], CENTER[1] + d[1], CENTER[2] + d[2]];
            let r = pixel(&camera, add(right));
            let d = pixel(&camera, add(down));
            assert!(
                r[0] > center[0] + 10.0 && (r[1] - center[1]).abs() < 1.0e-2,
                "{preset:?}"
            );
            assert!(
                d[1] > center[1] + 10.0 && (d[0] - center[0]).abs() < 1.0e-2,
                "{preset:?}"
            );
        }
    }

    #[test]
    fn ui_07_depth_points_down_on_screen_from_every_side() {
        let mut camera = framed(ViewPreset::Isometric);
        for step in 0..24 {
            camera.rotate(0.3, if step % 2 == 0 { 0.2 } else { -0.25 });
            let top = pixel(&camera, [0.0, 0.0, 0.0]);
            let bottom = pixel(&camera, [0.0, 0.0, 1.0]);
            // 위에서 내려다보는 방향이 아니면 깊은 점이 더 아래에 온다
            if camera.pitch_rad < 1.3 {
                assert!(bottom[1] > top[1], "yaw {}", camera.yaw_rad);
            }
        }
    }

    #[test]
    fn ui_07_frame_centres_the_volume_and_keeps_every_corner_inside() {
        for preset in ViewPreset::ALL {
            let camera = framed(preset);
            let center = pixel(&camera, CENTER);
            assert!((center[0] - 400.0).abs() < 1.0e-2 && (center[1] - 300.0).abs() < 1.0e-2);

            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for corner in 0..8 {
                let pick = |axis: usize| {
                    if corner >> axis & 1 == 0 {
                        MIN[axis]
                    } else {
                        MAX[axis]
                    }
                };
                let p = pixel(&camera, [pick(0), pick(1), pick(2)]);
                for i in 0..2 {
                    lo[i] = lo[i].min(p[i]);
                    hi[i] = hi[i].max(p[i]);
                }
            }
            assert!(lo[0] >= 0.0 && lo[1] >= 0.0, "{preset:?} {lo:?}");
            assert!(hi[0] <= SIZE.0 && hi[1] <= SIZE.1, "{preset:?} {hi:?}");
            // 가로와 세로 가운데 하나는 그림의 90 %를 채운다
            let fill = ((hi[0] - lo[0]) / SIZE.0).max((hi[1] - lo[1]) / SIZE.1);
            assert!(fill > 0.85 && fill < 0.91, "{preset:?} {fill}");
        }
    }

    #[test]
    fn ui_07_rotate_wraps_yaw_and_clamps_pitch() {
        let mut camera = framed(ViewPreset::Front);
        for _ in 0..1000 {
            camera.rotate(0.37, 0.0);
        }
        assert!(camera.yaw_rad.abs() <= PI + 1.0e-6);
        camera.rotate(0.0, 9.0);
        assert_eq!(camera.pitch_rad, FRAC_PI_2);
        camera.rotate(0.0, -9.0);
        assert_eq!(camera.pitch_rad, -FRAC_PI_2);
        let before = camera;
        camera.rotate(f32::NAN, 0.1);
        assert_eq!(camera, before);

        // 양의 yaw는 카메라를 화면 오른쪽(+X)으로, 양의 pitch는 측정면 위(−Z)로 보낸다
        let mut camera = framed(ViewPreset::Front);
        let start = camera.eye_m();
        camera.rotate(0.2, 0.0);
        assert!(camera.eye_m()[0] > start[0]);
        camera.rotate(0.0, 0.2);
        assert!(camera.eye_m()[2] < start[2]);
    }

    #[test]
    fn ui_07_zoom_changes_distance_and_clamps_it() {
        let mut camera = framed(ViewPreset::Isometric);
        let start = camera.distance_m;
        camera.zoom(2.0);
        assert!((camera.distance_m - 0.5 * start).abs() < 1.0e-6);
        camera.zoom(0.5);
        assert!((camera.distance_m - start).abs() < 1.0e-6);

        for _ in 0..100 {
            camera.zoom(3.0);
        }
        assert!((camera.distance_m - MIN_DISTANCE * camera.fit_radius_m).abs() < 1.0e-6);
        for _ in 0..100 {
            camera.zoom(0.2);
        }
        assert!((camera.distance_m - MAX_DISTANCE * camera.fit_radius_m).abs() < 1.0e-4);

        let before = camera;
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            camera.zoom(bad);
        }
        assert_eq!(camera, before);
    }

    #[test]
    fn ui_07_pan_moves_the_target_so_the_scene_follows_the_pointer() {
        for preset in ViewPreset::ALL {
            let mut camera = framed(preset);
            let (target, distance) = (camera.target_m, camera.distance_m);
            let before = pixel(&camera, target);
            // 포인터가 오른쪽으로 60화소, 아래로 30화소 갔다
            camera.pan(60.0 / SIZE.1, 30.0 / SIZE.1);
            assert_ne!(camera.target_m, target);
            assert_eq!(camera.distance_m, distance);
            let after = pixel(&camera, target);
            assert!((after[0] - before[0] - 60.0).abs() < 0.05, "{preset:?}");
            assert!((after[1] - before[1] - 30.0).abs() < 0.05, "{preset:?}");
        }
    }

    #[test]
    fn ui_07_points_behind_the_camera_do_not_project() {
        let camera = framed(ViewPreset::Front);
        let eye = camera.eye_m();
        assert!(
            camera
                .project([eye[0], eye[1] + 1.0, eye[2]], 800.0, 600.0)
                .is_none()
        );
        assert!(camera.project(CENTER, 800.0, 600.0).is_some());
    }

    #[test]
    fn ui_07_reset_returns_to_the_isometric_view() {
        let mut camera = framed(ViewPreset::Top);
        camera.zoom(3.0);
        camera.pan(0.2, 0.1);
        camera.fov_y_rad = 1.0;
        camera.reset(MIN, MAX, SIZE.0 / SIZE.1);
        assert_eq!(camera, framed(ViewPreset::Isometric));
        assert_eq!(camera, OrbitCamera::default());
    }
}
