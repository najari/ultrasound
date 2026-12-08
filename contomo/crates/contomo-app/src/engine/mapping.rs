//! 격자 스캔과 맵 볼륨 합성의 엔진 쪽(UI-08, PRC-05).
//!
//! 칸을 하나 재면 그 칸의 볼륨만 합성 볼륨에 더한다. 칸을 지우거나 처리 조건을 바꾸면 남은
//! 칸으로 처음부터 다시 합성한다. 다시 합성하는 일은 칸 하나씩 나눠 하고, 그 사이에 들어온
//! 명령을 먼저 본다(설계 문서 10.2절).

use contomo_core::ScanMap;
use contomo_recon::{Compound, MapVolume, MapVolumeError};

use super::*;

/// 화면이 정하는 격자
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapSpec {
    pub cols: u32,
    pub rows: u32,
    /// 칸 간격
    pub step_x: Meters,
    pub step_y: Meters,
}

impl Default for MapSpec {
    fn default() -> Self {
        Self {
            cols: 5,
            rows: 3,
            step_x: Meters::new(0.100),
            step_y: Meters::new(0.100),
        }
    }
}

/// 화면에 보낼 맵의 상태
#[derive(Clone, Debug, PartialEq)]
pub struct MapView {
    /// 격자. 잰 칸은 `Some`이다. 안의 번호는 화면이 쓰지 않는다.
    pub map: ScanMap,
    /// 지금 잴 칸(열, 행)
    pub current: (u32, u32),
    /// 합성 볼륨. 한 칸도 넣지 않았으면 없다.
    pub volume: Option<Arc<Volume>>,
    /// 합성 볼륨에서 구한 두께 지도
    pub thickness: Option<Arc<ThicknessMap>>,
    /// 열(X, Y)마다 그 열을 덮은 칸의 수. 순서는 `[y][x]`다.
    pub coverage: Arc<Vec<u8>>,
    pub compound: Compound,
    /// 볼륨이 바뀔 때마다 오른다.
    pub version: u64,
    /// 칸을 재거나 지울 수 있는가. 저장한 프로젝트에서 연 맵은 볼 수만 있다.
    pub editable: bool,
}

/// 칸 하나의 데이터가 있는 곳
enum MapCell {
    /// 이번 측정에서 잰 프레임과 그때의 교정
    Live {
        frame: Arc<RawFrame>,
        record: CalibrationRecord,
    },
    /// 연 프로젝트의 스캔
    Stored { scan: usize },
}

pub(super) struct MapSession {
    map: ScanMap,
    current: (u32, u32),
    /// 순서는 `[행][열]`이다.
    cells: Vec<Option<MapCell>>,
    volume: Option<MapVolume>,
    resolved: Option<Arc<Volume>>,
    thickness: Option<Arc<ThicknessMap>>,
    coverage: Arc<Vec<u8>>,
    compound: Compound,
    version: u64,
    editable: bool,
    /// 다시 합성하는 중이면 다음에 넣을 칸의 번호
    rebuild: Option<usize>,
    /// 한 프레임 측정을 시켜 놓고 기다리는 중인가
    awaiting_shot: bool,
}

impl MapSession {
    fn new(map: ScanMap, editable: bool) -> Self {
        let count = map.cells().len();
        Self {
            map,
            current: (0, 0),
            cells: (0..count).map(|_| None).collect(),
            volume: None,
            resolved: None,
            thickness: None,
            coverage: Arc::new(Vec::new()),
            compound: Compound::default(),
            version: 0,
            editable,
            rebuild: None,
            awaiting_shot: false,
        }
    }

    fn index(&self, col: u32, row: u32) -> usize {
        row as usize * self.map.cols() as usize + col as usize
    }

    fn measured(&self) -> usize {
        self.cells.iter().filter(|c| c.is_some()).count()
    }

    fn view(&self) -> MapView {
        MapView {
            map: self.map.clone(),
            current: self.current,
            volume: self.resolved.clone(),
            thickness: self.thickness.clone(),
            coverage: Arc::clone(&self.coverage),
            compound: self.compound,
            version: self.version,
            editable: self.editable,
        }
    }
}

impl Processing {
    pub(super) fn rebuilding(&self) -> bool {
        self.map.as_ref().is_some_and(|m| m.rebuild.is_some())
    }

    fn emit_map(&mut self) {
        if let Some(view) = self.map.as_ref().map(MapSession::view) {
            self.emit(Event::Map(Arc::new(view)));
        }
    }

