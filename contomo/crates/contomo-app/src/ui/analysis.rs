//! 분석 화면(UI-09): 재처리, 판독 도구(점, 거리, 상자, 곡선), 주석 목록.
//!
//! 연 프로젝트의 스캔 하나를 재구성한 볼륨이나 맵의 합성 볼륨을 본다. 단면을 눌러 표식을
//! 찍으면 주석이 되어 프로젝트에 저장된다.

use contomo_core::{AnnotationKind, AnnotationShape};
use contomo_dsp::Measure;
use egui_plot::{Line, MarkerShape, PlotPoints, Points, Polygon};

use super::*;
use crate::slices::Plane;
use crate::state::{Shown3d, Subject, Tool};

pub(super) fn kind_key(kind: AnnotationKind) -> Key {
    match kind {
        AnnotationKind::Rebar => Key::KindRebar,
        AnnotationKind::Duct => Key::KindDuct,
        AnnotationKind::Void => Key::KindVoid,
        AnnotationKind::Delamination => Key::KindDelamination,
        AnnotationKind::BackWall => Key::KindBackWall,
        AnnotationKind::Other => Key::KindOther,
    }
}

fn tool_key(tool: Tool) -> Key {
    match tool {
        Tool::Cursor => Key::ToolCursor,
        Tool::Point => Key::ToolPoint,
        Tool::Distance => Key::ToolDistance,
        Tool::Box => Key::ToolBox,
        Tool::Curve => Key::ToolCurve,
    }
}

/// 좌표 하나를 "X … · Y … · 깊이 …"로 적는다.
pub(super) fn position_text(p: Position, unit: LengthUnit, lang: Lang) -> String {
    format!(
        "X {} · Y {} · {} {}",
        unit.format(p.x),
        unit.format(p.y),
        tr(lang, Key::MeasDepth),
        unit.format(p.z)
    )
}

/// 측정값을 한 줄로 적는다(설계 문서 9.1절의 "결과").
pub(crate) fn measure_text(measure: &Measure, unit: LengthUnit, lang: Lang) -> String {
    match measure {
        Measure::Point {
            position,
            amplitude_db,
        } => format!(
            "{} · {amplitude_db:.1} dB",
            position_text(*position, unit, lang)
        ),
        Measure::Distance { length, components } => format!(
            "{} {} (ΔX {} · ΔY {} · Δ{} {})",
            tr(lang, Key::MeasLength),
            unit.format(*length),
            unit.format(components[0]),
            unit.format(components[1]),
            tr(lang, Key::MeasDepth),
            unit.format(components[2])
        ),
        Measure::Box {
            size,
            peak,
            peak_db,
            centroid,
        } => format!(
            "{} {} × {} × {} · {} {} · {peak_db:.1} dB · {} {}",
            tr(lang, Key::MeasSize),
            unit.format(size[0]),
            unit.format(size[1]),
            unit.format(size[2]),
            tr(lang, Key::MeasPeak),
            position_text(*peak, unit, lang),
            tr(lang, Key::MeasCentroid),
            position_text(*centroid, unit, lang)
        ),
        Measure::Curve { length, points } => format!(
            "{} {} · {} {points}",
            tr(lang, Key::MeasLength),
            unit.format(*length),
            tr(lang, Key::MeasPoints)
        ),
    }
}

/// 수치 표시줄
pub(super) fn readout(ui: &mut egui::Ui, state: &AppState, lang: Lang) {
    let unit = state.settings.length_unit;
    let none = tr(lang, Key::NoValue);
    let shown = state.analysis_shown();
    let at = state.analysis_cursor();
    ui.horizontal(|ui| {
        let amplitude = shown.as_ref().map_or(none.to_owned(), |shown| {
            let [ix, iy, iz] = state.analysis.cursor;
            let (volume, grid) = (shown.volume(), shown.volume().grid());
            let value = volume.at(
                ix.min(grid.nx() - 1),
                iy.min(grid.ny() - 1),
                iz.min(grid.nz() - 1),
            );
            let db = crate::slices::amplitude_db(value, volume.max());
            format!("{:.1} dB", db + state.display.digital_gain_db)
        });
        cell(ui, tr(lang, Key::ReadAmplitude), &amplitude);
        let position = at.map_or(none.to_owned(), |p| position_text(p, unit, lang));
        cell(ui, tr(lang, Key::ReadPosition), &position);
        // 커서가 놓인 열의 두께
        let [ix, iy, _] = state.analysis.cursor;
        let reading = match &shown {
            Some(Shown3d::Live(view, _)) => view.map.at(ix, iy).map(|c| c.reading),
            Some(Shown3d::Map(..)) => state
                .map
                .view
                .as_ref()
                .and_then(|view| view.thickness.as_ref())
                .and_then(|map| map.at(ix, iy))
                .map(|c| c.reading),
            None => None,
        };
        cell(
            ui,
            tr(lang, Key::ReadThickness),
            &reading_text(reading, unit, lang),
        );
        cell(
            ui,
            tr(lang, Key::ReadVelocity),
            &format!("{:.0} m/s", state.calibration.velocity().value()),
        );
        cell(
            ui,
            tr(lang, Key::SecAnnotations),
            &state.shown_annotations().len().to_string(),
        );
    });
}

