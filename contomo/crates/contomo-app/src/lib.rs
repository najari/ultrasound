//! ConTomo 화면 프로그램. egui에 의존하는 크레이트는 이것 하나다(NFR-15).
//!
//! 화면은 공통 틀(UI-01), 실시간 화면(UI-05), 파형 화면(UI-02), 설정 화면(UI-03)이다. 맵과
//! 분석 화면은 탭만 있고 내용은 뒤 단계에서 만든다.

#![forbid(unsafe_code)]

mod selfshot;

pub mod activity;
pub mod engine;
pub mod export;
pub mod fonts;
pub mod i18n;
pub mod slices;
pub mod state;
pub mod storage;
pub mod ui;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use contomo_render::view3d::{
    Colormap as Colormap3d, CutPlane, OrbitCamera, ViewParams, VolumeRenderer, optional_features,
};
use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};

use contomo_core::Message;

use crate::engine::{Command, EngineHandle};
use crate::state::{Action, AppState, Settings, Status};

/// 설정을 저장하는 이름
const SETTINGS_KEY: &str = "settings";
/// 뷰 배치를 저장하는 이름(UI-11)
const VIEWS_KEY: &str = "views";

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
    /// 보고서 그림으로 담으려고 받은 창의 화면과, 그때의 배율과 청
    captured: Captured,
    /// 다른 스레드에서 한 내보내기와 보고서 만들기의 결과: 쓴 자리 또는 실패한 까닭
    finished: (Sender<Finished>, Receiver<Finished>),
    /// GPU의 이름과 백엔드. 기록 묶음에 적는다.
    gpu_name: Option<String>,
}

/// 다른 스레드에서 한 일의 결과: 쓴 자리와 경고, 또는 실패한 까닭
type Finished = Result<(PathBuf, Option<Message>), Message>;

/// 화면을 받는 콜백과 앱이 함께 쥐는 자리
type Captured = Arc<std::sync::Mutex<Vec<(Arc<egui::ColorImage>, f32, state::CaptureRequest)>>>;

