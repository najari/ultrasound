//! 보고서에 넣을 그림을 담고 고르는 패널(RPT-01).
//!
//! 뷰를 그림으로 담으면 그 순간의 측정 조건과 커서 값을 함께 적어 둔다. 그림 자체는 앱이
//! 창의 화면에서 그 뷰의 자리를 오려 낸 것이어서, 축과 커서와 표식이 보이는 그대로 들어간다.

use std::sync::Arc;

use contomo_core::CalibrationMethod;
use contomo_render::view3d::DisplayMode;

use super::*;
use crate::slices::Plane;
use crate::state::{CaptureRequest, ExportKind, Shown3d};

/// 담을 수 있는 뷰
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// 분석 화면의 단면
    Slice(Plane),
    /// 3D 뷰
    View3d,
    /// 맵 화면의 두께 지도
    MapThickness,
    /// 맵 화면의 지금 칸 단면
    MapSection,
}

fn view_title(view: View, lang: Lang) -> &'static str {
    match view {
        View::Slice(Plane::Xz) => tr(lang, Key::ViewB),
        View::Slice(Plane::Xy) => tr(lang, Key::ViewC),
        View::Slice(Plane::Yz) => tr(lang, Key::ViewD),
        View::View3d => tr(lang, Key::View3d),
        View::MapThickness => tr(lang, Key::ViewMap),
        View::MapSection => tr(lang, Key::ViewSection),
    }
}

/// 뷰가 화면에 그려진 자리를 찾는 이름. [`remember_rect`]에 준 이름과 같다.
fn rect_name(view: View, lang: Lang) -> &'static str {
    match view {
        View::View3d => VIEW3D_RECT,
        other => view_title(other, lang),
    }
}

/// 지금 보는 데이터의 이름
fn data_name(state: &AppState, lang: Lang) -> String {
    let on_map = match state.tab {
        Tab::Map => true,
        Tab::Analysis => matches!(state.analysis_shown(), Some(Shown3d::Map(..))),
        _ => false,
    };
    if on_map {
        return tr(lang, Key::SubjectMap).to_owned();
    }
    state
        .scans
        .get(state.selected)
        .map_or_else(|| state.device_model.clone(), |scan| scan.label.clone())
}

/// 그림의 기본 제목: 뷰의 이름과 데이터의 이름
pub fn default_title(state: &AppState, lang: Lang, view: View) -> String {
    format!("{} · {}", view_title(view, lang), data_name(state, lang))
}

fn method_text(state: &AppState, lang: Lang) -> String {
    match state.calibration.method() {
        CalibrationMethod::Manual => tr(lang, Key::MethodManual).to_owned(),
        CalibrationMethod::TwoThickness { .. } => tr(lang, Key::MethodTwoThickness).to_owned(),
        CalibrationMethod::OneThickness { .. } => tr(lang, Key::MethodOneThickness).to_owned(),
        CalibrationMethod::SurfaceWave { residual, .. } => format!(
            "{} · {} {:.1} µs",
            tr(lang, Key::MethodSurfaceWave),
            tr(lang, Key::CalResidual),
            residual.as_micros()
        ),
    }
}

