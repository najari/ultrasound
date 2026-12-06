//! 3D 뷰(UI-07). 렌더러를 붙이기 전의 자리다.

use super::*;

/// 조정 패널의 3D 표시 항목
pub(super) fn rows(_ui: &mut egui::Ui, _state: &mut AppState, _lang: Lang) {}

/// 3D 뷰
pub(super) fn show(ui: &mut egui::Ui, _state: &mut AppState, lang: Lang, size: egui::Vec2) {
    ui.allocate_ui(size, |ui| {
        ui.centered_and_justified(|ui| ui.label(tr(lang, Key::View3d)));
    });
}