impl ContomoApp {
    /// `open`은 시작하자마자 열 파일이다. `log_dir`은 동작 기록을 남기는 폴더다.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        open: Option<PathBuf>,
        log_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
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
        state.log_dir = log_dir;
        // 끌어 바꾼 배치를 되살린다. 뷰가 빠졌거나 다른 배치의 것이면 처음 모양을 쓴다.
        if let Some(views) = cc
            .storage
            .and_then(|storage| eframe::get_value::<ui::tiles::ViewTree>(storage, VIEWS_KEY))
            .filter(|views| ui::tiles::is_complete(views, settings.layout))
        {
            state.views = views;
        }
        let gpu_name = cc.wgpu_render_state.as_ref().map(|render_state| {
            let info = render_state.adapter.get_info();
            format!("{} ({:?}, {})", info.name, info.backend, info.driver)
        });
        tracing::info!(
            "시작: ConTomo {} · {} {} · GPU {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            gpu_name.as_deref().unwrap_or("없음")
        );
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
            captured: Captured::default(),
            finished: channel(),
            gpu_name,
        };
        if let Some(path) = open {
            app.send(Command::Open(path));
        }
        Ok(app)
    }

    fn send(&mut self, command: Command) {
        if self.engine.commands.send(command).is_err() {
            self.state.status = Status::Error(Message::new(
                "처리 스레드가 끝났다. 프로그램을 다시 실행한다",
                "The processing thread has stopped. Restart the program",
            ));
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
        if !matches!(
            state.tab,
            state::Tab::Live | state::Tab::Map | state::Tab::Analysis
        ) {
            return;
        }
        let Some(shown) = state.shown_3d() else {
            return;
        };
        if gpu.uploaded != Some(shown.key()) {
            if let Err(reason) = gpu.renderer.upload_volume(shown.volume()) {
                state.status = Status::Error(Message::of(&reason));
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

impl ContomoApp {
    /// 오래 걸릴 수 있는 일(대화상자, 파일 쓰기)을 다른 스레드에서 한다. `work`가 `None`을
    /// 돌려주면 사용자가 대화상자를 닫은 것이다. 결과는 상태줄에 나온다.
    fn in_background(
        &self,
        ctx: &egui::Context,
        work: impl FnOnce() -> Option<Finished> + Send + 'static,
    ) {
        let (done, ctx) = (self.finished.0.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("contomo-export".to_owned())
            .spawn(move || {
                if let Some(result) = work() {
                    // 창이 먼저 닫혔으면 받을 곳이 없다
                    let _ = done.send(result);
                    ctx.request_repaint();
                }
            });
        if spawned.is_err() {
            log_dialog_failure();
        }
    }

    /// 내보낼 것을 모은 뒤, 자리를 묻고 쓴다(DAT-06).
    fn export(&mut self, ctx: &egui::Context, kind: state::ExportKind) {
        match kind {
            state::ExportKind::ThicknessCsv => {
                let Some((grid, map, coverage)) = self.state.thickness_source() else {
                    return;
                };
                self.in_background(ctx, move || {
                    let path = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .set_file_name("thickness.csv")
                        .save_file()?;
                    let text =
                        export::thickness_csv(&grid, &map, coverage.as_deref().map(Vec::as_slice));
                    let written = std::fs::write(&path, text)
                        .map_err(|e| Message::prefixed(path.display(), &Message::of(&e)));
                    Some(written.map(|()| (path, None)))
                });
            }
            state::ExportKind::VolumeNpy => {
                let Some(shown) = self.state.shown_3d() else {
                    return;
                };
                self.in_background(ctx, move || {
                    let path = rfd::FileDialog::new()
                        .add_filter("NumPy", &["npy"])
                        .set_file_name("volume.npy")
                        .save_file()?;
                    Some(export::write_volume_npy(&path, shown.volume()).map(|()| (path, None)))
                });
            }
            state::ExportKind::FiguresPng => {
                let figures = self.state.figures.clone();
                self.in_background(ctx, move || {
                    let dir = rfd::FileDialog::new().pick_folder()?;
                    Some(export::write_figures(&dir, &figures).map(|_| (dir, None)))
                });
            }
        }
    }

    /// 보고서 PDF를 만든다(RPT-02). 문서는 지금 만들고, 자리를 묻고 쓰는 일은 다른 스레드에서
    /// 한다. 글꼴은 화면과 같은 한글 글꼴을 쓴다.
    fn make_report(&self, ctx: &egui::Context) {
        let lang = self.state.settings.lang;
        let today = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let report = ui::document(&self.state, lang, today);
        let name = if self.state.details.info.name.is_empty() {
            "report.pdf".to_owned()
        } else {
            format!("{}.pdf", self.state.details.info.name)
        };
        self.in_background(ctx, move || {
            let path = rfd::FileDialog::new()
                .add_filter("PDF", &["pdf"])
                .set_file_name(name)
                .save_file()?;
            Some(export::write_report(&report, &path))
        });
    }

    /// 기록 묶음(ZIP)을 내보낸다. 자리를 묻고 쓰는 일은 다른 스레드에서 한다.
    fn export_log(&self, ctx: &egui::Context) {
        let Some(dir) = self.state.log_dir.clone() else {
            return;
        };
        let system = activity::system_text(self.gpu_name.as_deref(), &self.state.settings);
        tracing::info!("기록 묶음을 내보낸다");
        self.in_background(ctx, move || {
            let path = rfd::FileDialog::new()
                .add_filter("ZIP", &["zip"])
                .set_file_name("contomo-log.zip")
                .save_file()?;
            Some(activity::write_bundle(&dir, &path, &system).map(|()| (path, None)))
        });
    }

    /// 창의 화면을 받아 두게 한다. 다음 프레임에 `logic`이 청한 자리를 오려 그림으로 만든다.
    fn capture(&self, ctx: &egui::Context, request: state::CaptureRequest) {
        let slot = Arc::clone(&self.captured);
        let scale = ctx.pixels_per_point();
        let wake = ctx.clone();
        ctx.request_screenshot(move |screen| {
            if let Ok(mut slot) = slot.lock() {
                slot.push((screen, scale, request));
            }
            wake.request_repaint();
        });
    }
}

/// 대화상자 스레드를 만들지 못하면 할 수 있는 일이 없다. 다음에 다시 누르면 된다.
fn log_dialog_failure() {}

impl eframe::App for ContomoApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.engine.events.try_recv() {
            self.state.apply(event);
        }
        // 받아 둔 화면에서 청한 자리를 오려 보고서 그림으로 만든다
        let taken: Vec<_> = self
            .captured
            .lock()
            .map(|mut slot| slot.drain(..).collect())
            .unwrap_or_default();
        for (screen, scale, request) in taken {
            if let Some(figure) = state::Figure::from_screen(&screen, scale, request) {
                self.state.figures.push(figure);
            }
        }
        while let Ok(done) = self.finished.1.try_recv() {
            self.state.status = match done {
                Ok((path, None)) => Status::Saved(path),
                Ok((path, Some(warning))) => {
                    Status::Error(warning.then(&Message::same(path.display().to_string())))
                }
                Err(reason) => Status::Error(reason),
            };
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
                Action::Capture(request) => self.capture(ui.ctx(), *request),
                Action::PickReport => self.make_report(ui.ctx()),
                Action::Export(kind) => self.export(ui.ctx(), kind),
                Action::ExportLog => self.export_log(ui.ctx()),
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, SETTINGS_KEY, &self.state.settings);
        eframe::set_value(storage, VIEWS_KEY, &self.state.views);
    }
}

/// 창을 띄운다. `open`은 시작하자마자 열 파일이다.
pub fn run(open: Option<PathBuf>) -> eframe::Result {
    // 기록 파일을 만들지 못해도 프로그램은 돈다. 설정 화면에 기록하지 않는다고 나온다.
    let dir = activity::default_dir();
    let log_dir = activity::start(&dir).ok().map(|()| dir);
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
    let result = eframe::run_native(
        "contomo",
        options,
        Box::new(move |cc| Ok(Box::new(ContomoApp::new(cc, open, log_dir)?))),
    );
    match &result {
        Ok(()) => tracing::info!("끝"),
        Err(e) => tracing::error!("창을 띄우지 못했다: {}", activity::scrub(&e.to_string())),
    }
    result
}
