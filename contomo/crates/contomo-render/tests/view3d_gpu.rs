//! UI-07 3D 뷰를 실제 GPU로 그려 되읽어 확인한다.
//!
//! 밝은 복셀이 카메라의 투영이 말하는 자리에 찍히는지로 축과 방향을 본다.
//! GPU가 없는 환경(일부 CI 실행기)에서는 건너뛰고 그 사실을 출력한다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use contomo_core::{Meters, Position, Volume, VolumeGrid};
use contomo_render::view3d::{
    Axis, ClipSide, Colormap, CutPlane, DisplayMode, OrbitCamera, RenderError, Sampling,
    ViewParams, ViewPreset, VolumeRenderer, optional_features,
};

const DIMS: [u32; 3] = [40, 20, 50];
const VOXEL: f32 = 0.005;
/// 복셀 (0, 0, 0) 중심의 좌표. 상자는 X −0.1–0.1, Y −0.05–0.05, Z 0–0.25 m다.
const ORIGIN: [f32; 3] = [-0.0975, -0.0475, 0.0025];
const SIZE: (u32, u32) = (320, 240);
const BACKGROUND: [u8; 3] = [18, 20, 26];

/// 장치와 큐를 만든다. `filterable`이면 어댑터가 지원할 때 선형 필터링 기능을 켠다.
/// 어댑터가 없으면 `None`이다.
fn gpu(filterable: bool) -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference:
            wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance),
        ..Default::default()
    })) {
        Ok(adapter) => adapter,
        Err(e) => {
            eprintln!("건너뜀: GPU 어댑터가 없다({e})");
            return None;
        }
    };
    let required_features = if filterable {
        optional_features(&adapter)
    } else {
        wgpu::Features::empty()
    };
    match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("contomo view3d test"),
        required_features,
        ..Default::default()
    })) {
        Ok(pair) => Some(pair),
        Err(e) => {
            eprintln!("건너뜀: 장치를 만들지 못했다({e})");
            None
        }
    }
}

/// 필터링 경로와 직접 보간 경로의 렌더러. 어댑터가 필터링을 지원하지 않으면 둘 다
/// 직접 보간이다.
fn renderers() -> Option<Vec<VolumeRenderer>> {
    let mut out = Vec::new();
    for filterable in [true, false] {
        let (device, queue) = gpu(filterable)?;
        let mut renderer = VolumeRenderer::new(&device, &queue);
        assert!(renderer.resize(SIZE.0, SIZE.1));
        out.push(renderer);
    }
    assert_eq!(out[1].sampling(), Sampling::Manual);
    Some(out)
}

fn renderer() -> Option<VolumeRenderer> {
    let (device, queue) = gpu(true)?;
    let mut renderer = VolumeRenderer::new(&device, &queue);
    assert!(renderer.resize(SIZE.0, SIZE.1));
    Some(renderer)
}

fn index(dims: [u32; 3], v: [u32; 3]) -> usize {
    ((v[2] * dims[1] + v[1]) * dims[0] + v[0]) as usize
}

/// 값이 0인 볼륨에 밝은 복셀들을 둔다.
fn volume_with(dims: [u32; 3], bright: &[([u32; 3], f32)]) -> Vec<f32> {
    let mut data = vec![0.0f32; (dims[0] * dims[1] * dims[2]) as usize];
    for &(voxel, value) in bright {
        data[index(dims, voxel)] = value;
    }
    data
}

/// 복셀 중심의 좌표[m]
fn center_of(origin: [f32; 3], voxel_m: f32, v: [u32; 3]) -> [f32; 3] {
    [
        origin[0] + voxel_m * v[0] as f32,
        origin[1] + voxel_m * v[1] as f32,
        origin[2] + voxel_m * v[2] as f32,
    ]
}

fn params() -> ViewParams {
    ViewParams {
        mode: DisplayMode::Mip,
        colormap: Colormap::Gray,
        gain_db: 0.0,
        range_db: 40.0,
        max_value: 1.0,
        show_box: false,
        background: BACKGROUND,
        ..ViewParams::default()
    }
}

struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Image {
    fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2]]
    }

    /// 투영한 자리의 화소
    fn at_point(&self, p: [f32; 2]) -> [u8; 3] {
        assert!(p[0] >= 0.0 && p[1] >= 0.0, "그림 밖의 점 {p:?}");
        let (x, y) = (p[0].floor() as u32, p[1].floor() as u32);
        assert!(x < self.width && y < self.height, "그림 밖의 점 {p:?}");
        self.at(x, y)
    }

    /// 투영한 자리와 그 이웃 여덟 화소 가운데 가장 밝은 것
    fn brightest_near(&self, p: [f32; 2]) -> [u8; 3] {
        let (x, y) = (p[0].floor() as u32, p[1].floor() as u32);
        let mut best = [0; 3];
        for ny in y.saturating_sub(1)..=(y + 1).min(self.height - 1) {
            for nx in x.saturating_sub(1)..=(x + 1).min(self.width - 1) {
                if Self::luma(self.at(nx, ny)) > Self::luma(best) {
                    best = self.at(nx, ny);
                }
            }
        }
        best
    }

    fn luma(c: [u8; 3]) -> u32 {
        u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2])
    }

    /// 가장 밝은 화소들의 무게중심과 그 밝기(세 채널의 합)
    fn brightest(&self) -> ([f32; 2], u32) {
        let mut peak = 0;
        for y in 0..self.height {
            for x in 0..self.width {
                peak = peak.max(Self::luma(self.at(x, y)));
            }
        }
        let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0.0f64);
        for y in 0..self.height {
            for x in 0..self.width {
                if Self::luma(self.at(x, y)) + 6 >= peak {
                    sx += f64::from(x) + 0.5;
                    sy += f64::from(y) + 0.5;
                    n += 1.0;
                }
            }
        }
        ([(sx / n) as f32, (sy / n) as f32], peak)
    }

    /// 배경이 아닌 화소의 자리
    fn foreground(&self) -> Vec<[f32; 2]> {
        let mut out = Vec::new();
        for y in 0..self.height {
            for x in 0..self.width {
                if self.at(x, y) != BACKGROUND {
                    out.push([x as f32 + 0.5, y as f32 + 0.5]);
                }
            }
        }
        out
    }
}

fn draw(renderer: &mut VolumeRenderer, camera: &OrbitCamera, params: &ViewParams) -> Image {
    renderer.render(camera, params);
    renderer.wait_for_frame().unwrap();
    let (width, height) = renderer.size();
    let rgba = renderer.read_pixels().unwrap();
    assert_eq!(rgba.len(), (width * height * 4) as usize);
    assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    Image {
        width,
        height,
        rgba,
    }
}

/// 볼륨에 맞춘 카메라
fn camera_for(renderer: &VolumeRenderer, preset: ViewPreset) -> OrbitCamera {
    let (min, max) = renderer.volume_bounds().unwrap();
    let mut camera = OrbitCamera::default();
    camera.set_preset(preset);
    camera.frame(min, max, renderer.aspect());
    camera
}