    /// 지금 잴 칸의 자리로 시뮬레이터의 탐촉자를 옮긴다. 실제 장치는 사람이 옮긴다.
    fn place_current(&mut self) {
        let Some(session) = self.map.as_ref().filter(|m| m.editable) else {
            return;
        };
        let (col, row) = session.current;
        if let Ok(placement) = session.map.placement(col, row) {
            self.tell_device(DeviceCommand::Place(Some(placement)));
        }
    }

    /// 새 격자를 정한다. 앞의 격자와 합성 볼륨은 버린다. 이미 저장한 스캔은 남는다.
    pub(super) fn define_map(&mut self, spec: MapSpec) {
        if self.live.is_none() {
            return self.fail(Message::new(
                "격자 스캔은 장치를 연결한 뒤에 한다",
                "Grid scans need a connected device. Connect one first",
            ));
        }
        let map = match ScanMap::new(
            "맵",
            (Meters::ZERO, Meters::ZERO),
            (spec.step_x, spec.step_y),
            spec.cols,
            spec.rows,
        ) {
            Ok(map) => map,
            Err(reason) => return self.fail(reason),
        };
        self.tell_store(StoreCommand::MapDefine(map.clone()));
        self.map = Some(MapSession::new(map, true));
        self.emit(Event::MapProgress(None));
        self.place_current();
        self.emit_map();
    }

    pub(super) fn map_select(&mut self, col: u32, row: u32) {
        let Some(session) = &mut self.map else {
            return;
        };
        if col >= session.map.cols() || row >= session.map.rows() {
            return;
        }
        session.current = (col, row);
        self.place_current();
        self.emit_map();
    }

    /// 지금 칸을 잰다. 장치에 한 프레임을 시키고, 프레임이 오면 [`Self::on_shot`]이 잇는다.
    pub(super) fn map_measure(&mut self) {
        match &self.map {
            None => return self.fail(Message::new("먼저 격자를 정한다", "Define the grid first")),
            Some(session) if !session.editable => {
                return self.fail(Message::new(
                    "저장한 프로젝트의 맵은 다시 잴 수 없다",
                    "A map in a saved project cannot be measured again",
                ));
            }
            Some(session) if session.awaiting_shot => return,
            Some(_) => {}
        }
        self.pause();
        self.place_current();
        if let Some(session) = &mut self.map {
            session.awaiting_shot = true;
        }
        self.tell_device(DeviceCommand::Shot);
    }

    pub(super) fn shot_failed(&mut self, reason: Message) {
        if let Some(session) = &mut self.map {
            session.awaiting_shot = false;
        }
        self.fail(reason);
    }

    /// 한 프레임 측정이 끝났다. 지금 칸에 넣고 다음 칸으로 간다.
    pub(super) fn on_shot(&mut self, frame: Arc<RawFrame>) {
        if !self
            .map
            .as_ref()
            .is_some_and(|m| m.awaiting_shot && m.editable)
        {
            return;
        }
        // 실시간 화면도 이 프레임으로 바꾼다. 자동 교정도 여기서 한다.
        self.process_live(&frame);
        let Some(record) = self.live.as_mut().map(|live| {
            live.raw = Some(Arc::clone(&frame));
            live.record
        }) else {
            return;
        };
        let Some(session) = &mut self.map else {
            return;
        };
        session.awaiting_shot = false;
        let (col, row) = session.current;
        let Ok(placement) = session.map.placement(col, row) else {
            return;
        };
        let index = session.index(col, row);
        let replaced = session.cells[index].is_some();
        session.cells[index] = Some(MapCell::Live {
            frame: Arc::clone(&frame),
            record,
        });
        let _ = session.map.set_cell(col, row, Some(index));
        // 다음 칸: 재는 순서의 다음 칸이 비어 있으면 그 칸, 아니면 처음 만나는 빈 칸
        let next = session
            .map
            .next_in_path(col, row)
            .filter(|&(c, r)| session.map.cell(c, r).is_none())
            .or_else(|| session.map.first_empty());
        if let Some(next) = next {
            session.current = next;
        }
        self.tell_store(StoreCommand::MapCell {
            col,
            row,
            frame,
            record,
            placement,
        });

        if replaced {
            // 앞에 넣은 값을 빼야 하므로 처음부터 다시 합성한다
            self.start_rebuild();
        } else {
            match self.add_cell(index) {
                Ok(()) => self.resolve_map(),
                // 격자가 달라졌으면(재구성이 CPU로 넘어간 경우) 처음부터 다시 한다
                Err(CellError::Grid) => self.start_rebuild(),
                Err(CellError::Other(reason)) => self.fail(reason),
            }
        }
        self.place_current();
        self.emit_map();
    }

