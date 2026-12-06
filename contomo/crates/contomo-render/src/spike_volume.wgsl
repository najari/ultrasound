// 볼륨 표시(설계 문서 8.2절). 화면을 덮는 삼각형 하나를 그리고, 프래그먼트 셰이더가
// 시선을 따라 볼륨을 읽는다. 이 파일 앞에 `sample_volume` 함수의 정의가 붙는다.
// 선형 필터링이 되는 장치와 안 되는 장치에서 그 함수만 다르다.

struct View {
    // 클립 좌표를 볼륨 좌표[m]로 바꾸는 행렬
    inv_view_proj: mat4x4<f32>,
    box_min: vec4<f32>,
    box_max: vec4<f32>,
    // xyz = 복셀 수, w = 시선 위 표본 간격[m]
    dims: vec4<f32>,
    // x = 표시 방식(0 최대 강도 투영, 1 X–Z 단면), y = 값에 곱하는 배율,
    // z = 단면의 Y 위치(0–1), w = 쓰지 않음
    settings: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var colormap: texture_2d<f32>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    // 화면보다 큰 삼각형 하나: (-1, -1), (3, -1), (-1, 3)
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.position = vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(corner.x, 1.0 - corner.y);
    return out;
}

fn color_of(value: f32) -> vec4<f32> {
    let level = clamp(value * view.settings.y, 0.0, 1.0);
    return textureLoad(colormap, vec2<u32>(u32(level * 255.0 + 0.5), 0u), 0);
}

fn unproject(ndc: vec3<f32>) -> vec3<f32> {
    let p = view.inv_view_proj * vec4<f32>(ndc, 1.0);
    return p.xyz / p.w;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let size = view.box_max.xyz - view.box_min.xyz;

    if (view.settings.x > 0.5) {
        // X–Z 단면: 가로가 X, 세로가 깊이
        let uvw = vec3<f32>(in.uv.x, view.settings.z, in.uv.y);
        return color_of(sample_volume(uvw));
    }

    let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
    let near = unproject(vec3<f32>(ndc, 0.0));
    let far = unproject(vec3<f32>(ndc, 1.0));
    let dir = normalize(far - near);

    // 시선과 상자의 교차 구간
    let inv_dir = 1.0 / dir;
    let ta = (view.box_min.xyz - near) * inv_dir;
    let tb = (view.box_max.xyz - near) * inv_dir;
    let t_lo = min(ta, tb);
    let t_hi = max(ta, tb);
    let t_enter = max(max(t_lo.x, t_lo.y), max(t_lo.z, 0.0));
    let t_exit = min(min(t_hi.x, t_hi.y), t_hi.z);
    if (t_exit <= t_enter) {
        return vec4<f32>(0.07, 0.08, 0.10, 1.0);
    }

    let step = view.dims.w;
    let count = min(u32((t_exit - t_enter) / step) + 1u, 1024u);
    var peak = 0.0;
    for (var i = 0u; i < count; i = i + 1u) {
        let p = near + dir * (t_enter + (f32(i) + 0.5) * step);
        peak = max(peak, sample_volume((p - view.box_min.xyz) / size));
    }
    return color_of(peak);
}
