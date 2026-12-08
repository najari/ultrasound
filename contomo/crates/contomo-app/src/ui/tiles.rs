//! 뷰 배치(UI-11, 설계 문서 7.3절). 단면 셋과 3D 뷰를 `egui_tiles`로 놓는다.
//!
//! 뷰마다 위에 작은 탭이 있다. 탭을 끌어 다른 자리에 놓으면 그 자리를 나누어 들어가고, 다른
//! 뷰의 탭 줄에 놓으면 탭으로 묶인다. 뷰 사이의 경계를 끌면 크기가 바뀐다. 설정 화면의
//! "화면 배치"는 처음 놓는 모양이다. 고르면 그 모양으로 돌아간다. 배치는 설정과 함께 저장되어
//! 다시 실행해도 남는다.

use eframe::egui;
use egui_tiles::{
    Behavior, Container, SimplificationOptions, Tile, TileId, Tiles, Tree, UiResponse,
};

use crate::state::{ViewFocus, ViewLayout};

/// 실시간과 분석 화면이 함께 쓰는 뷰 배치
pub type ViewTree = Tree<ViewFocus>;

/// 배치를 egui가 가리는 이름
pub(crate) fn tree_id() -> egui::Id {
    egui::Id::unique("views")
}

/// 정해 둔 배치의 처음 모양
pub fn preset(layout: ViewLayout) -> ViewTree {
    let mut tiles = Tiles::default();
    // 뷰마다 탭 줄이 있어야 끌 수 있다
    let pane = |tiles: &mut Tiles<ViewFocus>, focus| {
        let id = tiles.insert_pane(focus);
        tiles.insert_tab_tile(vec![id])
    };
    let b = pane(&mut tiles, ViewFocus::B);
    let c = pane(&mut tiles, ViewFocus::C);
    let d = pane(&mut tiles, ViewFocus::D);
    let root = match layout {
        ViewLayout::Standard => {
            let v3d = pane(&mut tiles, ViewFocus::View3d);
            let right = tiles.insert_vertical_tile(vec![c, v3d]);
            set_shares(&mut tiles, right, &[(c, 40.0), (v3d, 60.0)]);
            let root = tiles.insert_horizontal_tile(vec![b, d, right]);
            set_shares(&mut tiles, root, &[(b, 36.0), (d, 22.0), (right, 42.0)]);
            root
        }
        ViewLayout::Large3d => {
            // B와 D는 깊이 방향으로 길어서 오른쪽 칸의 위에 나란히 두고, C를 그 아래에 둔다
            let v3d = pane(&mut tiles, ViewFocus::View3d);
            let top = tiles.insert_horizontal_tile(vec![b, d]);
            set_shares(&mut tiles, top, &[(b, 60.0), (d, 40.0)]);
            let right = tiles.insert_vertical_tile(vec![top, c]);
            set_shares(&mut tiles, right, &[(top, 62.0), (c, 38.0)]);
            let root = tiles.insert_horizontal_tile(vec![v3d, right]);
            set_shares(&mut tiles, root, &[(v3d, 55.0), (right, 45.0)]);
            root
        }
        ViewLayout::SlicesOnly => {
            let root = tiles.insert_horizontal_tile(vec![b, d, c]);
            set_shares(&mut tiles, root, &[(b, 40.0), (d, 25.0), (c, 35.0)]);
            root
        }
    };
    Tree::new(tree_id(), root, tiles)
}

fn set_shares(tiles: &mut Tiles<ViewFocus>, container: TileId, shares: &[(TileId, f32)]) {
    if let Some(Tile::Container(Container::Linear(linear))) = tiles.get_mut(container) {
        for &(child, share) in shares {
            linear.shares.set_share(child, share);
        }
    }
}

/// 화면에 보이는 뷰의 자리. 다른 탭 뒤에 가려진 뷰는 없다.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ViewRects([Option<egui::Rect>; 4]);

impl ViewRects {
    fn index(focus: ViewFocus) -> usize {
        match focus {
            ViewFocus::B => 0,
            ViewFocus::C => 1,
            ViewFocus::D => 2,
            ViewFocus::View3d => 3,
        }
    }

    pub(crate) fn of(&self, focus: ViewFocus) -> Option<egui::Rect> {
        self.0[Self::index(focus)]
    }
}

/// 뷰 하나를 그리는 쪽. 받은 `Ui`가 그 뷰의 자리다.
struct Panes<'a> {
    draw: &'a mut dyn FnMut(&mut egui::Ui, ViewFocus),
    rects: ViewRects,
}

impl Behavior<ViewFocus> for Panes<'_> {
    fn pane_ui(&mut self, ui: &mut egui::Ui, _tile_id: TileId, pane: &mut ViewFocus) -> UiResponse {
        self.rects.0[ViewRects::index(*pane)] = Some(ui.max_rect());
        (self.draw)(ui, *pane);
        UiResponse::None
    }

    fn tab_title_for_pane(&mut self, pane: &ViewFocus) -> egui::WidgetText {
        match pane {
            ViewFocus::B => "B",
            ViewFocus::C => "C",
            ViewFocus::D => "D",
            ViewFocus::View3d => "3D",
        }
        .into()
    }

    fn simplification_options(&self) -> SimplificationOptions {
        SimplificationOptions {
            all_panes_must_have_tabs: true,
            ..SimplificationOptions::default()
        }
    }

    fn gap_width(&self, style: &egui::Style) -> f32 {
        style.spacing.item_spacing.x
    }
}

/// 배치대로 뷰를 그린다. `draw`가 뷰 하나씩 그린다. 그린 뷰의 자리를 돌려준다.
pub(crate) fn show(
    ui: &mut egui::Ui,
    tree: &mut ViewTree,
    draw: &mut dyn FnMut(&mut egui::Ui, ViewFocus),
) -> ViewRects {
    let mut panes = Panes {
        draw,
        rects: ViewRects::default(),
    };
    tree.ui(&mut panes, ui);
    panes.rects
}

/// 저장해 둔 배치가 뷰 넷(단면만 배치면 셋)을 하나씩 다 가지고 있는가. 아니면 처음 모양을
/// 쓴다.
pub fn is_complete(tree: &ViewTree, layout: ViewLayout) -> bool {
    let wanted: &[ViewFocus] = match layout {
        ViewLayout::SlicesOnly => &[ViewFocus::B, ViewFocus::C, ViewFocus::D],
        _ => &[ViewFocus::B, ViewFocus::C, ViewFocus::D, ViewFocus::View3d],
    };
    let panes: Vec<ViewFocus> = tree
        .tiles
        .tiles()
        .filter_map(|tile| match tile {
            Tile::Pane(pane) => Some(*pane),
            Tile::Container(_) => None,
        })
        .collect();
    tree.root().is_some()
        && panes.len() == wanted.len()
        && wanted.iter().all(|focus| panes.contains(focus))
}
