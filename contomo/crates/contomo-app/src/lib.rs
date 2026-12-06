//! ConTomo 화면 프로그램. egui에 의존하는 크레이트는 이것 하나다(NFR-15).
//!
//! 화면은 공통 틀(UI-01), 실시간 화면(UI-05), 파형 화면(UI-02), 설정 화면(UI-03)이다. 맵과
//! 분석 화면은 탭만 있고 내용은 뒤 단계에서 만든다.

#![forbid(unsafe_code)]

mod selfshot;

pub mod engine;
pub mod fonts;
pub mod i18n;
pub mod slices;
pub mod state;
pub mod storage;
pub mod ui;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use contomo_render::view3d::{
    Colormap as Colormap3d, CutPlane, OrbitCamera, ViewParams, VolumeRenderer, optional_features,
};
use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};

use crate::engine::{Command, EngineHandle};
use crate::state::{Action, AppState, Settings, Status};

/// 설정을 저장하는 이름
const SETTINGS_KEY: &str = "settings";

/// 3D 뷰를 그리는 쪽(UI-07). eframe의 GPU 장치에서 화면 밖 텍스처에 그리고, 그 텍스처를
/// egui에 등록해 화면이 그림으로 띄우게 한다.
struct Gpu3d {
    render_state: egui_wgpu::RenderState,
    renderer: VolumeRenderer,
    texture: Option<egui::TextureId>,
    /// 올려 둔 볼륨이 무엇인지
    uploaded: Option<(u8, u64)>,
    /// 올려 둔 볼륨의 최댓값. 표시 범위의 0 dB다.
    max_value: f32,
    /// 마지막으로 그린 조건. 같으면 다시 그리지 않는다.
    drawn: Option<(OrbitCamera, ViewParams, (u32, u32))>,
    /// 조작하는 동안 마지막으로 그린 때
    last_draw: Option<Instant>,
}

/// 3D 그림이 이 시간 안에 다시 바뀌면 이어서 바뀌는 것으로 본다.
const REDRAW_GAP: std::time::Duration = std::time::Duration::from_millis(250);

/// eframe 앱. 상태를 쥐고 처리 스레드와 채널로 이야기한다.
pub struct ContomoApp {
    state: AppState,
    engine: EngineHandle,
    gpu3d: Option<Gpu3d>,
    /// 진단용: 화면을 그림으로 저장하고 끝낸다.
    shot: Option<selfshot::SelfShot>,
}

impl ContomoApp {
    /// `open`은 시작하자마자 열 파일이다.
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Result<Self, String> {
        let settings: Settings = cc
            .storage
            .and_then(|storage| eframe::get_value(storage, SETTINGS_KEY))
            .unwrap_or_default();
        let (font, bytes) = fonts::load();
        if let Some(bytes) = bytes {
            fonts::install(&cc.egui_ctx, bytes);
        }
        ui::apply_density(&cc.egui_ctx, settings.density);

        let wake = cc.egui_ctx.clone();
        let options = engine::EngineOptions {
            work_root: Some(engine::default_work_root()),
            ..engine::EngineOptions::default()
        };
        let engine = engine::spawn_with(options, move || wake.request_repaint())
            .map_err(|e| format!("처리 스레드를 만들지 못했다: {e}"))?;
        let mut state = AppState::new(settings, font);
        let gpu3d = cc.wgpu_render_state.clone().map(|render_state| Gpu3d {
            renderer: VolumeRenderer::new(&render_state.device, &render_state.queue),
            render_state,
            texture: None,
            uploaded: None,
            max_value: 1.0,
            drawn: None,
            last_draw: None,
        });
        state.view3d.unavailable = gpu3d.is_none();
        let mut app = Self {
            state,
            engine,
            gpu3d,
            shot: selfshot::SelfShot::from_env(),
        };
        if let Some(path) = open {
            app.send(Command::Open(path));
        }
        Ok(app)
    }

    fn send(&mut self, command: Command) {
        if self.engine.commands.send(command).is_err() {
            self.state.status = Status::Error("처리 스레드가 끝났다".to_owned());
        }
    }

    /// 파일을 고르는 대화상자를 다른 스레드에서 띄운다. 고르면 명령이 처리 스레드로 간다.
    fn pick(&self, ctx: &egui::Context, save: bool) {
        let commands = self.engine.commands.clone();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("contomo-dialog".to_owned())
            .spawn(move || {
                let dialog = rfd::FileDialog::new();
                let command = if save {
                    dialog
                        .add_filter("ConTomo", &["contomo"])
                        .set_file_name("project.contomo")
                        .save_file()
                        .map(Command::Save)
                } else {
                    dialog
                        .add_filter("ConTomo, CSV, NPY", &["contomo", "csv", "npy"])
                        .pick_file()
                        .map(Command::Open)
                };
                if let Some(command) = command {
                    // 창이 먼저 닫혔으면 받을 곳이 없다
                    let _ = commands.send(command);
                    ctx.request_repaint();
                }
            });
        if spawned.is_err() {
            log_dialog_failure();
        }
    }
}

