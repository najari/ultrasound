// 지연 합산 재구성(PRC-03, 설계 문서 6.2절). 복셀마다 모든 송수신 쌍의 해석 신호를
// 지연 시각에서 읽어 더하고 크기를 쓴다. CPU 기준 구현(contomo-dsp의 reconstruct_cpu)과
// 같은 식이어야 한다.

struct Params {
    // x, y, z = 격자 크기(복셀 수), w = 송수신 쌍의 수
    grid: vec4<u32>,
    // xyz = 복셀 (0, 0, 0) 중심의 좌표[m], w = 복셀 한 변[m]
    origin: vec4<f32>,
    // x = 1 / 음속[s/m], y = 영점 시간[s], z = 표본화 주파수[Hz], w = 쌍마다의 표본 수
    wave: vec4<f32>,
    // x = 이번 제출이 계산을 시작하는 깊이 방향 색인
    slab: vec4<u32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> elements: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> pairs: array<vec2<u32>>;
// 가로가 표본, 세로가 쌍. r = 실수부, g = 허수부
@group(0) @binding(3) var signals: texture_2d<f32>;
@group(0) @binding(4) var volume: texture_storage_3d<r32float, write>;

@compute @workgroup_size(8, 8, 4)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let voxel = gid + vec3<u32>(0u, 0u, params.slab.x);
    if (any(voxel >= params.grid.xyz)) {
        return;
    }
    let r = params.origin.xyz + vec3<f32>(voxel) * params.origin.w;
    let last = params.wave.w - 1.0;
    var acc = vec2<f32>(0.0, 0.0);

    for (var p = 0u; p < params.grid.w; p = p + 1u) {
        let pair = pairs[p];
        let de = r - elements[pair.x].xyz;
        let dq = r - elements[pair.y].xyz;
        let le = length(de);
        let lq = length(dq);
        let s = (params.wave.y + (le + lq) * params.wave.x) * params.wave.z;
        if (s >= 0.0 && s < last) {
            let i = u32(s);
            let f = s - f32(i);
            let a = textureLoad(signals, vec2<u32>(i, p), 0).xy;
            let b = textureLoad(signals, vec2<u32>(i + 1u, p), 0).xy;
            // 소자 지향성 가중: 측정면 법선과 이루는 각의 코사인
            let w = (de.z / max(le, 1.0e-6)) * (dq.z / max(lq, 1.0e-6));
            acc = acc + w * mix(a, b, f);
        }
    }

    textureStore(volume, voxel, vec4<f32>(length(acc), 0.0, 0.0, 1.0));
}
