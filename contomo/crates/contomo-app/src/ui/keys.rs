//! 단축키(설계 문서 7.3절)
//!
//! | 키 | 동작 |
//! | --- | --- |
//! | Space | 측정(재생) 시작과 정지. 실시간과 파형 화면 |
//! | Ctrl+S | 실시간 측정에서 지금 프레임 저장 |
//! | 1, 2, 3, 4 | B, C, D, 3D 뷰 고르기. 실시간과 분석 화면 |
//! | 화살표 | 고른 단면에서 커서를 한 복셀씩. 3D 뷰는 돌린다. 맵 화면에서는 칸 이동(map.rs) |
//!
//! 글을 입력하는 칸에 초점이 있으면 Ctrl+S 말고는 칸이 키를 받는다. 다른 위젯보다 먼저
//! 키를 가져가므로, 초점이 단추에 있어도 Space가 그 단추를 누르지 않는다.

use std::f32::consts::PI;

use eframe::egui::{self, Key as K, KeyboardShortcut, Modifiers};

use crate::engine::Command;
use crate::state::{AppState, Tab, ViewFocus, ViewLayout};

/// 화살표 한 번에 3D 뷰가 도는 각
const ROTATE_STEP: f32 = PI / 36.0;

/// 이번 프레임의 단축키를 처리한다. 화면을 그리기 전에 부른다.
pub(super) fn handle(ctx: &egui::Context, state: &mut AppState) {
    let save = ctx.input_mut(|input| {
        input.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, K::S))
    });
    if save && state.can_save_frame() {
        state.send(Command::SaveFrame);
    }
    if ctx.text_edit_focused() {
        return;
    }

    let can_play = match state.tab {
        Tab::Live => state.is_live(),
        Tab::Waveform => state.is_live() || !state.scans.is_empty(),
        _ => false,
    };
    if can_play && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, K::Space)) {
        state.send(if state.playing {
            Command::Pause
        } else {
            Command::Play
        });
    }

    if !matches!(state.tab, Tab::Live | Tab::Analysis) {
        return;
    }
    let has_3d = state.settings.layout != ViewLayout::SlicesOnly;
    for (key, focus) in [
        (K::Num1, ViewFocus::B),
        (K::Num2, ViewFocus::C),
        (K::Num3, ViewFocus::D),
        (K::Num4, ViewFocus::View3d),
    ] {
        if (focus != ViewFocus::View3d || has_3d)
            && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key))
        {
            state.focus = focus;
            // 단추 같은 위젯에 초점이 남아 있으면 화살표를 그 위젯이 가져간다
            release_focus(ctx);
        }
    }
    if state.focus == ViewFocus::View3d && !has_3d {
        state.focus = ViewFocus::B;
    }
    // 슬라이더 같은 위젯에 초점이 있으면 화살표는 그 위젯의 것이다
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    for (key, right, up) in [
        (K::ArrowRight, 1, 0),
        (K::ArrowLeft, -1, 0),
        (K::ArrowUp, 0, 1),
        (K::ArrowDown, 0, -1),
    ] {
        if !ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key)) {
            continue;
        }
        if state.focus == ViewFocus::View3d {
            // 끌어서 돌리는 방향과 같다
            state
                .view3d
                .camera
                .rotate(-(right as f32) * ROTATE_STEP, -(up as f32) * ROTATE_STEP);
        } else {
            state.step_cursor(right, up);
        }
    }
}

/// 위젯이 쥔 키보드 초점을 놓는다.
pub(super) fn release_focus(ctx: &egui::Context) {
    ctx.memory_mut(|memory| {
        if let Some(id) = memory.focused() {
            memory.surrender_focus(id);
        }
    });
}

/// 고른 뷰의 둘레에 테를 그린다.
pub(super) fn outline(ui: &egui::Ui, rect: egui::Rect) {
    let color = ui.visuals().selection.stroke.color;
    ui.painter().rect_stroke(
        rect.expand(1.0),
        2.0,
        egui::Stroke::new(1.5, color),
        egui::StrokeKind::Outside,
    );
}