/// 그림을 담는 순간의 측정 조건과 커서 값(RPT-01의 수용 기준)
pub fn conditions(state: &AppState, lang: Lang, view: View) -> Vec<(String, String)> {
    let unit = state.settings.length_unit;
    let name = |key: Key| tr(lang, key).to_owned();
    let on_off = |on: bool| name(if on { Key::On } else { Key::Off });
    let c = state.calibration;
    let mut rows = vec![
        (name(Key::ReportData), data_name(state, lang)),
        (
            name(Key::ReadVelocity),
            format!("{:.0} m/s", c.velocity().value()),
        ),
        (
            name(Key::ReadZeroTime),
            format!("{:.1} µs", c.zero_time().as_micros()),
        ),
        (name(Key::CalMethod), method_text(state, lang)),
        (
            name(Key::ProcBandwidth),
            format!("{:.0} kHz", state.processing.bandwidth.as_khz()),
        ),
        (
            name(Key::SurfaceMute),
            on_off(state.processing.surface_mute),
        ),
        (name(Key::ProcVoxel), unit.format(state.processing.voxel)),
        (
            name(Key::DispGain),
            format!("{:.0} dB", state.display.digital_gain_db),
        ),
        (
            name(Key::DispRange),
            format!("{:.0} dB", state.display.range_db),
        ),
    ];
    // 커서 값: 분석 화면에서는 분석 커서, 맵 화면에서는 지금 칸
    let cursor = state.cursor_3d();
    if let Some(at) = cursor {
        rows.push((
            name(Key::ReadCursor),
            format!(
                "X {} · Y {} · {} {}",
                unit.format(at.x),
                unit.format(at.y),
                tr(lang, Key::MeasDepth),
                unit.format(at.z)
            ),
        ));
    }
    if let (Some(shown), Some(at)) = (state.shown_3d(), cursor) {
        let volume = shown.volume();
        let [ix, iy, iz] = volume.grid().nearest(at);
        let db = crate::slices::amplitude_db(volume.at(ix, iy, iz), volume.max());
        rows.push((
            name(Key::ReadAmplitude),
            format!("{:.1} dB", db + state.display.digital_gain_db),
        ));
    }
    if state.tab == Tab::Map {
        rows.push((
            name(Key::ReadThickness),
            reading_text(state.map.current_reading(), unit, lang),
        ));
    }
    if view == View::View3d {
        let mode = match state.view3d.mode {
            DisplayMode::Mip => Key::ModeMip,
            DisplayMode::Isosurface => Key::ModeIso,
            DisplayMode::Composite => Key::ModeComposite,
        };
        rows.push((name(Key::Mode3d), name(mode)));
    }
    rows
}

/// 뷰 하나를 보고서 그림으로 담아 달라고 앱에 청한다. 그 뷰가 화면에 없으면 아무 일도 없다.
pub(super) fn capture(ctx: &egui::Context, state: &mut AppState, lang: Lang, view: View) {
    let Some(rect) = recall_rect(ctx, rect_name(view, lang)) else {
        return;
    };
    let request = CaptureRequest {
        rect,
        title: default_title(state, lang, view),
        conditions: conditions(state, lang, view),
    };
    state.outbox.push(Action::Capture(Box::new(request)));
}

