//! 0단계 기술 확인용 코드(PRD 8.1절).
//!
//! 확인하려는 것은 세 가지다.
//!
//! - wgpu 30의 컴퓨트 셰이더로 `R32Float` 3D 텍스처에 쓸 수 있는가
//! - 64만 복셀, 496쌍의 지연 합산이 내장 GPU에서 얼마나 걸리는가
//! - eframe이 만든 장치를 다른 스레드에서 같이 쓸 수 있는가
//!
//! 제품 코드가 아니다. 단위 자료형(`contomo-core`)이 생기기 전이어서 물리량을
//! 접미사를 붙인 `f32`로 다룬다. 2단계에서 PRC-03을 구현할 때 이 모듈은 지운다.

use std::f32::consts::TAU;

use wgpu::util::DeviceExt as _;

/// 볼륨 텍스처의 형식. 설계 문서 6.3절의 출력 형식이다.
pub const VOLUME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

/// 해석 신호 텍스처의 형식. r이 실수부, g가 허수부다.
pub const SIGNAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;

/// 컴퓨트 셰이더의 워크그룹 크기. 셰이더의 `@workgroup_size`와 같아야 한다.
const WORKGROUP: [u32; 3] = [8, 8, 4];

/// 재구성 격자. X가 배열의 긴 방향, Y가 짧은 방향, Z가 깊이다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub nx: u32,
    pub ny: u32,
    pub nz: u32,
    /// 복셀 한 변의 길이
    pub voxel_m: f32,
    /// 복셀 (0, 0, 0) 중심의 좌표
    pub origin_m: [f32; 3],
}

impl Grid {
    /// 설계 문서 6.3절의 기본 격자. 400 × 200 × 1,000 mm 영역에 5 mm 복셀, 64만 개.
    pub fn default_640k() -> Self {
        let voxel_m = 0.005;
        let (nx, ny, nz) = (80, 40, 200);
        Self {
            nx,
            ny,
            nz,
            voxel_m,
            origin_m: [
                -0.5 * (nx as f32 - 1.0) * voxel_m,
                -0.5 * (ny as f32 - 1.0) * voxel_m,
                0.5 * voxel_m,
            ],
        }
    }

    pub fn voxel_count(&self) -> u64 {
        u64::from(self.nx) * u64::from(self.ny) * u64::from(self.nz)
    }

    /// 복셀 중심의 좌표
    pub fn position_m(&self, ix: u32, iy: u32, iz: u32) -> [f32; 3] {
        [
            self.origin_m[0] + ix as f32 * self.voxel_m,
            self.origin_m[1] + iy as f32 * self.voxel_m,
            self.origin_m[2] + iz as f32 * self.voxel_m,
        ]
    }

    /// 좌표에 가장 가까운 복셀의 색인. 격자 밖이면 가장자리로 자른다.
    pub fn nearest_index(&self, p_m: [f32; 3]) -> [u32; 3] {
        let pick = |p: f32, o: f32, n: u32| -> u32 {
            let i = ((p - o) / self.voxel_m).round();
            i.clamp(0.0, n as f32 - 1.0) as u32
        };
        [
            pick(p_m[0], self.origin_m[0], self.nx),
            pick(p_m[1], self.origin_m[1], self.ny),
            pick(p_m[2], self.origin_m[2], self.nz),
        ]
    }

    /// 볼륨이 차지하는 상자의 두 꼭짓점(복셀의 바깥 면 기준)
    pub fn bounds_m(&self) -> ([f32; 3], [f32; 3]) {
        let h = 0.5 * self.voxel_m;
        let min = [
            self.origin_m[0] - h,
            self.origin_m[1] - h,
            self.origin_m[2] - h,
        ];
        let max = [
            min[0] + self.nx as f32 * self.voxel_m,
            min[1] + self.ny as f32 * self.voxel_m,
            min[2] + self.nz as f32 * self.voxel_m,
        ];
        (min, max)
    }