/// 조정 패널: 판독 도구, 주석 목록, 보고서, 볼 데이터와 재처리
pub(super) fn adjust(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    // 이 화면에서 주로 하는 일을 위에 둔다. 조정 패널이 길어 아래쪽은 스크롤해야 보인다.
    // --- 판독 도구 ---
    section(ui, tr(lang, Key::SecTools));
    let before = state.analysis.tool;
    ui.horizontal_wrapped(|ui| {
        for tool in Tool::ALL {
            ui.selectable_value(&mut state.analysis.tool, tool, tr(lang, tool_key(tool)));
        }
    });
    if state.analysis.tool != before {
        state.analysis.pending.clear();
    }
    let kinds: Vec<(AnnotationKind, String)> = AnnotationKind::ALL
        .into_iter()
        .map(|kind| (kind, tr(lang, kind_key(kind)).to_owned()))
        .collect();
    chooser(
        ui,
        tr(lang, Key::ToolKind),
        &mut state.analysis.kind,
        &kinds,
    );
    ui.checkbox(&mut state.analysis.snap, tr(lang, Key::ToolSnap));
    if !state.analysis.pending.is_empty() {
        value_row(
            ui,
            tr(lang, Key::ToolPending),
            &state.analysis.pending.len().to_string(),
        );
        ui.horizontal(|ui| {
            let can_finish =
                state.analysis.tool == Tool::Curve && state.analysis.pending.len() >= 2;
            if ui
                .add_enabled(can_finish, egui::Button::new(tr(lang, Key::CurveFinish)))
                .clicked()
            {
                state.finish_curve();
            }
            if ui.button(tr(lang, Key::PendingClear)).clicked() {
                state.analysis.pending.clear();
            }
        });
    }

    // --- 주석 목록 ---
    section(ui, tr(lang, Key::SecAnnotations));
    let unit = state.settings.length_unit;
    let rows: Vec<(usize, String, bool)> = state
        .shown_annotations()
        .into_iter()
        .map(|(index, note)| {
            let measured = state
                .measure_of(index)
                .map_or(String::new(), |m| measure_text(&m, unit, lang));
            let text = format!(
                "#{} {} · {measured}",
                index + 1,
                tr(lang, kind_key(note.kind))
            );
            (index, text, note.moved_under(&state.calibration))
        })
        .collect();
    if rows.is_empty() {
        ui.small(tr(lang, Key::AnnotationNone));
    }
    for (index, text, moved) in rows {
        let chosen = state.analysis.selected == Some(index);
        if ui.selectable_label(chosen, text).clicked() && !chosen {
            state.select_annotation(index);
        }
        if moved {
            // 표식을 찍은 뒤에 교정이 바뀌었다(설계 문서 9.1절)
            ui.colored_label(ui.visuals().warn_fg_color, tr(lang, Key::AnnotationMoved));
        }
        if state.analysis.selected != Some(index) {
            continue;
        }
        let Some(mut kind) = state.annotations.get(index).map(|note| note.kind) else {
            continue;
        };
        let update = |state: &mut AppState, kind: AnnotationKind| {
            let note = state.analysis.note.clone();
            state.send(Command::UpdateAnnotation { index, kind, note });
        };
        if chooser(ui, tr(lang, Key::AnnotationKind), &mut kind, &kinds) {
            update(state, kind);
        }
        ui.horizontal(|ui| {
            let name = ui.label(tr(lang, Key::AnnotationNote));
            let edit = ui
                .add(egui::TextEdit::singleline(&mut state.analysis.note).desired_width(200.0))
                .labelled_by(name.id);
            if edit.lost_focus() {
                update(state, kind);
            }
        });
        if ui.button(tr(lang, Key::AnnotationDelete)).clicked() {
            state.analysis.selected = None;
            state.send(Command::DeleteAnnotation(index));
        }
    }

    report::rows(ui, state, lang);

    section(ui, tr(lang, Key::SecSubject));
    let has_map = state
        .map
        .view
        .as_ref()
        .is_some_and(|view| view.volume.is_some());
    if has_map {
        let subjects = [
            (Subject::Scan, tr(lang, Key::SubjectScan).to_owned()),
            (Subject::Map, tr(lang, Key::SubjectMap).to_owned()),
        ];
        if chooser(
            ui,
            tr(lang, Key::AnalysisSubject),
            &mut state.analysis.subject,
            &subjects,
        ) {
            state.analysis.pending.clear();
            state.analysis.selected = None;
        }
    }
    if !state.scans.is_empty() {
        let mut number = (state.selected + 1) as f64;
        if stepper(
            ui,
            tr(lang, Key::ScanNumber),
            &mut number,
            1.0,
            1.0..=state.scans.len() as f64,
            0,
            "",
        ) {
            state.select(number as usize - 1);
        }
    }

    // --- 재처리: 교정이나 처리 조건을 바꾸면 볼륨을 다시 만든다 ---
    processing_rows(ui, state, lang, false);
    let stored = !state.is_live() && !state.scans.is_empty();
    if ui
        .add_enabled(stored, egui::Button::new(tr(lang, Key::AutoCalibrate)))
        .clicked()
    {
        state.send(Command::AutoCalibrate);
    }

    view3d::rows(ui, state, lang);
    display_rows(ui, state, lang);
}