/// 조정 패널의 보고서 구획: 그림 담기, 담은 그림의 제목과 설명과 순서, PDF 만들기
pub(super) fn rows(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    section(ui, tr(lang, Key::SecReport));
    let views: &[(View, Key)] = if state.tab == Tab::Map {
        &[
            (View::MapThickness, Key::CaptureMap),
            (View::MapSection, Key::CaptureSection),
            (View::View3d, Key::Capture3d),
        ]
    } else {
        &[
            (View::Slice(Plane::Xz), Key::CaptureB),
            (View::Slice(Plane::Xy), Key::CaptureC),
            (View::Slice(Plane::Yz), Key::CaptureD),
            (View::View3d, Key::Capture3d),
        ]
    };
    let has_data = state.shown_3d().is_some();
    ui.horizontal_wrapped(|ui| {
        for (view, key) in views {
            if ui
                .add_enabled(has_data, egui::Button::new(tr(lang, *key)))
                .clicked()
            {
                capture(ui.ctx(), state, lang, *view);
            }
        }
    });
    value_row(
        ui,
        tr(lang, Key::FigureCount),
        &state.figures.len().to_string(),
    );

    // 담은 그림: 제목과 설명을 적고 순서를 바꾼다
    let count = state.figures.len();
    let mut swap = None;
    let mut remove = None;
    for (index, figure) in state.figures.iter_mut().enumerate() {
        ui.push_id(("figure", index), |ui| {
            ui.separator();
            ui.horizontal(|ui| {
                let name = ui.label(format!("{} {}", tr(lang, Key::FigureTitle), index + 1));
                ui.add(egui::TextEdit::singleline(&mut figure.title).desired_width(170.0))
                    .labelled_by(name.id);
            });
            let name = ui.label(tr(lang, Key::FigureDescription));
            ui.add(
                egui::TextEdit::multiline(&mut figure.description)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(name.id);
            ui.horizontal(|ui| {
                let up = egui::Button::new(tr(lang, Key::FigureUp));
                if ui.add_enabled(index > 0, up).clicked() {
                    swap = Some((index, index - 1));
                }
                let down = egui::Button::new(tr(lang, Key::FigureDown));
                if ui.add_enabled(index + 1 < count, down).clicked() {
                    swap = Some((index, index + 1));
                }
                if ui.button(tr(lang, Key::FigureDelete)).clicked() {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some((a, b)) = swap {
        state.figures.swap(a, b);
    }
    if let Some(index) = remove {
        state.figures.remove(index);
    }

    // 그림이 없어도 프로젝트 정보, 교정 기록, 주석 표로 보고서를 만들 수 있다
    let has_project = !state.scans.is_empty() || state.map.view.is_some();
    if ui
        .add_enabled(has_project, egui::Button::new(tr(lang, Key::ReportMake)))
        .clicked()
    {
        state.outbox.push(Action::PickReport);
    }

    // --- 내보내기(DAT-06) ---
    section(ui, tr(lang, Key::SecExport));
    let options = [
        (
            ExportKind::ThicknessCsv,
            Key::ExportThickness,
            state.thickness_source().is_some(),
        ),
        (ExportKind::VolumeNpy, Key::ExportVolume, has_data),
        (
            ExportKind::FiguresPng,
            Key::ExportFigures,
            !state.figures.is_empty(),
        ),
    ];
    ui.horizontal_wrapped(|ui| {
        for (kind, key, enabled) in options {
            if ui
                .add_enabled(enabled, egui::Button::new(tr(lang, key)))
                .clicked()
            {
                state.outbox.push(Action::Export(kind));
            }
        }
    });
}

/// 1970-01-01부터의 날 수를 (연, 월, 일)로 바꾼다(그레고리력).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// 1970-01-01 00:00:00 UTC부터의 초를 "YYYY-MM-DD HH:MM UTC"로 적는다.
pub(crate) fn utc_text(unix_s: u64) -> String {
    let secs = unix_s as i64;
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let rest = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3_600,
        (rest % 3_600) / 60
    )
}

fn calibration_method(c: &contomo_core::Calibration, lang: Lang) -> String {
    match c.method() {
        CalibrationMethod::Manual => tr(lang, Key::MethodManual).to_owned(),
        CalibrationMethod::TwoThickness { references, .. } => format!(
            "{} ({} {:.1} mm, {:.1} mm)",
            tr(lang, Key::MethodTwoThickness),
            tr(lang, Key::KnownThickness),
            references[0].thickness.as_mm(),
            references[1].thickness.as_mm()
        ),
        CalibrationMethod::OneThickness { reference, .. } => format!(
            "{} ({} {:.1} mm)",
            tr(lang, Key::MethodOneThickness),
            tr(lang, Key::KnownThickness),
            reference.thickness.as_mm()
        ),
        CalibrationMethod::SurfaceWave {
            residual,
            pairs_used,
        } => format!(
            "{} · {} {:.2} µs · {pairs_used}",
            tr(lang, Key::MethodSurfaceWave),
            tr(lang, Key::CalResidual),
            residual.as_micros()
        ),
    }
}

/// 모양만으로 구한 값. 볼륨이 없어도 적을 수 있다.
fn shape_text(shape: &contomo_core::AnnotationShape, unit: LengthUnit, lang: Lang) -> String {
    use contomo_core::AnnotationShape as Shape;
    match shape {
        Shape::Point(p) => analysis::position_text(*p, unit, lang),
        Shape::Distance(..) | Shape::Curve(_) => format!(
            "{} {}",
            tr(lang, Key::MeasLength),
            unit.format(shape.length().unwrap_or(Meters::ZERO))
        ),
        Shape::Box { min, max } => format!(
            "{} {} × {} × {} · {}",
            tr(lang, Key::MeasSize),
            unit.format(max.x - min.x),
            unit.format(max.y - min.y),
            unit.format(max.z - min.z),
            analysis::position_text(shape.anchor(), unit, lang)
        ),
    }
}

/// 보고서에 넣을 두께 지도 그림. 맵이 있으면 맵의 것, 없으면 보고 있는 볼륨의 것이다.
fn thickness_figure(state: &AppState, lang: Lang) -> Option<contomo_io::report::ReportFigure> {
    let unit = state.settings.length_unit;
    let (map, coverage) = match state.map.view.as_ref().and_then(|v| {
        v.thickness
            .as_ref()
            .map(|t| (Arc::clone(t), Some(Arc::clone(&v.coverage))))
    }) {
        Some(found) => found,
        None => {
            let view = state.live.volume.as_ref()?;
            (Arc::new(view.map.clone()), None)
        }
    };
    let made = crate::slices::thickness_image(&map, coverage.as_deref().map_or(&[][..], |c| c));
    let none = tr(lang, Key::NoValue).to_owned();
    let range = made.range.map_or(none.clone(), |(lo, hi)| {
        format!("{} – {}", unit.format(lo), unit.format(hi))
    });
    let median = map.median().map_or(none, |d| unit.format(d));
    // 화면과 같이 위쪽이 +Y가 되게 줄의 순서를 뒤집는다. 그림의 첫 줄은 Y가 가장 작은 줄이다.
    let image = made.image;
    let row = image.width * 4;
    let rgba: Vec<u8> = image
        .rgba
        .chunks(row.max(1))
        .rev()
        .flatten()
        .copied()
        .collect();
    Some(contomo_io::report::ReportFigure {
        title: tr(lang, Key::RptThicknessMap).to_owned(),
        description: tr(lang, Key::RptMapLegend).to_owned(),
        conditions: vec![
            (tr(lang, Key::RptRange).to_owned(), range),
            (tr(lang, Key::ReadMedian).to_owned(), median),
            (
                tr(lang, Key::RptReadable).to_owned(),
                format!("{} / {}", map.readable(), map.columns().len()),
            ),
            (
                tr(lang, Key::ReadVelocity).to_owned(),
                format!("{:.0} m/s", state.calibration.velocity().value()),
            ),
        ],
        width: image.width as u32,
        height: image.height as u32,
        rgba,
    })
}

/// 보고서 문서를 만든다(RPT-02). 프로젝트 정보, 교정 기록, 주석 표, 담은 그림, 두께 지도다.
/// `today_unix_s`는 작성일이다.
pub fn document(state: &AppState, lang: Lang, today_unix_s: u64) -> contomo_io::report::Report {
    use contomo_io::report::{Report, ReportFigure, ReportTable};
    let unit = state.settings.length_unit;
    let details = &state.details;
    let none = tr(lang, Key::NoValue).to_owned();
    let or_none = |text: &str| {
        if text.is_empty() {
            none.clone()
        } else {
            text.to_owned()
        }
    };
    let title = if details.info.name.is_empty() {
        tr(lang, Key::ReportTitle).to_owned()
    } else {
        format!("{} · {}", tr(lang, Key::ReportTitle), details.info.name)
    };
    let device = details.device.clone().unwrap_or_else(|| {
        if state.device_model.is_empty() {
            none.clone()
        } else {
            state.device_model.clone()
        }
    });
    let mut info = vec![
        (
            tr(lang, Key::RptProject).to_owned(),
            or_none(&details.info.name),
        ),
        (
            tr(lang, Key::RptStructure).to_owned(),
            or_none(&details.info.structure),
        ),
        (
            tr(lang, Key::RptInspector).to_owned(),
            or_none(&details.info.inspector),
        ),
        (
            tr(lang, Key::RptDate).to_owned(),
            utc_text(today_unix_s)[..10].to_owned(),
        ),
        (tr(lang, Key::RptDevice).to_owned(), device),
        (
            tr(lang, Key::RptProgram).to_owned(),
            format!("ConTomo {}", env!("CARGO_PKG_VERSION")),
        ),
    ];
    if let Some(source) = state.source.as_ref().and_then(|p| p.file_name()) {
        info.push((
            tr(lang, Key::RptSource).to_owned(),
            source.to_string_lossy().into_owned(),
        ));
    }
    if !details.info.note.is_empty() {
        info.push((
            tr(lang, Key::ProjectNote).to_owned(),
            details.info.note.clone(),
        ));
    }

    // 교정 기록. 두께가 어느 교정에 근거했는지 쓰는 스캔으로 추적한다.
    // 실시간 측정이면 프레임마다 바뀌는 자동 교정의 마지막 값을 쓴다. 연 프로젝트면 파일의
    // 교정 기록을 모두 쓴다.
    let live = state.is_live() && details.scans.is_empty();
    let records: Vec<contomo_core::CalibrationRecord> = if live {
        state.calibration_record.into_iter().collect()
    } else {
        details.calibrations.clone()
    };
    let rows = records
        .iter()
        .enumerate()
        .map(|(index, record)| {
            let c = record.calibration;
            let users: Vec<&str> = details
                .scans
                .iter()
                .filter(|(_, used)| *used == Some(index))
                .map(|(label, _)| label.as_str())
                .collect();
            let uses = if live {
                tr(lang, Key::RptLive).to_owned()
            } else if users.len() > 4 {
                format!("{} … ({})", users[..4].join(", "), users.len())
            } else if users.is_empty() {
                none.clone()
            } else {
                users.join(", ")
            };
            vec![
                (index + 1).to_string(),
                format!("{:.0} m/s", c.velocity().value()),
                format!("{:.2} µs", c.zero_time().as_micros()),
                calibration_method(&c, lang),
                record.recorded_at_unix_s.map_or(none.clone(), utc_text),
                uses,
            ]
        })
        .collect::<Vec<_>>();
    let calibrations = ReportTable {
        title: tr(lang, Key::RptCalibrations).to_owned(),
        headers: [
            Key::RptNumber,
            Key::ReadVelocity,
            Key::ReadZeroTime,
            Key::CalMethod,
            Key::RptWhen,
            Key::RptUses,
        ]
        .map(|key| tr(lang, key).to_owned())
        .to_vec(),
        rows: if rows.is_empty() {
            vec![vec![tr(lang, Key::RptNoCalibration).to_owned()]]
        } else {
            rows
        },
    };

    // 주석 표. 보고 있는 볼륨에 붙은 주석은 진폭까지 잰 값을, 아니면 모양에서 구한 값을 적는다.
    let shown = state.analysis_target();
    let rows = state
        .annotations
        .iter()
        .enumerate()
        .map(|(index, note)| {
            let data = match note.target {
                contomo_core::AnnotationTarget::Scan(scan) => details
                    .scans
                    .get(scan)
                    .map_or_else(|| format!("#{}", scan + 1), |(label, _)| label.clone()),
                contomo_core::AnnotationTarget::Map(_) => tr(lang, Key::SubjectMap).to_owned(),
            };
            let measured = if Some(note.target) == shown {
                state
                    .measure_of(index)
                    .map(|m| analysis::measure_text(&m, unit, lang))
            } else {
                None
            }
            .unwrap_or_else(|| shape_text(&note.shape_under(&state.calibration), unit, lang));
            let mut text = note.note.clone();
            if note.moved_under(&state.calibration) {
                if !text.is_empty() {
                    text.push_str(" · ");
                }
                text.push_str(tr(lang, Key::AnnotationMoved));
            }
            vec![
                (index + 1).to_string(),
                tr(lang, analysis::kind_key(note.kind)).to_owned(),
                data,
                measured,
                text,
                format!("{:.0} m/s", note.placed_with.velocity().value()),
            ]
        })
        .collect::<Vec<_>>();
    let annotations = ReportTable {
        title: tr(lang, Key::SecAnnotations).to_owned(),
        headers: [
            Key::RptNumber,
            Key::AnnotationKind,
            Key::ReportData,
            Key::RptResult,
            Key::AnnotationNote,
            Key::RptPlaced,
        ]
        .map(|key| tr(lang, key).to_owned())
        .to_vec(),
        rows: if rows.is_empty() {
            vec![vec![tr(lang, Key::RptNoAnnotations).to_owned()]]
        } else {
            rows
        },
    };

    let mut figures: Vec<ReportFigure> = state
        .figures
        .iter()
        .map(|figure| ReportFigure {
            title: figure.title.clone(),
            description: figure.description.clone(),
            conditions: figure.conditions.clone(),
            width: figure.image.width as u32,
            height: figure.image.height as u32,
            rgba: figure.image.rgba.clone(),
        })
        .collect();
    figures.extend(thickness_figure(state, lang));

    Report {
        title,
        info,
        tables: vec![calibrations, annotations],
        figures,
        ..Report::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpt_02_dates_are_written_in_utc() {
        assert_eq!(utc_text(0), "1970-01-01 00:00 UTC");
        // 2026-12-07 13:45 UTC
        assert_eq!(utc_text(1_796_651_100), "2026-12-07 13:45 UTC");
        // 윤년의 2월 29일
        assert_eq!(utc_text(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(utc_text(4_107_542_400), "2100-03-01 00:00 UTC");
    }
}
