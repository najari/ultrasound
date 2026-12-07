//! 맵 화면(UI-08): 격자 지도와 두께 지도, 지금 칸의 단면, 합성 볼륨의 3D 뷰.

use contomo_recon::Compound;
use egui_plot::{PlotPoints, Polygon};

use super::*;
use crate::engine::MapSpec;

/// 수치 표시줄
pub(super) fn readout(ui: &mut egui::Ui, state: &AppState, lang: Lang) {
    let unit = state.settings.length_unit;
    let none = tr(lang, Key::NoValue);
    ui.horizontal(|ui| {
        let view = state.map.view.as_ref();
        let current = view.map_or(none.to_owned(), |v| cell_name(v.current, lang));
        cell(ui, tr(lang, Key::MapCurrent), &current);
        let measured = view.map_or(none.to_owned(), |v| {
            format!("{} / {}", v.map.measured(), v.map.cells().len())
        });
        cell(ui, tr(lang, Key::MapMeasured), &measured);
        cell(
            ui,
            tr(lang, Key::ReadThickness),
            &reading_text(state.map.current_reading(), unit, lang),
        );
        let median = view
            .and_then(|v| v.thickness.as_ref())
            .and_then(|t| t.median())
            .map_or(none.to_owned(), |d| unit.format(d));
        cell(ui, tr(lang, Key::ReadMedian), &median);
        cell(
            ui,
            tr(lang, Key::ReadVelocity),
            &format!("{:.0} m/s", state.calibration.velocity().value()),
        );
    });
}

fn cell_name(at: (u32, u32), lang: Lang) -> String {
    format!(
        "{} {} · {} {}",
        tr(lang, Key::MapCol),
        at.0 + 1,
        tr(lang, Key::MapRow),
        at.1 + 1
    )
}

/// 조정 패널: 격자 정의, 칸 측정과 삭제, 합성 방식, 표시
pub(super) fn adjust(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    section(ui, tr(lang, Key::SecMapGrid));
    ui.add_enabled_ui(state.is_live(), |ui| {
        let spec = state.map.spec;
        let (mut cols, mut rows) = (f64::from(spec.cols), f64::from(spec.rows));
        let (mut step_x, mut step_y) = (spec.step_x.as_mm(), spec.step_y.as_mm());
        let most = f64::from(contomo_core::MAX_CELLS_PER_SIDE);
        let mut changed = stepper(
            ui,
            tr(lang, Key::MapCols),
            &mut cols,
            1.0,
            1.0..=most,
            0,
            "",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::MapRows),
            &mut rows,
            1.0,
            1.0..=most,
            0,
            "",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::MapStepX),
            &mut step_x,
            10.0,
            10.0..=1000.0,
            0,
            " mm",
        );
        changed |= stepper(
            ui,
            tr(lang, Key::MapStepY),
            &mut step_y,
            10.0,
            10.0..=1000.0,
            0,
            " mm",
        );
        if changed {
            state.map.spec = MapSpec {
                cols: cols as u32,
                rows: rows as u32,
                step_x: Meters::from_mm(step_x),
                step_y: Meters::from_mm(step_y),
            };
            state.commit_map_spec();
        }
        if ui.button(tr(lang, Key::MapDefine)).clicked() {
            state.send(Command::DefineMap(state.map.spec));
        }
    });

    section(ui, tr(lang, Key::SecMapMeasure));
    let Some(view) = state.map.view.clone() else {
        ui.small(tr(lang, Key::MapNoGrid));
        display_rows(ui, state, lang);
        return;
    };
    value_row(
        ui,
        tr(lang, Key::MapCurrent),
        &cell_name(view.current, lang),
    );
    value_row(
        ui,
        tr(lang, Key::MapMeasured),
        &format!("{} / {}", view.map.measured(), view.map.cells().len()),
    );
    let (previous, next) = state.map.neighbors_in_path();
    let (col, row) = view.current;
    ui.add_enabled_ui(view.editable, |ui| {
        if ui.button(tr(lang, Key::MapMeasure)).clicked() {
            state.send(Command::MapMeasure);
        }
    });
    ui.horizontal(|ui| {
        for (target, key) in [(previous, Key::MapPrev), (next, Key::MapNext)] {
            let button = egui::Button::new(tr(lang, key));
            if ui.add_enabled(target.is_some(), button).clicked()
                && let Some((col, row)) = target
            {
                state.send(Command::MapSelect { col, row });
            }
        }
    });
    let can_delete = view.editable && view.map.cell(col, row).is_some();
    if ui
        .add_enabled(can_delete, egui::Button::new(tr(lang, Key::MapDelete)))
        .clicked()
    {
        state.send(Command::MapDelete { col, row });
    }
    if !view.editable {
        ui.small(tr(lang, Key::MapReadOnly));
    }
    // 오래 걸리는 다시 합성은 진행률을 보이고 그만둘 수 있다(설계 문서 10.2절)
    if let Some((done, total)) = state.map.progress {
        ui.horizontal(|ui| {
            ui.label(format!("{} {done} / {total}", tr(lang, Key::MapRebuilding)));
            if ui.button(tr(lang, Key::MapCancel)).clicked() {
                state.send(Command::CancelRebuild);
            }
        });
        let fraction = if total > 0 {
            done as f32 / total as f32
        } else {
            0.0
        };
        ui.add(egui::ProgressBar::new(fraction));
    }

    section(ui, tr(lang, Key::SecCompound));
    let modes = [
        (Compound::Mean, tr(lang, Key::CompoundMean).to_owned()),
        (Compound::Max, tr(lang, Key::CompoundMax).to_owned()),
    ];
    let mut compound = view.compound;
    if chooser(ui, tr(lang, Key::MapCompound), &mut compound, &modes) {
        state.send(Command::SetCompound(compound));
    }

    report::rows(ui, state, lang);
    view3d::rows(ui, state, lang);
    display_rows(ui, state, lang);
}

