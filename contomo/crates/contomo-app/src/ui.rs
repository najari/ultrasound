//! 화면 그리기(UI-01–UI-06, 설계 문서 7절).
//!
//! 여기서는 상태를 읽어 그리고 [`Action`](crate::state::Action)을 내는 일만 한다.
//! 계산과 입출력은 처리 스레드가 한다.

use std::ops::RangeInclusive;

use contomo_core::{CalibrationMethod, Hertz, Meters, Position, Seconds};
use contomo_device::SimProbe;
use contomo_dsp::{Reading, Unreadable};
use eframe::egui;
use egui_plot::{Axis, HLine, Legend, Line, Plot, PlotImage, PlotPoint, Span, VLine};

use crate::engine::{Backend, Command, LinkState};
use crate::i18n::{Key, Lang, tr};
use crate::slices::{Colormap, Smoothing};
use crate::state::{
    Action, AppState, Density, DeviceKind, FontSource, LengthUnit, Status, Tab, ViewLayout,
};
use crate::storage::DiskState;

mod analysis;
mod map;
mod report;
mod view3d;

pub use report::{View, conditions, default_title, document};

/// 조정 패널의 폭[px]
const ADJUST_WIDTH: f32 = 360.0;

/// 3D 뷰가 화면에 그려진 자리를 적어 두는 이름
const VIEW3D_RECT: &str = "view3d";

/// 뷰가 화면에 그려진 자리를 적어 둔다. 보고서 그림을 담을 때 이 자리를 오려 낸다.
fn remember_rect(ctx: &egui::Context, name: &str, rect: egui::Rect) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(("view-rect", name)), rect));
}

/// 적어 둔 자리. 그 뷰를 이번에 그리지 않았어도 앞에 그린 자리가 남아 있을 수 있다.
fn recall_rect(ctx: &egui::Context, name: &str) -> Option<egui::Rect> {
    ctx.data(|data| data.get_temp(egui::Id::unique(("view-rect", name))))
}

/// 화면 밀도를 egui 스타일에 반영한다. 이미 맞으면 아무것도 하지 않는다.
pub fn apply_density(ctx: &egui::Context, density: Density) {
    let height = density.target_height();
    if (ctx.global_style().spacing.interact_size.y - height).abs() < 0.5 {
        return;
    }
    let (body, heading, padding) = match density {
        Density::Field => (18.0, 24.0, egui::vec2(12.0, 8.0)),
        Density::Office => (14.0, 19.0, egui::vec2(6.0, 2.0)),
    };
    ctx.all_styles_mut(|style| {
        use egui::{FontFamily, FontId, TextStyle};
        style.spacing.interact_size.y = height;
        style.spacing.button_padding = padding;
        style.spacing.icon_width = (height * 0.5).max(16.0);
        for (text_style, size) in [
            (TextStyle::Body, body),
            (TextStyle::Button, body),
            (TextStyle::Heading, heading),
            (TextStyle::Small, body * 0.8),
        ] {
            style
                .text_styles
                .insert(text_style, FontId::new(size, FontFamily::Proportional));
        }
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(body, FontFamily::Monospace),
        );
    });
}

/// 화면 전체를 그린다.
pub fn draw(ui: &mut egui::Ui, state: &mut AppState) {
    apply_density(ui.ctx(), state.settings.density);
    let lang = state.settings.lang;

    egui::Panel::top("tabs").show(ui, |ui| tabs(ui, state, lang));
    egui::Panel::top("readout").show(ui, |ui| match state.tab {
        Tab::Live => live_readout(ui, state, lang),
        Tab::Map => map::readout(ui, state, lang),
        Tab::Analysis => analysis::readout(ui, state, lang),
        _ => readout(ui, state, lang),
    });
    egui::Panel::bottom("status").show(ui, |ui| status(ui, state, lang));

    let side =
        |ui: &mut egui::Ui, state: &mut AppState, body: fn(&mut egui::Ui, &mut AppState, Lang)| {
            egui::Panel::right("adjust")
                .exact_size(ADJUST_WIDTH)
                .show(ui, |ui| {
                    // 화면마다 스크롤 자리를 따로 둔다. 같이 쓰면 다른 화면에서 내린 만큼
                    // 내려간 채로 열린다.
                    egui::ScrollArea::vertical()
                        .id_salt(("adjust", state.tab))
                        .auto_shrink(false)
                        .show(ui, |ui| body(ui, state, lang));
                });
        };
    match state.tab {
        Tab::Live => {
            side(ui, state, live_adjust);
            egui::CentralPanel::default().show(ui, |ui| live_views(ui, state, lang));
        }
        Tab::Waveform => {
            side(ui, state, adjust);
            egui::CentralPanel::default().show(ui, |ui| waveform(ui, state, lang));
        }
        Tab::Settings => {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| settings(ui, state, lang));
            });
        }
        Tab::Map => {
            side(ui, state, map::adjust);
            egui::CentralPanel::default().show(ui, |ui| map::views(ui, state, lang));
        }
        Tab::Analysis => {
            side(ui, state, analysis::adjust);
            egui::CentralPanel::default().show(ui, |ui| analysis::views(ui, state, lang));
        }
    }
}

fn tabs(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    ui.horizontal(|ui| {
        for tab in Tab::ALL {
            ui.selectable_value(&mut state.tab, tab, tr(lang, tab.key()));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let name = match (&state.source, state.device) {
                (Some(path), _) => path.file_name().map(|n| n.to_string_lossy().into_owned()),
                (None, DeviceKind::Simulator(_) | DeviceKind::Tcp) => {
                    Some(state.device_model.clone())
                }
                _ => None,
            };
            if let Some(name) = name {
                ui.add(egui::Label::new(name).truncate());
            }
        });
    });
}

fn micros(t: Seconds) -> String {
    format!("{:.1} µs", t.as_micros())
}

/// 판독을 글로 만든다. 두께가 아니면 "판독 불가"와 그 이유다.
fn reading_text(reading: Option<Reading>, unit: LengthUnit, lang: Lang) -> String {
    match reading {
        None => tr(lang, Key::NoValue).to_owned(),
        Some(Reading::Thickness(d)) => unit.format(d),
        Some(Reading::Unreadable(reason)) => {
            let why = match reason {
                Unreadable::NoEcho => Key::ReasonNoEcho,
                Unreadable::LowContrast => Key::ReasonLowContrast,
                Unreadable::Ambiguous => Key::ReasonAmbiguous,
                Unreadable::Discontinuous => Key::ReasonDiscontinuous,
            };
            format!("{} ({})", tr(lang, Key::Unreadable), tr(lang, why))
        }
    }
}

/// 수치 표시줄의 한 칸: 작은 이름 위에 값
fn cell(ui: &mut egui::Ui, name: &str, value: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.small(name);
        ui.strong(value);
    });
    ui.add_space(12.0);
}

