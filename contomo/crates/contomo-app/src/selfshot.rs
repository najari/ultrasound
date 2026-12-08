//! 진단용: 창을 띄워 정해 둔 화면을 만든 뒤 그림으로 저장하고 끝낸다.
//!
//! 3D 뷰는 실제 창의 GPU 장치로만 그려지므로 화면 시험(`egui_kittest`)으로는 그 그림을 볼 수
//! 없다. 이 기능으로 실제 창의 화면을 파일로 받아 확인한다. 환경 변수로 켠다.
//!
//! | 환경 변수 | 값 |
//! | --- | --- |
//! | `CONTOMO_SHOT` | 저장할 PNG 파일. 이 값이 있어야 켜진다 |
//! | `CONTOMO_SHOT_SIM` | `single`, `linear`, `matrix`. 시뮬레이터를 장치로 골라 측정을 시작한다 |
//! | `CONTOMO_SHOT_MAP` | `열x행`(예: `5x3`). 격자를 만들어 모든 칸을 잰다 |
//! | `CONTOMO_SHOT_TAB` | `live`, `map`, `waveform`, `analysis`, `settings`. 보일 화면 |
//! | `CONTOMO_SHOT_3D` | `mip`, `iso`, `composite`. 3D 표시 방식 |
//! | `CONTOMO_SHOT_CUT` | `x`, `y`, `z`. 절단면 |
//! | `CONTOMO_SHOT_GATHER` | 송신 소자 번호(1부터). 파형 화면을 전체 파형 모아 보기로 바꾼다(UI-12) |
//! | `CONTOMO_SHOT_LAYOUT` | `standard`, `large3d`, `slices`. 뷰 배치(UI-11). 끝낼 때 원래 배치로 되돌린다 |
//! | `CONTOMO_SHOT_SIZE` | `너비x높이`(논리 픽셀, 예: `1400x2000`). 창 크기. 긴 설정 화면을 끝까지 찍을 때 쓴다 |
//! | `CONTOMO_SHOT_SPIN` | 초. 그림을 받기 전에 이 시간 동안 3D 뷰를 돌리고, 프레임 간격을 `<PNG 이름>.txt`에 적는다(AT-09) |

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use contomo_device::SimProbe;
use contomo_render::view3d::{Axis, DisplayMode};
use eframe::egui;

use crate::engine::{Command, MapSpec};
use crate::state::{AppState, Status, Tab, ViewLayout};

/// 화면이 다 만들어진 뒤 그림을 받기까지 더 그리는 프레임 수
const SETTLE_FRAMES: u32 = 30;

pub(crate) struct SelfShot {
    path: PathBuf,
    probe: Option<SimProbe>,
    map: Option<(u32, u32)>,
    tab: Option<Tab>,
    mode: Option<DisplayMode>,
    cut: Option<Axis>,
    /// 모아 보기의 송신 소자(0부터)
    gather: Option<u16>,
    layout: Option<ViewLayout>,
    /// 창 크기(논리 픽셀)
    size: Option<egui::Vec2>,
    /// 시작하기 전의 배치. 끝낼 때 되돌려 저장되는 설정을 바꾸지 않는다.
    previous_layout: Option<ViewLayout>,
    /// 3D 뷰를 돌릴 시간
    spin: Option<Duration>,
    /// 돌리는 동안 프레임마다의 시각
    spun: Vec<Instant>,
    started: bool,
    defined: bool,
    /// 재라고 시킨 칸의 수
    asked: usize,
    settle: u32,
    requested: bool,
    /// egui가 넘겨 준 화면 그림
    taken: Arc<Mutex<Option<Arc<egui::ColorImage>>>>,
}

