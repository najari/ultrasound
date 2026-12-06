//! 0단계 확인용 창 프로그램.
//!
//! ```text
//! cargo run --release -p contomo-app --example spike_window
//! ```
//!
//! 한 창에서 PRD 8.1절의 확인 항목을 본다.
//!
//! - 처리 스레드가 볼륨을 재구성하고, 화면이 그 3D 텍스처를 그린다
//! - 3D 뷰는 화면 밖 텍스처를 `egui::Image`로, 단면은 `egui_plot`의 `PlotImage`로 띄운다
//! - 한글 글꼴을 등록하고 메모 칸에서 한글 입력을 확인한다
//! - 3D 뷰에서 끌기, 두 손가락 확대, 길게 누르기를 세어 보여 준다
//!
//! 처리 스레드는 기본으로 자기 장치를 따로 만든다. 환경 변수 `CONTOMO_SPIKE_DEVICE=shared`를
//! 주면 eframe의 장치를 같이 쓰는데, 이 방식은 창 크기가 바뀔 때 wgpu 오류로 끝날 수 있다
//! (`docs/spike.md`). `CONTOMO_SPIKE_SLABS`는 재구성을 나눠 제출하는 조각 수다.
//!
//! 환경 변수 `CONTOMO_SPIKE_SCREENSHOT`에 PNG 경로를 주면 몇 초 돌린 뒤 화면을
//! 그 파일로 저장하고, 측정값을 출력하고 끝난다. 사람이 없이 돌릴 때 쓴다.
//!
//! 제품 코드가 아니다. 화면 문자열을 코드에 직접 쓴 것도 이 예제에서만이다.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use contomo_recon::spike::{
    ArrayLayout, DasPipeline, Grid, Scene, WaveParams, cpu_das_voxel, create_volume_texture,
    optional_features, read_volume, synth_frame, write_volume,
};
use contomo_render::spike::{
    Mode, OrbitCamera, Sampling, ViewParams, ViewSlot, VolumeRenderer, create_target,
};
use crossbeam_channel::{Receiver, Sender, TryRecvError};
use eframe::egui;
use eframe::egui_wgpu;
use glam::Vec3;

const N_SAMPLES: u32 = 2048;
/// 장치를 같이 쓸 때의 볼륨 텍스처 수. 처리 스레드가 쓰는 장과 화면이 읽는 장이 겹치지
/// 않게 세 장을 돌려 쓴다.
const RING: usize = 3;
/// 스크린숏을 찍기 전에 돌리는 시간
const SELF_CHECK_RUN: Duration = Duration::from_secs(6);
/// 재구성을 나눠 제출하는 조각 수의 기본값. 근거는 docs/spike.md의 측정이다.
const DEFAULT_SLABS: u32 = 5;

/// 화면이 처리 스레드에 보내는 명령
enum Command {
    Running(bool),
    /// 초당 볼륨 수의 상한. `None`이면 쉬지 않고 돈다.
    Rate(Option<f32>),
    /// 볼륨 하나를 몇 조각으로 나눠 제출할지
    Slabs(u32),
}

/// 처리 스레드가 쓰는 GPU 장치
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeviceMode {
    /// eframe이 만든 장치를 같이 쓴다. 볼륨은 텍스처째로 넘어간다.
    Shared,
    /// 처리 스레드가 자기 장치를 따로 만든다. 볼륨은 CPU 배열로 넘어간다.
    Separate,
}

/// 재구성한 볼륨을 화면에 넘기는 방법
enum Delivered {
    /// 같이 쓰는 텍스처 가운데 몇 번째인지
    Slot(usize),
    /// CPU로 읽어 온 볼륨
    Data(Vec<f32>),
}

/// 처리 스레드가 재구성 결과를 쓰는 곳
enum Output {
    Ring(Vec<wgpu::BindGroup>),
    Private {
        texture: wgpu::Texture,
        target: wgpu::BindGroup,
    },
}

/// 처리 스레드가 화면에 보내는 결과
enum Event {
    VolumeReady {
        volume: Delivered,
        seq: u64,
        synth_ms: f32,
        recon_ms: f32,
        readback_ms: f32,
    },
    Failed(String),
}