fn readout(ui: &mut egui::Ui, state: &AppState, lang: Lang) {
    let unit = state.settings.length_unit;
    let none = tr(lang, Key::NoValue);
    ui.horizontal(|ui| {
        let scan = if state.scans.is_empty() {
            none.to_owned()
        } else {
            format!("{} / {}", state.selected + 1, state.scans.len())
        };
        cell(ui, tr(lang, Key::ReadScan), &scan);

        let position = state
            .scans
            .get(state.selected)
            .and_then(|s| s.placement)
            .map_or(none.to_owned(), |p| {
                format!("X {} · Y {}", unit.format(p.x), unit.format(p.y))
            });
        cell(ui, tr(lang, Key::ReadPosition), &position);

        cell(
            ui,
            tr(lang, Key::ReadThickness),
            &reading_text(state.reading(), unit, lang),
        );
        cell(
            ui,
            tr(lang, Key::ReadVelocity),
            &format!("{:.0} m/s", state.calibration.velocity().value()),
        );
        cell(
            ui,
            tr(lang, Key::ReadZeroTime),
            &micros(state.calibration.zero_time()),
        );

        // 커서: 시각, 그 시각의 깊이, 포락선 진폭
        let cursor = state.cursor_us.map_or(none.to_owned(), |t_us| {
            let depth = contomo_dsp::thickness_from_echo(
                Seconds::from_micros(t_us),
                &state.calibration,
                state.half_spacing,
            );
            format!("{t_us:.1} µs · {}", unit.format(depth))
        });
        cell(ui, tr(lang, Key::ReadCursor), &cursor);
        let amplitude = state
            .cursor_us
            .and_then(|t| state.amplitude_db_at(t))
            .map_or(none.to_owned(), |db| format!("{db:.1} dB"));
        cell(ui, tr(lang, Key::ReadAmplitude), &amplitude);
    });
}

/// 실시간 화면의 수치 표시줄: 진폭, 커서 좌표, 두께, 음속, 이득, 갱신 속도
fn live_readout(ui: &mut egui::Ui, state: &AppState, lang: Lang) {
    let unit = state.settings.length_unit;
    let none = tr(lang, Key::NoValue);
    ui.horizontal(|ui| {
        let amplitude = state
            .cursor_amplitude_db()
            .map_or(none.to_owned(), |db| format!("{db:.1} dB"));
        cell(ui, tr(lang, Key::ReadAmplitude), &amplitude);
        let position = state.cursor_position().map_or(none.to_owned(), |p| {
            format!(
                "X {} · Y {} · Z {}",
                unit.format(p.x),
                unit.format(p.y),
                unit.format(p.z)
            )
        });
        cell(ui, tr(lang, Key::ReadPosition), &position);
        cell(
            ui,
            tr(lang, Key::ReadThickness),
            &reading_text(state.live_reading(), unit, lang),
        );
        cell(
            ui,
            tr(lang, Key::ReadVelocity),
            &format!("{:.0} m/s", state.calibration.velocity().value()),
        );
        cell(
            ui,
            tr(lang, Key::ReadGain),
            &format!("{:.0} dB", state.acquisition.gain_db),
        );
        let rate = state
            .live
            .interval_s
            .filter(|s| *s > 0.0)
            .map_or(none.to_owned(), |s| format!("{:.1} /s", 1.0 / s));
        cell(ui, tr(lang, Key::ReadRate), &rate);
    });
}

fn status(ui: &mut egui::Ui, state: &AppState, lang: Lang) {
    ui.horizontal(|ui| {
        match &state.status {
            Status::NoData => {
                ui.label(tr(lang, Key::StatusNoData));
            }
            Status::Info(key) => {
                ui.label(tr(lang, *key));
            }
            Status::Saved(path) => {
                ui.label(format!(
                    "{}: {}",
                    tr(lang, Key::StatusSaved),
                    path.display()
                ));
            }
            Status::Error(reason) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("{}: {reason}", tr(lang, Key::StatusError)),
                );
            }
        }
        let warn = ui.visuals().warn_fg_color;
        if state.saturated() {
            ui.separator();
            ui.colored_label(warn, tr(lang, Key::StatusSaturated));
        }
        // 자동 교정이 실패해 앞의 값을 쓰고 있다(CAL-03)
        if let Some(reason) = &state.calibration_warning {
            ui.separator();
            ui.colored_label(warn, format!("{}: {reason}", tr(lang, Key::CalWarning)));
        }
        // GPU를 쓸 수 없어 CPU로 계산하고 있다(PRC-06)
        if state.backend == Some(Backend::Cpu) {
            ui.separator();
            ui.colored_label(warn, tr(lang, Key::BackendCpu));
        }
        // 접촉이 나쁜 소자(DEV-07)
        if let Some(weak) = weak_elements_text(state, lang) {
            ui.separator();
            ui.colored_label(warn, weak);
        }
        // 장치와의 연결(DEV-06)
        match &state.link {
            Some(LinkState::Lost(_)) => {
                ui.separator();
                ui.colored_label(warn, tr(lang, Key::LinkLost));
            }
            Some(LinkState::GaveUp(_)) => {
                ui.separator();
                ui.colored_label(ui.visuals().error_fg_color, tr(lang, Key::LinkGaveUp));
            }
            Some(LinkState::Restored { attempt }) => {
                ui.separator();
                ui.label(format!("{} {attempt}", tr(lang, Key::LinkRestored)));
            }
            None => {}
        }
        let stats = state.link_stats;
        if stats.dropped_frames > 0 || stats.rejected_messages > 0 {
            ui.separator();
            ui.colored_label(
                warn,
                format!(
                    "{} {} · {} {}",
                    tr(lang, Key::LinkDropped),
                    stats.dropped_frames,
                    tr(lang, Key::LinkRejected),
                    stats.rejected_messages
                ),
            );
        }
        match state.disk {
            DiskState::Ok => {}
            DiskState::Low => {
                ui.separator();
                ui.colored_label(warn, tr(lang, Key::DiskLow));
            }
            DiskState::Full => {
                ui.separator();
                ui.colored_label(ui.visuals().error_fg_color, tr(lang, Key::DiskFull));
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if state.is_live() && state.stored_scans > 0 {
                ui.label(format!(
                    "{} {}",
                    tr(lang, Key::StoredScans),
                    state.stored_scans
                ));
            } else if !state.scans.is_empty() {
                ui.label(format!(
                    "{}{}",
                    state.scans.len(),
                    tr(lang, Key::StatusScans)
                ));
            } else if let Some(Backend::Gpu(name)) = &state.backend {
                ui.add(egui::Label::new(name).truncate());
            }
        });
    });
}

/// 길게 누르면 되풀이하기 시작할 때까지의 시간[s]과 되풀이하는 간격[s]
const HOLD_DELAY: f64 = 0.5;
const HOLD_INTERVAL: f64 = 0.1;

/// 단추를 눌렀거나, 길게 눌러 되풀이할 때가 됐으면 `true`다(설계 문서 7.3절). 터치로 값을
/// 크게 바꿀 때 여러 번 누르지 않아도 된다.
fn pressed_or_held(ui: &egui::Ui, button: &egui::Response) -> bool {
    if button.clicked() {
        return true;
    }
    if !button.is_pointer_button_down_on() {
        return false;
    }
    let (now, since) = ui.input(|i| (i.time, i.pointer.press_start_time()));
    let Some(held) = since.map(|start| now - start) else {
        return false;
    };
    // 누르고 있는 동안에는 입력이 없어도 화면을 다시 그려야 시간이 간다
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(HOLD_INTERVAL / 2.0));
    if held < HOLD_DELAY {
        return false;
    }
    // 이 단추가 마지막으로 되풀이한 시각
    let last: Option<f64> = ui.data(|data| data.get_temp(button.id));
    if last.is_some_and(|last| now - last < HOLD_INTERVAL && last >= now - held) {
        return false;
    }
    ui.data_mut(|data| data.insert_temp(button.id, now));
    true
}

