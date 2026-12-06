//! 화면 그리기(UI-01–UI-04, 설계 문서 7절).
//!
//! 여기서는 상태를 읽어 그리고 [`Action`](crate::state::Action)을 내는 일만 한다.
//! 계산과 입출력은 처리 스레드가 한다.

use std::ops::RangeInclusive;

use contomo_core::{Hertz, Meters, Seconds};
use contomo_dsp::{Reading, Unreadable};
use eframe::egui;
use egui_plot::{Axis, Legend, Line, Plot, Span, VLine};

use crate::engine::Command;
use crate::i18n::{Key, Lang, tr};
use crate::state::{Action, AppState, Density, FontSource, LengthUnit, Status, Tab};

/// 조정 패널의 폭[px]
const ADJUST_WIDTH: f32 = 360.0;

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
    egui::Panel::top("readout").show(ui, |ui| readout(ui, state, lang));
    egui::Panel::bottom("status").show(ui, |ui| status(ui, state, lang));

    match state.tab {
        Tab::Waveform => {
            egui::Panel::right("adjust")
                .exact_size(ADJUST_WIDTH)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| adjust(ui, state, lang));
                });
            egui::CentralPanel::default().show(ui, |ui| waveform(ui, state, lang));
        }
        Tab::Settings => {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| settings(ui, state, lang));
            });
        }
        Tab::Live | Tab::Map | Tab::Analysis => {
            let key = match state.tab {
                Tab::Live => Key::LaterLive,
                Tab::Map => Key::LaterMap,
                _ => Key::LaterAnalysis,
            };
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| ui.label(tr(lang, key)));
            });
        }
    }
}

fn tabs(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    ui.horizontal(|ui| {
        for tab in Tab::ALL {
            ui.selectable_value(&mut state.tab, tab, tr(lang, tab.key()));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(name) = state.source.as_ref().and_then(|p| p.file_name()) {
                ui.add(egui::Label::new(name.to_string_lossy()).truncate());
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
        if state.saturated() {
            ui.separator();
            ui.colored_label(ui.visuals().warn_fg_color, tr(lang, Key::StatusSaturated));
        }
        if !state.scans.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(format!(
                    "{}{}",
                    state.scans.len(),
                    tr(lang, Key::StatusScans)
                ));
            });
        }
    });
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
            if ui.button("+").clicked() {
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
            if ui.button("−").clicked() {
                *value -= step;
            }
        });
    });
    *value = value.clamp(*range.start(), *range.end());
    *value != before
}

/// 구획의 제목을 그린다. 제목의 id를 돌려주어 구획 안의 위젯에 이름으로 붙일 수 있게 한다.
fn section(ui: &mut egui::Ui, title: &str) -> egui::Id {
    ui.add_space(6.0);
    let id = ui.strong(title).id;
    ui.separator();
    id
}

fn adjust(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    let unit = state.settings.length_unit;
    let has_data = !state.scans.is_empty();

    section(ui, tr(lang, Key::SecPlayback));
    ui.add_enabled_ui(has_data, |ui| {
        ui.horizontal(|ui| {
            if state.playing {
                if ui.button(tr(lang, Key::Pause)).clicked() {
                    state.send(Command::Pause);
                }
            } else if ui.button(tr(lang, Key::Play)).clicked() {
                state.send(Command::Play);
            }
            if ui.button(tr(lang, Key::Restart)).clicked() {
                state.send(Command::Restart);
            }
        });
        let mut number = (state.selected + 1) as f64;
        let last = state.scans.len().max(1) as f64;
        if stepper(
            ui,
            tr(lang, Key::ScanNumber),
            &mut number,
            1.0,
            1.0..=last,
            0,
            "",
        ) {
            state.select(number as usize - 1);
        }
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
            if stepper(
                ui,
                tr(lang, Key::KnownThickness),
                &mut mm,
                1.0,
                10.0..=3000.0,
                1,
                " mm",
            ) {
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

    section(ui, tr(lang, Key::SecProcessing));
    let mut khz = state.processing.center.as_khz();
    let mut dead_us = state.processing.dead_time.as_micros();
    let mut processing_changed = stepper(
        ui,
        tr(lang, Key::CenterFreq),
        &mut khz,
        5.0,
        10.0..=100.0,
        0,
        " kHz",
    );
    processing_changed |= stepper(
        ui,
        tr(lang, Key::DeadTime),
        &mut dead_us,
        10.0,
        0.0..=1000.0,
        0,
        " µs",
    );
    ui.horizontal(|ui| {
        ui.label(tr(lang, Key::MinThickness));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(unit.format(state.min_thickness()));
        });
    });
    let mut mute = state.processing.surface_mute.is_some();
    if ui.checkbox(&mut mute, tr(lang, Key::SurfaceMute)).changed() {
        // 영점 시간부터 불감대의 절반까지를 줄인다
        state.processing.surface_mute =
            mute.then(|| state.calibration.zero_time() + state.processing.dead_time / 2.0);
        processing_changed = true;
    }
    if processing_changed {
        state.processing.center = Hertz::from_khz(khz);
        state.processing.dead_time = Seconds::from_micros(dead_us);
        state.commit_processing();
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
        ui.horizontal(|ui| {
            ui.label(tr(lang, Key::GatePeak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.strong(peak);
            });
        });
    }
    if gates_changed {
        state.refresh_gates();
    }
    ui.horizontal(|ui| {
        ui.label(tr(lang, Key::GateDifference));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let difference = state
                .gate_difference()
                .map_or(tr(lang, Key::NoValue).to_owned(), micros);
            ui.strong(difference);
        });
    });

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

fn waveform(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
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
    // 1단계에는 파일 재생뿐이다. 나머지는 자리만 보여 준다.
    let _ = ui.radio(true, tr(lang, Key::DeviceReplay));
    ui.add_enabled(
        false,
        egui::RadioButton::new(false, tr(lang, Key::DeviceSimulator)),
    );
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
                !state.scans.is_empty(),
                egui::Button::new(tr(lang, Key::SaveProject)),
            )
            .clicked()
        {
            state.outbox.push(Action::PickSave);
        }
    });
    ui.small(tr(lang, Key::OpenHint));
    if let Some(path) = &state.source {
        ui.label(format!(
            "{}: {}",
            tr(lang, Key::CurrentFile),
            path.display()
        ));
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

    section(ui, tr(lang, Key::SetFont));
    let font = match &state.font {
        FontSource::Bundled(name) => format!("{}: {name}", tr(lang, Key::FontBundled)),
        FontSource::System(name) => format!("{}: {name}", tr(lang, Key::FontSystem)),
        FontSource::Missing => tr(lang, Key::FontMissing).to_owned(),
    };
    ui.label(font);
}