/// 좌표를 단면 위의 점으로 옮긴다. 세로가 깊이인 단면은 부호를 뒤집는다.
fn project(plane: Plane, p: Position, sign: f64) -> [f64; 2] {
    match plane {
        Plane::Xz => [p.x.as_mm(), sign * p.z.as_mm()],
        Plane::Xy => [p.x.as_mm(), sign * p.y.as_mm()],
        Plane::Yz => [p.y.as_mm(), sign * p.z.as_mm()],
    }
}

/// 주석과 찍고 있는 점을 단면 위에 겹쳐 그린다. 단면에서 떨어져 있는 것도 그 단면에
/// 비춘 자리에 그린다.
fn overlay(
    plot: &mut egui_plot::PlotUi<'_>,
    sign: f64,
    plane: Plane,
    shapes: &[(AnnotationShape, bool)],
    pending: &[Position],
) {
    let normal = egui::Color32::from_rgb(110, 230, 255);
    let chosen = egui::Color32::from_rgb(255, 235, 90);
    for (shape, selected) in shapes {
        let color = if *selected { chosen } else { normal };
        let points: Vec<[f64; 2]> = shape
            .points()
            .into_iter()
            .map(|p| project(plane, p, sign))
            .collect();
        match shape {
            AnnotationShape::Box { .. } => {
                let (a, b) = (points[0], points[1]);
                let corners = vec![a, [b[0], a[1]], b, [a[0], b[1]]];
                plot.polygon(
                    Polygon::new("", PlotPoints::from(corners))
                        .fill_color(egui::Color32::TRANSPARENT)
                        .stroke(egui::Stroke::new(2.0, color)),
                );
            }
            AnnotationShape::Distance(..) | AnnotationShape::Curve(_) => {
                plot.line(Line::new("", PlotPoints::from(points.clone())).color(color));
                plot.points(
                    Points::new("", PlotPoints::from(points))
                        .radius(3.0)
                        .color(color),
                );
            }
            AnnotationShape::Point(_) => {
                plot.points(
                    Points::new("", PlotPoints::from(points))
                        .radius(5.0)
                        .shape(MarkerShape::Cross)
                        .color(color),
                );
            }
        }
    }
    if !pending.is_empty() {
        let points: Vec<[f64; 2]> = pending.iter().map(|p| project(plane, *p, sign)).collect();
        let color = egui::Color32::from_rgb(255, 150, 60);
        plot.line(Line::new("", PlotPoints::from(points.clone())).color(color));
        plot.points(
            Points::new("", PlotPoints::from(points))
                .radius(4.0)
                .color(color),
        );
    }
}

