//! 0단계 기술 확인용 코드(PRD 8.1절).
//!
//! 확인하려는 것은 세 가지다.
//!
//! - `R32Float` 3D 텍스처를 선형 필터링으로 읽을 수 있는가. 안 되는 장치에서는
//!   셰이더에서 직접 보간하는 경로가 같은 그림을 내는가
//! - 화면 밖 `Rgba8Unorm` 텍스처에 그린 결과를 egui에 넘길 수 있는가
//! - 64만 복셀 볼륨의 최대 강도 투영이 내장 GPU에서 얼마나 걸리는가
//!
//! 제품 코드가 아니다. 4단계에서 UI-07을 구현할 때 이 모듈은 지운다.

use glam::{Mat4, Vec3};

/// egui에 등록할 수 있는 화면 밖 텍스처의 형식
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// 선형 필터링 샘플러로 볼륨을 읽는다. `FLOAT32_FILTERABLE` 기능이 필요하다.
const SAMPLE_FILTERED: &str = r"
@group(1) @binding(0) var volume: texture_3d<f32>;
@group(1) @binding(1) var volume_sampler: sampler;

fn sample_volume(uvw: vec3<f32>) -> f32 {
    return textureSampleLevel(volume, volume_sampler, uvw, 0.0).r;
}
";

/// 이웃한 여덟 복셀을 읽어 셰이더에서 보간한다. 어느 장치에서나 된다.
const SAMPLE_MANUAL: &str = r"
@group(1) @binding(0) var volume: texture_3d<f32>;

fn sample_volume(uvw: vec3<f32>) -> f32 {
    let top = vec3<i32>(textureDimensions(volume)) - vec3<i32>(1);
    let p = clamp(uvw, vec3<f32>(0.0), vec3<f32>(1.0)) * view.dims.xyz - vec3<f32>(0.5);
    let base = floor(p);
    let f = p - base;
    let i0 = clamp(vec3<i32>(base), vec3<i32>(0), top);
    let i1 = clamp(vec3<i32>(base) + vec3<i32>(1), vec3<i32>(0), top);
    let c000 = textureLoad(volume, vec3<i32>(i0.x, i0.y, i0.z), 0).r;
    let c100 = textureLoad(volume, vec3<i32>(i1.x, i0.y, i0.z), 0).r;
    let c010 = textureLoad(volume, vec3<i32>(i0.x, i1.y, i0.z), 0).r;
    let c110 = textureLoad(volume, vec3<i32>(i1.x, i1.y, i0.z), 0).r;
    let c001 = textureLoad(volume, vec3<i32>(i0.x, i0.y, i1.z), 0).r;
    let c101 = textureLoad(volume, vec3<i32>(i1.x, i0.y, i1.z), 0).r;
    let c011 = textureLoad(volume, vec3<i32>(i0.x, i1.y, i1.z), 0).r;
    let c111 = textureLoad(volume, vec3<i32>(i1.x, i1.y, i1.z), 0).r;
    let near = mix(mix(c000, c100, f.x), mix(c010, c110, f.x), f.y);
    let far = mix(mix(c001, c101, f.x), mix(c011, c111, f.x), f.y);
    return mix(near, far, f.z);
}
";

/// 볼륨을 읽는 방법
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sampling {
    /// 샘플러의 선형 필터링
    Filtered,
    /// 셰이더에서 직접 보간
    Manual,
}

impl Sampling {
    /// 장치가 켠 기능에 맞는 방법을 고른다.
    pub fn best_for(device: &wgpu::Device) -> Self {
        if device
            .features()
            .contains(wgpu::Features::FLOAT32_FILTERABLE)
        {
            Self::Filtered
        } else {
            Self::Manual
        }
    }
}

/// 표시 방식
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// 최대 강도 투영
    MaxIntensity { inv_view_proj: Mat4 },
    /// X–Z 단면. `y`는 단면의 Y 위치(0–1)다.
    SliceXz { y: f32 },
}

