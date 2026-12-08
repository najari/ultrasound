//! 3D 뷰(UI-07)와 그 조작(UI-10).
//!
//! 여기서는 카메라와 표시 조건만 바꾼다. 그림은 앱이 GPU로 그려 텍스처로 넘겨 준다
//! (`ContomoApp::draw_3d`). 그래서 GPU가 없는 화면 시험에서도 조작은 시험할 수 있다.

use std::f32::consts::PI;

use contomo_render::view3d::{Axis, DisplayMode, ViewPreset};

use super::*;

/// 휠 한 칸에 확대되는 정도
const WHEEL_ZOOM: f32 = 0.002;

/// 조정 패널의 3D 표시 항목
pub(super) fn rows(ui: &mut egui::Ui, state: &mut AppState, lang: Lang) {
    section(ui, tr(lang, Key::Sec3d));
    let modes: Vec<(DisplayMode, String)> = [
        (DisplayMode::Mip, Key::ModeMip),
        (DisplayMode::Isosurface, Key::ModeIso),
        (DisplayMode::Composite, Key::ModeComposite),
    ]
    .into_iter()
    .map(|(mode, key)| (mode, tr(lang, key).to_owned()))
    .collect();
    chooser(ui, tr(lang, Key::Mode3d), &mut state.view3d.mode, &modes);
    // 표시 방식에 따라 쓰는 값만 보인다
    match state.view3d.mode {
        DisplayMode::Mip => {}
        DisplayMode::Isosurface => {
            let mut percent = f64::from(state.view3d.threshold) * 100.0;
            if stepper(
                ui,
                tr(lang, Key::Threshold3d),
                &mut percent,
                5.0,
                5.0..=95.0,
                0,
                " %",
            ) {
                state.view3d.threshold = (percent / 100.0) as f32;
            }
        }
        DisplayMode::Composite => {
            let mut percent = f64::from(state.view3d.opacity) * 100.0;
            if stepper(
                ui,
                tr(lang, Key::Opacity3d),
                &mut percent,
                5.0,
                5.0..=100.0,
                0,
                " %",
            ) {
                state.view3d.opacity = (percent / 100.0) as f32;
            }
        }
    }
    // 절단면은 커서를 지난다. 단면 뷰가 볼륨의 어디를 자르는지 3D에서 본다.
    let cuts: Vec<(Option<Axis>, String)> = [
        (None, Key::CutOff),
        (Some(Axis::X), Key::CutX),
        (Some(Axis::Y), Key::CutY),
        (Some(Axis::Z), Key::CutZ),
    ]
    .into_iter()
    .map(|(axis, key)| (axis, tr(lang, key).to_owned()))
    .collect();
    chooser(ui, tr(lang, Key::CutPlane), &mut state.view3d.cut, &cuts);
}

/// 3D 뷰. 끌면 돌고, 휠이나 두 손가락 벌리기로 확대하고, 두 손가락이나 오른쪽 단추로 끌면
/// 옮겨진다(설계 문서 8.3절).
pub(super) fn show(ui: &mut egui::Ui, state: &mut AppState, lang: Lang, size: egui::Vec2) {
    let bounds = state.shown_3d().map(|shown| shown.bounds());
    ui.allocate_ui(size, |ui| {
        ui.set_min_size(size);
        let mut preset = None;
        let mut reset = false;
        ui.horizontal(|ui| {
            ui.strong(tr(lang, Key::View3d));
            for (direction, key) in [
                (ViewPreset::Front, Key::ViewFront),
                (ViewPreset::Top, Key::ViewTop),
                (ViewPreset::Side, Key::ViewSide),
                (ViewPreset::Isometric, Key::ViewIso),
            ] {
                if ui.button(tr(lang, key)).clicked() {
                    preset = Some(direction);
                }
            }
            reset = ui.button(tr(lang, Key::ViewReset)).clicked();
        });

        let room = ui.available_size().max(egui::vec2(16.0, 16.0));
        let (rect, response) = ui.allocate_exact_size(room, egui::Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Canvas, true, tr(lang, Key::View3dArea))
        });
        remember_rect(ui.ctx(), VIEW3D_RECT, rect);
        let scale = ui.ctx().pixels_per_point();
        state.view3d.wanted = [
            (rect.width() * scale).round().max(1.0) as u32,
            (rect.height() * scale).round().max(1.0) as u32,
        ];
        let aspect = rect.width() / rect.height().max(1.0);
        // 누르거나 끌면 화살표 키가 3D 뷰를 돌린다
        if response.clicked() || response.drag_started() {
            state.focus = crate::state::ViewFocus::View3d;
            super::keys::release_focus(ui.ctx());
        }
        let view = &mut state.view3d;

        // 볼륨의 상자가 달라졌으면(다른 장치, 맵이 커짐) 카메라를 다시 맞춘다
        if let Some((min, max)) = bounds {
            if view.bounds != bounds || reset || response.double_clicked() {
                view.camera.reset(min, max, aspect);
                view.bounds = bounds;
            }
            if let Some(direction) = preset {
                view.camera.set_preset(direction);
                view.camera.frame(min, max, aspect);
            }
        }

        let height = rect.height().max(1.0);
        let touch = ui.input(|input| input.multi_touch());
        let mut interacting = false;
        if response.hovered() || response.dragged() {
            if let Some(touch) = touch {
                // 두 손가락: 벌리면 확대, 같이 끌면 이동
                view.camera.zoom(touch.zoom_delta);
                let moved = touch.translation_delta / height;
                view.camera.pan(moved.x, moved.y);
                interacting = true;
            } else {
                if response.dragged() {
                    let moved = response.drag_delta();
                    let pan = response.dragged_by(egui::PointerButton::Secondary)
                        || response.dragged_by(egui::PointerButton::Middle)
                        || ui.input(|input| input.modifiers.shift);
                    if pan {
                        view.camera.pan(moved.x / height, moved.y / height);
                    } else {
                        // 뷰의 높이만큼 끌면 반 바퀴 돈다
                        view.camera
                            .rotate(-moved.x * PI / height, moved.y * PI / height);
                    }
                    interacting = true;
                }
                let (wheel, pinch) =
                    ui.input(|input| (input.smooth_scroll_delta.y, input.zoom_delta()));
                if wheel != 0.0 {
                    view.camera.zoom((wheel * WHEEL_ZOOM).exp());
                    interacting = true;
                }
                if pinch != 1.0 {
                    view.camera.zoom(pinch);
                    interacting = true;
                }
            }
        }
        view.interacting = interacting;

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, egui::Color32::from_rgb(18, 20, 26));
        match (view.texture, bounds) {
            (Some(texture), Some(_)) => {
                let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(texture, rect, whole, egui::Color32::WHITE);
                // 그림이 바뀌는 동안의 속도를 그림의 왼쪽 위에 겹쳐 적는다. 기준은 초당
                // 30장이다(AT-09). 제목 줄에는 자리가 없다.
                if let Some(ms) = view.interval_ms.filter(|ms| *ms > 0.0) {
                    painter.text(
                        rect.left_top() + egui::vec2(8.0, 6.0),
                        egui::Align2::LEFT_TOP,
                        format!("{:.0} /s", 1000.0 / ms),
                        egui::TextStyle::Body.resolve(ui.style()),
                        egui::Color32::WHITE,
                    );
                }
            }
            _ => {
                let key = if view.unavailable {
                    Key::View3dUnavailable
                } else {
                    Key::StatusNoVolume
                };
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    tr(lang, key),
                    egui::TextStyle::Body.resolve(ui.style()),
                    ui.visuals().weak_text_color(),
                );
            }
        }
    });
}
