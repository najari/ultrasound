// 3D 뷰(요구사항 UI-07, 설계 문서 8.2절). 화면을 덮는 삼각형 하나를 그리고, 프래그먼트
// 셰이더가 시선을 따라 볼륨을 읽는다. 이 파일 앞에 `sample_volume` 함수의 정의가 붙는다.
// 선형 필터링이 되는 장치와 안 되는 장치에서 그 함수만 다르다.
//
// 표시 방식마다 프래그먼트 진입점이 따로 있다: fs_mip, fs_iso, fs_composite.
// 겹쳐 그리는 선은 vs_line, fs_line이 그린다.

struct View {
    // 카메라의 위치[m]
    eye: vec4<f32>,
    // 카메라의 오른쪽과 위. 시야각 절반의 탄젠트(오른쪽은 가로세로비도)를 곱해 둔다
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    // 볼륨 전체의 상자[m]. 텍스처 좌표의 기준이다
    box_min: vec4<f32>,
    box_max: vec4<f32>,
    // 절단면으로 자르고 남은 상자[m]. 시선은 이 안에서만 읽는다
    clip_min: vec4<f32>,
    clip_max: vec4<f32>,
    // xyz = 복셀 수, w = 시선 위 표본 간격[m]
    dims: vec4<f32>,
    // 표시 수준 = clamp(x · log2(값) + y, 0, 1). z = 등가면의 값, w = 누적 표시의 불투명도
    level: vec4<f32>,
    // x = 절단면의 축(0, 1, 2. 없으면 −1), y = 단면으로 들어가는 시선의 방향(+1 또는 −1),
    // z = 복셀 크기[m]
    cut: vec4<f32>,
    background: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var colormap: texture_2d<f32>;

// 시선 하나가 읽는 표본 수의 상한. 넘으면 간격을 늘린다
const MAX_STEPS: f32 = 4096.0;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    // 클립 좌표. x는 오른쪽, y는 위가 양수다
    @location(0) ndc: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    // 화면보다 큰 삼각형 하나: (-1, -1), (3, -1), (-1, 3)
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.ndc = corner * 2.0 - 1.0;
    out.position = vec4<f32>(out.ndc, 0.0, 1.0);
    return out;
}

fn level_of(value: f32) -> f32 {
    return clamp(view.level.x * log2(max(value, 1.0e-30)) + view.level.y, 0.0, 1.0);
}

fn color_at(level: f32) -> vec3<f32> {
    return textureLoad(colormap, vec2<u32>(u32(level * 255.0 + 0.5), 0u), 0).rgb;
}

fn uvw_of(p: vec3<f32>) -> vec3<f32> {
    return (p - view.box_min.xyz) / (view.box_max.xyz - view.box_min.xyz);
}

struct March {
    origin: vec3<f32>,
    dir: vec3<f32>,
    t_enter: f32,
    t_exit: f32,
    // 0 = 볼륨을 지나지 않는다, 1 = 볼륨을 지난다, 2 = 절단면으로 들어간다
    kind: u32,
    // 표본 수와 간격[m]
    count: u32,
    dt: f32,
}

fn begin(ndc: vec2<f32>) -> March {
    var m: March;
    m.origin = view.eye.xyz;
    let d = normalize(view.forward.xyz + ndc.x * view.right.xyz + ndc.y * view.up.xyz);
    // 0으로 나누지 않도록 아주 작은 성분은 0에서 밀어낸다
    let tiny = vec3<f32>(1.0e-7);
    m.dir = select(d, select(tiny, -tiny, d < vec3<f32>(0.0)), abs(d) < tiny);

    // 시선과 남은 상자의 교차 구간
    let inv_dir = 1.0 / m.dir;
    let ta = (view.clip_min.xyz - m.origin) * inv_dir;
    let tb = (view.clip_max.xyz - m.origin) * inv_dir;
    let t_lo = min(ta, tb);
    let t_hi = max(ta, tb);
    m.t_enter = max(max(t_lo.x, t_lo.y), max(t_lo.z, 0.0));
    m.t_exit = min(min(t_hi.x, t_hi.y), t_hi.z);
    m.kind = 0u;
    m.count = 0u;
    m.dt = view.dims.w;
    if (m.t_exit <= m.t_enter) {
        return m;
    }
    m.kind = 1u;

    // 카메라가 잘라 낸 쪽에 있고 시선이 절단면을 지나 상자로 들어가면 단면이 보인다
    let axis = i32(view.cut.x);
    if (axis >= 0) {
        let t_cut = t_lo[axis];
        if (t_cut > 0.0 && t_cut >= m.t_enter && m.dir[axis] * view.cut.y > 0.0) {
            m.kind = 2u;
            return m;
        }
    }

    // 구간을 같은 간격으로 나눈다. 간격은 복셀 크기의 절반을 넘지 않는다
    let length = m.t_exit - m.t_enter;
    let count = clamp(ceil(length / view.dims.w), 1.0, MAX_STEPS);
    m.count = u32(count);
    m.dt = length / count;
    return m;
}

// 절단면에 보이는 단면의 색
fn section_color(m: March) -> vec4<f32> {
    let value = sample_volume(uvw_of(m.origin + m.dir * m.t_enter));
    return vec4<f32>(color_at(level_of(value)), 1.0);
}

