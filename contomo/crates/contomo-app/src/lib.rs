//! ConTomo 화면 프로그램. egui에 의존하는 크레이트는 이것 하나다(NFR-15).
//!
//! 화면은 공통 틀(UI-01), 실시간 화면(UI-05), 파형 화면(UI-02), 설정 화면(UI-03)이다. 맵과
//! 분석 화면은 탭만 있고 내용은 뒤 단계에서 만든다.

#![forbid(unsafe_code)]

pub mod engine;
pub mod fonts;
pub mod i18n;
pub mod slices;
pub mod state;
pub mod storage;
pub mod ui;

use std::path::PathBuf;

use eframe::egui;

use crate::engine::{Command, EngineHandle};
use crate::state::{Action, AppState, Settings, Status};

/// 설정을 저장하는 이름
const SETTINGS_KEY: &str = "settings";

/// eframe 앱. 상태를 쥐고 처리 스레드와 채널로 이야기한다.
pub struct ContomoApp {
    state: AppState,
    engine: EngineHandle,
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
        let mut app = Self {
            state: AppState::new(settings, font),
            engine,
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

/// 대화상자 스레드를 만들지 못하면 할 수 있는 일이 없다. 다음에 다시 누르면 된다.
fn log_dialog_failure() {}

impl eframe::App for ContomoApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.engine.events.try_recv() {
            self.state.apply(event);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui::draw(ui, &mut self.state);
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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ConTomo")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([1024.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        "contomo",
        options,
        Box::new(move |cc| Ok(Box::new(ContomoApp::new(cc, open)?))),
    )
}
