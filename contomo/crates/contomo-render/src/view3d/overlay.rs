//! 볼륨 위에 겹쳐 그리는 선: 상자의 모서리, 절단면의 테두리, 커서.
//!
//! 선분을 CPU에서 화면에 투영해 화소 단위의 두께를 가진 사각형으로 만든다. 셰이더는
//! 받은 꼭짓점을 그대로 그리고 가장자리만 부드럽게 한다.

use glam::{Vec2, Vec3};

use super::camera::Basis;

/// 한 번에 그리는 선분의 최대 개수: 상자 12, 절단면 4, 커서 3보다 넉넉하게 잡는다
pub(crate) const MAX_SEGMENTS: usize = 32;

/// 선분 하나를 그리는 꼭짓점 수(삼각형 둘)
pub(crate) const VERTICES_PER_SEGMENT: usize = 6;

const BOX_COLOR: [f32; 4] = [0.72, 0.76, 0.82, 0.5];
/// 측정면의 모서리. 어느 면이 측정면인지 보이도록 더 밝게 한다.
const SURFACE_COLOR: [f32; 4] = [0.95, 0.97, 1.0, 0.9];
const CUT_COLOR: [f32; 4] = [1.0, 0.82, 0.3, 0.9];
/// 단면 뷰의 커서 선과 같은 색
const CURSOR_COLOR: [f32; 4] = [0.353, 0.667, 1.0, 0.95];

/// 볼륨 좌표의 선분
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Segment {
    pub a: Vec3,
    pub b: Vec3,
    pub color: [f32; 4],
    /// 기본 두께에 곱하는 배율
    pub weight: f32,
}

/// 셰이더에 넘기는 꼭짓점
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct LineVertex {
    /// 클립 좌표(x, y)
    pub position: [f32; 2],
    /// x = 선의 가운데에서 잰 거리[화소], y = 선 두께의 절반[화소]
    pub edge: [f32; 2],
    pub color: [f32; 4],
}

/// 상자의 열두 모서리. Z가 가장 작은 면(측정면)의 넷은 더 밝다.
pub(crate) fn box_segments(min: Vec3, max: Vec3, out: &mut Vec<Segment>) {
    let corner = |i: usize| {
        Vec3::new(
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        )
    };
    for i in 0..8usize {
        for bit in [1usize, 2, 4] {
            // 모서리마다 한 번만: 그 축의 좌표가 작은 쪽 꼭짓점에서 긋는다
            if i & bit != 0 {
                continue;
            }
            let on_surface = bit != 4 && i & 4 == 0;
            out.push(Segment {
                a: corner(i),
                b: corner(i | bit),
                color: if on_surface { SURFACE_COLOR } else { BOX_COLOR },
                weight: 1.0,
            });
        }
    }
}

/// 절단면의 테두리. `axis`축의 `position`에 놓인 사각형이다.
pub(crate) fn cut_segments(
    min: Vec3,
    max: Vec3,
    axis: usize,
    position: f32,
    out: &mut Vec<Segment>,
) {
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let corner = |su: bool, sv: bool| {
        let mut p = Vec3::ZERO;
        p[axis] = position;
        p[u] = if su { max[u] } else { min[u] };
        p[v] = if sv { max[v] } else { min[v] };
        p
    };
    let ring = [
        corner(false, false),
        corner(true, false),
        corner(true, true),
        corner(false, true),
    ];
    for i in 0..4 {
        out.push(Segment {
            a: ring[i],
            b: ring[(i + 1) % 4],
            color: CUT_COLOR,
            weight: 1.0,
        });
    }
}

/// 커서를 지나며 축에 나란한 세 선. 상자의 끝에서 끝까지 긋는다.
pub(crate) fn cursor_segments(min: Vec3, max: Vec3, cursor: Vec3, out: &mut Vec<Segment>) {
    for axis in 0..3 {
        let (mut a, mut b) = (cursor, cursor);
        a[axis] = min[axis];
        b[axis] = max[axis];
        out.push(Segment {
            a,
            b,
            color: CURSOR_COLOR,
            weight: 1.5,
        });
    }
}