/// 시각 `t`에서의 가상 시편. 점 반사체 하나가 원을 그리며 돌고, 하나는 서 있다.
fn scene_at(t: f32) -> Scene {
    Scene {
        reflectors_m: vec![
            [
                0.10 * t.cos(),
                0.05 * t.sin(),
                0.30 + 0.05 * (0.5 * t).sin(),
            ],
            [-0.08, 0.02, 0.55],
        ],
        backwall_depth_m: Some(0.8),
        noise: 0.02,
    }
}

struct Worker {
    device: wgpu::Device,
    queue: wgpu::Queue,
    das: DasPipeline,
    output: Output,
    layout: ArrayLayout,
    wave: WaveParams,
    grid: Grid,
    commands: Receiver<Command>,
    events: Sender<Event>,
    repaint: egui::Context,
    slabs: u32,
}

impl Worker {
    fn run(self) {
        if let Err(reason) = self.run_inner() {
            // 화면이 먼저 끝났으면 받을 곳이 없다
            let _ = self.events.send(Event::Failed(reason));
            self.repaint.request_repaint();
        }
    }

    fn run_inner(&self) -> Result<(), String> {
        let mut running = true;
        let mut rate: Option<f32> = None;
        let mut slabs = self.slabs;
        let mut seq = 0u64;
        let mut slot = 0usize;
        let started = Instant::now();

        loop {
            loop {
                let command = if running {
                    match self.commands.try_recv() {
                        Ok(c) => c,
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return Ok(()),
                    }
                } else {
                    // 멈춘 동안에는 다음 명령을 기다린다
                    match self.commands.recv() {
                        Ok(c) => c,
                        Err(_) => return Ok(()),
                    }
                };
                match command {
                    Command::Running(on) => running = on,
                    Command::Rate(r) => rate = r,
                    Command::Slabs(n) => slabs = n,
                }
            }

            let cycle = Instant::now();
            let scene = scene_at(started.elapsed().as_secs_f32());
            let frame = synth_frame(&self.layout, &self.wave, &scene, N_SAMPLES);
            let synth_ms = cycle.elapsed().as_secs_f32() * 1e3;

            let gpu = Instant::now();
            self.das.upload_frame(&self.queue, &frame)?;
            self.das.reconstruct_in_slabs(
                &self.device,
                &self.queue,
                &self.grid,
                &self.wave,
                match &self.output {
                    Output::Ring(ring) => &ring[slot],
                    Output::Private { target, .. } => target,
                },
                slabs,
            )?;
            let recon_ms = gpu.elapsed().as_secs_f32() * 1e3;

            let readback = Instant::now();
            let volume = match &self.output {
                Output::Ring(_) => Delivered::Slot(slot),
                Output::Private { texture, .. } => {
                    Delivered::Data(read_volume(&self.device, &self.queue, texture, &self.grid)?)
                }
            };
            let readback_ms = readback.elapsed().as_secs_f32() * 1e3;
            // 용량 1인 채널이다. 화면이 앞의 볼륨을 받아 갈 때까지 여기서 기다리므로
            // 화면이 읽는 텍스처에 덮어쓰는 일이 없다.
            let ready = Event::VolumeReady {
                volume,
                seq,
                synth_ms,
                recon_ms,
                readback_ms,
            };
            if self.events.send(ready).is_err() {
                return Ok(());
            }
            self.repaint.request_repaint();
            slot = (slot + 1) % RING;
            seq += 1;

            if let Some(per_second) = rate {
                let period = Duration::from_secs_f32(1.0 / per_second.max(0.1));
                if let Some(rest) = period.checked_sub(cycle.elapsed()) {
                    std::thread::sleep(rest);
                }
            }
        }
    }
}

/// egui에 등록한 화면 밖 텍스처
struct Target {
    view: wgpu::TextureView,
    id: egui::TextureId,
    size: [u32; 2],
}

/// 뷰 하나: 그릴 자리, 원하는 크기, 지금의 텍스처
struct ViewPane {
    slot: ViewSlot,
    wanted: [u32; 2],
    target: Option<Target>,
}