/// 이름, 값, 감소·증가 단추로 이루어진 한 줄(설계 문서 7.3절). 값이 바뀌었으면 `true`.
fn stepper(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    step: f64,
    range: RangeInclusive<f64>,
    decimals: usize,
    suffix: &str,
) -> bool {
    let before = *value;
    ui.horizontal(|ui| {
        // 값 칸의 접근성 이름은 이 줄의 이름이다. 화면 시험도 이 이름으로 찾는다.
        let name = ui.label(label).id;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // 누른 채로 있어도 egui가 누름을 놓지 않게 끌기도 받는다
            let held = egui::Sense::click_and_drag();
            let plus = ui.add(egui::Button::new("+").sense(held));
            if pressed_or_held(ui, &plus) {
                *value += step;
            }
            ui.add(
                egui::DragValue::new(value)
                    .speed(step)
                    .range(range.clone())
                    .fixed_decimals(decimals)
                    .suffix(suffix),
            )
            .labelled_by(name);
            let minus = ui.add(egui::Button::new("−").sense(held));
            if pressed_or_held(ui, &minus) {
                *value -= step;
            }
        });
    });
    *value = value.clamp(*range.start(), *range.end());
    *value != before
}

/// 정해진 값 가운데 하나를 고르는 한 줄. 값이 바뀌었으면 `true`.
fn chooser<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    options: &[(T, String)],
) -> bool {
    let before = *value;
    ui.horizontal(|ui| {
        let name = ui.label(label).id;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let shown = options
                .iter()
                .find(|(option, _)| option == value)
                .map_or(String::new(), |(_, text)| text.clone());
            egui::ComboBox::from_id_salt(label)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for (option, text) in options {
                        ui.selectable_value(value, *option, text);
                    }
                })
                .response
                .labelled_by(name);
        });
    });
    *value != before
}

/// 구획의 제목을 그린다. 제목의 id를 돌려주어 구획 안의 위젯에 이름으로 붙일 수 있게 한다.
fn section(ui: &mut egui::Ui, title: &str) -> egui::Id {
    ui.add_space(6.0);
    let id = ui.strong(title).id;
    ui.separator();
    id
}

fn value_row(ui: &mut egui::Ui, name: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.strong(value);
        });
    });
}

/// 음속과 영점 시간, 교정 기록. 자동 교정을 켜면 값 칸이 잠긴다.
fn calibration_rows(ui: &mut egui::Ui, state: &mut AppState, lang: Lang, locked: bool) {
    ui.add_enabled_ui(!locked, |ui| {
        let mut changed = stepper(
            ui,
            tr(lang, Key::Velocity),
            &mut state.velocity_input,
            10.0,
            1000.0..=4000.0,
            0,
            " m/s",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::ZeroTime),
            &mut state.zero_time_input_us,
            0.5,
            -100.0..=500.0,
            1,
            " µs",
        );
        if changed {
            state.commit_calibration();
        }
    });
    // 교정 기록(CAL-04): 구한 방법과 잔차
    if let Some(record) = state.calibration_record {
        let method = match record.calibration.method() {
            CalibrationMethod::Manual => tr(lang, Key::MethodManual).to_owned(),
            CalibrationMethod::TwoThickness { .. } => tr(lang, Key::MethodTwoThickness).to_owned(),
            CalibrationMethod::OneThickness { .. } => tr(lang, Key::MethodOneThickness).to_owned(),
            CalibrationMethod::SurfaceWave { residual, .. } => format!(
                "{} · {} {}",
                tr(lang, Key::MethodSurfaceWave),
                tr(lang, Key::CalResidual),
                micros(residual)
            ),
        };
        value_row(ui, tr(lang, Key::CalMethod), &method);
    }
}

