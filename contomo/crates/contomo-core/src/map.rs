//! 격자 스캔(설계 문서 5.1절의 `ScanMap`).
//!
//! 측정면에 격자를 정하고 칸마다 한 번씩 잰다. 칸은 스캔을 번호로 가리킨다.

use crate::project::ScanPlacement;
use crate::units::Meters;

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum MapError {
    #[error("격자의 칸 수는 0일 수 없다")]
    Empty,
    #[error("격자가 {cols} × {rows}칸으로 너무 크다. 한 변은 {max}칸까지다")]
    TooLarge { cols: u32, rows: u32, max: u32 },
    #[error("칸 간격 {0} m는 쓸 수 없다")]
    BadStep(f64),
    #[error("칸이 {actual}개인데 격자는 {expected}개다")]
    CellCount { expected: usize, actual: usize },
    #[error("격자에 ({col}, {row}) 칸은 없다")]
    NoSuchCell { col: u32, row: u32 },
}

impl crate::Explain for MapError {
    fn english(&self) -> String {
        match self {
            Self::Empty => "The number of grid cells cannot be 0.".to_string(),
            Self::TooLarge { cols, rows, max } => format!(
                "The grid of {cols} × {rows} cells is too large. Each side can have at most {max} cells."
            ),
            Self::BadStep(step) => format!("The cell spacing {step} m cannot be used."),
            Self::CellCount { expected, actual } => {
                format!("There are {actual} cells, but the grid has {expected}.")
            }
            Self::NoSuchCell { col, row } => {
                format!("The grid has no cell ({col}, {row}).")
            }
        }
    }
}

/// 격자 한 변의 최대 칸 수
pub const MAX_CELLS_PER_SIDE: u32 = 200;

/// 격자 스캔. 칸 (0, 0)의 가운데가 `origin`이고 X로 `cols`칸, Y로 `rows`칸이다.
#[derive(Clone, Debug, PartialEq)]
pub struct ScanMap {
    name: String,
    origin_x: Meters,
    origin_y: Meters,
    step_x: Meters,
    step_y: Meters,
    cols: u32,
    rows: u32,
    /// 칸마다의 스캔 번호([`crate::Project::scans`]의 색인). 순서는 `[행][열]`이다.
    cells: Vec<Option<usize>>,
}

impl ScanMap {
    /// 아무것도 재지 않은 격자를 만든다.
    pub fn new(
        name: impl Into<String>,
        origin: (Meters, Meters),
        step: (Meters, Meters),
        cols: u32,
        rows: u32,
    ) -> Result<Self, MapError> {
        if cols == 0 || rows == 0 {
            return Err(MapError::Empty);
        }
        if cols > MAX_CELLS_PER_SIDE || rows > MAX_CELLS_PER_SIDE {
            return Err(MapError::TooLarge {
                cols,
                rows,
                max: MAX_CELLS_PER_SIDE,
            });
        }
        for value in [step.0, step.1] {
            if !(value.is_finite() && value.value() > 0.0) {
                return Err(MapError::BadStep(value.value()));
            }
        }
        Ok(Self {
            name: name.into(),
            origin_x: origin.0,
            origin_y: origin.1,
            step_x: step.0,
            step_y: step.1,
            cols,
            rows,
            cells: vec![None; cols as usize * rows as usize],
        })
    }

