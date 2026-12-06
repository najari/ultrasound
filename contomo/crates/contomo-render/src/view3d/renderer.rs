//! 볼륨을 화면 밖 텍스처에 그리는 렌더러.

use glam::Vec3;

use super::camera::OrbitCamera;
use super::colormap::Colormap;
use super::display::{check_volume, display_volume};
use super::overlay::{
    LineVertex, MAX_SEGMENTS, Segment, VERTICES_PER_SEGMENT, box_segments, build_vertices,
    cursor_segments, cut_segments,
};
use super::{ClipSide, DisplayMode, RenderError, ViewParams};

/// 그림을 그려 넣는 화면 밖 텍스처의 형식. egui에 등록할 수 있다.
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const VOLUME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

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
    /// 셰이더에서 직접 보간. 그림은 같고 더 느리다.
    Manual,
}

/// 장치를 만들 때 켜 두면 좋은 기능. 어댑터가 지원하는 것만 돌려준다.
///
/// `FLOAT32_FILTERABLE`이 켜져 있으면 [`Sampling::Filtered`]로 그린다. 앱은 eframe이
/// 장치를 만들 때 쓰는 설정의 `required_features`에 이 값을 더한다.
pub fn optional_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    adapter.features() & wgpu::Features::FLOAT32_FILTERABLE
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ViewRaw {
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
    box_min: [f32; 4],
    box_max: [f32; 4],
    clip_min: [f32; 4],
    clip_max: [f32; 4],
    dims: [f32; 4],
    level: [f32; 4],
    cut: [f32; 4],
    background: [f32; 4],
}

/// GPU에 올라가 있는 볼륨
struct Loaded {
    texture: wgpu::Texture,
    bind: wgpu::BindGroup,
    dims: [u32; 3],
    voxel_m: f32,
    box_min: Vec3,
    box_max: Vec3,
}

/// 절단면을 볼륨의 상자에 맞춘 결과
struct Clip {
    min: Vec3,
    max: Vec3,
    /// 단면이 보이는 축. 절단면이 볼륨의 면에 붙어 있으면 단면이 없다.
    section_axis: Option<usize>,
    /// 단면으로 들어가는 시선의 방향
    entry_sign: f32,
    /// 테두리를 그릴 자리(축, 위치)
    outline: Option<(usize, f32)>,
}

fn clip_box(params: &ViewParams, box_min: Vec3, box_max: Vec3) -> Clip {
    let mut clip = Clip {
        min: box_min,
        max: box_max,
        section_axis: None,
        entry_sign: 0.0,
        outline: None,
    };
    let Some(cut) = params.cut else {
        return clip;
    };
    if !cut.position_m.is_finite() {
        return clip;
    }
    let axis = cut.axis.index();
    let position = cut.position_m.clamp(box_min[axis], box_max[axis]);
    let inside = position > box_min[axis] && position < box_max[axis];
    match cut.clip {
        ClipSide::Negative => {
            clip.min[axis] = position;
            clip.entry_sign = 1.0;
        }
        ClipSide::Positive => {
            clip.max[axis] = position;
            clip.entry_sign = -1.0;
        }
    }
    if inside {
        clip.section_axis = Some(axis);
        clip.outline = Some((axis, position));
    }
    clip
}