    pub(super) fn map_delete(&mut self, col: u32, row: u32) {
        let Some(session) = &mut self.map else {
            return;
        };
        if !session.editable {
            return self.fail(Message::new(
                "저장한 프로젝트의 맵은 고칠 수 없다",
                "A map in a saved project cannot be changed",
            ));
        }
        if col >= session.map.cols() || row >= session.map.rows() {
            return;
        }
        let index = session.index(col, row);
        if session.cells[index].take().is_none() {
            return;
        }
        let _ = session.map.set_cell(col, row, None);
        // 지운 칸을 다시 재도록 그 칸으로 간다
        session.current = (col, row);
        self.tell_store(StoreCommand::MapClear { col, row });
        self.place_current();
        self.start_rebuild();
        self.emit_map();
    }

    pub(super) fn set_compound(&mut self, compound: Compound) {
        let Some(session) = &mut self.map else {
            return;
        };
        if session.compound != compound {
            session.compound = compound;
            self.start_rebuild();
            self.emit_map();
        }
    }

    /// 프로젝트 파일로 저장한 뒤, 저장 스레드가 이어서 잴 칸을 받을 수 있게 격자를 다시 알린다.
    pub(super) fn redefine_map_for_store(&mut self) {
        let Some(session) = self.map.as_ref().filter(|m| m.editable) else {
            return;
        };
        let (map, origin, step) = (&session.map, session.map.origin(), session.map.step());
        if let Ok(empty) = ScanMap::new(map.name(), origin, step, map.cols(), map.rows()) {
            self.tell_store(StoreCommand::MapDefine(empty));
        }
    }

    /// 연 프로젝트에 맵이 있으면 그 맵을 합성한다. 맵이 여럿이면 첫째 것만 본다.
    pub(super) fn open_maps(&mut self) {
        let Some(map) = self.project.as_ref().and_then(|p| p.maps.first()).cloned() else {
            return;
        };
        let mut session = MapSession::new(map, false);
        for (index, cell) in session.map.cells().iter().enumerate() {
            session.cells[index] = cell.map(|scan| MapCell::Stored { scan });
        }
        if let Some(first) = session.map.first_empty() {
            session.current = first;
        }
        self.map = Some(session);
        self.start_rebuild();
        self.emit_map();
    }

    /// 남은 칸으로 처음부터 다시 합성한다. 처리 조건이나 교정이 바뀌었을 때도 부른다.
    pub(super) fn start_rebuild(&mut self) {
        let Some(session) = &mut self.map else {
            return;
        };
        session.volume = None;
        session.rebuild = Some(0);
        let total = session.measured();
        self.emit(Event::MapProgress(Some((0, total))));
    }

    pub(super) fn cancel_rebuild(&mut self) {
        if let Some(session) = &mut self.map
            && session.rebuild.take().is_some()
        {
            self.resolve_map();
            self.emit(Event::MapProgress(None));
            self.emit_map();
        }
    }

    /// 다시 합성하는 일을 칸 하나만큼 한다.
    pub(super) fn rebuild_step(&mut self) {
        let Some(session) = &mut self.map else {
            return;
        };
        let Some(from) = session.rebuild else {
            return;
        };
        let next = (from..session.cells.len()).find(|&i| session.cells[i].is_some());
        let total = session.measured();
        let Some(index) = next else {
            session.rebuild = None;
            self.resolve_map();
            self.emit(Event::MapProgress(None));
            self.emit_map();
            return;
        };
        session.rebuild = Some(index + 1);
        let done = session.cells[..=index].iter().flatten().count();
        match self.add_cell(index) {
            Ok(()) => self.emit(Event::MapProgress(Some((done, total)))),
            Err(CellError::Grid) => {
                // 도중에 재구성이 CPU로 넘어가 격자가 달라졌다. 처음부터 다시 한다.
                self.start_rebuild();
            }
            Err(CellError::Other(reason)) => {
                if let Some(session) = &mut self.map {
                    session.rebuild = None;
                }
                self.emit(Event::MapProgress(None));
                self.fail(reason);
                self.resolve_map();
                self.emit_map();
            }
        }
    }