/// 격자 지도. 두께 지도 위에 칸을 그린다. 누른 자리의 좌표[mm]를 돌려준다.
fn grid_view(
    ui: &mut egui::Ui,
    state: &AppState,
    lang: Lang,
    texture: Option<egui::TextureId>,
    size: egui::Vec2,
) -> Option<(f64, f64)> {
    let view = state.map.view.as_ref()?;
    let map = &view.map;
    let (origin, step) = (map.origin(), map.step());
    let (half_x, half_y) = (0.5 * step.0.as_mm(), 0.5 * step.1.as_mm());
    let unit = state.settings.length_unit;
    let mut picked = None;
    let drawn = ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.strong(tr(lang, Key::ViewMap));
            let range = state.map.thickness.as_ref().and_then(|t| t.range);
            if let Some((thin, thick)) = range {
                ui.small(format!(
                    "{} {}–{} · {}",
                    tr(lang, Key::ReadThickness),
                    unit.format(thin),
                    unit.format(thick),
                    tr(lang, Key::MapLegend)
                ));
            }
        });
        let mut plot = Plot::new("map-grid")
            .width(size.x)
            .height(size.y - ui.spacing().interact_size.y)
            .data_aspect(1.0)
            .allow_drag(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .show_x(false)
            .show_y(false)
            .x_axis_label(tr(lang, Key::AxisX))
            .y_axis_label(tr(lang, Key::AxisY))
            .include_x(origin.0.as_mm() - half_x)
            .include_x(origin.0.as_mm() + step.0.as_mm() * f64::from(map.cols() - 1) + half_x)
            .include_y(origin.1.as_mm() - half_y)
            .include_y(origin.1.as_mm() + step.1.as_mm() * f64::from(map.rows() - 1) + half_y);
        if let Some(volume) = &view.volume {
            let (min, max) = volume.grid().bounds();
            plot = plot
                .include_x(min.x.as_mm())
                .include_x(max.x.as_mm())
                .include_y(min.y.as_mm())
                .include_y(max.y.as_mm());
        }
        plot.show(ui, |plot| {
            if let (Some(texture), Some(volume)) = (texture, &view.volume) {
                let (min, max) = volume.grid().bounds();
                let center = PlotPoint::new(
                    0.5 * (min.x.as_mm() + max.x.as_mm()),
                    0.5 * (min.y.as_mm() + max.y.as_mm()),
                );
                let extent = [
                    (max.x.as_mm() - min.x.as_mm()) as f32,
                    (max.y.as_mm() - min.y.as_mm()) as f32,
                ];
                // 그림의 첫 줄은 Y가 가장 작은 줄이다. 플롯은 위가 큰 값이어서 뒤집는다.
                let flipped = egui::Rect::from_min_max(egui::pos2(0.0, 1.0), egui::pos2(1.0, 0.0));
                plot.image(PlotImage::new("thickness", texture, center, extent).uv(flipped));
            }
            let outline = |col: u32, row: u32| {
                let (x, y) = (
                    origin.0.as_mm() + step.0.as_mm() * f64::from(col),
                    origin.1.as_mm() + step.1.as_mm() * f64::from(row),
                );
                PlotPoints::from(vec![
                    [x - half_x, y - half_y],
                    [x + half_x, y - half_y],
                    [x + half_x, y + half_y],
                    [x - half_x, y + half_y],
                ])
            };
            let measured = egui::Stroke::new(1.0, egui::Color32::from_gray(230));
            let empty = egui::Stroke::new(1.0, egui::Color32::from_gray(110));
            for row in 0..map.rows() {
                for col in 0..map.cols() {
                    let stroke = if map.cell(col, row).is_some() {
                        measured
                    } else {
                        empty
                    };
                    plot.polygon(
                        Polygon::new("", outline(col, row))
                            .fill_color(egui::Color32::TRANSPARENT)
                            .stroke(stroke),
                    );
                }
            }
            // 지금 잴 칸은 굵은 테두리로 보인다
            let (col, row) = view.current;
            plot.polygon(
                Polygon::new("", outline(col, row))
                    .fill_color(egui::Color32::TRANSPARENT)
                    .stroke(egui::Stroke::new(
                        3.0,
                        egui::Color32::from_rgb(90, 170, 255),
                    )),
            );
            if plot.response().clicked() {
                picked = plot.pointer_coordinate().map(|p| (p.x, p.y));
            }
        });
    });
    remember_rect(ui.ctx(), tr(lang, Key::ViewMap), drawn.response.rect);
    picked
}