fn project(renderer: &VolumeRenderer, camera: &OrbitCamera, p: [f32; 3]) -> [f32; 2] {
    let (width, height) = renderer.size();
    camera.project(p, width as f32, height as f32).unwrap()
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[test]
fn ui_07_mip_puts_a_bright_voxel_where_the_camera_projects_it() {
    let Some(renderers) = renderers() else {
        return;
    };
    // 가운데에서 세 축 모두 벗어난 복셀. 축이 뒤집히면 수십 화소 어긋난다
    let voxel = [30u32, 5, 12];
    let data = volume_with(DIMS, &[(voxel, 1.0)]);
    let point = center_of(ORIGIN, VOXEL, voxel);

    for mut renderer in renderers {
        renderer.upload(DIMS, VOXEL, ORIGIN, &data).unwrap();
        let (min, max) = renderer.volume_bounds().unwrap();
        for (got, want) in min
            .iter()
            .chain(&max)
            .zip([-0.1, -0.05, 0.0, 0.1, 0.05, 0.25])
        {
            assert!((got - want).abs() < 1.0e-6);
        }

        for preset in ViewPreset::ALL {
            let camera = camera_for(&renderer, preset);
            let image = draw(&mut renderer, &camera, &params());
            let (found, peak) = image.brightest();
            let expected = project(&renderer, &camera, point);
            assert!(
                distance(found, expected) < 2.0,
                "{:?} {preset:?}: 밝은 점 {found:?}, 투영 {expected:?}",
                renderer.sampling()
            );
            assert!(peak >= 3 * 200, "{preset:?}: 밝기 {peak}");

            let center = [SIZE.0 as f32 / 2.0, SIZE.1 as f32 / 2.0];
            match preset {
                // 위에서 보면 +X가 오른쪽, +Y가 아래: 복셀은 오른쪽 위에 있다
                ViewPreset::Top => assert!(found[0] > center[0] + 20.0 && found[1] < center[1]),
                // 정면에서는 +X가 오른쪽, 깊이가 아래: 얕은 복셀이 가운데보다 위에 있다
                ViewPreset::Front => {
                    assert!(found[0] > center[0] + 20.0 && found[1] < center[1] - 20.0);
                }
                // 옆에서는 +Y가 오른쪽, 깊이가 아래
                ViewPreset::Side => {
                    assert!(found[0] < center[0] - 10.0 && found[1] < center[1] - 20.0);
                }
                ViewPreset::Isometric => {}
            }

            // 볼륨 밖은 배경이고, 볼륨 안의 빈 곳은 색상표의 바닥(검정)이다
            assert_eq!(image.at(0, 0), BACKGROUND);
            let empty = project(&renderer, &camera, center_of(ORIGIN, VOXEL, [8, 14, 40]));
            assert_eq!(image.at_point(empty), [0, 0, 0], "{preset:?}");
        }
    }
}

#[test]
fn ui_07_depth_points_down_in_the_front_view() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // 같은 X, Y에서 깊이만 다른 두 복셀을 하나씩 그린다
    let (shallow, deep) = ([20u32, 10, 8], [20u32, 10, 40]);
    let camera = {
        renderer
            .upload(DIMS, VOXEL, ORIGIN, &volume_with(DIMS, &[]))
            .unwrap();
        camera_for(&renderer, ViewPreset::Front)
    };
    let mut rows = Vec::new();
    for voxel in [shallow, deep] {
        let data = volume_with(DIMS, &[(voxel, 1.0)]);
        renderer.upload(DIMS, VOXEL, ORIGIN, &data).unwrap();
        let (found, _) = draw(&mut renderer, &camera, &params()).brightest();
        let expected = project(&renderer, &camera, center_of(ORIGIN, VOXEL, voxel));
        assert!(distance(found, expected) < 2.0, "{found:?} {expected:?}");
        rows.push(found[1]);
    }
    assert!(
        rows[1] > rows[0] + 100.0,
        "깊은 복셀이 화면 아래에 와야 한다: {rows:?}"
    );
}

#[test]
fn ui_07_isosurface_draws_the_reflector_and_background_elsewhere() {
    let Some(renderers) = renderers() else {
        return;
    };
    let voxel = [30u32, 5, 12];
    let data = volume_with(DIMS, &[(voxel, 1.0)]);
    let point = center_of(ORIGIN, VOXEL, voxel);
    let view = ViewParams {
        mode: DisplayMode::Isosurface,
        threshold: 0.5,
        ..params()
    };

    for mut renderer in renderers {
        renderer.upload(DIMS, VOXEL, ORIGIN, &data).unwrap();
        for preset in ViewPreset::ALL {
            let camera = camera_for(&renderer, preset);
            let image = draw(&mut renderer, &camera, &view);
            let expected = project(&renderer, &camera, point);
            assert_ne!(image.at_point(expected), BACKGROUND, "{preset:?}");

            // 면은 반사체 둘레의 한 복셀 안에만 있다. 한 복셀은 이 그림에서 8화소보다 작다
            let surface = image.foreground();
            assert!(surface.len() >= 9, "{preset:?}: {}화소", surface.len());
            let farthest = surface
                .iter()
                .map(|&p| distance(p, expected))
                .fold(0.0, f32::max);
            assert!(farthest < 10.0, "{preset:?}: {farthest}화소 떨어진 면");

            // 음영: 면의 가운데가 가장자리보다 밝다
            let lumas: Vec<u32> = surface
                .iter()
                .map(|&p| Image::luma(image.at_point(p)))
                .collect();
            let (dark, bright) = (lumas.iter().min().unwrap(), lumas.iter().max().unwrap());
            assert!(bright > dark, "{preset:?}: 음영이 없다");
            assert!(Image::luma(image.at_point(expected)) + 60 > *bright);
        }

        // 문턱을 가장 큰 값 위로 올리면 면이 없다
        let camera = camera_for(&renderer, ViewPreset::Isometric);
        let none = draw(
            &mut renderer,
            &camera,
            &ViewParams {
                gain_db: -6.0,
                threshold: 0.99,
                ..view
            },
        );
        assert!(none.foreground().is_empty());
    }
}