    fn extent(&self) -> wgpu::Extent3d {
        wgpu::Extent3d {
            width: self.nx,
            height: self.ny,
            depth_or_array_layers: self.nz,
        }
    }
}

/// 수집과 전파 조건
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaveParams {
    /// 횡파 속도
    pub cs_m_per_s: f32,
    /// 영점 시간
    pub t0_s: f32,
    /// 표본화 주파수
    pub fs_hz: f32,
    /// 탐촉자 중심 주파수
    pub f0_hz: f32,
}

impl Default for WaveParams {
    fn default() -> Self {
        Self {
            cs_m_per_s: 2700.0,
            t0_s: 0.0,
            fs_hz: 1.0e6,
            f0_hz: 50.0e3,
        }
    }
}

/// 소자 좌표와 송수신 쌍
#[derive(Clone, Debug, PartialEq)]
pub struct ArrayLayout {
    pub elements_m: Vec<[f32; 3]>,
    pub pairs: Vec<[u32; 2]>,
}

impl ArrayLayout {
    /// 4 × 8 행렬 어레이. 서로 다른 두 소자의 조합 496쌍을 쓴다.
    ///
    /// 소자 간격 30 mm는 이 확인용 코드가 정한 값이다. 실제 장치의 값이 아니다.
    pub fn matrix_4x8() -> Self {
        let pitch_m = 0.030;
        let (cols, rows) = (8u32, 4u32);
        let mut elements_m = Vec::with_capacity((cols * rows) as usize);
        for row in 0..rows {
            for col in 0..cols {
                elements_m.push([
                    (col as f32 - 0.5 * (cols as f32 - 1.0)) * pitch_m,
                    (row as f32 - 0.5 * (rows as f32 - 1.0)) * pitch_m,
                    0.0,
                ]);
            }
        }
        let n = cols * rows;
        let mut pairs = Vec::with_capacity((n * (n - 1) / 2) as usize);
        for e in 0..n {
            for q in (e + 1)..n {
                pairs.push([e, q]);
            }
        }
        Self { elements_m, pairs }
    }
}

/// 한 번 수집한 해석 신호. `iq[pair * n_samples + sample]`이 (실수부, 허수부)다.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub n_pairs: u32,
    pub n_samples: u32,
    pub iq: Vec<[f32; 2]>,
}

/// 가상 시편. 점 반사체와 평평한 저면으로 이루어진다.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub reflectors_m: Vec<[f32; 3]>,
    /// 저면의 깊이. `None`이면 저면이 없다.
    pub backwall_depth_m: Option<f32>,
    /// 잡음의 크기. 깊이 0.3 m 점 반사체의 진폭을 1로 본 값이다.
    pub noise: f32,
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// 가상 시편에서 해석 신호를 합성한다.
///
/// 반사파는 도달 시각에 중심을 둔 가우스 포락선의 톤버스트다. 저면 반사는
/// 거울상 소자에서 오는 것으로 계산한다.
pub fn synth_frame(
    layout: &ArrayLayout,
    wave: &WaveParams,
    scene: &Scene,
    n_samples: u32,
) -> Frame {
    let n_pairs = layout.pairs.len() as u32;
    let mut iq = vec![[0.0f32; 2]; (n_pairs * n_samples) as usize];

    // 포락선의 표준편차는 한 주기
    let sigma_s = 1.0 / wave.f0_hz;
    let half_window = (4.0 * sigma_s * wave.fs_hz).ceil() as i64;
    // 깊이 0.3 m에서 진폭이 1이 되도록 맞춘다
    let ref_spread = 0.3 * 0.3;

    let add_echo = |row: &mut [[f32; 2]], arrival_s: f32, amplitude: f32| {
        let center = (arrival_s * wave.fs_hz).round() as i64;
        let lo = (center - half_window).max(0);
        let hi = (center + half_window).min(i64::from(n_samples) - 1);
        for k in lo..=hi {
            let dt = k as f32 / wave.fs_hz - arrival_s;
            let env = amplitude * (-0.5 * (dt / sigma_s).powi(2)).exp();
            let phase = TAU * wave.f0_hz * dt;
            let cell = &mut row[k as usize];
            cell[0] += env * phase.cos();
            cell[1] += env * phase.sin();
        }
    };

    for (p, pair) in layout.pairs.iter().enumerate() {
        let re = layout.elements_m[pair[0] as usize];
        let rq = layout.elements_m[pair[1] as usize];
        let start = p * n_samples as usize;
        let row = &mut iq[start..start + n_samples as usize];

        for &target in &scene.reflectors_m {
            let (le, lq) = (distance(target, re), distance(target, rq));
            let arrival = wave.t0_s + (le + lq) / wave.cs_m_per_s;
            add_echo(row, arrival, ref_spread / (le * lq).max(1.0e-6));
        }
        if let Some(depth) = scene.backwall_depth_m {
            let mirror = [rq[0], rq[1], 2.0 * depth];
            let path = distance(re, mirror);
            let arrival = wave.t0_s + path / wave.cs_m_per_s;
            add_echo(row, arrival, 0.6 / path.max(1.0e-6));
        }
    }

    if scene.noise > 0.0 {
        // 실행할 때마다 같은 값이 나오는 선형 합동 난수
        let mut state: u32 = 0x1234_5678;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        for cell in &mut iq {
            cell[0] += scene.noise * next();
            cell[1] += scene.noise * next();
        }
    }

    Frame {
        n_pairs,
        n_samples,
        iq,
    }
}