/// 그림을 텍스처로 올린다. 그림이 바뀌었을 때만 다시 올린다.
pub(super) fn upload(
    ui: &egui::Ui,
    slot: &mut Option<(u64, egui::TextureHandle)>,
    name: &str,
    image: Option<&crate::slices::SliceImage>,
    version: u64,
    options: egui::TextureOptions,
) -> Option<egui::TextureId> {
    let image = image?;
    if !slot.as_ref().is_some_and(|(v, _)| *v == version) {
        let pixels =
            egui::ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.rgba);
        if let Some((v, handle)) = slot.as_mut() {
            handle.set(pixels, options);
            *v = version;
        } else {
            *slot = Some((version, ui.ctx().load_texture(name, pixels, options)));
        }
    }
    slot.as_ref().map(|(_, handle)| handle.id())
}

/// 뷰 영역
pub(super) fn views(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    let Some(view) = state.map.view.clone() else {
        ui.centered_and_justified(|ui| ui.label(tr(lang, Key::MapNoGrid)));
        return;
    };
    let version = state.map.version;
    // 두께 지도는 열 하나가 화소 하나다. 빗금이 뭉개지지 않게 보간하지 않는다.
    let thickness = state.map.thickness.as_ref().map(|t| &t.image);
    let [slot_map, slot_section] = &mut state.map.textures;
    let tex_map = upload(
        ui,
        slot_map,
        "map-thickness",
        thickness,
        version,
        egui::TextureOptions::NEAREST,
    );
    let tex_section = upload(
        ui,
        slot_section,
        "map-section",
        state.map.section.as_ref(),
        version,
        egui::TextureOptions::LINEAR,
    );

    // 화살표로 칸을 옮긴다(설계 문서 7.3절). 글을 넣는 중에는 하지 않는다.
    if !ui.ctx().egui_wants_keyboard_input() {
        let (col, row) = view.current;
        let moved = ui.input(|input| {
            let pressed = |key| input.key_pressed(key);
            if pressed(egui::Key::ArrowRight) && col + 1 < view.map.cols() {
                Some((col + 1, row))
            } else if pressed(egui::Key::ArrowLeft) && col > 0 {
                Some((col - 1, row))
            } else if pressed(egui::Key::ArrowUp) && row + 1 < view.map.rows() {
                Some((col, row + 1))
            } else if pressed(egui::Key::ArrowDown) && row > 0 {
                Some((col, row - 1))
            } else {
                None
            }
        });
        if let Some((col, row)) = moved {
            state.send(Command::MapSelect { col, row });
        }
    }

    let total = ui.available_size();
    let gap = ui.spacing().item_spacing;
    let left = (total.x - gap.x) * 0.52;
    let right = total.x - gap.x - left;
    let mut picked = None;
    ui.horizontal(|ui| {
        picked = grid_view(ui, state, lang, tex_map, egui::vec2(left, total.y));
        ui.vertical(|ui| {
            let half = egui::vec2(right, 0.5 * (total.y - gap.y));
            match (tex_section, &view.volume, state.map.current_center()) {
                (Some(texture), Some(volume), Some((x, _))) => {
                    let (min, max) = volume.grid().bounds();
                    let depth = state
                        .map
                        .current_reading()
                        .and_then(Reading::thickness)
                        .map_or(0.0, Meters::as_mm);
                    plane_view(
                        ui,
                        tr(lang, Key::ViewSection),
                        (tr(lang, Key::AxisX), tr(lang, Key::AxisDepth)),
                        texture,
                        [
                            (min.x.as_mm(), max.x.as_mm()),
                            (min.z.as_mm(), max.z.as_mm()),
                        ],
                        (x.as_mm(), depth),
                        true,
                        half,
                    );
                }
                _ => {
                    ui.allocate_ui(half, |ui| {
                        ui.centered_and_justified(|ui| ui.label(tr(lang, Key::StatusNoVolume)));
                    });
                }
            }
            view3d::show(ui, state, lang, half);
        });
    });
    if let Some((x, y)) = picked
        && let Some((col, row)) = state.map.cell_at(Meters::from_mm(x), Meters::from_mm(y))
    {
        state.send(Command::MapSelect { col, row });
    }
}