// 최대 강도 투영
@fragment
fn fs_mip(in: VertexOut) -> @location(0) vec4<f32> {
    let m = begin(in.ndc);
    if (m.kind == 0u) {
        return view.background;
    }
    if (m.kind == 2u) {
        return section_color(m);
    }
    let start = uvw_of(m.origin + m.dir * (m.t_enter + 0.5 * m.dt));
    let delta = m.dir * m.dt / (view.box_max.xyz - view.box_min.xyz);
    var peak = 0.0;
    for (var i = 0u; i < m.count; i = i + 1u) {
        peak = max(peak, sample_volume(start + f32(i) * delta));
    }
    return vec4<f32>(color_at(level_of(peak)), 1.0);
}

// 등가면
@fragment
fn fs_iso(in: VertexOut) -> @location(0) vec4<f32> {
    let m = begin(in.ndc);
    if (m.kind == 0u) {
        return view.background;
    }
    if (m.kind == 2u) {
        return section_color(m);
    }
    let iso = view.level.z;
    let size = view.box_max.xyz - view.box_min.xyz;
    let start = uvw_of(m.origin + m.dir * m.t_enter);
    // 텍스처 좌표로 본 시선: 거리 t만큼 가면 start + t · along
    let along = m.dir / size;

    // 문턱을 처음 넘는 표본을 찾는다
    var t_below = 0.0;
    var t_hit = -1.0;
    for (var i = 0u; i < m.count; i = i + 1u) {
        let t = (f32(i) + 0.5) * m.dt;
        if (sample_volume(start + t * along) >= iso) {
            t_hit = t;
            break;
        }
        t_below = t;
    }
    if (t_hit < 0.0) {
        return view.background;
    }

    // 넘기 전 표본과 넘은 표본 사이를 이분법으로 좁힌다
    for (var k = 0; k < 5; k = k + 1) {
        let mid = 0.5 * (t_below + t_hit);
        if (sample_volume(start + mid * along) >= iso) {
            t_hit = mid;
        } else {
            t_below = mid;
        }
    }
    let surface = start + t_hit * along;

    // 값의 기울기가 면의 법선이다. 이웃 복셀과의 차이로 구한다
    let e = 1.0 / view.dims.xyz;
    let gradient = vec3<f32>(
        sample_volume(surface + vec3<f32>(e.x, 0.0, 0.0))
            - sample_volume(surface - vec3<f32>(e.x, 0.0, 0.0)),
        sample_volume(surface + vec3<f32>(0.0, e.y, 0.0))
            - sample_volume(surface - vec3<f32>(0.0, e.y, 0.0)),
        sample_volume(surface + vec3<f32>(0.0, 0.0, e.z))
            - sample_volume(surface - vec3<f32>(0.0, 0.0, e.z)),
    );
    // 빛은 카메라에서 나온다. 면이 시선을 마주 볼수록 밝다
    var facing = 1.0;
    let steepness = dot(gradient, gradient);
    if (steepness > 1.0e-12 * iso * iso) {
        facing = abs(dot(gradient * inverseSqrt(steepness), m.dir));
    }

    // 면 바로 안쪽 네 복셀에서 가장 큰 값으로 색을 정한다. 센 반사체일수록 색이 밝다
    var peak = iso;
    for (var k = 1u; k <= 8u; k = k + 1u) {
        let t = t_hit + f32(k) * m.dt;
        if (t > m.t_exit - m.t_enter) {
            break;
        }
        peak = max(peak, sample_volume(start + t * along));
    }
    let lit = 0.3 + 0.7 * facing;
    return vec4<f32>(color_at(level_of(peak)) * lit, 1.0);
}

// 앞에서 뒤로 쌓는 누적 표시
@fragment
fn fs_composite(in: VertexOut) -> @location(0) vec4<f32> {
    let m = begin(in.ndc);
    if (m.kind == 0u) {
        return view.background;
    }
    if (m.kind == 2u) {
        return section_color(m);
    }
    let start = uvw_of(m.origin + m.dir * (m.t_enter + 0.5 * m.dt));
    let delta = m.dir * m.dt / (view.box_max.xyz - view.box_min.xyz);
    // 불투명도는 복셀 하나를 지날 때의 값이다. 표본 간격에 맞게 고친다
    let step_voxels = m.dt / view.cut.z;
    var color = vec3<f32>(0.0);
    var alpha = 0.0;
    for (var i = 0u; i < m.count; i = i + 1u) {
        let level = level_of(sample_volume(start + f32(i) * delta));
        if (level > 0.0) {
            let per_voxel = min(view.level.w * level * level, 0.999);
            let a = 1.0 - pow(1.0 - per_voxel, step_voxels);
            color = color + (1.0 - alpha) * a * color_at(level);
            alpha = alpha + (1.0 - alpha) * a;
            if (alpha > 0.99) {
                break;
            }
        }
    }
    return vec4<f32>(color + (1.0 - alpha) * view.background.rgb, 1.0);
}

struct LineIn {
    @location(0) position: vec2<f32>,
    @location(1) edge: vec2<f32>,
    @location(2) color: vec4<f32>,
}

struct LineOut {
    @builtin(position) position: vec4<f32>,
    // x = 선의 가운데에서 잰 거리[화소], y = 선 두께의 절반[화소]
    @location(0) edge: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vs_line(in: LineIn) -> LineOut {
    var out: LineOut;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.edge = in.edge;
    out.color = in.color;
    return out;
}

@fragment
fn fs_line(in: LineOut) -> @location(0) vec4<f32> {
    // 가장자리 한 화소에 걸쳐 흐려진다
    let cover = clamp(in.edge.y + 0.5 - abs(in.edge.x), 0.0, 1.0);
    return vec4<f32>(in.color.rgb, in.color.a * cover);
}