fn adjust(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    let unit = state.settings.length_unit;
    let has_data = !state.scans.is_empty();
    let has_signal = has_data || state.is_live();

    section(ui, tr(lang, Key::SecPlayback));
    ui.add_enabled_ui(has_signal, |ui| {
        ui.horizontal(|ui| {
            if state.playing {
                if ui.button(tr(lang, Key::Pause)).clicked() {
                    state.send(Command::Pause);
                }
            } else if ui.button(tr(lang, Key::Play)).clicked() {
                state.send(Command::Play);
            }
            if ui
                .add_enabled(has_data, egui::Button::new(tr(lang, Key::Restart)))
                .clicked()
            {
                state.send(Command::Restart);
            }
        });
        ui.add_enabled_ui(has_data, |ui| {
            let mut number = (state.selected + 1) as f64;
            let last = state.scans.len().max(1) as f64;
            let label = tr(lang, Key::ScanNumber);
            if stepper(ui, label, &mut number, 1.0, 1.0..=last, 0, "") {
                state.select(number as usize - 1);
            }
        });
        let mut rate = state.rate_hz;
        if stepper(
            ui,
            tr(lang, Key::Rate),
            &mut rate,
            1.0,
            1.0..=50.0,
            0,
            " /s",
        ) {
            state.rate_hz = rate;
            state.send(Command::SetRate(rate));
        }
    });

    section(ui, tr(lang, Key::SecCalibration));
    calibration_rows(ui, state, lang, false);

    ui.add_space(4.0);
    ui.label(tr(lang, Key::TwoThickness));
    for (slot, name) in [(0, Key::RefA), (1, Key::RefB)] {
        ui.horizontal(|ui| {
            let captured = state.references[slot].scan.map_or_else(
                || tr(lang, Key::NotCaptured).to_owned(),
                |index| format!("{} {}", tr(lang, Key::ReadScan), index + 1),
            );
            ui.label(format!("{}: {captured}", tr(lang, name)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // 두 줄의 단추가 같은 글이어서 줄마다 다른 id를 준다
                ui.push_id(slot, |ui| {
                    if ui
                        .add_enabled(has_data, egui::Button::new(tr(lang, Key::Capture)))
                        .clicked()
                    {
                        state.references[slot].scan = Some(state.selected);
                    }
                });
            });
        });
        let mut mm = state.references[slot].thickness.as_mm();
        ui.push_id(("known", slot), |ui| {
            let label = tr(lang, Key::KnownThickness);
            if stepper(ui, label, &mut mm, 1.0, 10.0..=3000.0, 1, " mm") {
                state.references[slot].thickness = Meters::from_mm(mm);
            }
        });
    }
    let ready = state.references.iter().all(|r| r.scan.is_some());
    if ui
        .add_enabled(ready, egui::Button::new(tr(lang, Key::Compute)))
        .clicked()
    {
        state.request_two_thickness();
    }
    // 한 두께 교정(CAL-05): 영점 시간을 둔 채 기준 A로 음속만 구한다
    let one_ready = state.references[0].scan.is_some();
    if ui
        .add_enabled(one_ready, egui::Button::new(tr(lang, Key::ComputeOne)))
        .on_hover_text(tr(lang, Key::ComputeOneHint))
        .clicked()
    {
        state.request_one_thickness();
    }

    section(ui, tr(lang, Key::SecProcessing));
    let mut khz = state.processing.center.as_khz();
    let mut dead_us = state.processing.dead_time.as_micros();
    let mut changed = stepper(
        ui,
        tr(lang, Key::CenterFreq),
        &mut khz,
        5.0,
        10.0..=100.0,
        0,
        " kHz",
    );
    changed |= stepper(
        ui,
        tr(lang, Key::DeadTime),
        &mut dead_us,
        10.0,
        0.0..=1000.0,
        0,
        " µs",
    );
    value_row(
        ui,
        tr(lang, Key::MinThickness),
        &unit.format(state.min_thickness()),
    );
    changed |= ui
        .checkbox(
            &mut state.processing.surface_mute,
            tr(lang, Key::SurfaceMute),
        )
        .changed();
    if changed {
        state.processing.center = Hertz::from_khz(khz);
        state.processing.dead_time = Seconds::from_micros(dead_us);
        state.commit_processing();
    }

    // 전체 파형 모아 보기(UI-12): 송신 소자 하나와 모든 수신 소자
    section(ui, tr(lang, Key::SecGather));
    let mut on = state.gather.on;
    let mut tx = f64::from(state.gather.tx) + 1.0;
    let count = state
        .gather
        .shown
        .as_ref()
        .map(|g| g.traces.len())
        .or_else(|| state.elements.as_ref().map(|e| e.positions.len()))
        .unwrap_or(32)
        .max(1) as f64;
    let mut changed = ui.checkbox(&mut on, tr(lang, Key::GatherOn)).changed();
    ui.add_enabled_ui(on, |ui| {
        changed |= stepper(
            ui,
            tr(lang, Key::GatherTx),
            &mut tx,
            1.0,
            1.0..=count,
            0,
            "",
        );
    });
    if changed {
        state.set_gather(on, (tx as u16).saturating_sub(1));
    }

    section(ui, tr(lang, Key::SecDisplay));
    ui.horizontal(|ui| {
        ui.checkbox(&mut state.layers.raw, tr(lang, Key::ShowRaw));
        ui.checkbox(&mut state.layers.rectified, tr(lang, Key::ShowRectified));
        ui.checkbox(&mut state.layers.envelope, tr(lang, Key::ShowEnvelope));
    });

    section(ui, tr(lang, Key::SecGates));
    let record_us = state.trace.as_ref().map_or(2000.0, |t| {
        t.envelope.len() as f64 / t.sample_rate.value() * 1e6
    });
    let mut gates_changed = false;
    for (index, name) in [(0, Key::Gate1), (1, Key::Gate2)] {
        ui.label(tr(lang, name));
        let mut start = state.gates[index].start.as_micros();
        let mut width = state.gates[index].width.as_micros();
        ui.push_id(("gate", index), |ui| {
            gates_changed |= stepper(
                ui,
                tr(lang, Key::GateStart),
                &mut start,
                10.0,
                0.0..=record_us,
                0,
                " µs",
            );
            gates_changed |= stepper(
                ui,
                tr(lang, Key::GateWidth),
                &mut width,
                10.0,
                10.0..=record_us,
                0,
                " µs",
            );
        });
        state.gates[index].start = Seconds::from_micros(start);
        state.gates[index].width = Seconds::from_micros(width);
        let peak = state.gates[index]
            .peak
            .map_or(tr(lang, Key::NoValue).to_owned(), |p| micros(p.time));
        value_row(ui, tr(lang, Key::GatePeak), &peak);
    }
    if gates_changed {
        state.refresh_gates();
    }
    let difference = state
        .gate_difference()
        .map_or(tr(lang, Key::NoValue).to_owned(), micros);
    value_row(ui, tr(lang, Key::GateDifference), &difference);

    let note_title = section(ui, tr(lang, Key::SecNote));
    let note = ui
        .add_enabled(
            has_data,
            egui::TextEdit::multiline(&mut state.note)
                .hint_text(tr(lang, Key::NoteHint))
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(note_title);
    if note.changed() {
        state.commit_note();
    }
}

/// 실시간 화면의 조정 패널: 설계 문서 7.2절의 열세 항목(UI-06)
fn live_adjust(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    let live = state.is_live();
    ui.add_enabled_ui(live, |ui| {
        ui.horizontal(|ui| {
            if state.playing {
                if ui.button(tr(lang, Key::MeasureStop)).clicked() {
                    state.send(Command::Pause);
                }
            } else if ui.button(tr(lang, Key::MeasureStart)).clicked() {
                state.send(Command::Play);
            }
            // 지금 보는 프레임을 스캔으로 저장한다. 시작, 정지, 저장의 세 번이면 된다(NFR-09).
            let can_save = state.live.volume.is_some() || state.trace.is_some();
            if ui
                .add_enabled(can_save, egui::Button::new(tr(lang, Key::SaveFrame)))
                .clicked()
            {
                state.send(Command::SaveFrame);
            }
        });
        let mut recording = state.recording;
        if ui
            .checkbox(&mut recording, tr(lang, Key::RecordAll))
            .changed()
        {
            state.send(Command::Record(recording));
        }
        value_row(
            ui,
            tr(lang, Key::StoredScans),
            &state.stored_scans.to_string(),
        );
    });

    // --- 장치에 전송하는 항목. 저장한 데이터에서는 읽기만 한다. ---
    section(ui, tr(lang, Key::SecAcquisition));
    ui.add_enabled_ui(live, |ui| {
        let limits = state.limits;
        let mut a = state.acquisition;
        let (mut khz, mut cycles, mut gain) = (
            a.frequency.as_khz(),
            f64::from(a.half_cycles),
            f64::from(a.gain_db),
        );
        let (mut slope, mut delay, mut averages) = (
            f64::from(a.tgc_slope_db_per_us),
            a.tgc_delay.as_micros(),
            f64::from(a.averages),
        );
        let mut changed = stepper(
            ui,
            tr(lang, Key::AcqFrequency),
            &mut khz,
            5.0,
            limits.frequency.0.as_khz()..=limits.frequency.1.as_khz(),
            0,
            " kHz",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::AcqHalfCycles),
            &mut cycles,
            0.5,
            f64::from(limits.half_cycles.0)..=f64::from(limits.half_cycles.1),
            1,
            "",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::AcqGain),
            &mut gain,
            1.0,
            f64::from(limits.gain_db.0)..=f64::from(limits.gain_db.1),
            0,
            " dB",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::AcqTgcSlope),
            &mut slope,
            0.01,
            f64::from(limits.tgc_slope_db_per_us.0)..=f64::from(limits.tgc_slope_db_per_us.1),
            2,
            " dB/µs",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::AcqTgcDelay),
            &mut delay,
            10.0,
            limits.tgc_delay.0.as_micros()..=limits.tgc_delay.1.as_micros(),
            0,
            " µs",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::AcqAverages),
            &mut averages,
            1.0,
            f64::from(limits.averages.0)..=f64::from(limits.averages.1),
            0,
            "",
        );
        // 깊이 범위는 정해진 값 가운데 장치가 받는 것만 고른다
        let depths: Vec<(u32, String)> = [500u32, 1000, 2000, 2700]
            .into_iter()
            .filter(|mm| {
                let d = Meters::from_mm(f64::from(*mm));
                d >= limits.depth_range.0 && d <= limits.depth_range.1
            })
            .map(|mm| (mm, format!("{:.1} m", f64::from(mm) / 1000.0)))
            .collect();
        let mut depth_mm = a.depth_range.as_mm().round() as u32;
        changed |= chooser(ui, tr(lang, Key::AcqDepth), &mut depth_mm, &depths);
        if changed {
            a.frequency = Hertz::from_khz(khz);
            a.half_cycles = cycles as f32;
            a.gain_db = gain as f32;
            a.tgc_slope_db_per_us = slope as f32;
            a.tgc_delay = Seconds::from_micros(delay);
            a.averages = averages as u16;
            a.depth_range = Meters::from_mm(f64::from(depth_mm));
            state.acquisition = a;
            state.commit_acquisition();
        }
    });

    device_status(ui, state, lang);
    processing_rows(ui, state, lang, true);
    view3d::rows(ui, state, lang);
    display_rows(ui, state, lang);
}