impl ViewPane {
    /// 원하는 크기와 텍스처의 크기가 다르면 텍스처를 다시 만든다. 다시 만들었으면 `true`.
    fn ensure_target(&mut self, state: &egui_wgpu::RenderState) -> bool {
        if self.wanted[0] == 0 || self.wanted[1] == 0 {
            return false;
        }
        if self.target.as_ref().is_some_and(|t| t.size == self.wanted) {
            return false;
        }
        let texture = create_target(&state.device, self.wanted[0], self.wanted[1]);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut renderer = state.renderer.write();
        let id = match self.target.take() {
            Some(old) => {
                renderer.update_egui_texture_from_wgpu_texture(
                    &state.device,
                    &view,
                    wgpu::FilterMode::Linear,
                    old.id,
                );
                old.id
            }
            None => {
                renderer.register_native_texture(&state.device, &view, wgpu::FilterMode::Linear)
            }
        };
        self.target = Some(Target {
            view,
            id,
            size: self.wanted,
        });
        true
    }
}

/// 최근 값 몇 개를 모아 중앙값을 낸다.
#[derive(Default)]
struct Recent {
    values: Vec<f32>,
}

impl Recent {
    const KEEP: usize = 240;

    fn push(&mut self, v: f32) {
        if self.values.len() == Self::KEEP {
            self.values.remove(0);
        }
        self.values.push(v);
    }

    fn quantile(&self, q: f32) -> Option<f32> {
        if self.values.is_empty() {
            return None;
        }
        let mut sorted = self.values.clone();
        sorted.sort_by(f32::total_cmp);
        Some(sorted[((sorted.len() - 1) as f32 * q).round() as usize])
    }

    fn text(&self) -> String {
        match (self.quantile(0.5), self.quantile(0.95)) {
            (Some(m), Some(p)) => format!("{m:.1} / {p:.1} ms"),
            _ => "—".to_owned(),
        }
    }
}

/// 터치와 포인터 조작을 센 값
#[derive(Default)]
struct Gestures {
    drag_frames: u32,
    pinch_frames: u32,
    long_presses: u32,
    max_touches: usize,
    touch_screen: bool,
}

/// 입력기(IME) 이벤트를 센 값
#[derive(Default)]
struct ImeCounts {
    preedit: u32,
    commit: u32,
}

struct SelfCheck {
    path: PathBuf,
    started: Instant,
    requested: bool,
}

struct SpikeApp {
    state: egui_wgpu::RenderState,
    renderer: VolumeRenderer,
    volumes: Vec<wgpu::BindGroup>,
    /// 장치를 따로 쓸 때 화면 쪽에서 볼륨을 올려 두는 텍스처
    uploaded: Option<wgpu::Texture>,
    device_mode: DeviceMode,
    grid: Grid,
    base_gain: f32,

    commands: Sender<Command>,
    events: Receiver<Event>,
    current: Option<usize>,
    last_seq: u64,
    received: u64,
    failure: Option<String>,

    view3d: ViewPane,
    slice: ViewPane,
    camera: OrbitCamera,
    slice_y: f32,
    gain: f32,
    dirty: bool,

    running: bool,
    limit_rate: bool,
    slabs: u32,
    memo: String,
    font_source: String,
    hangul_ok: Option<bool>,
    adapter: String,
    gestures: Gestures,
    ime: ImeCounts,

    recon_ms: Recent,
    readback_ms: Recent,
    upload_ms: Recent,
    synth_ms: Recent,
    interval_ms: Recent,
    cpu_ms: Recent,
    last_volume_at: Option<Instant>,
    frames: u64,
    last_frame_at: Option<Instant>,
    volume_period_ms: Recent,

    self_check: Option<SelfCheck>,
}

/// 한글 글꼴을 찾아 읽는다. `assets/fonts`에 넣은 파일이 먼저고, 없으면 운영체제의 글꼴을 쓴다.
fn load_korean_font() -> Option<(String, Vec<u8>)> {
    let bundled = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(&bundled)
        .map(|dir| {
            let mut found: Vec<PathBuf> = dir
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .filter(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf"))
                })
                .collect();
            found.sort();
            found
        })
        .unwrap_or_default();
    let bundled_count = candidates.len();
    candidates.extend(
        [
            "C:/Windows/Fonts/malgun.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
            "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        ]
        .map(PathBuf::from),
    );
    candidates.into_iter().enumerate().find_map(|(i, path)| {
        let bytes = std::fs::read(&path).ok()?;
        let name = path.file_name()?.to_string_lossy().into_owned();
        let origin = if i < bundled_count {
            "넣은 글꼴"
        } else {
            "운영체제 글꼴"
        };
        Some((format!("{origin}: {name}"), bytes))
    })
}