/// 복셀 하나의 영상값을 CPU로 계산한다. 셰이더와 같은 식이며 GPU 결과의 대조용이다.
pub fn cpu_das_voxel(
    layout: &ArrayLayout,
    wave: &WaveParams,
    frame: &Frame,
    position_m: [f32; 3],
) -> f32 {
    let last = frame.n_samples as f32 - 1.0;
    let inv_cs = 1.0 / wave.cs_m_per_s;
    let mut acc = [0.0f32; 2];
    for (p, pair) in layout.pairs.iter().enumerate() {
        let re = layout.elements_m[pair[0] as usize];
        let rq = layout.elements_m[pair[1] as usize];
        let (le, lq) = (distance(position_m, re), distance(position_m, rq));
        let s = (wave.t0_s + (le + lq) * inv_cs) * wave.fs_hz;
        if s >= 0.0 && s < last {
            let i = s as usize;
            let f = s - i as f32;
            let row = p * frame.n_samples as usize;
            let (a, b) = (frame.iq[row + i], frame.iq[row + i + 1]);
            let w = ((position_m[2] - re[2]) / le.max(1.0e-6))
                * ((position_m[2] - rq[2]) / lq.max(1.0e-6));
            acc[0] += w * (a[0] + (b[0] - a[0]) * f);
            acc[1] += w * (a[1] + (b[1] - a[1]) * f);
        }
    }
    (acc[0] * acc[0] + acc[1] * acc[1]).sqrt()
}

/// 이 코드가 있으면 쓰는 선택 기능. 장치가 지원하는 것만 돌려준다.
///
/// `FLOAT32_FILTERABLE`이 있으면 `R32Float` 볼륨을 선형 필터링으로 읽을 수 있다.
/// 없으면 렌더러가 셰이더에서 직접 보간한다.
pub fn optional_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    adapter.features() & wgpu::Features::FLOAT32_FILTERABLE
}

/// 창 없이 쓸 어댑터, 장치, 큐를 만든다. 벤치마크와 시험에서 쓴다.
///
/// 백엔드는 환경 변수 `WGPU_BACKEND`로 고를 수 있다.
pub async fn request_headless() -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), String> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::from_env()
                .unwrap_or(wgpu::PowerPreference::HighPerformance),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("어댑터를 찾지 못했다: {e}"))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("contomo spike device"),
            required_features: optional_features(&adapter),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("장치를 만들지 못했다: {e}"))?;
    Ok((adapter, device, queue))
}