/// 신호가 약한 소자가 있으면 그 번호(1부터)를 적은 글
fn weak_elements_text(state: &AppState, lang: Lang) -> Option<String> {
    let weak = state.elements.as_ref()?.levels.weak_elements();
    if weak.is_empty() {
        return None;
    }
    let numbers: Vec<String> = weak.iter().map(|index| (index + 1).to_string()).collect();
    Some(format!(
        "{}: {}. {}",
        tr(lang, Key::ElementsWeak),
        numbers.join(", "),
        tr(lang, Key::ElementsHint)
    ))
}

/// 장치 상태(DEV-07): 배터리와 온도, 소자별 신호 수준을 색으로 보인 배열 그림
fn device_status(ui: &mut egui::Ui, state: &AppState, lang: Lang) {
    if state.health.is_none() && state.elements.is_none() {
        return;
    }
    section(ui, tr(lang, Key::SecDeviceStatus));
    if let Some(health) = state.health {
        let none = tr(lang, Key::NoValue).to_owned();
        let battery = health
            .battery_percent
            .map_or(none.clone(), |v| format!("{v:.0} %"));
        let temperature = health.temperature_c.map_or(none, |v| format!("{v:.0} °C"));
        value_row(ui, tr(lang, Key::Battery), &battery);
        value_row(ui, tr(lang, Key::Temperature), &temperature);
    }
    let Some(status) = &state.elements else {
        return;
    };
    // 배열 그림: 소자를 제자리에 점으로 찍는다. 약한 소자는 경고색으로 크게 그린다.
    let bounds =
        status
            .positions
            .iter()
            .fold([f64::MAX, f64::MIN, f64::MAX, f64::MIN], |b, (x, y)| {
                [
                    b[0].min(x.as_mm()),
                    b[1].max(x.as_mm()),
                    b[2].min(y.as_mm()),
                    b[3].max(y.as_mm()),
                ]
            });
    let (span_x, span_y) = (
        (bounds[1] - bounds[0]).max(1.0),
        (bounds[3] - bounds[2]).max(1.0),
    );
    let width = ui.available_width();
    let margin = 14.0f32;
    let scale = (f64::from(width - 2.0 * margin) / span_x).min(4.0);
    let height = (span_y * scale) as f32 + 2.0 * margin;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Image, true, tr(lang, Key::ArrayDiagram))
    });
    let painter = ui.painter_at(rect);
    let (ok, bad) = (
        egui::Color32::from_rgb(90, 190, 120),
        ui.visuals().warn_fg_color,
    );
    let left = rect.center().x - (span_x * scale) as f32 / 2.0;
    for (index, (x, y)) in status.positions.iter().enumerate() {
        let at = egui::pos2(
            left + ((x.as_mm() - bounds[0]) * scale) as f32,
            rect.top() + margin + ((y.as_mm() - bounds[2]) * scale) as f32,
        );
        if status.levels.weak.get(index).copied().unwrap_or(false) {
            painter.circle_filled(at, 7.0, bad);
            painter.text(
                at,
                egui::Align2::CENTER_CENTER,
                (index + 1).to_string(),
                egui::FontId::proportional(9.0),
                egui::Color32::BLACK,
            );
        } else {
            painter.circle_filled(at, 4.0, ok);
        }
    }
    match weak_elements_text(state, lang) {
        Some(text) => ui.colored_label(bad, text),
        None => ui.small(tr(lang, Key::ElementsOk)),
    };
}

/// 다시 계산하는 항목: 교정, 필터, 표면파 억제, 복셀 크기. 실시간 화면과 분석 화면이 같이
/// 쓴다. `auto`면 프레임마다 하는 음속 자동 교정의 켬·끔을 보인다.
fn processing_rows(ui: &mut egui::Ui, state: &mut AppState, lang: Lang, auto: bool) {
    section(ui, tr(lang, Key::SecProcessing));
    let mut p = state.processing;
    let mut changed = false;
    if auto {
        changed = ui
            .checkbox(&mut p.auto_velocity, tr(lang, Key::ProcAutoVelocity))
            .changed();
    }
    calibration_rows(ui, state, lang, auto && p.auto_velocity);
    let mut bandwidth = p.bandwidth.as_khz();
    changed |= stepper(
        ui,
        tr(lang, Key::ProcBandwidth),
        &mut bandwidth,
        5.0,
        10.0..=100.0,
        0,
        " kHz",
    );
    changed |= ui
        .checkbox(&mut p.surface_mute, tr(lang, Key::SurfaceMute))
        .changed();
    let voxels: Vec<(u32, String)> = [25u32, 50, 100]
        .into_iter()
        .map(|tenths| (tenths, format!("{:.1} mm", f64::from(tenths) / 10.0)))
        .collect();
    let mut voxel = (p.voxel.as_mm() * 10.0).round() as u32;
    changed |= chooser(ui, tr(lang, Key::ProcVoxel), &mut voxel, &voxels);
    if changed {
        p.bandwidth = Hertz::from_khz(bandwidth);
        p.voxel = Meters::from_mm(f64::from(voxel) / 10.0);
        state.processing = p;
        state.commit_processing();
    }
}

/// 표시만 바꾸는 항목. 실시간 화면과 맵 화면이 같이 쓴다.
fn display_rows(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    section(ui, tr(lang, Key::SecDisplay));
    let mut d = state.display;
    let (mut gain, mut range) = (f64::from(d.digital_gain_db), f64::from(d.range_db));
    let mut changed = stepper(
        ui,
        tr(lang, Key::DispGain),
        &mut gain,
        1.0,
        -10.0..=60.0,
        0,
        " dB",
    );
    let maps: Vec<(Colormap, String)> = Colormap::ALL
        .into_iter()
        .map(|map| {
            let key = match map {
                Colormap::Heat => Key::ColorHeat,
                Colormap::Gray => Key::ColorGray,
                Colormap::Viridis => Key::ColorViridis,
                Colormap::Jet => Key::ColorJet,
            };
            (map, tr(lang, key).to_owned())
        })
        .collect();
    changed |= chooser(ui, tr(lang, Key::DispColormap), &mut d.colormap, &maps);
    changed |= stepper(
        ui,
        tr(lang, Key::DispRange),
        &mut range,
        5.0,
        10.0..=60.0,
        0,
        " dB",
    );
    let levels: Vec<(Smoothing, String)> = Smoothing::ALL
        .into_iter()
        .map(|level| {
            let key = match level {
                Smoothing::Off => Key::SmoothOff,
                Smoothing::Weak => Key::SmoothWeak,
                Smoothing::Medium => Key::SmoothMedium,
                Smoothing::Strong => Key::SmoothStrong,
            };
            (level, tr(lang, key).to_owned())
        })
        .collect();
    changed |= chooser(ui, tr(lang, Key::DispSmoothing), &mut d.smoothing, &levels);
    if changed {
        d.digital_gain_db = gain as f32;
        d.range_db = range as f32;
        state.display = d;
        state.commit_display();
    }
}