#[test]
fn ui_07_cut_plane_hides_the_clipped_side_and_keeps_the_other() {
    let Some(renderers) = renderers() else {
        return;
    };
    let (a, b) = ([8u32, 10, 20], [30u32, 10, 35]);
    let data = volume_with(DIMS, &[(a, 1.0), (b, 1.0)]);
    let (point_a, point_b) = (center_of(ORIGIN, VOXEL, a), center_of(ORIGIN, VOXEL, b));
    let bright = |c: [u8; 3]| Image::luma(c) >= 3 * 200;
    let cut = |axis, position_m, clip| ViewParams {
        cut: Some(CutPlane {
            axis,
            position_m,
            clip,
        }),
        ..params()
    };

    for mut renderer in renderers {
        renderer.upload(DIMS, VOXEL, ORIGIN, &data).unwrap();

        // 정면: 절단면(X = 0)이 화면을 세로로 가른다
        let camera = camera_for(&renderer, ViewPreset::Front);
        let (pixel_a, pixel_b) = (
            project(&renderer, &camera, point_a),
            project(&renderer, &camera, point_b),
        );
        let whole = draw(&mut renderer, &camera, &params());
        assert!(bright(whole.at_point(pixel_a)) && bright(whole.at_point(pixel_b)));

        let low_cut = draw(
            &mut renderer,
            &camera,
            &cut(Axis::X, 0.0, ClipSide::Negative),
        );
        assert_eq!(low_cut.at_point(pixel_a), BACKGROUND, "X < 0이 사라진다");
        assert!(bright(low_cut.at_point(pixel_b)));

        let high_cut = draw(
            &mut renderer,
            &camera,
            &cut(Axis::X, 0.0, ClipSide::Positive),
        );
        assert!(bright(high_cut.at_point(pixel_a)));
        assert_eq!(high_cut.at_point(pixel_b), BACKGROUND, "X > 0이 사라진다");

        // 깊이 축: 측정면에서 절단면까지를 잘라 내면 얕은 복셀이 사라진다
        let depth_cut = draw(
            &mut renderer,
            &camera,
            &cut(Axis::Z, 0.14, ClipSide::Negative),
        );
        assert_eq!(depth_cut.at_point(pixel_a), BACKGROUND);
        assert!(bright(depth_cut.at_point(pixel_b)));

        // 옆(−X 쪽)에서 본다. 복셀 a를 지나는 절단면에서 카메라 쪽을 잘라 내면 그 자리의
        // 단면이 불투명하게 보인다: a는 밝고, 뒤에 있는 b는 단면에 가려 검다
        let camera = camera_for(&renderer, ViewPreset::Side);
        let (pixel_a, pixel_b) = (
            project(&renderer, &camera, point_a),
            project(&renderer, &camera, point_b),
        );
        let whole = draw(&mut renderer, &camera, &params());
        assert!(bright(whole.at_point(pixel_a)) && bright(whole.at_point(pixel_b)));

        let facing = CutPlane::facing(Axis::X, point_a[0], &camera);
        assert_eq!(facing.clip, ClipSide::Negative);
        let section = draw(
            &mut renderer,
            &camera,
            &ViewParams {
                cut: Some(facing),
                ..params()
            },
        );
        assert!(Image::luma(section.at_point(pixel_a)) >= 3 * 225);
        // 단면에서 b가 가려지는 자리. 절단면 위에서 b와 같은 Y, Z다
        let hidden = project(&renderer, &camera, [point_a[0], point_b[1], point_b[2]]);
        assert_eq!(section.at_point(hidden), [0, 0, 0]);
        assert_eq!(section.at_point(pixel_b), [0, 0, 0]);

        // 반대쪽을 잘라 내면 단면은 보이지 않고 b가 사라진다
        let behind = draw(
            &mut renderer,
            &camera,
            &cut(Axis::X, point_a[0] + 0.02, ClipSide::Positive),
        );
        assert!(bright(behind.at_point(pixel_a)));
        assert_eq!(behind.at_point(pixel_b), [0, 0, 0]);

        // 절단면이 볼륨을 다 잘라 내면 배경만 남는다
        let nothing = draw(
            &mut renderer,
            &camera,
            &cut(Axis::Z, 9.0, ClipSide::Negative),
        );
        assert!(nothing.foreground().is_empty());
    }
}

