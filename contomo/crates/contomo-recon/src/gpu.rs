//! GPU 재구성(PRC-03, 설계 문서 6.3절).
//!
//! 지연 합산을 컴퓨트 셰이더로 계산한다. 식은 CPU 기준 구현
//! (`contomo_dsp::reconstruct_cpu`)과 같고, 두 결과의 차이가 최댓값의 0.1 % 안이어야
//! 한다(AT-03).
//!
//! 0단계의 측정 결과([`docs/spike.md`])를 따라 두 가지를 정했다.
//!
//! - 화면을 그리는 장치와 따로 장치를 만든다. 같은 장치를 다른 스레드에서 쓰면 화면이
//!   표면을 다시 설정할 때 wgpu가 오류를 낸다.
//! - 볼륨을 깊이 방향으로 잘라 조각마다 제출하고 기다린다. 긴 작업 하나가 GPU를 붙잡으면
//!   화면 프레임이 밀린다.
//!
//! 결과 볼륨은 CPU 배열로 읽어 온다. 두께 계산과 화면이 그것을 쓴다.

use contomo_core::{
    AnalyticFrame, Calibration, Explain, Message, ProbeGeometry, Volume, VolumeGrid,
};
use wgpu::util::DeviceExt as _;

/// 컴퓨트 셰이더의 워크그룹 크기. 셰이더의 `@workgroup_size`와 같아야 한다.
const WORKGROUP: [u32; 3] = [8, 8, 4];
/// 볼륨을 나눠 제출하는 조각 수의 기본값
pub const DEFAULT_SLABS: u32 = 5;

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("쓸 수 있는 GPU를 찾지 못했다: {0}")]
    NoAdapter(String),
    #[error("GPU 장치를 만들지 못했다: {0}")]
    NoDevice(String),
    #[error("프레임은 {frame}쌍인데 배열 기하는 {geometry}쌍이다")]
    PairCountMismatch { frame: u32, geometry: usize },
    #[error("이 GPU는 한 변이 {limit}복셀을 넘는 볼륨을 다루지 못한다")]
    GridTooLarge { limit: u32 },
    /// 실패한 까닭. wgpu가 만든 문장은 두 언어에 같은 글을 쓴다.
    #[error("GPU 작업이 실패했다: {0}")]
    Failed(Message),
}

impl Explain for GpuError {
    fn english(&self) -> String {
        match self {
            Self::NoAdapter(reason) => format!("No usable GPU was found: {reason}"),
            Self::NoDevice(reason) => format!("Could not create the GPU device: {reason}"),
            Self::PairCountMismatch { frame, geometry } => {
                format!("The frame has {frame} pairs, but the array geometry has {geometry}.")
            }
            Self::GridTooLarge { limit } => {
                format!("This GPU cannot handle a volume with a side longer than {limit} voxels.")
            }
            Self::Failed(reason) => format!("The GPU task failed: {}", reason.english()),
        }
    }
}

/// wgpu 등 바깥 크레이트가 만든 오류. 그 문장을 두 언어에 그대로 쓴다.
fn failed(error: impl std::fmt::Display) -> GpuError {
    GpuError::Failed(Message::same(error.to_string()))
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ParamsRaw {
    grid: [u32; 4],
    origin: [f32; 4],
    wave: [f32; 4],
    slab: [u32; 4],
}

/// 프레임과 격자의 모양에 맞춰 만든 자원. 모양이 바뀌면 다시 만든다.
struct Buffers {
    shape: Shape,
    elements: wgpu::Buffer,
    pairs: wgpu::Buffer,
    signals: wgpu::Texture,
    volume: wgpu::Texture,
    readback: wgpu::Buffer,
    bind: wgpu::BindGroup,
    padded_row: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    n_pairs: u32,
    n_samples: u32,
    n_elements: usize,
    grid: [u32; 3],
}

/// GPU 재구성기. 자기 장치와 큐를 쥔다.
pub struct GpuReconstructor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter: String,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    buffers: Option<Buffers>,
    max_side: u32,
}