/// 선분들을 화면의 사각형으로 바꿔 `out`에 더한다.
///
/// `tan_half_fov`는 세로 시야각 절반의 탄젠트, `size`는 그림의 크기[화소]다. 카메라 뒤로
/// 넘어가는 선분은 카메라 앞에서 자른다. [`MAX_SEGMENTS`]를 넘는 선분은 버린다.
pub(crate) fn build_vertices(
    segments: &[Segment],
    basis: &Basis,
    tan_half_fov: f32,
    size: (u32, u32),
    out: &mut Vec<LineVertex>,
) {
    let (width, height) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let tan_y = tan_half_fov.max(1.0e-6);
    let tan_x = tan_y * width / height;
    // 반 해상도로 그려 늘려도 두께가 비슷하게 보이도록 그림의 높이에 맞춘다
    let base_width = (height / 540.0).clamp(1.0, 3.0);

    // 카메라 좌표: x 오른쪽, y 위, z 앞
    let to_camera = |p: Vec3| {
        let d = p - basis.eye;
        Vec3::new(d.dot(basis.right), d.dot(basis.up), d.dot(basis.forward))
    };
    let to_pixel = |c: Vec3| {
        Vec2::new(
            (0.5 + 0.5 * c.x / (c.z * tan_x)) * width,
            (0.5 - 0.5 * c.y / (c.z * tan_y)) * height,
        )
    };
    let to_clip = |p: Vec2| [p.x / width * 2.0 - 1.0, 1.0 - p.y / height * 2.0];

    for segment in segments.iter().take(MAX_SEGMENTS) {
        let (mut a, mut b) = (to_camera(segment.a), to_camera(segment.b));
        if !(a.is_finite() && b.is_finite()) {
            continue;
        }
        // 카메라 앞의 이 거리보다 가까운 부분은 잘라 낸다
        let near = 1.0e-3 * (a.z.abs().max(b.z.abs())).max(1.0e-6);
        if a.z < near && b.z < near {
            continue;
        }
        if a.z < near {
            a = a.lerp(b, (near - a.z) / (b.z - a.z));
        } else if b.z < near {
            b = b.lerp(a, (near - b.z) / (a.z - b.z));
        }

        // 그림 밖으로 멀리 나가는 선은 그림 둘레에서 자른다. 좌표가 커져 선이 떨리는 것을 막는다
        let margin = Vec2::splat(16.0);
        let Some((pa, pb)) = clip_to_rect(
            to_pixel(a),
            to_pixel(b),
            -margin,
            Vec2::new(width, height) + margin,
        ) else {
            continue;
        };
        let along = pb - pa;
        let length = along.length();
        if !length.is_finite() || length < 1.0e-3 {
            continue;
        }
        let along = along / length;
        let across = Vec2::new(-along.y, along.x);
        let half = 0.5 * base_width * segment.weight;
        // 가장자리를 부드럽게 할 자리로 한 화소를 더 둔다
        let reach = half + 1.0;
        let (start, end) = (pa - along * 0.5, pb + along * 0.5);
        let vertex = |p: Vec2, side: f32| LineVertex {
            position: to_clip(p + across * (side * reach)),
            edge: [side * reach, half],
            color: segment.color,
        };
        let quad = [
            vertex(start, -1.0),
            vertex(start, 1.0),
            vertex(end, 1.0),
            vertex(end, -1.0),
        ];
        out.extend_from_slice(&[quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]);
    }
}