impl ContomoApp {
    /// 3D 뷰를 그린다. 화면을 그린 뒤, egui가 화면에 내보내기 전에 부른다. 그래서 이번
    /// 프레임의 조작이 이번 프레임의 그림에 들어간다.
    fn draw_3d(&mut self, ctx: &egui::Context) {
        let (Some(gpu), state) = (&mut self.gpu3d, &mut self.state) else {
            return;
        };
        // 3D 뷰가 없는 화면에서는 그리지 않는다
        if !matches!(state.tab, state::Tab::Live | state::Tab::Map) {
            return;
        }
        let Some(shown) = state.shown_3d() else {
            return;
        };
        if gpu.uploaded != Some(shown.key()) {
            if let Err(reason) = gpu.renderer.upload_volume(shown.volume()) {
                state.status = Status::Error(reason.to_string());
                return;
            }
            gpu.uploaded = Some(shown.key());
            gpu.max_value = shown.volume().max();
            gpu.drawn = None;
        }
        let [width, height] = state.view3d.wanted;
        if width == 0 || height == 0 {
            return;
        }
        // 돌리는 동안에는 절반 해상도로 그려 반응 속도를 지킨다(설계 문서 8.2절)
        let size = if state.view3d.interacting {
            ((width / 2).max(1), (height / 2).max(1))
        } else {
            (width, height)
        };
        let camera = state.view3d.camera;
        let cursor = state
            .cursor_3d()
            .map(|p| [p.x.value() as f32, p.y.value() as f32, p.z.value() as f32]);
        let cut = match (state.view3d.cut, cursor) {
            (Some(axis), Some(at)) => {
                let position = match axis {
                    contomo_render::view3d::Axis::X => at[0],
                    contomo_render::view3d::Axis::Y => at[1],
                    contomo_render::view3d::Axis::Z => at[2],
                };
                Some(CutPlane::facing(axis, position, &camera))
            }
            _ => None,
        };
        let params = ViewParams {
            mode: state.view3d.mode,
            colormap: match state.display.colormap {
                slices::Colormap::Heat => Colormap3d::Heat,
                slices::Colormap::Gray => Colormap3d::Gray,
                slices::Colormap::Viridis => Colormap3d::Viridis,
                slices::Colormap::Jet => Colormap3d::Jet,
            },
            gain_db: state.display.digital_gain_db,
            range_db: state.display.range_db,
            max_value: gpu.max_value,
            threshold: state.view3d.threshold,
            opacity: state.view3d.opacity,
            cut,
            cursor_m: cursor,
            ..ViewParams::default()
        };
        if gpu.drawn == Some((camera, params, size)) {
            // 그림이 한동안 바뀌지 않았으면 속도 표시를 지운다
            if gpu.last_draw.is_none_or(|at| at.elapsed() > REDRAW_GAP) {
                state.view3d.interval_ms = None;
                gpu.last_draw = None;
            }
            return;
        }
        let resized = gpu.renderer.resize(size.0, size.1);
        if resized || gpu.texture.is_none() {
            let device = &gpu.render_state.device;
            let view = gpu.renderer.target_view();
            let mut painter = gpu.render_state.renderer.write();
            match gpu.texture {
                Some(id) => painter.update_egui_texture_from_wgpu_texture(
                    device,
                    view,
                    wgpu::FilterMode::Linear,
                    id,
                ),
                None => {
                    gpu.texture = Some(painter.register_native_texture(
                        device,
                        view,
                        wgpu::FilterMode::Linear,
                    ));
                    // 이번 프레임의 화면은 그림 없이 그렸다. 한 번 더 그린다.
                    ctx.request_repaint();
                }
            }
        }
        gpu.renderer.render(&camera, &params);
        gpu.drawn = Some((camera, params, size));
        state.view3d.texture = gpu.texture;

        // 그림이 이어서 바뀌는 동안(돌리거나 확대하는 동안) 그 간격을 잰다. 3D 뷰에 초당
        // 장수로 보인다(AT-09).
        let now = Instant::now();
        match gpu.last_draw {
            Some(before) if now - before <= REDRAW_GAP => {
                let ms = (now - before).as_secs_f32() * 1.0e3;
                // 조금씩 따라가게 해서 숫자가 떨리지 않게 한다
                let smoothed = state
                    .view3d
                    .interval_ms
                    .map_or(ms, |old| old + 0.1 * (ms - old));
                state.view3d.interval_ms = Some(smoothed);
            }
            _ => state.view3d.interval_ms = None,
        }
        gpu.last_draw = Some(now);
    }
}

/// 대화상자 스레드를 만들지 못하면 할 수 있는 일이 없다. 다음에 다시 누르면 된다.
fn log_dialog_failure() {}

impl eframe::App for ContomoApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.engine.events.try_recv() {
            self.state.apply(event);
        }
        if let Some(shot) = &mut self.shot {
            for command in shot.step(_ctx, &mut self.state) {
                if self.engine.commands.send(command).is_err() {
                    break;
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui::draw(ui, &mut self.state);
        self.draw_3d(ui.ctx());
        for action in std::mem::take(&mut self.state.outbox) {
            match action {
                Action::Engine(command) => self.send(command),
                Action::PickOpen => self.pick(ui.ctx(), false),
                Action::PickSave => self.pick(ui.ctx(), true),
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, SETTINGS_KEY, &self.state.settings);
    }
}

/// 창을 띄운다. `open`은 시작하자마자 열 파일이다.
pub fn run(open: Option<PathBuf>) -> eframe::Result {
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ConTomo")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([1024.0, 640.0]),
        ..Default::default()
    };
    // eframe의 기본 장치 설정에 3D 뷰가 쓰는 선형 필터링 기능만 더한다. 장치가 그 기능을
    // 주지 않으면 렌더러가 셰이더에서 직접 보간한다.
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let base = Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = base(adapter);
            descriptor.required_features |= optional_features(adapter);
            descriptor
        });
    }
    eframe::run_native(
        "contomo",
        options,
        Box::new(move |cc| Ok(Box::new(ContomoApp::new(cc, open)?))),
    )
}