#[test]
fn ui_07_composite_accumulates_front_to_back() {
    let Some(renderers) = renderers() else {
        return;
    };
    // 측정면 쪽에 수준 0.5(−20 dB)의 두꺼운 층, 깊은 쪽에 수준 1의 층
    let dims = [20u32, 20, 40];
    let mut data = vec![0.0f32; 20 * 20 * 40];
    for z in 0..40u32 {
        let value = match z {
            4..20 => 0.1,
            28..34 => 1.0,
            _ => 0.0,
        };
        for y in 0..20 {
            for x in 0..20 {
                data[index(dims, [x, y, z])] = value;
            }
        }
    }
    let view = |opacity| ViewParams {
        mode: DisplayMode::Composite,
        opacity,
        ..params()
    };
    let center = |image: &Image| image.at(image.width / 2, image.height / 2);

    for mut renderer in renderers {
        renderer.upload(dims, VOXEL, [0.0; 3], &data).unwrap();
        let mut camera = camera_for(&renderer, ViewPreset::Top);

        // 불투명도가 0이면 아무것도 쌓이지 않는다
        let clear = draw(&mut renderer, &camera, &view(0.0));
        assert!(clear.foreground().is_empty());

        // 위에서 보면 앞의 회색 층이 뒤의 흰 층을 가린다
        let from_top = center(&draw(&mut renderer, &camera, &view(1.0)));
        assert!(
            (100..=150).contains(&from_top[0]),
            "앞의 층이 보여야 한다: {from_top:?}"
        );
        // 아래에서 보면 흰 층이 앞이다
        camera.rotate(0.0, -std::f32::consts::PI);
        let from_below = center(&draw(&mut renderer, &camera, &view(1.0)));
        assert!(from_below[0] >= 200, "흰 층이 보여야 한다: {from_below:?}");

        // 불투명도를 낮추면 뒤의 층이 비친다
        camera.rotate(0.0, std::f32::consts::PI);
        let thin = center(&draw(&mut renderer, &camera, &view(0.2)));
        assert!(thin[0] > from_top[0] + 20, "{thin:?} {from_top:?}");
    }
}

#[test]
fn ui_07_gain_range_and_colormap_change_the_picture() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // 기준의 −20 dB인 복셀 하나
    let voxel = [20u32, 10, 25];
    let data = volume_with(DIMS, &[(voxel, 0.1)]);
    renderer.upload(DIMS, VOXEL, ORIGIN, &data).unwrap();
    let camera = camera_for(&renderer, ViewPreset::Front);
    let pixel = project(&renderer, &camera, center_of(ORIGIN, VOXEL, voxel));
    let mut peak = |view: ViewParams| {
        let image = draw(&mut renderer, &camera, &view);
        let (found, _) = image.brightest();
        assert!(distance(found, pixel) < 2.0);
        image.at_point(found)
    };

    // 범위 40 dB에서 −20 dB는 색상표의 가운데다. 표본이 복셀 중심을 조금 비켜 가므로
    // 가운데보다 약간 어둡다
    let half = peak(params());
    assert!((90..=128).contains(&half[0]), "{half:?}");
    // 이득 20 dB를 더하면 색상표의 끝에 가깝다
    let boosted = peak(ViewParams {
        gain_db: 20.0,
        ..params()
    });
    assert!(boosted[0] >= 215, "{boosted:?}");
    // 기준값을 복셀의 값으로 잡아도 같다
    let rescaled = peak(ViewParams {
        max_value: 0.1,
        ..params()
    });
    assert!(
        rescaled[0].abs_diff(boosted[0]) <= 1,
        "{rescaled:?} {boosted:?}"
    );
    // 범위를 넓히면 같은 값이 더 밝다: −20 dB는 60 dB 범위의 2/3다
    let wide = peak(ViewParams {
        range_db: 60.0,
        ..params()
    });
    assert!(wide[0] > half[0] + 25, "{wide:?} {half:?}");
    // 색상표를 바꾸면 같은 수준의 색이 그 색상표의 색이다
    let heat = peak(ViewParams {
        colormap: Colormap::Heat,
        gain_db: 20.0,
        ..params()
    });
    let level = f32::from(boosted[0]) / 255.0;
    let want = Colormap::Heat.color(level);
    assert!(
        heat.iter()
            .zip(want)
            .all(|(got, want)| got.abs_diff(want) <= 2),
        "{heat:?} {want:?}"
    );
}