/// 선분에서 사각형 안에 있는 부분. 모두 밖이면 `None`이다.
fn clip_to_rect(a: Vec2, b: Vec2, min: Vec2, max: Vec2) -> Option<(Vec2, Vec2)> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    // 네 변마다: p는 그 변을 향해 나가는 빠르기, q는 그 변까지 남은 거리
    for (p, q) in [
        (-d.x, a.x - min.x),
        (d.x, max.x - a.x),
        (-d.y, a.y - min.y),
        (d.y, max.y - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then(|| (a + d * t0, a + d * t1))
}

#[cfg(test)]
mod tests {
    use super::super::camera::{OrbitCamera, ViewPreset};
    use super::*;

    const MIN: Vec3 = Vec3::new(-0.2, -0.1, 0.0);
    const MAX: Vec3 = Vec3::new(0.2, 0.1, 1.0);

    #[test]
    fn ui_07_box_has_twelve_edges_with_the_measured_face_marked() {
        let mut segments = Vec::new();
        box_segments(MIN, MAX, &mut segments);
        assert_eq!(segments.len(), 12);
        let size = MAX - MIN;
        let total: f32 = segments.iter().map(|s| (s.b - s.a).length()).sum();
        assert!((total - 4.0 * (size.x + size.y + size.z)).abs() < 1.0e-5);
        let surface: Vec<_> = segments
            .iter()
            .filter(|s| s.color == SURFACE_COLOR)
            .collect();
        assert_eq!(surface.len(), 4);
        assert!(surface.iter().all(|s| s.a.z == 0.0 && s.b.z == 0.0));
    }

    #[test]
    fn ui_07_cut_outline_and_cursor_lines_stay_on_their_planes() {
        let mut segments = Vec::new();
        cut_segments(MIN, MAX, 2, 0.3, &mut segments);
        assert_eq!(segments.len(), 4);
        assert!(segments.iter().all(|s| s.a.z == 0.3 && s.b.z == 0.3));
        let total: f32 = segments.iter().map(|s| (s.b - s.a).length()).sum();
        assert!((total - 1.2).abs() < 1.0e-5);

        segments.clear();
        let cursor = Vec3::new(0.05, -0.02, 0.4);
        cursor_segments(MIN, MAX, cursor, &mut segments);
        assert_eq!(segments.len(), 3);
        for (axis, s) in segments.iter().enumerate() {
            assert_eq!((s.a[axis], s.b[axis]), (MIN[axis], MAX[axis]));
            for other in (0..3).filter(|&o| o != axis) {
                assert_eq!((s.a[other], s.b[other]), (cursor[other], cursor[other]));
            }
        }
    }

    #[test]
    fn ui_07_line_quads_follow_the_camera_projection() {
        let mut camera = OrbitCamera::default();
        camera.set_preset(ViewPreset::Front);
        camera.frame(MIN.to_array(), MAX.to_array(), 800.0 / 600.0);
        let (a, b) = (Vec3::new(-0.1, 0.0, 0.2), Vec3::new(0.15, 0.0, 0.7));
        let segment = Segment {
            a,
            b,
            color: [1.0; 4],
            weight: 1.0,
        };
        let mut vertices = Vec::new();
        build_vertices(
            &[segment],
            &camera.basis(),
            camera.tan_half_fov(),
            (800, 600),
            &mut vertices,
        );
        assert_eq!(vertices.len(), VERTICES_PER_SEGMENT);

        let to_pixel = |v: &LineVertex| {
            Vec2::new((v.position[0] + 1.0) * 400.0, (1.0 - v.position[1]) * 300.0)
        };
        // 사각형의 가운데가 선분의 가운데이고, 폭은 두께에 부드럽게 할 자리를 더한 값이다
        let pa = Vec2::from_array(camera.project(a.to_array(), 800.0, 600.0).unwrap());
        let pb = Vec2::from_array(camera.project(b.to_array(), 800.0, 600.0).unwrap());
        let start = 0.5 * (to_pixel(&vertices[0]) + to_pixel(&vertices[1]));
        let end = 0.5 * (to_pixel(&vertices[2]) + to_pixel(&vertices[5]));
        let along = (pb - pa).normalize();
        assert!((start - (pa - 0.5 * along)).length() < 0.01);
        assert!((end - (pb + 0.5 * along)).length() < 0.01);
        let half = 0.5 * (600.0f32 / 540.0);
        let across = (to_pixel(&vertices[1]) - to_pixel(&vertices[0])).length();
        assert!((across - 2.0 * (half + 1.0)).abs() < 0.01);
        assert!(vertices.iter().all(|v| (v.edge[1] - half).abs() < 1.0e-6));
    }

    #[test]
    fn ui_07_lines_behind_the_camera_are_clipped_or_dropped() {
        let mut camera = OrbitCamera::default();
        camera.set_preset(ViewPreset::Front);
        camera.frame(MIN.to_array(), MAX.to_array(), 1.0);
        let basis = camera.basis();
        let behind = basis.eye - basis.forward * 0.5;
        let ahead = basis.eye + basis.forward * 0.5 + basis.right * 0.01;
        let segment = |a, b| Segment {
            a,
            b,
            color: [1.0; 4],
            weight: 1.0,
        };
        let mut vertices = Vec::new();
        let build = |segments: &[Segment], out: &mut Vec<LineVertex>| {
            build_vertices(segments, &basis, camera.tan_half_fov(), (400, 400), out);
        };

        // 통째로 뒤에 있으면 그리지 않는다
        build(&[segment(behind, behind + basis.right)], &mut vertices);
        assert!(vertices.is_empty());
        // 걸쳐 있으면 앞부분만 그린다. 좌표가 모두 유한하다
        build(&[segment(behind, ahead)], &mut vertices);
        assert_eq!(vertices.len(), VERTICES_PER_SEGMENT);
        assert!(
            vertices
                .iter()
                .all(|v| v.position.iter().all(|c| c.is_finite()))
        );
        // 너무 많으면 앞의 것만 그린다
        vertices.clear();
        let many = vec![segment(ahead, ahead + basis.right * 0.1); MAX_SEGMENTS + 5];
        build(&many, &mut vertices);
        assert_eq!(vertices.len(), MAX_SEGMENTS * VERTICES_PER_SEGMENT);
    }
}