/// 재구성 결과를 담을 3D 텍스처를 만든다.
pub fn create_volume_texture(device: &wgpu::Device, grid: &Grid) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("contomo volume"),
        size: grid.extent(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: VOLUME_FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// CPU에 있는 볼륨을 텍스처로 올린다. 순서는 [`read_volume`]이 돌려주는 것과 같다.
///
/// 재구성하는 장치와 화면을 그리는 장치가 다를 때 볼륨을 넘기는 데 쓴다.
pub fn write_volume(
    queue: &wgpu::Queue,
    volume: &wgpu::Texture,
    grid: &Grid,
    data: &[f32],
) -> Result<(), String> {
    if data.len() as u64 != grid.voxel_count() {
        return Err(format!(
            "볼륨 크기가 다르다: {} (기대값 {})",
            data.len(),
            grid.voxel_count()
        ));
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: volume,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(grid.nx * 4),
            rows_per_image: Some(grid.ny),
        },
        grid.extent(),
    );
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ParamsRaw {
    grid: [u32; 4],
    origin: [f32; 4],
    wave: [f32; 4],
    slab: [u32; 4],
}

/// 지연 합산 컴퓨트 파이프라인
pub struct DasPipeline {
    pipeline: wgpu::ComputePipeline,
    bind_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    elements: wgpu::Buffer,
    pairs: wgpu::Buffer,
    signals: wgpu::Texture,
    signals_view: wgpu::TextureView,
    n_pairs: u32,
    n_samples: u32,
}

impl DasPipeline {
    pub fn new(device: &wgpu::Device, layout: &ArrayLayout, n_samples: u32) -> Self {
        let n_pairs = layout.pairs.len() as u32;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("contomo das"),
            source: wgpu::ShaderSource::Wgsl(include_str!("spike_das.wgsl").into()),
        });

        let buffer_entry = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("contomo das"),
            entries: &[
                buffer_entry(0, wgpu::BufferBindingType::Uniform),
                buffer_entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
                buffer_entry(2, wgpu::BufferBindingType::Storage { read_only: true }),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: VOLUME_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D3,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("contomo das"),
            bind_group_layouts: &[Some(&bind_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("contomo das"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });

        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("contomo das params"),
            size: size_of::<ParamsRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let elements_raw: Vec<[f32; 4]> = layout
            .elements_m
            .iter()
            .map(|e| [e[0], e[1], e[2], 0.0])
            .collect();
        let elements = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("contomo das elements"),
            contents: bytemuck::cast_slice(&elements_raw),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let pairs = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("contomo das pairs"),
            contents: bytemuck::cast_slice(&layout.pairs),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let signals = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("contomo das signals"),
            size: wgpu::Extent3d {
                width: n_samples,
                height: n_pairs,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SIGNAL_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let signals_view = signals.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            pipeline,
            bind_layout,
            params,
            elements,
            pairs,
            signals,
            signals_view,
            n_pairs,
            n_samples,
        }
    }

    /// 한 번 수집한 해석 신호를 GPU로 올린다.
    pub fn upload_frame(&self, queue: &wgpu::Queue, frame: &Frame) -> Result<(), String> {
        if frame.n_pairs != self.n_pairs || frame.n_samples != self.n_samples {
            return Err(format!(
                "프레임 크기가 다르다: {} × {} (기대값 {} × {})",
                frame.n_pairs, frame.n_samples, self.n_pairs, self.n_samples
            ));
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.signals,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&frame.iq),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.n_samples * 8),
                rows_per_image: Some(self.n_pairs),
            },
            wgpu::Extent3d {
                width: self.n_samples,
                height: self.n_pairs,
                depth_or_array_layers: 1,
            },
        );
        Ok(())
    }

    /// 재구성 결과를 쓸 볼륨을 묶는다. 볼륨마다 한 번만 만들면 된다.
    pub fn bind_target(
        &self,
        device: &wgpu::Device,
        volume: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("contomo das"),
            layout: &self.bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.elements.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.pairs.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.signals_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(volume),
                },
            ],
        })
    }

    /// 볼륨 전체의 재구성을 한 번에 제출한다. 끝나기를 기다리지 않는다.
    pub fn reconstruct(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: &Grid,
        wave: &WaveParams,
        target: &wgpu::BindGroup,
    ) -> wgpu::SubmissionIndex {
        self.reconstruct_slab(device, queue, grid, wave, target, 0, grid.nz)
    }

    /// 깊이 방향 `z_start`부터 `z_count`장만 재구성하도록 제출한다. 끝나기를 기다리지 않는다.
    ///
    /// 계산은 워크그룹 두께(4장) 단위로 올림해서 한다.
    #[expect(clippy::too_many_arguments)]
    pub fn reconstruct_slab(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: &Grid,
        wave: &WaveParams,
        target: &wgpu::BindGroup,
        z_start: u32,
        z_count: u32,
    ) -> wgpu::SubmissionIndex {
        let raw = ParamsRaw {
            grid: [grid.nx, grid.ny, grid.nz, self.n_pairs],
            origin: [
                grid.origin_m[0],
                grid.origin_m[1],
                grid.origin_m[2],
                grid.voxel_m,
            ],
            wave: [
                1.0 / wave.cs_m_per_s,
                wave.t0_s,
                wave.fs_hz,
                self.n_samples as f32,
            ],
            slab: [z_start, 0, 0, 0],
        };
        // 큐에 쓴 값은 다음 제출보다 먼저 적용된다
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&raw));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("contomo das"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("contomo das"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, target, &[]);
            pass.dispatch_workgroups(
                grid.nx.div_ceil(WORKGROUP[0]),
                grid.ny.div_ceil(WORKGROUP[1]),
                z_count.div_ceil(WORKGROUP[2]),
            );
        }
        queue.submit([encoder.finish()])
    }

    /// 볼륨을 깊이 방향으로 `slabs`조각 내어 조각마다 제출하고 끝나기를 기다린다.
    ///
    /// 긴 컴퓨트 작업 하나가 GPU를 붙잡으면 그동안 화면 프레임이 밀린다. 조각 사이에는
    /// 화면이 제출한 작업이 끼어들 수 있다.
    pub fn reconstruct_in_slabs(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: &Grid,
        wave: &WaveParams,
        target: &wgpu::BindGroup,
        slabs: u32,
    ) -> Result<(), String> {
        let per_slab = grid
            .nz
            .div_ceil(slabs.max(1))
            .next_multiple_of(WORKGROUP[2]);
        let mut z = 0;
        while z < grid.nz {
            let submission = self.reconstruct_slab(device, queue, grid, wave, target, z, per_slab);
            wait_for(device, submission)?;
            z += per_slab;
        }
        Ok(())
    }
}
/// 제출한 작업이 GPU에서 끝날 때까지 기다린다.
pub fn wait_for(device: &wgpu::Device, submission: wgpu::SubmissionIndex) -> Result<(), String> {
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })
        .map(|_| ())
        .map_err(|e| format!("GPU 작업을 기다리다 실패했다: {e}"))
}