/// 표시 수준을 `scale · log2(값) + offset`으로 구하는 두 수와 등가면의 값
fn level_terms(params: &ViewParams) -> (f32, f32, f32) {
    let range = if params.range_db.is_finite() {
        params.range_db.max(1.0)
    } else {
        40.0
    };
    let gain = if params.gain_db.is_finite() {
        params.gain_db
    } else {
        0.0
    };
    let reference = if params.max_value.is_finite() {
        params.max_value.max(1.0e-30)
    } else {
        1.0
    };
    // 20·log10(v) = 20·log10(2)·log2(v)
    let scale = 20.0 * std::f32::consts::LOG10_2 / range;
    let offset = 1.0 + (gain - 20.0 * reference.log10()) / range;
    // 수준이 문턱과 같아지는 값: scale · log2(v) + offset = threshold
    let threshold = if params.threshold.is_finite() {
        params.threshold.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let iso = ((threshold - offset) / scale).exp2().max(1.0e-30);
    (scale, offset, iso)
}

/// 3D 뷰의 렌더러. 볼륨 하나와 그림 하나를 쥔다.
///
/// 장치와 큐는 부르는 쪽이 준 것을 쓴다. 앱은 eframe의 것을 넘긴다.
pub struct VolumeRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    sampling: Sampling,
    max_side: u32,
    max_target_side: u32,
    mip: wgpu::RenderPipeline,
    iso: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    volume_layout: wgpu::BindGroupLayout,
    sampler: Option<wgpu::Sampler>,
    uniform: wgpu::Buffer,
    view_bind: wgpu::BindGroup,
    colormap_texture: wgpu::Texture,
    colormap: Option<Colormap>,
    line_buffer: wgpu::Buffer,
    segments: Vec<Segment>,
    vertices: Vec<LineVertex>,
    volume: Option<Loaded>,
    target: wgpu::Texture,
    target_view: wgpu::TextureView,
    last_submission: Option<wgpu::SubmissionIndex>,
}