/// 단면에서 고른 자리
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pick {
    /// 가로와 세로의 좌표[mm]
    at: (f64, f64),
    /// 끌지 않고 눌렀다 뗀 것인가
    clicked: bool,
    /// 길게 누른 것인가
    long_pressed: bool,
}

/// 단면 하나를 그리고, 누르거나 끈 자리의 좌표를 돌려준다.
///
/// `extent`는 가로와 세로의 범위[mm]다. `depth_down`이면 세로가 깊이여서 아래로 커진다.
#[expect(clippy::too_many_arguments)]
fn plane_view(
    ui: &mut egui::Ui,
    title: &str,
    labels: (&str, &str),
    texture: egui::TextureId,
    extent: [(f64, f64); 2],
    cursor: (f64, f64),
    depth_down: bool,
    size: egui::Vec2,
) -> Option<(f64, f64)> {
    plane_view_with(
        ui,
        title,
        labels,
        texture,
        extent,
        cursor,
        depth_down,
        size,
        &|_, _| {},
    )
    .map(|pick| pick.at)
}

/// [`plane_view`]에 그림 위에 겹쳐 그리는 것을 더한 것이다. `overlay`는 플롯과 세로축의
/// 부호(깊이 단면이면 −1)를 받는다. 세로 좌표에 그 부호를 곱해 그린다.
#[expect(clippy::too_many_arguments)]
fn plane_view_with(
    ui: &mut egui::Ui,
    title: &str,
    labels: (&str, &str),
    texture: egui::TextureId,
    extent: [(f64, f64); 2],
    cursor: (f64, f64),
    depth_down: bool,
    size: egui::Vec2,
    overlay: &dyn Fn(&mut egui_plot::PlotUi<'_>, f64),
) -> Option<Pick> {
    let [(u0, u1), (v0, v1)] = extent;
    // 깊이 단면은 세로축을 −깊이로 두어 측정면이 위에 오게 한다
    let sign = if depth_down { -1.0 } else { 1.0 };
    let center = PlotPoint::new(0.5 * (u0 + u1), sign * 0.5 * (v0 + v1));
    let mut image = PlotImage::new(title, texture, center, [(u1 - u0) as f32, (v1 - v0) as f32]);
    if !depth_down {
        // 그림의 첫 줄은 Y가 가장 작은 줄이다. 플롯은 위가 큰 값이어서 뒤집는다.
        image = image.uv(egui::Rect::from_min_max(
            egui::pos2(0.0, 1.0),
            egui::pos2(1.0, 0.0),
        ));
    }
    let mut picked = None;
    let drawn = ui.vertical(|ui| {
        ui.strong(title);
        Plot::new(title)
            .width(size.x)
            .height(size.y - ui.spacing().interact_size.y)
            .data_aspect(1.0)
            // 끌면 커서가 움직인다. 두 손가락을 벌리거나 Ctrl과 휠로 확대하고, 두 번 누르면
            // 처음 범위로 돌아간다(UI-10).
            .allow_drag(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .show_x(false)
            .show_y(false)
            .x_axis_label(labels.0)
            .y_axis_label(labels.1)
            .y_axis_formatter(move |mark, _| {
                // 0에 음수 부호가 붙지 않게 한다
                let value = sign * mark.value;
                format!("{:.0}", if value == 0.0 { 0.0 } else { value })
            })
            .show(ui, |plot| {
                plot.image(image);
                let line = egui::Color32::from_rgb(90, 170, 255);
                plot.vline(VLine::new("", cursor.0).color(line));
                plot.hline(HLine::new("", sign * cursor.1).color(line));
                overlay(plot, sign);
                let response = plot.response();
                let (clicked, long_pressed) = (response.clicked(), response.long_touched());
                if clicked || long_pressed || response.dragged() {
                    picked = plot.pointer_coordinate().map(|p| Pick {
                        at: (p.x, sign * p.y),
                        clicked,
                        long_pressed,
                    });
                }
            });
    });
    remember_rect(ui.ctx(), title, drawn.response.rect);
    picked
}

/// 실시간 화면의 뷰 영역: B, D, C 단면과 연동 커서(UI-05)
/// 단면 셋과 3D 뷰의 자리(UI-11)
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewRects {
    pub b: egui::Rect,
    pub d: egui::Rect,
    pub c: egui::Rect,
    /// 3D 뷰. 단면만 보는 배치에서는 없다.
    pub v3d: Option<egui::Rect>,
}

/// 배치에 따라 `area`를 나눈다. `gap`은 뷰 사이의 간격이다.
pub(crate) fn view_rects(layout: ViewLayout, area: egui::Rect, gap: f32) -> ViewRects {
    let (w, h) = (area.width(), area.height());
    let at = |x: f32, y: f32, width: f32, height: f32| {
        egui::Rect::from_min_size(
            area.min + egui::vec2(x, y),
            egui::vec2(width.max(1.0), height.max(1.0)),
        )
    };
    match layout {
        ViewLayout::Standard => {
            let [wb, wd, wr] = [0.36, 0.22, 0.42].map(|share| (w - 2.0 * gap) * share);
            let right = wb + wd + 2.0 * gap;
            let upper = (h - gap) * 0.40;
            ViewRects {
                b: at(0.0, 0.0, wb, h),
                d: at(wb + gap, 0.0, wd, h),
                c: at(right, 0.0, wr, upper),
                v3d: Some(at(right, upper + gap, wr, h - gap - upper)),
            }
        }
        ViewLayout::Large3d => {
            // B와 D는 깊이 방향으로 길어서 오른쪽 칸의 위에 나란히 두고, C를 그 아래에 둔다
            let left = (w - gap) * 0.55;
            let right = w - gap - left;
            let x = left + gap;
            let upper = (h - gap) * 0.62;
            let wb = (right - gap) * 0.6;
            ViewRects {
                b: at(x, 0.0, wb, upper),
                d: at(x + wb + gap, 0.0, right - gap - wb, upper),
                c: at(x, upper + gap, right, h - gap - upper),
                v3d: Some(at(0.0, 0.0, left, h)),
            }
        }
        ViewLayout::SlicesOnly => {
            let [wb, wd, wc] = [0.40, 0.25, 0.35].map(|share| (w - 2.0 * gap) * share);
            ViewRects {
                b: at(0.0, 0.0, wb, h),
                d: at(wb + gap, 0.0, wd, h),
                c: at(wb + wd + 2.0 * gap, 0.0, wc, h),
                v3d: None,
            }
        }
    }
}

/// `rect` 안에 그린다.
pub(crate) fn in_rect<R>(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), add)
        .inner
}

/// 3D 뷰를 `rect`에 그린다. 자리가 없으면 3D를 그리지 않게 한다.
pub(crate) fn show_3d_in(
    ui: &mut egui::Ui,
    state: &mut AppState,
    lang: Lang,
    rect: Option<egui::Rect>,
) {
    match rect {
        Some(rect) => in_rect(ui, rect, |ui| view3d::show(ui, state, lang, rect.size())),
        None => state.view3d.wanted = [0, 0],
    }
}