impl SpikeApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        let font_source = match load_korean_font() {
            Some((source, bytes)) => {
                use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
                cc.egui_ctx.add_font(FontInsert::new(
                    "korean",
                    egui::FontData::from_owned(bytes),
                    vec![
                        InsertFontFamily {
                            family: egui::FontFamily::Proportional,
                            priority: FontPriority::Lowest,
                        },
                        InsertFontFamily {
                            family: egui::FontFamily::Monospace,
                            priority: FontPriority::Lowest,
                        },
                    ],
                ));
                source
            }
            None => "한글 글꼴을 찾지 못했다".to_owned(),
        };

        let state = cc
            .wgpu_render_state
            .clone()
            .ok_or("eframe이 wgpu 렌더러로 뜨지 않았다")?;
        let info = state.adapter.get_info();
        let adapter = format!("{} · {:?}", info.name, info.backend);

        let grid = Grid::default_640k();
        let layout = ArrayLayout::matrix_4x8();
        let wave = WaveParams::default();

        let device_mode = match std::env::var("CONTOMO_SPIKE_DEVICE").as_deref() {
            Ok("shared") => DeviceMode::Shared,
            _ => DeviceMode::Separate,
        };
        let renderer = VolumeRenderer::new(
            &state.device,
            &state.queue,
            Sampling::best_for(&state.device),
        );
        let whole = wgpu::TextureViewDescriptor::default();
        let mut volumes = Vec::new();
        let mut uploaded = None;
        let (worker_device, worker_queue, das, output) = match device_mode {
            DeviceMode::Shared => {
                let das = DasPipeline::new(&state.device, &layout, N_SAMPLES);
                let mut ring = Vec::with_capacity(RING);
                for _ in 0..RING {
                    let view = create_volume_texture(&state.device, &grid).create_view(&whole);
                    ring.push(das.bind_target(&state.device, &view));
                    volumes.push(renderer.bind_volume(&state.device, &view));
                }
                (
                    state.device.clone(),
                    state.queue.clone(),
                    das,
                    Output::Ring(ring),
                )
            }
            DeviceMode::Separate => {
                // 같은 어댑터에서 장치를 하나 더 만든다. 화면 쪽 장치와는 큐가 따로다.
                let (device, queue) =
                    pollster::block_on(state.adapter.request_device(&wgpu::DeviceDescriptor {
                        label: Some("contomo recon device"),
                        required_features: optional_features(&state.adapter),
                        ..Default::default()
                    }))
                    .map_err(|e| format!("재구성용 장치를 만들지 못했다: {e}"))?;
                let das = DasPipeline::new(&device, &layout, N_SAMPLES);
                let texture = create_volume_texture(&device, &grid);
                let target = das.bind_target(&device, &texture.create_view(&whole));

                let shown = create_volume_texture(&state.device, &grid);
                volumes.push(renderer.bind_volume(&state.device, &shown.create_view(&whole)));
                uploaded = Some(shown);
                (device, queue, das, Output::Private { texture, target })
            }
        };
        // 색상표의 끝을 첫 장면의 점 반사체 값에 맞춘다
        let scene = scene_at(0.0);
        let frame = synth_frame(&layout, &wave, &scene, N_SAMPLES);
        let peak = cpu_das_voxel(&layout, &wave, &frame, scene.reflectors_m[0]);
        let base_gain = 1.0 / peak.max(1.0e-9);

        // 재구성을 나눠 제출하는 조각 수. 측정할 때 환경 변수로 바꾼다.
        let slabs = std::env::var("CONTOMO_SPIKE_SLABS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(DEFAULT_SLABS);

        let (command_tx, command_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::bounded(1);
        let worker = Worker {
            device: worker_device,
            queue: worker_queue,
            das,
            output,
            layout,
            wave,
            grid,
            commands: command_rx,
            events: event_tx,
            repaint: cc.egui_ctx.clone(),
            slabs,
        };
        std::thread::Builder::new()
            .name("contomo-recon".to_owned())
            .spawn(move || worker.run())
            .map_err(|e| format!("처리 스레드를 만들지 못했다: {e}"))?;

        let self_check = std::env::var_os("CONTOMO_SPIKE_SCREENSHOT").map(|path| SelfCheck {
            path: PathBuf::from(path),
            started: Instant::now(),
            requested: false,
        });

        Ok(Self {
            view3d: ViewPane {
                slot: renderer.create_view_slot(&state.device),
                wanted: [0, 0],
                target: None,
            },
            slice: ViewPane {
                slot: renderer.create_view_slot(&state.device),
                wanted: [grid.nx * 2, grid.nz * 2],
                target: None,
            },
            state,
            renderer,
            volumes,
            uploaded,
            device_mode,
            grid,
            base_gain,
            commands: command_tx,
            events: event_rx,
            current: None,
            last_seq: 0,
            received: 0,
            failure: None,
            camera: OrbitCamera::default(),
            slice_y: 0.5,
            gain: 1.0,
            dirty: true,
            running: true,
            limit_rate: false,
            slabs,
            memo: String::new(),
            font_source,
            hangul_ok: None,
            adapter,
            gestures: Gestures::default(),
            ime: ImeCounts::default(),
            recon_ms: Recent::default(),
            readback_ms: Recent::default(),
            upload_ms: Recent::default(),
            synth_ms: Recent::default(),
            interval_ms: Recent::default(),
            cpu_ms: Recent::default(),
            last_volume_at: None,
            frames: 0,
            last_frame_at: None,
            volume_period_ms: Recent::default(),
            self_check,
        })
    }

    fn send(&mut self, command: Command) {
        if self.commands.send(command).is_err() && self.failure.is_none() {
            self.failure = Some("처리 스레드가 끝났다".to_owned());
        }
    }

    fn view_params(&self, mode: Mode) -> ViewParams {
        let (min, max) = self.grid.bounds_m();
        ViewParams {
            mode,
            box_min_m: Vec3::from_array(min),
            box_max_m: Vec3::from_array(max),
            dims: [self.grid.nx, self.grid.ny, self.grid.nz],
            voxel_m: self.grid.voxel_m,
            gain: self.base_gain * self.gain,
        }
    }

    /// 지금의 볼륨을 두 뷰의 화면 밖 텍스처에 그린다.
    fn render_views(&mut self) {
        let resized =
            self.view3d.ensure_target(&self.state) | self.slice.ensure_target(&self.state);
        if !(self.dirty || resized) {
            return;
        }
        let Some(current) = self.current else {
            return;
        };
        let volume = &self.volumes[current];
        let (min, max) = self.grid.bounds_m();
        let center = 0.5 * (Vec3::from_array(min) + Vec3::from_array(max));

        if let Some(target) = &self.view3d.target {
            let aspect = target.size[0] as f32 / target.size[1] as f32;
            let params = self.view_params(Mode::MaxIntensity {
                inv_view_proj: self.camera.inv_view_proj(aspect, center),
            });
            self.renderer.render(
                &self.state.device,
                &self.state.queue,
                &self.view3d.slot,
                volume,
                &target.view,
                &params,
            );
        }
        if let Some(target) = &self.slice.target {
            let params = self.view_params(Mode::SliceXz { y: self.slice_y });
            self.renderer.render(
                &self.state.device,
                &self.state.queue,
                &self.slice.slot,
                volume,
                &target.view,
                &params,
            );
        }
        self.dirty = false;
    }

    fn print_self_check(&self) {
        println!("| 항목 | 값 |");
        println!("| --- | --- |");
        println!("| 어댑터 | {} |", self.adapter);
        println!("| 볼륨 표시 경로 | {:?} |", self.renderer.sampling());
        println!("| 글꼴 | {} |", self.font_source);
        println!(
            "| 한글 글리프 | {} |",
            match self.hangul_ok {
                Some(true) => "있음",
                Some(false) => "없음",
                None => "확인 전",
            }
        );
        println!("| 처리 스레드의 장치 | {:?} |", self.device_mode);
        println!("| 재구성을 나눠 제출하는 조각 수 | {} |", self.slabs);
        println!("| 받은 볼륨 수 | {} |", self.received);
        println!("| 그린 프레임 수 | {} |", self.frames);
        println!(
            "| 재구성(처리 스레드, 중앙값 / 95 백분위) | {} |",
            self.recon_ms.text()
        );
        println!(
            "| 볼륨 되읽기(처리 스레드, 중앙값 / 95 백분위) | {} |",
            self.readback_ms.text()
        );
        println!(
            "| 볼륨 올리기(화면 스레드, 중앙값 / 95 백분위) | {} |",
            self.upload_ms.text()
        );
        println!(
            "| 볼륨 도착 간격(중앙값 / 95 백분위) | {} |",
            self.volume_period_ms.text()
        );
        println!(
            "| 가상 시편 합성(CPU, 중앙값 / 95 백분위) | {} |",
            self.synth_ms.text()
        );
        println!(
            "| 화면 한 프레임의 CPU 시간(중앙값 / 95 백분위) | {} |",
            self.cpu_ms.text()
        );
        println!(
            "| 화면 갱신 간격(중앙값 / 95 백분위) | {} |",
            self.interval_ms.text()
        );
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.heading("ConTomo 0단계 확인");
        ui.label(&self.adapter);
        ui.label(format!("볼륨 표시 경로: {:?}", self.renderer.sampling()));
        ui.label(match self.device_mode {
            DeviceMode::Shared => "처리 스레드의 장치: 화면과 공유",
            DeviceMode::Separate => "처리 스레드의 장치: 따로",
        });
        if let Some(reason) = &self.failure {
            ui.colored_label(egui::Color32::RED, format!("오류: {reason}"));
        }
        ui.separator();

        ui.strong("재구성");
        let mut running = self.running;
        if ui.checkbox(&mut running, "계속 재구성").changed() {
            self.running = running;
            self.send(Command::Running(running));
        }
        let mut limit = self.limit_rate;
        if ui.checkbox(&mut limit, "초당 10볼륨으로 제한").changed() {
            self.limit_rate = limit;
            self.send(Command::Rate(limit.then_some(10.0)));
        }
        let mut slabs = self.slabs;
        if ui
            .add(egui::Slider::new(&mut slabs, 1..=50).text("나눠 제출하는 조각 수"))
            .changed()
        {
            self.slabs = slabs;
            self.send(Command::Slabs(slabs));
        }
        egui::Grid::new("timing").num_columns(2).show(ui, |ui| {
            ui.label("받은 볼륨");
            ui.label(format!("{} (순번 {})", self.received, self.last_seq));
            ui.end_row();
            ui.label("재구성");
            ui.label(self.recon_ms.text());
            ui.end_row();
            ui.label("볼륨 되읽기");
            ui.label(self.readback_ms.text());
            ui.end_row();
            ui.label("볼륨 올리기");
            ui.label(self.upload_ms.text());
            ui.end_row();
            ui.label("볼륨 도착 간격");
            ui.label(self.volume_period_ms.text());
            ui.end_row();
            ui.label("시편 합성(CPU)");
            ui.label(self.synth_ms.text());
            ui.end_row();
            ui.label("화면 CPU 시간");
            ui.label(self.cpu_ms.text());
            ui.end_row();
            ui.label("화면 갱신 간격");
            ui.label(self.interval_ms.text());
            ui.end_row();
        });
        ui.small("값은 최근 240개의 중앙값 / 95 백분위");
        ui.separator();

        ui.strong("표시");
        if ui
            .add(
                egui::Slider::new(&mut self.gain, 0.2..=5.0)
                    .logarithmic(true)
                    .text("밝기 배율"),
            )
            .changed()
        {
            self.dirty = true;
        }
        if ui
            .add(egui::Slider::new(&mut self.slice_y, 0.0..=1.0).text("단면의 Y 위치"))
            .changed()
        {
            self.dirty = true;
        }
        if ui.button("카메라 초기화").clicked() {
            self.camera = OrbitCamera::default();
            self.dirty = true;
        }
        ui.separator();

        ui.strong("한글 글꼴과 입력");
        ui.label(&self.font_source);
        ui.label(match self.hangul_ok {
            Some(true) => "한글 글리프: 있음",
            Some(false) => "한글 글리프: 없음",
            None => "한글 글리프: 확인 전",
        });
        ui.add(
            egui::TextEdit::multiline(&mut self.memo)
                .hint_text("여기에 한글을 입력해 본다")
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.label(format!(
            "글자 수 {} · 조합 이벤트 {} · 확정 이벤트 {}",
            self.memo.chars().count(),
            self.ime.preedit,
            self.ime.commit
        ));
        ui.separator();

        ui.strong("터치 조작(3D 뷰에서)");
        egui::Grid::new("gestures").num_columns(2).show(ui, |ui| {
            ui.label("터치 화면");
            ui.label(if self.gestures.touch_screen {
                "감지됨"
            } else {
                "감지 안 됨"
            });
            ui.end_row();
            ui.label("끌기");
            ui.label(format!("{}프레임", self.gestures.drag_frames));
            ui.end_row();
            ui.label("두 손가락 확대");
            ui.label(format!("{}프레임", self.gestures.pinch_frames));
            ui.end_row();
            ui.label("길게 누르기");
            ui.label(format!("{}회", self.gestures.long_presses));
            ui.end_row();
            ui.label("동시 터치 최대");
            ui.label(format!("{}개", self.gestures.max_touches));
            ui.end_row();
        });
    }

    fn slice_view(&mut self, ui: &mut egui::Ui) {
        ui.strong("X–Z 단면 (mm)");
        let Some(id) = self.slice.target.as_ref().map(|t| t.id) else {
            return;
        };
        let (min, max) = self.grid.bounds_m();
        let width_mm = f64::from(max[0] - min[0]) * 1e3;
        let depth_mm = f64::from(max[2] - min[2]) * 1e3;
        // 세로축은 -깊이다. 측정면(깊이 0)이 위에 오도록 한다.
        egui_plot::Plot::new("slice")
            .data_aspect(1.0)
            .x_axis_label("X")
            .y_axis_label("−깊이")
            .show(ui, |plot| {
                plot.image(egui_plot::PlotImage::new(
                    "단면",
                    id,
                    egui_plot::PlotPoint::new(0.0, -0.5 * depth_mm),
                    [width_mm as f32, depth_mm as f32],
                ));
            });
    }

    fn volume_view(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size();
        let scale = ui.ctx().pixels_per_point();
        let wanted = [
            (available.x * scale).round().max(1.0) as u32,
            (available.y * scale).round().max(1.0) as u32,
        ];
        if wanted != self.view3d.wanted {
            self.view3d.wanted = wanted;
            ui.ctx().request_repaint();
        }
        let Some(id) = self.view3d.target.as_ref().map(|t| t.id) else {
            ui.allocate_space(available);
            return;
        };
        let response = ui.add(
            egui::Image::from_texture(egui::load::SizedTexture::new(id, available))
                .sense(egui::Sense::click_and_drag()),
        );

        let touch = ui.input(|i| i.multi_touch());
        self.gestures.touch_screen |= ui.input(|i| i.has_touch_screen());
        if let Some(touch) = touch {
            self.gestures.max_touches = self.gestures.max_touches.max(touch.num_touches);
        }
        match touch {
            Some(touch) if touch.num_touches >= 2 && response.contains_pointer() => {
                self.gestures.pinch_frames += 1;
                self.camera.zoom(touch.zoom_delta);
                self.dirty = true;
            }
            _ if response.dragged() => {
                let delta = response.drag_delta();
                self.gestures.drag_frames += 1;
                self.camera.rotate(-0.01 * delta.x, 0.01 * delta.y);
                self.dirty = true;
            }
            _ => {}
        }
        if response.hovered() && touch.is_none() {
            // 휠과 터치패드 확대
            let (zoom, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y));
            let factor = zoom * (0.002 * scroll).exp();
            if (factor - 1.0).abs() > 1.0e-4 {
                self.camera.zoom(factor);
                self.dirty = true;
            }
        }
        if response.long_touched() {
            self.gestures.long_presses += 1;
        }
        if response.double_clicked() {
            self.camera = OrbitCamera::default();
            self.dirty = true;
        }
        if self.dirty {
            ui.ctx().request_repaint();
        }
    }
}