/// 볼륨 텍스처를 CPU로 읽어 온다. 순서는 `[(iz * ny + iy) * nx + ix]`다.
///
/// 확인과 시험에서만 쓴다. 제품의 표시 경로는 볼륨을 CPU로 되읽지 않는다.
pub fn read_volume(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    volume: &wgpu::Texture,
    grid: &Grid,
) -> Result<Vec<f32>, String> {
    let row_bytes = grid.nx * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = row_bytes.div_ceil(align) * align;
    let size = u64::from(padded) * u64::from(grid.ny) * u64::from(grid.nz);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("contomo volume readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("contomo volume readback"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: volume,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(grid.ny),
            },
        },
        grid.extent(),
    );
    let submission = queue.submit([encoder.finish()]);

    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            // 받는 쪽이 사라졌으면 결과를 쓸 곳이 없으므로 버린다
            let _ = tx.send(result);
        });
    wait_for(device, submission)?;
    rx.recv()
        .map_err(|e| format!("되읽기 결과를 받지 못했다: {e}"))?
        .map_err(|e| format!("버퍼를 읽지 못했다: {e}"))?;

    let mapped = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|e| format!("버퍼를 읽지 못했다: {e}"))?;
    let mut out = Vec::with_capacity(grid.voxel_count() as usize);
    for row in mapped.chunks_exact(padded as usize) {
        let (texels, _) = row[..row_bytes as usize].as_chunks::<4>();
        out.extend(texels.iter().map(|texel| f32::from_le_bytes(*texel)));
    }
    drop(mapped);
    buffer.unmap();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spike_default_grid_has_640k_voxels() {
        let grid = Grid::default_640k();
        assert_eq!(grid.voxel_count(), 640_000);
        let (min, max) = grid.bounds_m();
        assert!((max[0] - min[0] - 0.4).abs() < 1e-6);
        assert!((max[1] - min[1] - 0.2).abs() < 1e-6);
        assert!((max[2] - min[2] - 1.0).abs() < 1e-6);
        assert!(min[2].abs() < 1e-6, "측정면이 z = 0이어야 한다");
    }

    #[test]
    fn spike_matrix_array_has_496_pairs() {
        let layout = ArrayLayout::matrix_4x8();
        assert_eq!(layout.elements_m.len(), 32);
        assert_eq!(layout.pairs.len(), 496);
        assert!(layout.pairs.iter().all(|p| p[0] < p[1] && p[1] < 32));
    }

    #[test]
    fn spike_echo_arrives_at_path_time() {
        let layout = ArrayLayout::matrix_4x8();
        let wave = WaveParams::default();
        let target = [0.02, -0.01, 0.30];
        let scene = Scene {
            reflectors_m: vec![target],
            ..Scene::default()
        };
        let frame = synth_frame(&layout, &wave, &scene, 2048);

        for p in [0usize, 100, 495] {
            let pair = layout.pairs[p];
            let path = distance(target, layout.elements_m[pair[0] as usize])
                + distance(target, layout.elements_m[pair[1] as usize]);
            let expected = (path / wave.cs_m_per_s * wave.fs_hz).round() as usize;
            let row = &frame.iq[p * 2048..(p + 1) * 2048];
            let peak = row
                .iter()
                .enumerate()
                .max_by(|a, b| {
                    let (ma, mb) = (a.1[0].hypot(a.1[1]), b.1[0].hypot(b.1[1]));
                    ma.total_cmp(&mb)
                })
                .map(|(i, _)| i)
                .unwrap();
            assert_eq!(peak, expected, "쌍 {p}");
        }
    }

    #[test]
    fn spike_cpu_das_peaks_at_reflector() {
        let layout = ArrayLayout::matrix_4x8();
        let wave = WaveParams::default();
        let grid = Grid::default_640k();
        let [ix, iy, iz] = [45u32, 17, 60];
        let target = grid.position_m(ix, iy, iz);
        let scene = Scene {
            reflectors_m: vec![target],
            ..Scene::default()
        };
        let frame = synth_frame(&layout, &wave, &scene, 2048);

        let at = |dx: i32, dy: i32, dz: i32| {
            let p = grid.position_m(
                (ix as i32 + dx) as u32,
                (iy as i32 + dy) as u32,
                (iz as i32 + dz) as u32,
            );
            cpu_das_voxel(&layout, &wave, &frame, p)
        };
        let center = at(0, 0, 0);
        for (dx, dy, dz) in [
            (1, 0, 0),
            (-1, 0, 0),
            (0, 1, 0),
            (0, -1, 0),
            (0, 0, 1),
            (0, 0, -1),
        ] {
            assert!(center > at(dx, dy, dz), "이웃 ({dx}, {dy}, {dz})");
        }
    }
}