/// 뷰 영역: B, D, C 단면과 3D 뷰. 단면에는 주석이 겹쳐 보인다.
pub(super) fn views(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    state.refresh_analysis();
    let Some(shown) = state.analysis_shown() else {
        ui.centered_and_justified(|ui| ui.label(tr(lang, Key::AnalysisNoData)));
        return;
    };
    let version = state.analysis.version;
    let mut textures = [None; 3];
    for (index, name) in ["analysis-b", "analysis-c", "analysis-d"]
        .into_iter()
        .enumerate()
    {
        let image = state.analysis.images[index].as_ref();
        let slot = &mut state.analysis.textures[index];
        textures[index] = map::upload(ui, slot, name, image, version, egui::TextureOptions::LINEAR);
    }
    let [Some(tex_b), Some(tex_c), Some(tex_d)] = textures else {
        return;
    };

    let grid = *shown.volume().grid();
    let (min, max) = grid.bounds();
    let x = (min.x.as_mm(), max.x.as_mm());
    let y = (min.y.as_mm(), max.y.as_mm());
    let z = (min.z.as_mm(), max.z.as_mm());
    let at = state.analysis_cursor().unwrap_or_default();
    let (cx, cy, cz) = (at.x.as_mm(), at.y.as_mm(), at.z.as_mm());
    let axis_x = tr(lang, Key::AxisX);
    let axis_y = tr(lang, Key::AxisY);
    let axis_z = tr(lang, Key::AxisDepth);

    // 주석은 지금의 교정에서의 모양으로 그린다
    let shapes: Vec<(AnnotationShape, bool)> = state
        .shown_annotations()
        .into_iter()
        .map(|(index, note)| {
            (
                note.shape_under(&state.calibration),
                state.analysis.selected == Some(index),
            )
        })
        .collect();
    let pending = state.analysis.pending.clone();

    // 실시간 화면과 같은 배치를 쓴다(UI-11)
    let area = ui.available_rect_before_wrap();
    let rects = view_rects(state.settings.layout, area, ui.spacing().item_spacing.x);
    let mut picked: [Option<Pick>; 3] = [None; 3];
    picked[0] = in_rect(ui, rects.b, |ui| {
        plane_view_with(
            ui,
            tr(lang, Key::ViewB),
            (axis_x, axis_z),
            tex_b,
            [x, z],
            (cx, cz),
            true,
            rects.b.size(),
            &|plot, sign| overlay(plot, sign, Plane::Xz, &shapes, &pending),
        )
    });
    picked[2] = in_rect(ui, rects.d, |ui| {
        plane_view_with(
            ui,
            tr(lang, Key::ViewD),
            (axis_y, axis_z),
            tex_d,
            [y, z],
            (cy, cz),
            true,
            rects.d.size(),
            &|plot, sign| overlay(plot, sign, Plane::Yz, &shapes, &pending),
        )
    });
    picked[1] = in_rect(ui, rects.c, |ui| {
        plane_view_with(
            ui,
            tr(lang, Key::ViewC),
            (axis_x, axis_y),
            tex_c,
            [x, y],
            (cx, cy),
            false,
            rects.c.size(),
            &|plot, sign| overlay(plot, sign, Plane::Xy, &shapes, &pending),
        )
    });
    show_3d_in(ui, state, lang, rects.v3d);
    ui.advance_cursor_after_rect(area);

    let before = state.analysis.cursor;
    for (pick, plane) in picked.into_iter().zip([Plane::Xz, Plane::Xy, Plane::Yz]) {
        if let Some(pick) = pick {
            let at = (Meters::from_mm(pick.at.0), Meters::from_mm(pick.at.1));
            state.analysis_pick(plane, at, pick.clicked);
            // 뷰를 길게 누르면 그 뷰를 보고서 그림으로 담는다(설계 문서 7.3절)
            if pick.long_pressed {
                report::capture(ui.ctx(), state, lang, report::View::Slice(plane));
            }
        }
    }
    if state.analysis.cursor != before {
        // 다른 뷰와 수치 표시줄이 같은 프레임에 바뀌도록 이번 패스를 버리고 다시 그린다
        ui.ctx().request_discard("분석 화면의 커서를 옮겼다");
    }
}