impl eframe::App for SpikeApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::VolumeReady {
                    volume,
                    seq,
                    synth_ms,
                    recon_ms,
                    readback_ms,
                } => {
                    match volume {
                        Delivered::Slot(slot) => self.current = Some(slot),
                        Delivered::Data(data) => {
                            let Some(texture) = &self.uploaded else {
                                continue;
                            };
                            let upload = Instant::now();
                            if let Err(reason) =
                                write_volume(&self.state.queue, texture, &self.grid, &data)
                            {
                                self.failure = Some(reason);
                                continue;
                            }
                            self.upload_ms.push(upload.elapsed().as_secs_f32() * 1e3);
                            self.readback_ms.push(readback_ms);
                            self.current = Some(0);
                        }
                    }
                    self.last_seq = seq;
                    self.received += 1;
                    self.recon_ms.push(recon_ms);
                    self.synth_ms.push(synth_ms);
                    let now = Instant::now();
                    if let Some(before) = self.last_volume_at.replace(now) {
                        self.volume_period_ms
                            .push((now - before).as_secs_f32() * 1e3);
                    }
                    self.dirty = true;
                }
                Event::Failed(reason) => self.failure = Some(reason),
            }
        }

        if self.hangul_ok.is_none() && ctx.cumulative_pass_nr() > 0 {
            let font = egui::FontId::proportional(14.0);
            self.hangul_ok = Some(ctx.fonts_mut(|f| f.has_glyphs(&font, "한글 입력 확인")));
        }

        ctx.input(|i| {
            for event in &i.events {
                match event {
                    egui::Event::Ime(egui::ImeEvent::Preedit { .. }) => self.ime.preedit += 1,
                    egui::Event::Ime(egui::ImeEvent::Commit(_)) => self.ime.commit += 1,
                    _ => {}
                }
            }
        });
        if let Some(seconds) = frame.info().cpu_usage {
            self.cpu_ms.push(seconds * 1e3);
        }

        if self.self_check.is_some() {
            self.camera.rotate(0.01, 0.0);
            self.dirty = true;
        }
        self.render_views();

        if let Some(check) = &mut self.self_check {
            if !check.requested && check.started.elapsed() >= SELF_CHECK_RUN {
                check.requested = true;
                let path = check.path.clone();
                let close = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |shot| {
                        let (width, height) = (shot.width(), shot.height());
                        let saved = image::save_buffer(
                            &path,
                            shot.as_raw(),
                            width as u32,
                            height as u32,
                            image::ExtendedColorType::Rgba8,
                        );
                        match saved {
                            Ok(()) => println!("스크린숏: {}", path.display()),
                            Err(e) => eprintln!("스크린숏을 저장하지 못했다: {e}"),
                        }
                        close.send_viewport_cmd(egui::ViewportCommand::Close);
                    }),
                ));
                self.print_self_check();
            }
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frames += 1;
        let now = Instant::now();
        if let Some(before) = self.last_frame_at.replace(now) {
            self.interval_ms.push((now - before).as_secs_f32() * 1e3);
        }
        egui::Panel::left("controls")
            .exact_size(330.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui));
            });
        egui::Panel::right("slice")
            .default_size(300.0)
            .show(ui, |ui| self.slice_view(ui));
        egui::CentralPanel::default().show(ui, |ui| self.volume_view(ui));
    }
}

fn main() -> eframe::Result {
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ConTomo 0단계 확인")
            .with_inner_size([1280.0, 800.0]),
        ..Default::default()
    };
    // eframe의 기본 장치 설정에 선형 필터링 기능만 더한다
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let base = Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = base(adapter);
            descriptor.required_features |= optional_features(adapter);
            descriptor
        });
    }
    eframe::run_native(
        "contomo-spike",
        options,
        Box::new(|cc| Ok(Box::new(SpikeApp::new(cc)?))),
    )
}