#[test]
fn ui_07_overlays_draw_box_edges_and_the_cursor() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    renderer
        .upload(DIMS, VOXEL, ORIGIN, &volume_with(DIMS, &[]))
        .unwrap();
    let camera = camera_for(&renderer, ViewPreset::Isometric);
    let (min, max) = renderer.volume_bounds().unwrap();
    let cursor = [0.03, -0.01, 0.1];
    // 상자 모서리의 가운데(측정면의 모서리 하나)와 커서 선 위의 점
    let edge = project(&renderer, &camera, [0.0, max[1], min[2]]);
    let on_cursor_line = project(&renderer, &camera, [cursor[0], cursor[1], 0.2]);

    let plain = draw(&mut renderer, &camera, &params());
    assert!(Image::luma(plain.at_point(edge)) < 3 * 30);
    assert_eq!(plain.at_point(on_cursor_line), [0, 0, 0]);

    let marked = draw(
        &mut renderer,
        &camera,
        &ViewParams {
            show_box: true,
            cursor_m: Some(cursor),
            ..params()
        },
    );
    // 선의 두께가 한 화소쯤이므로 투영한 자리의 이웃 화소까지 본다
    let edge_color = marked.brightest_near(edge);
    assert!(
        Image::luma(edge_color) > 3 * 150,
        "상자의 모서리가 보여야 한다: {edge_color:?}"
    );
    // 커서 선은 단면 뷰의 커서와 같은 푸른색이다
    let line = marked.brightest_near(on_cursor_line);
    assert!(
        line[2] > 150 && line[2] > line[0] + 60,
        "커서 선이 보여야 한다: {line:?}"
    );
    // 선에서 떨어진 볼륨 안쪽은 그대로다
    let away = project(&renderer, &camera, [-0.05, 0.02, 0.15]);
    assert_eq!(marked.at_point(away), plain.at_point(away));
}

#[test]
fn ui_07_volume_can_be_replaced_with_other_dimensions() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    assert!(renderer.volume_dims().is_none() && renderer.volume_bounds().is_none());
    // 볼륨이 없으면 배경만 그린다
    let empty = draw(&mut renderer, &OrbitCamera::default(), &params());
    assert!(empty.foreground().is_empty());

    let check = |renderer: &mut VolumeRenderer, dims, voxel_m, origin, voxel: [u32; 3]| {
        let data = volume_with(dims, &[(voxel, 3.0)]);
        renderer.upload(dims, voxel_m, origin, &data).unwrap();
        assert_eq!(renderer.volume_dims(), Some(dims));
        let camera = camera_for(renderer, ViewPreset::Isometric);
        let view = ViewParams {
            max_value: 3.0,
            ..params()
        };
        let (found, peak) = draw(renderer, &camera, &view).brightest();
        let expected = project(renderer, &camera, center_of(origin, voxel_m, voxel));
        assert!(
            distance(found, expected) < 2.0,
            "{dims:?}: {found:?} {expected:?}"
        );
        assert!(peak >= 3 * 180, "{dims:?}: 밝기 {peak}");
    };
    check(&mut renderer, DIMS, VOXEL, ORIGIN, [30, 5, 12]);
    // 복셀 수가 같으면 텍스처를 다시 쓴다. 값만 바뀐다
    check(&mut renderer, DIMS, VOXEL, ORIGIN, [6, 15, 41]);
    // 복셀 수와 크기, 위치가 모두 다른 볼륨
    check(
        &mut renderer,
        [16, 24, 12],
        0.01,
        [0.5, -0.3, 0.005],
        [3, 20, 9],
    );
    check(&mut renderer, [3, 2, 70], 0.002, [0.0; 3], [2, 0, 66]);

    renderer.clear_volume();
    assert!(renderer.volume_dims().is_none());
    let empty = draw(&mut renderer, &OrbitCamera::default(), &params());
    assert!(empty.foreground().is_empty());
}