    /// 칸 하나를 재구성해 합성 볼륨에 넣는다.
    fn add_cell(&mut self, index: usize) -> Result<(), CellError> {
        let other = CellError::Other;
        let Some(session) = &self.map else {
            return Ok(());
        };
        let cols = session.map.cols() as usize;
        let (col, row) = ((index % cols) as u32, (index / cols) as u32);
        let (frame, geometry, calibration, placement) = match &session.cells[index] {
            None => return Ok(()),
            Some(MapCell::Live { frame, record }) => {
                let geometry = self
                    .live
                    .as_ref()
                    .map(|live| live.geometry.clone())
                    .ok_or_else(|| other(Message::new("장치가 없다", "There is no device")))?;
                let placement = session
                    .map
                    .placement(col, row)
                    .map_err(|e| other(Message::of(&e)))?;
                (Arc::clone(frame), geometry, record.calibration, placement)
            }
            Some(MapCell::Stored { scan }) => {
                let project = self
                    .project
                    .as_ref()
                    .ok_or_else(|| other(Message::new("프로젝트가 없다", "There is no project")))?;
                let scan = project.scans.get(*scan).ok_or_else(|| {
                    other(Message::new(
                        "맵의 칸이 없는 스캔을 가리킨다",
                        "A map cell points to a scan that does not exist",
                    ))
                })?;
                let calibration = scan
                    .calibration
                    .and_then(|i| project.calibrations.get(i))
                    .map_or_else(Calibration::nominal, |r| r.calibration);
                let placement = scan.placement.ok_or_else(|| {
                    other(Message::prefixed(
                        &scan.label,
                        &Message::new("탐촉자를 댄 자리가 없다", "the probe position is missing"),
                    ))
                })?;
                (
                    Arc::new(scan.frame.clone()),
                    scan.geometry.clone(),
                    calibration,
                    placement,
                )
            }
        };
        let cell = self
            .cell_volume(&frame, &geometry, &calibration)
            .map_err(other)?;
        let Some(session) = &mut self.map else {
            return Ok(());
        };
        if session.volume.is_none() {
            let grid = MapVolume::grid_for(&session.map, cell.grid())
                .map_err(|e| other(Message::of(&e)))?;
            session.volume =
                Some(MapVolume::new(grid, session.compound).map_err(|e| other(Message::of(&e)))?);
        }
        let Some(volume) = &mut session.volume else {
            return Ok(());
        };
        match volume.add(&cell, placement) {
            Ok(()) => Ok(()),
            Err(MapVolumeError::VoxelMismatch { .. } | MapVolumeError::DepthMismatch) => {
                Err(CellError::Grid)
            }
            Err(e) => Err(other(Message::of(&e))),
        }
    }

    /// 프레임 하나를 주어진 교정으로 재구성한다. 실시간 화면과 같은 처리 조건을 쓴다.
    pub(super) fn cell_volume(
        &mut self,
        raw: &RawFrame,
        geometry: &ProbeGeometry,
        calibration: &Calibration,
    ) -> Result<Volume, Message> {
        let params = FrameParams {
            band: self.params.band(),
            direct_mute: self.params.direct_mute(calibration),
        };
        let frame = preprocess_frame(raw, geometry, &params).map_err(|e| Message::of(&e))?;
        let first_y = geometry.elements().first().map(|e| e.position.y);
        let planar = geometry
            .elements()
            .iter()
            .any(|e| Some(e.position.y) != first_y);
        self.reconstruct(&frame, geometry, calibration, planar)
            .map(|(volume, _)| volume)
    }

    /// 지금까지 넣은 칸으로 볼륨과 두께 지도를 만든다.
    fn resolve_map(&mut self) {
        let Some(session) = &mut self.map else {
            return;
        };
        session.version += 1;
        let Some(volume) = &session.volume else {
            session.resolved = None;
            session.thickness = None;
            session.coverage = Arc::new(Vec::new());
            return;
        };
        let grid = *volume.grid();
        let coverage = (0..grid.ny())
            .flat_map(|iy| (0..grid.nx()).map(move |ix| (ix, iy)))
            .map(|(ix, iy)| volume.coverage(ix, iy).min(255) as u8)
            .collect();
        match volume.resolve() {
            Ok(resolved) => {
                session.thickness = Some(Arc::new(thickness_map(
                    &resolved,
                    &VolumeThicknessParams::default(),
                )));
                session.resolved = Some(Arc::new(resolved));
                session.coverage = Arc::new(coverage);
            }
            Err(reason) => self.fail(reason),
        }
    }
}

/// 칸을 넣지 못한 까닭
enum CellError {
    /// 칸의 격자가 합성 볼륨과 다르다. 처음부터 다시 합성하면 된다.
    Grid,
    Other(Message),
}