fn live_views(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    let Some(view) = state.live.volume.clone() else {
        ui.centered_and_justified(|ui| ui.label(tr(lang, Key::StatusNoVolume)));
        return;
    };
    // 그림이 바뀌었으면 텍스처를 다시 올린다
    let version = state.live.version;
    for (index, name) in ["slice-b", "slice-c", "slice-d"].into_iter().enumerate() {
        let Some(image) = &state.live.images[index] else {
            continue;
        };
        if state.live.textures[index]
            .as_ref()
            .is_some_and(|(v, _)| *v == version)
        {
            continue;
        }
        let pixels =
            egui::ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.rgba);
        match &mut state.live.textures[index] {
            Some((v, handle)) => {
                handle.set(pixels, egui::TextureOptions::LINEAR);
                *v = version;
            }
            slot => {
                let handle = ui
                    .ctx()
                    .load_texture(name, pixels, egui::TextureOptions::LINEAR);
                *slot = Some((version, handle));
            }
        }
    }
    let texture = |index: usize| state.live.textures[index].as_ref().map(|(_, h)| h.id());
    let (Some(tex_b), Some(tex_c), Some(tex_d)) = (texture(0), texture(1), texture(2)) else {
        return;
    };

    let grid = *view.volume.grid();
    let (min, max) = grid.bounds();
    let x = (min.x.as_mm(), max.x.as_mm());
    let y = (min.y.as_mm(), max.y.as_mm());
    let z = (min.z.as_mm(), max.z.as_mm());
    let at = state.cursor_position().unwrap_or_default();
    let (cx, cy, cz) = (at.x.as_mm(), at.y.as_mm(), at.z.as_mm());
    let axis_x = tr(lang, Key::AxisX);
    let axis_y = tr(lang, Key::AxisY);
    let axis_z = tr(lang, Key::AxisDepth);

    let area = ui.available_rect_before_wrap();
    let rects = view_rects(state.settings.layout, area, ui.spacing().item_spacing.x);
    let mut picked: [Option<(f64, f64)>; 3] = [None; 3];
    picked[0] = in_rect(ui, rects.b, |ui| {
        plane_view(
            ui,
            tr(lang, Key::ViewB),
            (axis_x, axis_z),
            tex_b,
            [x, z],
            (cx, cz),
            true,
            rects.b.size(),
        )
    });
    picked[2] = in_rect(ui, rects.d, |ui| {
        plane_view(
            ui,
            tr(lang, Key::ViewD),
            (axis_y, axis_z),
            tex_d,
            [y, z],
            (cy, cz),
            true,
            rects.d.size(),
        )
    });
    picked[1] = in_rect(ui, rects.c, |ui| {
        plane_view(
            ui,
            tr(lang, Key::ViewC),
            (axis_x, axis_y),
            tex_c,
            [x, y],
            (cx, cy),
            false,
            rects.c.size(),
        )
    });
    show_3d_in(ui, state, lang, rects.v3d);
    ui.advance_cursor_after_rect(area);

    // 한 뷰에서 고른 두 좌표로 커서를 옮긴다. 나머지 한 좌표는 그대로 둔다.
    let mut target = at;
    if let Some((u, v)) = picked[0] {
        (target.x, target.z) = (Meters::from_mm(u), Meters::from_mm(v));
    }
    if let Some((u, v)) = picked[1] {
        (target.x, target.y) = (Meters::from_mm(u), Meters::from_mm(v));
    }
    if let Some((u, v)) = picked[2] {
        (target.y, target.z) = (Meters::from_mm(u), Meters::from_mm(v));
    }
    if picked.iter().any(Option::is_some) {
        let before = state.live.cursor;
        state.set_cursor(grid.nearest(Position { ..target }));
        if state.live.cursor != before {
            // 다른 뷰와 수치 표시줄이 같은 프레임에 바뀌도록 이번 패스를 버리고 다시 그린다
            ui.ctx().request_discard("단면 커서를 옮겼다");
        }
    }
}

/// 전체 파형 모아 보기(UI-12). 소자를 배열의 자리대로 늘어놓고, 칸마다 그 소자가 받은
/// 파형을 같은 눈금으로 그린다. 위쪽이 +Y다.
fn gather_view(ui: &mut egui::Ui, state: &AppState, lang: Lang) {
    let Some(gather) = state.gather.shown.clone() else {
        ui.centered_and_justified(|ui| ui.label(tr(lang, Key::GatherNone)));
        return;
    };
    ui.label(format!(
        "{} {} · {} {} · {:.0} µs",
        tr(lang, Key::GatherTx),
        gather.tx + 1,
        tr(lang, Key::GatherCount),
        gather.shown(),
        gather.duration.as_micros()
    ));
    // 0.1 mm로 반올림한 좌표로 열과 행을 가린다
    let key = |m: contomo_core::Meters| (m.as_mm() * 10.0).round() as i64;
    let mut xs: Vec<i64> = gather.traces.iter().map(|t| key(t.x)).collect();
    let mut ys: Vec<i64> = gather.traces.iter().map(|t| key(t.y)).collect();
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable_by(|a, b| b.cmp(a));
    ys.dedup();
    let room = ui.available_size().max(egui::vec2(64.0, 64.0));
    let (rect, response) = ui.allocate_exact_size(room, egui::Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Image,
            true,
            format!("{} {}", tr(lang, Key::GatherArea), gather.shown()),
        )
    });
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    let (cols, rows) = (xs.len().max(1) as f32, ys.len().max(1) as f32);
    let cell = egui::vec2(rect.width() / cols, rect.height() / rows);
    let scale = if gather.peak > 0.0 { gather.peak } else { 1.0 };
    let font = egui::FontId::proportional(11.0);
    for trace in &gather.traces {
        let col = xs.binary_search(&key(trace.x)).unwrap_or(0) as f32;
        let row = ys.iter().position(|&y| y == key(trace.y)).unwrap_or(0) as f32;
        let area =
            egui::Rect::from_min_size(rect.min + egui::vec2(col * cell.x, row * cell.y), cell)
                .shrink(2.0);
        let is_tx = trace.element == gather.tx;
        let fill = if is_tx {
            visuals.selection.bg_fill.gamma_multiply(0.4)
        } else {
            visuals.extreme_bg_color
        };
        painter.rect_filled(area, 2.0, fill);
        painter.rect_stroke(
            area,
            2.0,
            visuals.widgets.noninteractive.bg_stroke,
            egui::StrokeKind::Inside,
        );
        let name = if is_tx {
            format!("{} · {}", trace.element + 1, tr(lang, Key::GatherSource))
        } else {
            (trace.element + 1).to_string()
        };
        painter.text(
            area.left_top() + egui::vec2(3.0, 1.0),
            egui::Align2::LEFT_TOP,
            name,
            font.clone(),
            visuals.weak_text_color(),
        );
        let Some(samples) = &trace.samples else {
            continue;
        };
        let n = samples.len().max(2) as f32 - 1.0;
        let middle = area.center().y;
        let half = area.height() * 0.45;
        let points: Vec<egui::Pos2> = samples
            .iter()
            .enumerate()
            .map(|(i, v)| {
                egui::pos2(
                    area.left() + area.width() * i as f32 / n,
                    middle - half * (v / scale).clamp(-1.0, 1.0),
                )
            })
            .collect();
        painter.add(egui::Shape::line(
            points,
            egui::Stroke::new(1.0, visuals.text_color()),
        ));
    }
}