#[test]
fn ui_07_upload_rejects_bad_volumes_and_keeps_the_old_one() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let data = volume_with(DIMS, &[]);
    renderer.upload(DIMS, VOXEL, ORIGIN, &data).unwrap();

    assert_eq!(
        renderer.upload([0, 2, 2], VOXEL, ORIGIN, &[]),
        Err(RenderError::EmptyVolume)
    );
    assert_eq!(
        renderer.upload(DIMS, VOXEL, ORIGIN, &data[1..]),
        Err(RenderError::DataLength {
            expected: 40_000,
            actual: 39_999
        })
    );
    assert!(matches!(
        renderer.upload(DIMS, -1.0, ORIGIN, &data),
        Err(RenderError::BadVoxel(_))
    ));
    assert_eq!(
        renderer.upload(DIMS, VOXEL, [f32::NAN, 0.0, 0.0], &data),
        Err(RenderError::BadOrigin)
    );
    // 장치의 3D 텍스처 한계를 넘는 볼륨
    let long = vec![0.0f32; 100_000];
    assert!(matches!(
        renderer.upload([100_000, 1, 1], VOXEL, ORIGIN, &long),
        Err(RenderError::VolumeTooLarge { .. })
    ));
    assert_eq!(renderer.volume_dims(), Some(DIMS));
}

#[test]
fn ui_07_upload_volume_takes_a_reconstruction_grid() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let grid = VolumeGrid::covering(
        Meters::from_mm(200.0),
        Meters::from_mm(100.0),
        Meters::from_mm(250.0),
        Meters::from_mm(5.0),
    )
    .unwrap();
    let voxel = [30u32, 5, 12];
    let mut data = vec![0.0f32; grid.voxel_count()];
    data[grid.index(voxel[0], voxel[1], voxel[2])] = 2.0;
    let volume = Volume::new(grid, data).unwrap();
    assert_eq!(renderer.upload_volume(&volume), Ok(1));
    assert_eq!(renderer.volume_dims(), Some(DIMS));

    // 렌더러의 상자가 격자의 상자와 같다
    let (min, max) = renderer.volume_bounds().unwrap();
    let (grid_min, grid_max) = grid.bounds();
    let as_array = |p: Position| [p.x.value() as f32, p.y.value() as f32, p.z.value() as f32];
    for (got, want) in min.iter().zip(as_array(grid_min)) {
        assert!((got - want).abs() < 1.0e-6);
    }
    for (got, want) in max.iter().zip(as_array(grid_max)) {
        assert!((got - want).abs() < 1.0e-6);
    }

    let camera = camera_for(&renderer, ViewPreset::Front);
    let view = ViewParams {
        max_value: volume.max(),
        ..params()
    };
    let (found, _) = draw(&mut renderer, &camera, &view).brightest();
    let expected = project(
        &renderer,
        &camera,
        as_array(grid.position(voxel[0], voxel[1], voxel[2])),
    );
    assert!(distance(found, expected) < 2.0, "{found:?} {expected:?}");
}