impl VolumeRenderer {
    /// 렌더러를 만든다. 장치에 `FLOAT32_FILTERABLE`이 켜져 있으면 샘플러의 선형
    /// 필터링으로, 아니면 셰이더에서 직접 보간해 볼륨을 읽는다.
    ///
    /// 그림의 크기는 처음에 16 × 16이다. [`resize`](Self::resize)로 정한다.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let sampling = if device
            .features()
            .contains(wgpu::Features::FLOAT32_FILTERABLE)
        {
            Sampling::Filtered
        } else {
            Sampling::Manual
        };
        let filtered = sampling == Sampling::Filtered;
        let prefix = if filtered {
            SAMPLE_FILTERED
        } else {
            SAMPLE_MANUAL
        };
        let source = format!("{prefix}\n{}", include_str!("volume.wgsl"));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("contomo view3d"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });

        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("contomo view3d view"),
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
            label: Some("contomo view3d volume"),
            entries: &volume_entries,
        });

        let volume_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("contomo view3d volume"),
                bind_group_layouts: &[Some(&view_layout), Some(&volume_layout)],
                immediate_size: 0,
            });
        let volume_pipeline = |label: &str, fragment: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&volume_pipeline_layout),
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
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: TARGET_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let mip = volume_pipeline("contomo view3d mip", "fs_mip");
        let iso = volume_pipeline("contomo view3d iso", "fs_iso");
        let composite = volume_pipeline("contomo view3d composite", "fs_composite");

        let line_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("contomo view3d lines"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let lines = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("contomo view3d lines"),
            layout: Some(&line_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_line"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<LineVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2,
                        1 => Float32x2,
                        2 => Float32x4
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_line"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let colormap_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("contomo view3d colormap"),
            size: wgpu::Extent3d {
                width: Colormap::STEPS as u32,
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
        let colormap_view = colormap_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("contomo view3d view"),
            size: size_of::<ViewRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("contomo view3d view"),
            layout: &view_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&colormap_view),
                },
            ],
        });

        let sampler = filtered.then(|| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("contomo view3d volume"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        });

        let line_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("contomo view3d lines"),
            size: (MAX_SEGMENTS * VERTICES_PER_SEGMENT * size_of::<LineVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let limits = device.limits();
        let (target, target_view) = create_target(device, 16, 16);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            sampling,
            max_side: limits.max_texture_dimension_3d,
            max_target_side: limits.max_texture_dimension_2d,
            mip,
            iso,
            composite,
            lines,
            volume_layout,
            sampler,
            uniform,
            view_bind,
            colormap_texture,
            colormap: None,
            line_buffer,
            segments: Vec::with_capacity(MAX_SEGMENTS),
            vertices: Vec::with_capacity(MAX_SEGMENTS * VERTICES_PER_SEGMENT),
            volume: None,
            target,
            target_view,
            last_submission: None,
        }
    }

    /// 볼륨을 읽는 방법
    pub fn sampling(&self) -> Sampling {
        self.sampling
    }

    /// 볼륨을 올린다.
    ///
    /// `dims`는 복셀 수 `[nx, ny, nz]`, `voxel_m`은 복셀 크기[m], `origin_m`은 복셀
    /// (0, 0, 0) **중심**의 좌표[m]다(`VolumeGrid::origin`과 같다). `data`는 `[z][y][x]`
    /// 순서, 곧 `x + nx · (y + ny · z)`번째가 복셀 `(x, y, z)`다.
    ///
    /// 복셀 수가 앞에 올린 것과 같으면 텍스처를 다시 만들지 않고 값만 바꾼다. 줄이지
    /// 않으므로 큰 볼륨은 [`display_volume`]을 거치거나
    /// [`upload_volume`](Self::upload_volume)을 쓴다.
    pub fn upload(
        &mut self,
        dims: [u32; 3],
        voxel_m: f32,
        origin_m: [f32; 3],
        data: &[f32],
    ) -> Result<(), RenderError> {
        check_volume(dims, voxel_m, data.len())?;
        if !origin_m.iter().all(|c| c.is_finite()) {
            return Err(RenderError::BadOrigin);
        }
        if dims.iter().any(|&n| n > self.max_side) {
            return Err(RenderError::VolumeTooLarge {
                dims,
                max_side: self.max_side,
            });
        }
        let extent = wgpu::Extent3d {
            width: dims[0],
            height: dims[1],
            depth_or_array_layers: dims[2],
        };

        let reusable = self.volume.take().filter(|loaded| loaded.dims == dims);
        let (texture, bind) = match reusable {
            Some(loaded) => (loaded.texture, loaded.bind),
            None => {
                let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("contomo view3d volume"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D3,
                    format: VOLUME_FORMAT,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let mut entries = vec![wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }];
                if let Some(sampler) = &self.sampler {
                    entries.push(wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    });
                }
                let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("contomo view3d volume"),
                    layout: &self.volume_layout,
                    entries: &entries,
                });
                (texture, bind)
            }
        };

        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(data),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(dims[0] * 4),
                rows_per_image: Some(dims[1]),
            },
            extent,
        );

        // 상자는 복셀의 바깥 면까지다
        let origin = Vec3::from_array(origin_m);
        let box_min = origin - Vec3::splat(0.5 * voxel_m);
        let size = Vec3::new(dims[0] as f32, dims[1] as f32, dims[2] as f32) * voxel_m;
        self.volume = Some(Loaded {
            texture,
            bind,
            dims,
            voxel_m,
            box_min,
            box_max: box_min + size,
        });
        Ok(())
    }

    /// 재구성한 볼륨을 올린다. 6,400만 복셀이나 한 변 2,048을 넘으면
    /// [`display_volume`]으로 줄여서 올리고, 줄인 배율을 돌려준다(1이면 그대로).
    pub fn upload_volume(&mut self, volume: &contomo_core::Volume) -> Result<u32, RenderError> {
        let grid = volume.grid();
        let origin = grid.origin();
        let shown = display_volume(
            [grid.nx(), grid.ny(), grid.nz()],
            grid.voxel().value() as f32,
            [
                origin.x.value() as f32,
                origin.y.value() as f32,
                origin.z.value() as f32,
            ],
            volume.data(),
        )?;
        self.upload(shown.dims, shown.voxel_m, shown.origin_m, &shown.data)?;
        Ok(shown.factor)
    }

    /// 올린 볼륨을 버린다. 그 뒤에는 배경만 그린다.
    pub fn clear_volume(&mut self) {
        self.volume = None;
    }

    /// 올린 볼륨의 복셀 수
    pub fn volume_dims(&self) -> Option<[u32; 3]> {
        self.volume.as_ref().map(|v| v.dims)
    }

    /// 올린 볼륨이 차지하는 상자의 두 꼭짓점[m]. 복셀의 바깥 면 기준이다.
    /// [`OrbitCamera::frame`]에 넘긴다.
    pub fn volume_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        self.volume
            .as_ref()
            .map(|v| (v.box_min.to_array(), v.box_max.to_array()))
    }

    /// 그림의 크기를 정한다. 크기가 바뀌어 텍스처를 새로 만들었으면 `true`를 돌려준다.
    /// 그때는 [`target_view`](Self::target_view)를 egui에 다시 등록해야 한다.
    ///
    /// 크기는 1과 장치의 2D 텍스처 한계 사이로 자른다.
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        let width = width.clamp(1, self.max_target_side);
        let height = height.clamp(1, self.max_target_side);
        if (width, height) == self.size() {
            return false;
        }
        (self.target, self.target_view) = create_target(&self.device, width, height);
        true
    }

    /// 그림의 크기(너비, 높이)[화소]
    pub fn size(&self) -> (u32, u32) {
        (self.target.width(), self.target.height())
    }

    /// 그림의 너비를 높이로 나눈 값. [`OrbitCamera::frame`]에 넘긴다.
    pub fn aspect(&self) -> f32 {
        let (width, height) = self.size();
        width as f32 / height as f32
    }

    /// 그림이 그려지는 텍스처. 형식은 [`TARGET_FORMAT`]이다.
    pub fn target(&self) -> &wgpu::Texture {
        &self.target
    }

    /// 그림이 그려지는 텍스처의 뷰. 앱이 `egui_wgpu::Renderer::register_native_texture`에
    /// 넘긴다. [`resize`](Self::resize)가 `true`를 돌려주면 새 뷰로 바뀐다.
    pub fn target_view(&self) -> &wgpu::TextureView {
        &self.target_view
    }

    /// 그림을 그리도록 제출한다. 끝나기를 기다리지 않는다.
    ///
    /// 볼륨을 올리지 않았으면 배경만 그린다.
    pub fn render(&mut self, camera: &OrbitCamera, params: &ViewParams) {
        let (width, height) = self.size();
        let basis = camera.basis();
        let tan_y = camera.tan_half_fov();
        let background = [
            f64::from(params.background[0]) / 255.0,
            f64::from(params.background[1]) / 255.0,
            f64::from(params.background[2]) / 255.0,
        ];

        self.segments.clear();
        self.vertices.clear();
        if let Some(volume) = &self.volume {
            let clip = clip_box(params, volume.box_min, volume.box_max);
            let (scale, offset, iso) = level_terms(params);
            let opacity = if params.opacity.is_finite() {
                params.opacity.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let raw = ViewRaw {
                eye: basis.eye.extend(0.0).to_array(),
                right: (basis.right * (tan_y * width as f32 / height as f32))
                    .extend(0.0)
                    .to_array(),
                up: (basis.up * tan_y).extend(0.0).to_array(),
                forward: basis.forward.extend(0.0).to_array(),
                box_min: volume.box_min.extend(0.0).to_array(),
                box_max: volume.box_max.extend(0.0).to_array(),
                clip_min: clip.min.extend(0.0).to_array(),
                clip_max: clip.max.extend(0.0).to_array(),
                // 표본 간격은 복셀 크기의 절반(설계 문서 8.2절)
                dims: [
                    volume.dims[0] as f32,
                    volume.dims[1] as f32,
                    volume.dims[2] as f32,
                    0.5 * volume.voxel_m,
                ],
                level: [scale, offset, iso, opacity],
                cut: [
                    clip.section_axis.map_or(-1.0, |axis| axis as f32),
                    clip.entry_sign,
                    volume.voxel_m,
                    0.0,
                ],
                background: [
                    background[0] as f32,
                    background[1] as f32,
                    background[2] as f32,
                    1.0,
                ],
            };
            self.queue
                .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&raw));

            if self.colormap != Some(params.colormap) {
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.colormap_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &params.colormap.table_rgba(),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(Colormap::STEPS as u32 * 4),
                        rows_per_image: Some(1),
                    },
                    wgpu::Extent3d {
                        width: Colormap::STEPS as u32,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                );
                self.colormap = Some(params.colormap);
            }

            if params.show_box {
                box_segments(volume.box_min, volume.box_max, &mut self.segments);
            }
            if let Some((axis, position)) = clip.outline {
                cut_segments(
                    volume.box_min,
                    volume.box_max,
                    axis,
                    position,
                    &mut self.segments,
                );
            }
            if let Some(cursor) = params.cursor_m.map(Vec3::from_array)
                && cursor.is_finite()
            {
                cursor_segments(volume.box_min, volume.box_max, cursor, &mut self.segments);
            }
            build_vertices(
                &self.segments,
                &basis,
                tan_y,
                (width, height),
                &mut self.vertices,
            );
            if !self.vertices.is_empty() {
                self.queue
                    .write_buffer(&self.line_buffer, 0, bytemuck::cast_slice(&self.vertices));
            }
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("contomo view3d"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("contomo view3d"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: background[0],
                            g: background[1],
                            b: background[2],
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(volume) = &self.volume {
                pass.set_pipeline(match params.mode {
                    DisplayMode::Mip => &self.mip,
                    DisplayMode::Isosurface => &self.iso,
                    DisplayMode::Composite => &self.composite,
                });
                pass.set_bind_group(0, &self.view_bind, &[]);
                pass.set_bind_group(1, &volume.bind, &[]);
                pass.draw(0..3, 0..1);
            }
            if !self.vertices.is_empty() {
                pass.set_pipeline(&self.lines);
                pass.set_vertex_buffer(0, self.line_buffer.slice(..));
                pass.draw(0..self.vertices.len() as u32, 0..1);
            }
        }
        self.last_submission = Some(self.queue.submit([encoder.finish()]));
    }

    /// 마지막으로 제출한 그림을 GPU가 다 그릴 때까지 기다린다. 시간을 잴 때 쓴다.
    pub fn wait_for_frame(&self) -> Result<(), RenderError> {
        let Some(submission) = self.last_submission.clone() else {
            return Ok(());
        };
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .map(|_| ())
            .map_err(|e| RenderError::Wait(e.to_string()))
    }

    /// 그림을 CPU로 읽어 온다. 한 화소가 RGBA 4바이트이고 위에서 아래, 왼쪽에서 오른쪽
    /// 순서다. 길이는 `너비 · 높이 · 4`다. 시험과 측정에서 쓴다.
    pub fn read_pixels(&self) -> Result<Vec<u8>, RenderError> {
        let (width, height) = self.size();
        let row_bytes = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = row_bytes.div_ceil(align) * align;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("contomo view3d readback"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("contomo view3d readback"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.target,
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
        let submission = self.queue.submit([encoder.finish()]);

        let (tx, rx) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                // 받는 쪽이 사라졌으면 결과를 쓸 곳이 없으므로 버린다
                let _ = tx.send(result);
            });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .map_err(|e| RenderError::Wait(e.to_string()))?;
        rx.recv()
            .map_err(|e| RenderError::Readback(e.to_string()))?
            .map_err(|e| RenderError::Readback(e.to_string()))?;

        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        let mut out = Vec::with_capacity(row_bytes as usize * height as usize);
        for row in mapped.chunks_exact(padded as usize) {
            out.extend_from_slice(&row[..row_bytes as usize]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(out)
    }
}

fn create_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("contomo view3d target"),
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
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

#[cfg(test)]
mod tests {
    use super::super::{Axis, CutPlane};
    use super::*;

    const MIN: Vec3 = Vec3::new(-0.2, -0.1, 0.0);
    const MAX: Vec3 = Vec3::new(0.2, 0.1, 1.0);

    fn with_cut(axis: Axis, position_m: f32, clip: ClipSide) -> ViewParams {
        ViewParams {
            cut: Some(CutPlane {
                axis,
                position_m,
                clip,
            }),
            ..ViewParams::default()
        }
    }

    #[test]
    fn ui_07_level_terms_match_the_slice_view_mapping() {
        let params = ViewParams {
            gain_db: 6.0,
            range_db: 40.0,
            max_value: 250.0,
            threshold: 0.5,
            ..ViewParams::default()
        };
        let (scale, offset, iso) = level_terms(&params);
        let level = |v: f32| (scale * v.log2() + offset).clamp(0.0, 1.0);
        // 단면 뷰의 계산: (20·log10(v / max) + 이득 + 범위) / 범위
        let slice = |v: f32| ((20.0 * (v / 250.0).log10() + 6.0 + 40.0) / 40.0).clamp(0.0, 1.0);
        for v in [0.5, 2.5, 25.0, 100.0, 125.0, 250.0, 900.0] {
            assert!((level(v) - slice(v)).abs() < 1.0e-5, "{v}");
        }
        // 문턱 0.5는 이득을 더해 −20 dB인 값, 곧 기준의 −26 dB다
        assert!((iso - 250.0 * 10f32.powf(-26.0 / 20.0)).abs() < 1.0e-3);
        assert!((level(iso) - 0.5).abs() < 1.0e-5);
    }

    #[test]
    fn ui_07_level_terms_survive_bad_parameters() {
        let params = ViewParams {
            gain_db: f32::NAN,
            range_db: 0.0,
            max_value: 0.0,
            threshold: f32::INFINITY,
            ..ViewParams::default()
        };
        let (scale, offset, iso) = level_terms(&params);
        assert!(scale.is_finite() && offset.is_finite() && iso.is_finite() && iso > 0.0);
    }

    #[test]
    fn ui_07_cut_plane_clips_the_named_side() {
        let none = clip_box(&ViewParams::default(), MIN, MAX);
        assert_eq!((none.min, none.max), (MIN, MAX));
        assert!(none.section_axis.is_none() && none.outline.is_none());

        // 작은 쪽을 자르면 상자의 아래 끝이 절단면으로 온다
        let low = clip_box(&with_cut(Axis::Z, 0.3, ClipSide::Negative), MIN, MAX);
        assert_eq!(low.min, Vec3::new(-0.2, -0.1, 0.3));
        assert_eq!(low.max, MAX);
        assert_eq!((low.section_axis, low.entry_sign), (Some(2), 1.0));
        assert_eq!(low.outline, Some((2, 0.3)));

        let high = clip_box(&with_cut(Axis::X, 0.05, ClipSide::Positive), MIN, MAX);
        assert_eq!(high.min, MIN);
        assert_eq!(high.max, Vec3::new(0.05, 0.1, 1.0));
        assert_eq!((high.section_axis, high.entry_sign), (Some(0), -1.0));
    }

    #[test]
    fn ui_07_cut_plane_outside_the_volume_is_pulled_to_its_face() {
        // 자를 것이 없다: 상자는 그대로이고 단면도 없다
        let nothing = clip_box(&with_cut(Axis::Y, -5.0, ClipSide::Negative), MIN, MAX);
        assert_eq!((nothing.min, nothing.max), (MIN, MAX));
        assert!(nothing.section_axis.is_none() && nothing.outline.is_none());

        // 모두 자른다: 상자의 두께가 0이 되어 아무것도 그리지 않는다
        let all = clip_box(&with_cut(Axis::Y, 5.0, ClipSide::Negative), MIN, MAX);
        assert_eq!(all.min.y, all.max.y);
        assert!(all.section_axis.is_none());

        let bad = clip_box(&with_cut(Axis::Y, f32::NAN, ClipSide::Negative), MIN, MAX);
        assert_eq!((bad.min, bad.max), (MIN, MAX));
    }

    #[test]
    fn ui_07_cut_plane_facing_clips_the_camera_side() {
        let mut camera = OrbitCamera::default();
        camera.reset(MIN.to_array(), MAX.to_array(), 1.0);
        // 비스듬히 보는 카메라는 +X, +Y 쪽의 측정면 위(−Z)에 있다
        assert_eq!(
            CutPlane::facing(Axis::X, 0.0, &camera).clip,
            ClipSide::Positive
        );
        assert_eq!(
            CutPlane::facing(Axis::Y, 0.0, &camera).clip,
            ClipSide::Positive
        );
        assert_eq!(
            CutPlane::facing(Axis::Z, 0.5, &camera).clip,
            ClipSide::Negative
        );
    }
}