/// 한 번 그리는 데 필요한 값
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewParams {
    pub mode: Mode,
    pub box_min_m: Vec3,
    pub box_max_m: Vec3,
    /// 볼륨의 복셀 수
    pub dims: [u32; 3],
    pub voxel_m: f32,
    /// 값에 곱하는 배율. 곱한 값 1이 색상표의 끝이다.
    pub gain: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ViewRaw {
    inv_view_proj: [f32; 16],
    box_min: [f32; 4],
    box_max: [f32; 4],
    dims: [f32; 4],
    settings: [f32; 4],
}

impl ViewRaw {
    fn new(p: &ViewParams) -> Self {
        let (inv_view_proj, mode, slice_y) = match p.mode {
            Mode::MaxIntensity { inv_view_proj } => (inv_view_proj, 0.0, 0.0),
            Mode::SliceXz { y } => (Mat4::IDENTITY, 1.0, y),
        };
        Self {
            inv_view_proj: inv_view_proj.to_cols_array(),
            box_min: p.box_min_m.extend(0.0).to_array(),
            box_max: p.box_max_m.extend(0.0).to_array(),
            // 표본 간격은 복셀 크기의 절반(설계 문서 8.2절)
            dims: [
                p.dims[0] as f32,
                p.dims[1] as f32,
                p.dims[2] as f32,
                0.5 * p.voxel_m,
            ],
            settings: [mode, p.gain, slice_y, 0.0],
        }
    }
}

/// 볼륨 둘레를 도는 카메라. 화면에서는 측정면이 위에 오도록 깊이 축을 아래로 둔다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    pub yaw_rad: f32,
    pub pitch_rad: f32,
    pub distance_m: f32,
    pub fov_y_rad: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            yaw_rad: 0.6,
            pitch_rad: 0.25,
            distance_m: 1.6,
            fov_y_rad: 0.6,
        }
    }
}

impl OrbitCamera {
    pub fn rotate(&mut self, d_yaw: f32, d_pitch: f32) {
        self.yaw_rad += d_yaw;
        self.pitch_rad = (self.pitch_rad + d_pitch).clamp(-1.5, 1.5);
    }

    pub fn zoom(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.distance_m = (self.distance_m / factor).clamp(0.3, 6.0);
        }
    }

    /// 클립 좌표를 볼륨 좌표로 바꾸는 행렬
    pub fn inv_view_proj(&self, aspect: f32, target_m: Vec3) -> Mat4 {
        let (sy, cy) = self.yaw_rad.sin_cos();
        let (sp, cp) = self.pitch_rad.sin_cos();
        // 깊이(+Z)가 화면 아래로 가도록 위쪽 방향을 -Z로 잡는다
        let eye = target_m + self.distance_m * Vec3::new(sy * cp, -cy * cp, -sp);
        let view = glam::camera::rh::view::look_at_mat4(eye, target_m, Vec3::NEG_Z);
        // wgpu의 클립 공간은 y가 위, 깊이가 0–1이어서 DirectX 규약과 같다
        let proj = glam::camera::rh::proj::directx::perspective(
            self.fov_y_rad,
            aspect.max(1.0e-3),
            0.05,
            20.0,
        );
        (proj * view).inverse()
    }
}