fn waveform(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    if state.gather.on {
        return gather_view(ui, state, lang);
    }
    let Some(trace) = state.trace.clone() else {
        ui.centered_and_justified(|ui| ui.label(tr(lang, Key::StatusNoData)));
        return;
    };
    let dt_us = 1.0e6 / trace.sample_rate.value();
    let points = |values: &mut dyn Iterator<Item = f64>| -> Vec<[f64; 2]> {
        values
            .enumerate()
            .map(|(i, v)| [i as f64 * dt_us, v])
            .collect()
    };
    let gate_fill = [
        egui::Color32::from_rgba_unmultiplied(80, 140, 240, 40),
        egui::Color32::from_rgba_unmultiplied(240, 160, 60, 40),
    ];

    let response = Plot::new("waveform")
        .x_axis_label(tr(lang, Key::AxisTime))
        .y_axis_label(tr(lang, Key::AxisAmplitude))
        .legend(Legend::default())
        .show(ui, |plot| {
            for (gate, (name, fill)) in state
                .gates
                .iter()
                .zip([Key::Gate1, Key::Gate2].into_iter().zip(gate_fill))
            {
                plot.span(
                    Span::new(
                        tr(lang, name),
                        gate.start.as_micros()..=gate.end().as_micros(),
                    )
                    .axis(Axis::X)
                    .fill(fill),
                );
            }
            if state.layers.raw {
                let raw = points(&mut trace.raw.iter().map(|&v| f64::from(v)));
                plot.line(Line::new(tr(lang, Key::ShowRaw), raw));
            }
            if state.layers.rectified {
                let rectified = points(&mut trace.filtered.iter().map(|v| v.abs()));
                plot.line(Line::new(tr(lang, Key::ShowRectified), rectified));
            }
            if state.layers.envelope {
                let envelope = points(&mut trace.envelope.iter().copied());
                plot.line(Line::new(tr(lang, Key::ShowEnvelope), envelope).width(2.0));
            }
            plot.vline(VLine::new(
                tr(lang, Key::MarkSearchStart),
                state.search_start().as_micros(),
            ));
            if let Some(echo) = state.echo() {
                plot.vline(VLine::new(tr(lang, Key::MarkEcho), echo.time.as_micros()).width(2.0));
            }
            plot.pointer_coordinate().map(|p| p.x)
        });
    state.cursor_us = response.inner;
}

fn radio<T: PartialEq + Copy>(ui: &mut egui::Ui, current: &mut T, options: &[(T, &str)]) {
    ui.horizontal(|ui| {
        for (value, label) in options {
            ui.radio_value(current, *value, *label);
        }
    });
}

fn settings(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    section(ui, tr(lang, Key::SetDevice));
    // 파일 재생은 파일을 열면 고른 것이 된다. 시뮬레이터는 고르는 즉시 장치가 된다.
    let _ = ui.radio(
        state.device == DeviceKind::Replay,
        tr(lang, Key::DeviceReplay),
    );
    // 한 줄에 놓는다. 세로로 쌓으면 현장용 밀도에서 설정 화면이 창보다 길어진다.
    ui.horizontal(|ui| {
        for (probe, key) in [
            (SimProbe::SinglePair, Key::DeviceSimPair),
            (SimProbe::Linear12, Key::DeviceSimLinear),
            (SimProbe::Matrix4x8, Key::DeviceSimMatrix),
        ] {
            let chosen = state.device == DeviceKind::Simulator(probe);
            if ui.radio(chosen, tr(lang, key)).clicked() && !chosen {
                state.send(Command::UseSimulator(probe));
            }
        }
    });
    // TCP 장치(DEV-04)와 직렬 장치(DEV-05)는 주소를 적고 연결한다. COM3, /dev/ttyACM0은 직렬이다
    ui.horizontal(|ui| {
        let _ = ui.radio(state.device == DeviceKind::Tcp, tr(lang, Key::DeviceTcp));
        let name = ui.label(tr(lang, Key::DeviceAddress));
        ui.add(egui::TextEdit::singleline(&mut state.address_input).desired_width(200.0))
            .labelled_by(name.id);
        if ui.button(tr(lang, Key::DeviceConnect)).clicked() {
            state.send(Command::Connect(state.address_input.trim().to_owned()));
        }
    });
    ui.add_enabled(
        false,
        egui::RadioButton::new(false, tr(lang, Key::DeviceReal)),
    );
    ui.horizontal(|ui| {
        if ui.button(tr(lang, Key::OpenFile)).clicked() {
            state.outbox.push(Action::PickOpen);
        }
        if ui
            .add_enabled(
                !state.scans.is_empty() || state.stored_scans > 0,
                egui::Button::new(tr(lang, Key::SaveProject)),
            )
            .clicked()
        {
            state.outbox.push(Action::PickSave);
        }
    });
    ui.small(tr(lang, Key::OpenHint));
    if let Some((path, scans)) = &state.recovered {
        ui.label(format!(
            "{}: {} ({} {scans})",
            tr(lang, Key::Recovered),
            path.display(),
            tr(lang, Key::StoredScans)
        ));
    }
    if let Some(path) = &state.source {
        ui.label(format!(
            "{}: {}",
            tr(lang, Key::CurrentFile),
            path.display()
        ));
    }

    // 보고서의 첫 쪽에 들어가는 정보. 칸을 벗어나면 엔진에 보낸다.
    section(ui, tr(lang, Key::SetProject));
    let mut changed = false;
    for (key, value) in [
        (Key::ProjectName, &mut state.info_input.name),
        (Key::ProjectStructure, &mut state.info_input.structure),
        (Key::ProjectInspector, &mut state.info_input.inspector),
        (Key::ProjectNote, &mut state.info_input.note),
    ] {
        ui.horizontal(|ui| {
            let name = ui.label(tr(lang, key));
            let edit = ui
                .add(egui::TextEdit::singleline(value).desired_width(320.0))
                .labelled_by(name.id);
            changed |= edit.lost_focus();
        });
    }
    if changed {
        state.commit_info();
    }

    section(ui, tr(lang, Key::SetUnits));
    radio(
        ui,
        &mut state.settings.length_unit,
        &[
            (LengthUnit::Millimeter, tr(lang, Key::UnitMm)),
            (LengthUnit::Inch, tr(lang, Key::UnitInch)),
        ],
    );

    section(ui, tr(lang, Key::SetLanguage));
    radio(
        ui,
        &mut state.settings.lang,
        &[
            (Lang::Ko, tr(lang, Key::LangKo)),
            (Lang::En, tr(lang, Key::LangEn)),
        ],
    );

    section(ui, tr(lang, Key::SetDensity));
    radio(
        ui,
        &mut state.settings.density,
        &[
            (Density::Field, tr(lang, Key::DensityField)),
            (Density::Office, tr(lang, Key::DensityOffice)),
        ],
    );

    // 실시간과 분석 화면의 뷰 배치(UI-11). 다시 실행해도 남는다.
    section(ui, tr(lang, Key::SetLayout));
    radio(
        ui,
        &mut state.settings.layout,
        &[
            (ViewLayout::Standard, tr(lang, Key::LayoutStandard)),
            (ViewLayout::Large3d, tr(lang, Key::LayoutLarge3d)),
            (ViewLayout::SlicesOnly, tr(lang, Key::LayoutSlices)),
        ],
    );

    section(ui, tr(lang, Key::SetFont));
    let font = match &state.font {
        FontSource::Bundled(name) => format!("{}: {name}", tr(lang, Key::FontBundled)),
        FontSource::System(name) => format!("{}: {name}", tr(lang, Key::FontSystem)),
        FontSource::Missing => tr(lang, Key::FontMissing).to_owned(),
    };
    ui.label(font);
}