impl SelfShot {
    pub(crate) fn from_env() -> Option<Self> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let path = PathBuf::from(var("CONTOMO_SHOT")?);
        Some(Self {
            path,
            probe: var("CONTOMO_SHOT_SIM").and_then(|v| match v.as_str() {
                "single" => Some(SimProbe::SinglePair),
                "linear" => Some(SimProbe::Linear12),
                "matrix" => Some(SimProbe::Matrix4x8),
                _ => None,
            }),
            map: var("CONTOMO_SHOT_MAP").and_then(|v| {
                let (cols, rows) = v.split_once('x')?;
                Some((cols.parse().ok()?, rows.parse().ok()?))
            }),
            tab: var("CONTOMO_SHOT_TAB").and_then(|v| match v.as_str() {
                "live" => Some(Tab::Live),
                "map" => Some(Tab::Map),
                "waveform" => Some(Tab::Waveform),
                "settings" => Some(Tab::Settings),
                "analysis" => Some(Tab::Analysis),
                _ => None,
            }),
            mode: var("CONTOMO_SHOT_3D").and_then(|v| match v.as_str() {
                "mip" => Some(DisplayMode::Mip),
                "iso" => Some(DisplayMode::Isosurface),
                "composite" => Some(DisplayMode::Composite),
                _ => None,
            }),
            cut: var("CONTOMO_SHOT_CUT").and_then(|v| match v.as_str() {
                "x" => Some(Axis::X),
                "y" => Some(Axis::Y),
                "z" => Some(Axis::Z),
                _ => None,
            }),
            gather: var("CONTOMO_SHOT_GATHER")
                .and_then(|v| v.parse::<u16>().ok())
                .and_then(|n| n.checked_sub(1)),
            layout: var("CONTOMO_SHOT_LAYOUT").and_then(|v| match v.as_str() {
                "standard" => Some(ViewLayout::Standard),
                "large3d" => Some(ViewLayout::Large3d),
                "slices" => Some(ViewLayout::SlicesOnly),
                _ => None,
            }),
            size: var("CONTOMO_SHOT_SIZE").and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some(egui::vec2(w.parse().ok()?, h.parse().ok()?))
            }),
            previous_layout: None,
            spin: var("CONTOMO_SHOT_SPIN")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s > 0.0)
                .map(Duration::from_secs_f64),
            spun: Vec::new(),
            started: false,
            defined: false,
            asked: 0,
            settle: SETTLE_FRAMES,
            requested: false,
            taken: Arc::new(Mutex::new(None)),
        })
    }

    /// 돌리는 동안의 프레임 간격을 그림 옆의 글 파일에 적는다.
    fn write_spin_report(&self) {
        let mut ms: Vec<f64> = self
            .spun
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1.0e3)
            .collect();
        if ms.is_empty() {
            return;
        }
        let total: f64 = ms.iter().sum();
        ms.sort_by(f64::total_cmp);
        let at = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
        let report = format!(
            "frames {}\nseconds {:.2}\nfps_mean {:.1}\ninterval_ms_median {:.2}\ninterval_ms_p95 {:.2}\ninterval_ms_max {:.2}\n",
            ms.len(),
            total / 1.0e3,
            ms.len() as f64 / (total / 1.0e3),
            at(0.5),
            at(0.95),
            at(1.0)
        );
        // 진단용이다. 적지 못해도 그림은 받는다.
        let _ = std::fs::write(self.path.with_extension("txt"), report);
    }

    /// 한 프레임만큼 일을 진행한다. 엔진에 보낼 명령을 돌려준다.
    pub(crate) fn step(&mut self, ctx: &egui::Context, state: &mut AppState) -> Vec<Command> {
        // 기다리는 동안에도 화면이 계속 그려져야 한다
        ctx.request_repaint();
        let mut commands = Vec::new();

        // 받은 그림을 저장하고 창을 닫는다
        let image = self.taken.lock().ok().and_then(|mut slot| slot.take());
        if let Some(image) = image {
            let saved = image::RgbaImage::from_raw(
                image.width() as u32,
                image.height() as u32,
                image.as_raw().to_vec(),
            )
            .ok_or_else(|| "그림의 크기가 맞지 않는다".to_owned())
            .and_then(|png| png.save(&self.path).map_err(|e| e.to_string()));
            if let Err(reason) = saved {
                state.status = Status::Error(contomo_core::Message::same(format!(
                    "{}: {reason}",
                    self.path.display()
                )));
            }
            if let Some(layout) = self.previous_layout {
                state.settings.layout = layout;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return commands;
        }
        if self.requested {
            return commands;
        }

        if !self.started {
            self.started = true;
            if let Some(size) = self.size {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            }
            if let Some(layout) = self.layout {
                self.previous_layout = Some(state.settings.layout);
                state.settings.layout = layout;
            }
            if let Some(tx) = self.gather {
                state.gather.on = true;
                state.gather.tx = tx;
                commands.push(Command::SetGather(Some(tx)));
            }
            if let Some(probe) = self.probe {
                commands.push(Command::UseSimulator(probe));
                if self.map.is_none() {
                    commands.push(Command::Play);
                }
            }
            return commands;
        }
        if let Some(mode) = self.mode {
            state.view3d.mode = mode;
        }
        state.view3d.cut = self.cut.or(state.view3d.cut);

        // 격자를 만들고 칸을 하나씩 잰다
        let mut ready = state.status != Status::NoData;
        if let Some((cols, rows)) = self.map {
            let total = (cols * rows) as usize;
            let measured = state.map.view.as_ref().map(|view| view.map.measured());
            if !self.defined {
                if state.is_live() {
                    self.defined = true;
                    commands.push(Command::DefineMap(MapSpec {
                        cols,
                        rows,
                        ..MapSpec::default()
                    }));
                }
                return commands;
            }
            match measured {
                Some(done) if done < total => {
                    if done == self.asked {
                        self.asked += 1;
                        commands.push(Command::MapMeasure);
                    }
                    return commands;
                }
                Some(_) => ready = state.map.progress.is_none(),
                None => return commands,
            }
        }
        if let Some(tab) = self.tab
            && state.tab != tab
        {
            state.tab = tab;
            return commands;
        }
        // 3D 뷰가 있는 화면이면 그림이 그려질 때까지 기다린다
        let needs_3d = matches!(state.tab, Tab::Live | Tab::Map)
            && !state.view3d.unavailable
            && !(state.tab == Tab::Live && state.settings.layout == ViewLayout::SlicesOnly);
        if self.gather.is_some() && state.gather.shown.is_none() {
            ready = false;
        }
        if needs_3d && (state.shown_3d().is_none() || state.view3d.texture.is_none()) {
            ready = false;
        }
        if !ready {
            self.settle = SETTLE_FRAMES;
            return commands;
        }
        self.settle = self.settle.saturating_sub(1);
        // 3D 뷰를 정한 시간 동안 돌리며 프레임 간격을 잰다. 다 돌리면 결과를 적는다.
        if self.settle == 0
            && let Some(spin) = self.spin
        {
            let now = Instant::now();
            let begun = self.spun.first().copied().unwrap_or(now);
            self.spun.push(now);
            if now - begun < spin {
                state.view3d.camera.rotate(0.02, 0.0);
                return commands;
            }
            self.spin = None;
            self.write_spin_report();
        }
        if self.settle == 0 {
            self.requested = true;
            let slot = Arc::clone(&self.taken);
            ctx.request_screenshot(move |image| {
                if let Ok(mut slot) = slot.lock() {
                    *slot = Some(image);
                }
            });
        }
        commands
    }
}