/// 값을 색으로 바꾸는 256단계 색상표. 어두운 남색에서 주황을 거쳐 밝은 노랑으로 간다.
fn colormap_rgba() -> Vec<u8> {
    const STOPS: [(f32, [f32; 3]); 5] = [
        (0.00, [0.02, 0.02, 0.08]),
        (0.25, [0.25, 0.06, 0.42]),
        (0.55, [0.78, 0.22, 0.30]),
        (0.80, [0.98, 0.60, 0.12]),
        (1.00, [0.99, 0.98, 0.70]),
    ];
    let mut out = Vec::with_capacity(256 * 4);
    for i in 0..256u32 {
        let t = i as f32 / 255.0;
        let hi = STOPS
            .iter()
            .position(|s| s.0 >= t)
            .unwrap_or(STOPS.len() - 1)
            .max(1);
        let (a, b) = (STOPS[hi - 1], STOPS[hi]);
        let f = (t - a.0) / (b.0 - a.0);
        for c in 0..3 {
            let v = a.1[c] + (b.1[c] - a.1[c]) * f;
            out.push((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
        out.push(255);
    }
    out
}

/// 그림을 그려 넣을 화면 밖 텍스처를 만든다.
pub fn create_target(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("contomo view target"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// 뷰 하나의 조건을 담는 버퍼와 묶음. 뷰마다 하나씩 만든다.
pub struct ViewSlot {
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

/// 볼륨 렌더러
pub struct VolumeRenderer {
    pipeline: wgpu::RenderPipeline,
    view_layout: wgpu::BindGroupLayout,
    volume_layout: wgpu::BindGroupLayout,
    colormap_view: wgpu::TextureView,
    sampler: Option<wgpu::Sampler>,
    sampling: Sampling,
}

impl VolumeRenderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, sampling: Sampling) -> Self {
        let filtered = sampling == Sampling::Filtered;
        let prefix = if filtered {
            SAMPLE_FILTERED
        } else {
            SAMPLE_MANUAL
        };
        let source = format!("{prefix}\n{}", include_str!("spike_volume.wgsl"));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("contomo volume"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });

        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("contomo volume view"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let mut volume_entries = vec![wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float {
                    filterable: filtered,
                },
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
            },
            count: None,
        }];
        if filtered {
            volume_entries.push(wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            });
        }
        let volume_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("contomo volume data"),
            entries: &volume_entries,
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("contomo volume"),
            bind_group_layouts: &[Some(&view_layout), Some(&volume_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("contomo volume"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let colormap = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("contomo colormap"),
            size: wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &colormap,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &colormap_rgba(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256 * 4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let colormap_view = colormap.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = filtered.then(|| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("contomo volume"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        });

        Self {
            pipeline,
            view_layout,
            volume_layout,
            colormap_view,
            sampler,
            sampling,
        }
    }

    pub fn sampling(&self) -> Sampling {
        self.sampling
    }

    /// 뷰 하나가 쓸 자리를 만든다.
    pub fn create_view_slot(&self, device: &wgpu::Device) -> ViewSlot {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("contomo volume view"),
            size: size_of::<ViewRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("contomo volume view"),
            layout: &self.view_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.colormap_view),
                },
            ],
        });
        ViewSlot { uniform, bind }
    }

    /// 그릴 볼륨을 묶는다. 볼륨마다 한 번만 만들면 된다.
    pub fn bind_volume(
        &self,
        device: &wgpu::Device,
        volume: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(volume),
        }];
        if let Some(sampler) = &self.sampler {
            entries.push(wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            });
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("contomo volume data"),
            layout: &self.volume_layout,
            entries: &entries,
        })
    }

    /// 볼륨을 `target`에 그리도록 제출한다. 끝나기를 기다리지 않는다.
    pub fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: &ViewSlot,
        volume: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        params: &ViewParams,
    ) -> wgpu::SubmissionIndex {
        queue.write_buffer(&slot.uniform, 0, bytemuck::bytes_of(&ViewRaw::new(params)));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("contomo volume"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("contomo volume"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &slot.bind, &[]);
            pass.set_bind_group(1, volume, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()])
    }
}

/// 화면 밖 텍스처를 CPU로 읽어 온다. 한 화소가 RGBA 4바이트이고 위에서 아래 순서다.
///
/// 확인과 시험에서만 쓴다.
pub fn read_target(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &wgpu::Texture,
) -> Result<Vec<u8>, String> {
    let (width, height) = (target.width(), target.height());
    let row_bytes = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = row_bytes.div_ceil(align) * align;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("contomo target readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("contomo target readback"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let submission = queue.submit([encoder.finish()]);

    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            // 받는 쪽이 사라졌으면 결과를 쓸 곳이 없으므로 버린다
            let _ = tx.send(result);
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })
        .map_err(|e| format!("GPU 작업을 기다리다 실패했다: {e}"))?;
    rx.recv()
        .map_err(|e| format!("되읽기 결과를 받지 못했다: {e}"))?
        .map_err(|e| format!("버퍼를 읽지 못했다: {e}"))?;

    let mapped = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|e| format!("버퍼를 읽지 못했다: {e}"))?;
    let mut out = Vec::with_capacity((row_bytes * height) as usize);
    for row in mapped.chunks_exact(padded as usize) {
        out.extend_from_slice(&row[..row_bytes as usize]);
    }
    drop(mapped);
    buffer.unmap();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spike_colormap_is_256_opaque_steps_getting_brighter() {
        let map = colormap_rgba();
        assert_eq!(map.len(), 256 * 4);
        assert!(map.as_chunks::<4>().0.iter().all(|c| c[3] == 255));
        let luma = |c: &[u8]| u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2]);
        assert!(luma(&map[255 * 4..]) > luma(&map[128 * 4..132 * 4]));
        assert!(luma(&map[128 * 4..132 * 4]) > luma(&map[..4]));
    }

    #[test]
    fn spike_camera_looks_at_target_with_depth_down() {
        let camera = OrbitCamera::default();
        let target = Vec3::new(0.0, 0.0, 0.5);
        let view_proj = camera.inv_view_proj(1.5, target).inverse();
        let project = |p: Vec3| view_proj.project_point3(p);

        let center = project(target);
        assert!(center.x.abs() < 1e-4 && center.y.abs() < 1e-4);
        // 더 깊은 점은 화면에서 더 아래(클립 좌표 y가 작다)에 온다
        assert!(project(target + Vec3::new(0.0, 0.0, 0.2)).y < center.y);
    }
}