#[test]
fn ui_07_target_can_be_resized() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let voxel = [30u32, 5, 12];
    let data = volume_with(DIMS, &[(voxel, 1.0)]);
    renderer.upload(DIMS, VOXEL, ORIGIN, &data).unwrap();
    let point = center_of(ORIGIN, VOXEL, voxel);
    assert_eq!(renderer.size(), SIZE);
    assert!(!renderer.resize(SIZE.0, SIZE.1), "같은 크기는 그대로 둔다");

    // 끄는 동안 쓰는 반 해상도, 가로세로비가 다른 크기, 줄 맞춤이 필요한 너비
    for (width, height) in [(160u32, 120u32), (640, 200), (333, 257), (320, 240)] {
        assert!(renderer.resize(width, height));
        assert_eq!(renderer.size(), (width, height));
        assert_eq!(
            (renderer.target().width(), renderer.target().height()),
            (width, height)
        );
        assert_eq!(
            renderer.target().format(),
            contomo_render::view3d::TARGET_FORMAT
        );
        let camera = camera_for(&renderer, ViewPreset::Isometric);
        let image = draw(&mut renderer, &camera, &params());
        assert_eq!((image.width, image.height), (width, height));
        let (found, peak) = image.brightest();
        let expected = project(&renderer, &camera, point);
        assert!(
            distance(found, expected) < 2.0,
            "{width} × {height}: {found:?} {expected:?}"
        );
        assert!(peak >= 3 * 180, "{width} × {height}: 밝기 {peak}");
    }

    // 크기 0은 1로 자른다
    assert!(renderer.resize(0, 0));
    assert_eq!(renderer.size(), (1, 1));
    let camera = camera_for(&renderer, ViewPreset::Isometric);
    assert_eq!(draw(&mut renderer, &camera, &params()).rgba.len(), 4);
}

#[test]
fn ui_07_both_sampling_paths_draw_the_same_picture() {
    let Some(mut renderers) = renderers() else {
        return;
    };
    if renderers[0].sampling() != Sampling::Filtered {
        eprintln!("건너뜀: 이 장치는 R32Float 선형 필터링을 지원하지 않는다");
        return;
    }
    // 매끄러운 덩어리 둘
    let mut data = vec![0.0f32; (DIMS[0] * DIMS[1] * DIMS[2]) as usize];
    for z in 0..DIMS[2] {
        for y in 0..DIMS[1] {
            for x in 0..DIMS[0] {
                let blob = |c: [f32; 3], width: f32| {
                    let d2 = (x as f32 - c[0]).powi(2)
                        + (y as f32 - c[1]).powi(2)
                        + (z as f32 - c[2]).powi(2);
                    (-d2 / (2.0 * width * width)).exp()
                };
                data[index(DIMS, [x, y, z])] =
                    blob([28.0, 8.0, 14.0], 3.0) + 0.4 * blob([10.0, 12.0, 36.0], 5.0);
            }
        }
    }
    let camera = {
        renderers[0].upload(DIMS, VOXEL, ORIGIN, &data).unwrap();
        camera_for(&renderers[0], ViewPreset::Isometric)
    };
    for mode in [
        DisplayMode::Mip,
        DisplayMode::Isosurface,
        DisplayMode::Composite,
    ] {
        let view = ViewParams {
            mode,
            show_box: true,
            cursor_m: Some([0.0, 0.0, 0.1]),
            ..params()
        };
        let mut images = Vec::new();
        for renderer in &mut renderers {
            renderer.upload(DIMS, VOXEL, ORIGIN, &data).unwrap();
            images.push(draw(renderer, &camera, &view));
        }
        let diffs: Vec<u8> = images[0]
            .rgba
            .iter()
            .zip(&images[1].rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .collect();
        let mean = diffs.iter().map(|&d| f64::from(d)).sum::<f64>() / diffs.len() as f64;
        let large = diffs.iter().filter(|&&d| d > 12).count();
        eprintln!(
            "{mode:?}: 두 경로의 차이 평균 {mean:.3}, 최대 {}, 12 초과 {large}개",
            diffs.iter().max().unwrap()
        );
        assert!(mean < 0.5, "{mode:?}: 평균 차이 {mean}");
        // 등가면의 가장자리 화소는 한쪽 경로에서만 면에 걸릴 수 있다
        assert!(
            large < diffs.len() / 500,
            "{mode:?}: {large}개가 크게 다르다"
        );
        assert!(!images[0].foreground().is_empty());
    }
}