    /// 칸 목록을 주어 만든다. 파일에서 읽을 때 쓴다.
    pub fn with_cells(mut self, cells: Vec<Option<usize>>) -> Result<Self, MapError> {
        if cells.len() != self.cells.len() {
            return Err(MapError::CellCount {
                expected: self.cells.len(),
                actual: cells.len(),
            });
        }
        self.cells = cells;
        Ok(self)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn origin(&self) -> (Meters, Meters) {
        (self.origin_x, self.origin_y)
    }

    pub fn step(&self) -> (Meters, Meters) {
        (self.step_x, self.step_y)
    }

    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// 모든 칸. 순서는 `[행][열]`이다.
    pub fn cells(&self) -> &[Option<usize>] {
        &self.cells
    }

    fn index(&self, col: u32, row: u32) -> Result<usize, MapError> {
        if col < self.cols && row < self.rows {
            Ok(row as usize * self.cols as usize + col as usize)
        } else {
            Err(MapError::NoSuchCell { col, row })
        }
    }

    /// 칸이 가리키는 스캔 번호. 재지 않았거나 없는 칸이면 `None`이다.
    pub fn cell(&self, col: u32, row: u32) -> Option<usize> {
        self.index(col, row).ok().and_then(|i| self.cells[i])
    }

    /// 칸에 스캔을 잇거나 뗀다. 앞에 이어 둔 스캔 번호를 돌려준다.
    pub fn set_cell(
        &mut self,
        col: u32,
        row: u32,
        scan: Option<usize>,
    ) -> Result<Option<usize>, MapError> {
        let index = self.index(col, row)?;
        Ok(std::mem::replace(&mut self.cells[index], scan))
    }

    /// 칸 가운데에 탐촉자를 대는 자리. 방향은 돌리지 않는다.
    pub fn placement(&self, col: u32, row: u32) -> Result<ScanPlacement, MapError> {
        self.index(col, row)?;
        Ok(ScanPlacement {
            x: self.origin_x + self.step_x * f64::from(col),
            y: self.origin_y + self.step_y * f64::from(row),
            rotation_deg: 0.0,
        })
    }

    /// 잰 칸의 수
    pub fn measured(&self) -> usize {
        self.cells.iter().filter(|c| c.is_some()).count()
    }

    /// 재는 순서에서 `(col, row)` 다음 칸. 행마다 방향을 바꿔 가며 간다. 마지막 칸이면
    /// `None`이다.
    pub fn next_in_path(&self, col: u32, row: u32) -> Option<(u32, u32)> {
        self.index(col, row).ok()?;
        let forward = row.is_multiple_of(2);
        if forward && col + 1 < self.cols {
            Some((col + 1, row))
        } else if !forward && col > 0 {
            Some((col - 1, row))
        } else if row + 1 < self.rows {
            Some((col, row + 1))
        } else {
            None
        }
    }

    /// 재는 순서에서 처음 만나는 빈 칸
    pub fn first_empty(&self) -> Option<(u32, u32)> {
        let mut at = Some((0, 0));
        while let Some((col, row)) = at {
            if self.cell(col, row).is_none() {
                return Some((col, row));
            }
            at = self.next_in_path(col, row);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> ScanMap {
        ScanMap::new(
            "교각 3 북면",
            (Meters::from_mm(100.0), Meters::from_mm(50.0)),
            (Meters::from_mm(200.0), Meters::from_mm(100.0)),
            3,
            2,
        )
        .unwrap()
    }

    #[test]
    fn ui_08_cells_sit_on_the_grid_and_hold_scan_numbers() {
        let mut map = map();
        assert_eq!((map.cols(), map.rows()), (3, 2));
        assert_eq!(map.measured(), 0);
        let at = map.placement(2, 1).unwrap();
        assert!((at.x.as_mm() - 500.0).abs() < 1.0e-9 && (at.y.as_mm() - 150.0).abs() < 1.0e-9);
        assert_eq!(at.rotation_deg, 0.0);

        assert_eq!(map.set_cell(2, 1, Some(7)), Ok(None));
        assert_eq!(map.cell(2, 1), Some(7));
        assert_eq!(map.measured(), 1);
        // 다시 재면 앞의 스캔 번호가 나온다. 지우면 빈 칸이 된다.
        assert_eq!(map.set_cell(2, 1, Some(9)), Ok(Some(7)));
        assert_eq!(map.set_cell(2, 1, None), Ok(Some(9)));
        assert_eq!(map.cell(2, 1), None);

        assert_eq!(map.cell(3, 0), None);
        assert_eq!(
            map.set_cell(3, 0, Some(1)),
            Err(MapError::NoSuchCell { col: 3, row: 0 })
        );
        assert!(map.placement(0, 2).is_err());
    }

    #[test]
    fn ui_08_the_measuring_path_snakes_through_every_cell_once() {
        let mut map = map();
        let mut path = vec![(0, 0)];
        while let Some(next) = map.next_in_path(path[path.len() - 1].0, path[path.len() - 1].1) {
            path.push(next);
        }
        assert_eq!(path, [(0, 0), (1, 0), (2, 0), (2, 1), (1, 1), (0, 1)]);

        // 빈 칸은 재는 순서대로 찾는다
        assert_eq!(map.first_empty(), Some((0, 0)));
        for (n, &(col, row)) in path.iter().take(4).enumerate() {
            map.set_cell(col, row, Some(n)).unwrap();
        }
        assert_eq!(map.first_empty(), Some((1, 1)));
        map.set_cell(1, 0, None).unwrap();
        assert_eq!(map.first_empty(), Some((1, 0)));
        for &(col, row) in &path {
            map.set_cell(col, row, Some(0)).unwrap();
        }
        assert_eq!(map.first_empty(), None);
    }

    #[test]
    fn ui_08_unusable_grids_are_refused() {
        let step = (Meters::from_mm(100.0), Meters::from_mm(100.0));
        let origin = (Meters::ZERO, Meters::ZERO);
        assert_eq!(
            ScanMap::new("", origin, step, 0, 4).unwrap_err(),
            MapError::Empty
        );
        assert!(matches!(
            ScanMap::new("", origin, step, 201, 4),
            Err(MapError::TooLarge { .. })
        ));
        assert!(matches!(
            ScanMap::new("", origin, (Meters::ZERO, step.1), 2, 2),
            Err(MapError::BadStep(_))
        ));
        assert!(matches!(
            ScanMap::new("", origin, (step.0, Meters::new(f64::NAN)), 2, 2),
            Err(MapError::BadStep(_))
        ));
        let map = ScanMap::new("", origin, step, 2, 2).unwrap();
        assert_eq!(
            map.clone().with_cells(vec![None; 3]).unwrap_err(),
            MapError::CellCount {
                expected: 4,
                actual: 3
            }
        );
        let filled = map.with_cells(vec![Some(0), None, None, Some(1)]).unwrap();
        assert_eq!(filled.cell(1, 1), Some(1));
    }
}