impl GpuReconstructor {
    /// 어댑터를 골라 장치를 만든다. GPU가 없으면 오류를 돌려주며, 부르는 쪽은 CPU로
    /// 재구성한다(PRC-06). 백엔드는 환경 변수 `WGPU_BACKEND`로 고를 수 있다.
    pub fn new() -> Result<Self, GpuError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter =
            pollster::block_on(
                instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::from_env()
                        .unwrap_or(wgpu::PowerPreference::HighPerformance),
                    ..Default::default()
                }),
            )
            .map_err(|e| GpuError::NoAdapter(e.to_string()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("contomo recon"),
            ..Default::default()
        }))
        .map_err(|e| GpuError::NoDevice(e.to_string()))?;
        let info = adapter.get_info();

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("contomo das"),
            source: wgpu::ShaderSource::Wgsl(include_str!("das.wgsl").into()),
        });
        let buffer = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("contomo das"),
            entries: &[
                buffer(0, wgpu::BufferBindingType::Uniform),
                buffer(1, wgpu::BufferBindingType::Storage { read_only: true }),
                buffer(2, wgpu::BufferBindingType::Storage { read_only: true }),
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
                        format: wgpu::TextureFormat::R32Float,
                        view_dimension: wgpu::TextureViewDimension::D3,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("contomo das"),
            bind_group_layouts: &[Some(&layout)],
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
        let max_side = device.limits().max_texture_dimension_3d;
        Ok(Self {
            device,
            queue,
            adapter: format!("{} · {:?}", info.name, info.backend),
            pipeline,
            layout,
            params,
            buffers: None,
            max_side,
        })
    }

    /// 쓰는 GPU와 백엔드의 이름
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    fn wait(&self, submission: wgpu::SubmissionIndex) -> Result<(), GpuError> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .map(|_| ())
            .map_err(failed)
    }

    fn make_buffers(&self, shape: Shape, geometry: &ProbeGeometry) -> Buffers {
        let elements: Vec<[f32; 4]> = geometry
            .elements()
            .iter()
            .map(|e| {
                [
                    e.position.x.value() as f32,
                    e.position.y.value() as f32,
                    e.position.z.value() as f32,
                    0.0,
                ]
            })
            .collect();
        let pairs: Vec<[u32; 2]> = geometry
            .pair_list()
            .iter()
            .map(|p| [u32::from(p.tx), u32::from(p.rx)])
            .collect();
        let elements = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("contomo das elements"),
                contents: bytemuck::cast_slice(&elements),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            });
        let pairs = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("contomo das pairs"),
                contents: bytemuck::cast_slice(&pairs),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            });
        let signals = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("contomo das signals"),
            size: wgpu::Extent3d {
                width: shape.n_samples,
                height: shape.n_pairs,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let [nx, ny, nz] = shape.grid;
        let volume = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("contomo das volume"),
            size: wgpu::Extent3d {
                width: nx,
                height: ny,
                depth_or_array_layers: nz,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row = (nx * 4).div_ceil(align) * align;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("contomo das readback"),
            size: u64::from(padded_row) * u64::from(ny) * u64::from(nz),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let whole = wgpu::TextureViewDescriptor::default();
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("contomo das"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: elements.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: pairs.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&signals.create_view(&whole)),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&volume.create_view(&whole)),
                },
            ],
        });
        Buffers {
            shape,
            elements,
            pairs,
            signals,
            volume,
            readback,
            bind,
            padded_row,
        }
    }

    /// 프레임을 재구성해 볼륨을 CPU 배열로 돌려준다. `slabs`는 나눠 제출하는 조각 수다.
    pub fn reconstruct(
        &mut self,
        frame: &AnalyticFrame,
        geometry: &ProbeGeometry,
        calibration: &Calibration,
        grid: &VolumeGrid,
        slabs: u32,
    ) -> Result<Volume, GpuError> {
        if frame.n_pairs() as usize != geometry.pair_count() {
            return Err(GpuError::PairCountMismatch {
                frame: frame.n_pairs(),
                geometry: geometry.pair_count(),
            });
        }
        let (nx, ny, nz) = (grid.nx(), grid.ny(), grid.nz());
        if nx.max(ny).max(nz) > self.max_side {
            return Err(GpuError::GridTooLarge {
                limit: self.max_side,
            });
        }
        let shape = Shape {
            n_pairs: frame.n_pairs(),
            n_samples: frame.n_samples(),
            n_elements: geometry.elements().len(),
            grid: [nx, ny, nz],
        };
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        if self.buffers.as_ref().is_none_or(|b| b.shape != shape) {
            self.buffers = Some(self.make_buffers(shape, geometry));
        } else if let Some(buffers) = &self.buffers {
            // 모양이 같아도 소자 좌표는 바뀌었을 수 있다. 작은 버퍼여서 매번 다시 쓴다.
            let elements: Vec<[f32; 4]> = geometry
                .elements()
                .iter()
                .map(|e| {
                    [
                        e.position.x.value() as f32,
                        e.position.y.value() as f32,
                        e.position.z.value() as f32,
                        0.0,
                    ]
                })
                .collect();
            let pairs: Vec<[u32; 2]> = geometry
                .pair_list()
                .iter()
                .map(|p| [u32::from(p.tx), u32::from(p.rx)])
                .collect();
            self.queue
                .write_buffer(&buffers.elements, 0, bytemuck::cast_slice(&elements));
            self.queue
                .write_buffer(&buffers.pairs, 0, bytemuck::cast_slice(&pairs));
        }
        let Some(buffers) = &self.buffers else {
            return Err(GpuError::Failed(Message::new(
                "자원을 만들지 못했다",
                "could not create the resources",
            )));
        };

        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &buffers.signals,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(frame.iq()),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(shape.n_samples * 8),
                rows_per_image: Some(shape.n_pairs),
            },
            wgpu::Extent3d {
                width: shape.n_samples,
                height: shape.n_pairs,
                depth_or_array_layers: 1,
            },
        );

        let origin = grid.origin();
        let per_slab = nz.div_ceil(slabs.max(1)).next_multiple_of(WORKGROUP[2]);
        let mut z = 0;
        while z < nz {
            let raw = ParamsRaw {
                grid: [nx, ny, nz, shape.n_pairs],
                origin: [
                    origin.x.value() as f32,
                    origin.y.value() as f32,
                    origin.z.value() as f32,
                    grid.voxel().value() as f32,
                ],
                wave: [
                    (1.0 / calibration.velocity().value()) as f32,
                    calibration.zero_time().value() as f32,
                    frame.sample_rate().value() as f32,
                    shape.n_samples as f32,
                ],
                slab: [z, 0, 0, 0],
            };
            // 큐에 쓴 값은 다음 제출보다 먼저 적용된다
            self.queue
                .write_buffer(&self.params, 0, bytemuck::bytes_of(&raw));
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("contomo das"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("contomo das"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &buffers.bind, &[]);
                pass.dispatch_workgroups(
                    nx.div_ceil(WORKGROUP[0]),
                    ny.div_ceil(WORKGROUP[1]),
                    per_slab.div_ceil(WORKGROUP[2]),
                );
            }
            self.wait(self.queue.submit([encoder.finish()]))?;
            z += per_slab;
        }

        // 볼륨을 CPU로 읽어 온다
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("contomo das readback"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &buffers.volume,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffers.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(buffers.padded_row),
                    rows_per_image: Some(ny),
                },
            },
            wgpu::Extent3d {
                width: nx,
                height: ny,
                depth_or_array_layers: nz,
            },
        );
        let submission = self.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffers
            .readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                // 받는 쪽이 사라졌으면 결과를 쓸 곳이 없으므로 버린다
                let _ = tx.send(result);
            });
        self.wait(submission)?;
        rx.recv().map_err(failed)?.map_err(failed)?;

        let row_bytes = nx as usize * 4;
        let mut data = Vec::with_capacity(grid.voxel_count());
        {
            let mapped = buffers
                .readback
                .slice(..)
                .get_mapped_range()
                .map_err(failed)?;
            for row in mapped.chunks_exact(buffers.padded_row as usize) {
                let (texels, _) = row[..row_bytes].as_chunks::<4>();
                data.extend(texels.iter().map(|t| f32::from_le_bytes(*t)));
            }
        }
        buffers.readback.unmap();

        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(failed(error));
        }
        Volume::new(*grid, data).map_err(|e| GpuError::Failed(Message::of(&e)))
    }
}
