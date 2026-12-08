//! 화면 스레드가 쥐는 상태(설계 문서 3.4절).
//!
//! 상태는 한 방향으로 흐른다. 화면이 [`Action`]을 내고, 처리 스레드가 [`Event`]로 답하며,
//! [`AppState`]는 화면 스레드만 고친다.

use std::path::PathBuf;
use std::sync::Arc;

use contomo_core::{
    Calibration, CalibrationRecord, Hertz, Message, Meters, MetersPerSecond, Position, Seconds,
};
use contomo_device::{AcquisitionLimits, AcquisitionParams, LinkStats, SimProbe};
use contomo_dsp::{Echo, Reading, ScanReading, min_measurable_thickness, peak_between};
use contomo_render::view3d::{Axis, DisplayMode, OrbitCamera};
use serde::{Deserialize, Serialize};

use crate::engine::{
    Backend, Command, DEFAULT_RATE_HZ, Event, ProcessingParams, ScanSummary, TraceView, VolumeView,
};
use crate::engine::{LinkState, MapSpec, MapView};
use crate::i18n::{Key, Lang};
use crate::slices::{
    DisplayParams, Plane, SliceImage, ThicknessImage, amplitude_db, slice, thickness_image,
};
use crate::storage::DiskState;

/// 전체 파형 모아 보기(UI-12)
#[derive(Clone, Debug, Default)]
pub struct GatherPanel {
    /// 켰는가. 켜면 파형 화면이 모아 보기가 된다.
    pub on: bool,
    /// 송신 소자(0부터)
    pub tx: u16,
    /// 엔진이 보낸 마지막 모아 보기
    pub shown: Option<Arc<contomo_dsp::Gather>>,
}

/// 화면
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    Live,
    Map,
    #[default]
    Waveform,
    Analysis,
    Settings,
}

impl Tab {
    pub const ALL: [Self; 5] = [
        Self::Live,
        Self::Map,
        Self::Waveform,
        Self::Analysis,
        Self::Settings,
    ];

    pub fn key(self) -> Key {
        match self {
            Self::Live => Key::TabLive,
            Self::Map => Key::TabMap,
            Self::Waveform => Key::TabWaveform,
            Self::Analysis => Key::TabAnalysis,
            Self::Settings => Key::TabSettings,
        }
    }
}

/// 화면 밀도(설계 문서 7.3절)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Density {
    /// 현장용. 누르는 대상의 높이 44 px 이상
    #[default]
    Field,
    /// 사무실용. 24 px
    Office,
}

impl Density {
    /// 누르는 대상의 높이[px]
    pub fn target_height(self) -> f32 {
        match self {
            Self::Field => 44.0,
            Self::Office => 24.0,
        }
    }
}

/// 길이를 보여 주는 단위
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LengthUnit {
    #[default]
    Millimeter,
    Inch,
}

impl LengthUnit {
    /// 길이를 이 단위의 글로 만든다.
    pub fn format(self, length: Meters) -> String {
        match self {
            Self::Millimeter => format!("{:.1} mm", length.as_mm()),
            Self::Inch => format!("{:.2} in", length.as_mm() / 25.4),
        }
    }
}

/// 다시 켜도 남는 설정(UI-03)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub lang: Lang,
    pub density: Density,
    pub length_unit: LengthUnit,
    /// 실시간과 분석 화면의 뷰 배치(UI-11). 이 값이 없던 판의 설정은 표준으로 읽는다.
    #[serde(default)]
    pub layout: ViewLayout,
}

/// 실시간과 분석 화면에서 단면 셋과 3D 뷰를 놓는 방식(UI-11)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ViewLayout {
    /// 왼쪽부터 B, D, 그리고 오른쪽 칸의 위에 C, 아래에 3D
    #[default]
    Standard,
    /// 왼쪽에 3D를 크게, 오른쪽 위에 B와 D, 그 아래에 C
    Large3d,
    /// 단면 셋만. 3D를 그리지 않아 GPU가 약한 장비에서 쓴다
    SlicesOnly,
}

/// 뷰 하나. 키보드가 움직이는 뷰(설계 문서 7.3절의 1–4 키)이고, 뷰 배치의 칸이다. 뷰를 누르면
/// 그 뷰가 키보드를 받는다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ViewFocus {
    #[default]
    B,
    C,
    D,
    View3d,
}

/// 화면이 내는 요청
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// 처리 스레드로 보낼 명령
    Engine(Command),
    /// 열 파일을 고르는 대화상자를 띄운다
    PickOpen,
    /// 저장할 자리를 고르는 대화상자를 띄운다
    PickSave,
    /// 화면의 한 자리를 보고서 그림으로 담는다(RPT-01)
    Capture(Box<CaptureRequest>),
    /// 보고서 PDF를 저장할 자리를 고르는 대화상자를 띄운다(RPT-02)
    PickReport,
    /// 내보낼 자리를 고르는 대화상자를 띄우고 내보낸다(DAT-06)
    Export(ExportKind),
    /// 동작 기록 묶음을 저장할 자리를 묻고 쓴다
    ExportLog,
}

/// 내보낼 것
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    /// 두께 지도를 CSV로
    ThicknessCsv,
    /// 지금 보는 볼륨을 npy로
    VolumeNpy,
    /// 보고서에 담은 그림들을 PNG로
    FiguresPng,
}

/// 보고서 그림을 담아 달라는 청. 앱이 창의 화면을 받아 `rect`를 오려 낸다.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureRequest {
    /// 뷰가 화면에 그려진 자리[egui 점]
    pub rect: eframe::egui::Rect,
    pub title: String,
    /// 담는 순간의 측정 조건과 커서 값
    pub conditions: Vec<(String, String)>,
}

/// 보고서에 담은 그림(RPT-01)
#[derive(Clone, Debug, PartialEq)]
pub struct Figure {
    pub title: String,
    pub description: String,
    /// 담는 순간의 측정 조건과 커서 값
    pub conditions: Vec<(String, String)>,
    pub image: SliceImage,
}

impl Figure {
    /// 창의 화면에서 청한 자리를 오려 그림을 만든다. `scale`은 egui 점 하나의 화소 수다.
    /// 자리가 화면 밖이면 `None`이다.
    pub fn from_screen(
        screen: &eframe::egui::ColorImage,
        scale: f32,
        request: CaptureRequest,
    ) -> Option<Self> {
        let (width, height) = (screen.width(), screen.height());
        let edge =
            |value: f32, limit: usize| (value * scale).round().clamp(0.0, limit as f32) as usize;
        let (x0, x1) = (
            edge(request.rect.min.x, width),
            edge(request.rect.max.x, width),
        );
        let (y0, y1) = (
            edge(request.rect.min.y, height),
            edge(request.rect.max.y, height),
        );
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut rgba = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            for pixel in &screen.pixels()[y * width + x0..y * width + x1] {
                // 보고서의 그림은 불투명하다
                rgba.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b(), 255]);
            }
        }
        Some(Self {
            title: request.title,
            description: String::new(),
            conditions: request.conditions,
            image: SliceImage {
                width: x1 - x0,
                height: y1 - y0,
                rgba,
            },
        })
    }
}

/// 게이트 하나. 시각 구간과 그 안의 최댓값이다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gate {
    pub start: Seconds,
    pub width: Seconds,
    pub peak: Option<Echo>,
}

impl Gate {
    pub fn end(&self) -> Seconds {
        self.start + self.width
    }
}

/// 두 두께 교정에 담아 둔 기준 하나
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReferenceSlot {
    /// 담은 스캔의 번호
    pub scan: Option<usize>,
    pub thickness: Meters,
}

/// 파형 화면에서 무엇을 그릴지
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layers {
    pub raw: bool,
    pub rectified: bool,
    pub envelope: bool,
}

/// 상태줄에 보이는 말
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    NoData,
    /// 번역 키로 나타낼 수 있는 상태
    Info(Key),
    Saved(PathBuf),
    /// 처리 스레드가 알린 오류. 한국어와 영어 문장을 오류를 낸 쪽이 만든다.
    Error(Message),
}

/// 데이터가 오는 곳
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceKind {
    #[default]
    None,
    /// 파일 재생
    Replay,
    Simulator(SimProbe),
    /// TCP로 연결한 장치
    Tcp,
}

/// 설정 화면의 주소 칸에 처음 들어 있는 값. `contomo-cli sim-server`의 기본 주소다.
pub const DEFAULT_ADDRESS: &str = "127.0.0.1:7340";

/// 실시간 화면의 상태(UI-05)
#[derive(Default)]
pub struct LiveView {
    pub volume: Option<Arc<VolumeView>>,
    /// 커서가 가리키는 복셀. 모든 단면이 이 한 점을 지난다.
    pub cursor: [u32; 3],
    /// B(X–Z), C(X–Y), D(Y–Z) 단면 그림
    pub images: [Option<SliceImage>; 3],
    /// 그림을 다시 만들 때마다 오른다. 화면은 이 값이 바뀌면 텍스처를 다시 올린다.
    pub version: u64,
    /// 화면이 올려 둔 텍스처와 그때의 `version`
    pub textures: [Option<(u64, eframe::egui::TextureHandle)>; 3],
    /// 볼륨이 도착하는 간격[s]. 갱신 속도를 보여 주는 데 쓴다.
    pub interval_s: Option<f32>,
    last_volume_at: Option<std::time::Instant>,
    /// 볼륨을 받을 때마다 오른다. 같은 프레임을 다시 처리한 볼륨도 새 볼륨이다.
    pub volume_version: u64,
}

/// 3D 뷰에 보이는 볼륨
pub enum Shown3d {
    /// 실시간 화면의 볼륨과, 볼륨이 바뀔 때마다 오르는 번호
    Live(Arc<VolumeView>, u64),
    /// 맵의 합성 볼륨과 그 판 번호
    Map(Arc<contomo_core::Volume>, u64),
}

impl Shown3d {
    pub fn volume(&self) -> &contomo_core::Volume {
        match self {
            Self::Live(view, _) => &view.volume,
            Self::Map(volume, _) => volume,
        }
    }

    /// 볼륨이 바뀌었는지 알아보는 값. 같은 값이면 GPU에 다시 올리지 않는다.
    pub fn key(&self) -> (u8, u64) {
        match self {
            Self::Live(_, version) => (0, *version),
            Self::Map(_, version) => (1, *version),
        }
    }

    /// 볼륨이 차지하는 상자의 두 꼭짓점[m]
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let (min, max) = self.volume().grid().bounds();
        let point = |p: Position| [p.x.value() as f32, p.y.value() as f32, p.z.value() as f32];
        (point(min), point(max))
    }
}

/// 3D 뷰의 상태(UI-07). 그리는 일은 앱이 한다. 화면은 카메라와 표시 조건만 바꾼다.
pub struct View3d {
    pub camera: OrbitCamera,
    pub mode: DisplayMode,
    /// 등가면의 문턱. 표시 범위 안에서의 수준(0–1)이다.
    pub threshold: f32,
    /// 반투명 합성의 불투명도(0–1)
    pub opacity: f32,
    /// 절단면의 축. 위치는 커서를 따른다.
    pub cut: Option<Axis>,
    /// 앱이 그려 둔 그림. 아직 그리지 않았으면 없다.
    pub texture: Option<eframe::egui::TextureId>,
    /// GPU 렌더러를 쓸 수 없는 환경인가
    pub unavailable: bool,
    /// 화면이 바라는 그림의 크기[화소]
    pub wanted: [u32; 2],
    /// 끌거나 벌리는 중인가. 그동안은 절반 해상도로 그린다(설계 문서 8.2절).
    pub interacting: bool,
    /// 카메라를 맞춰 둔 볼륨의 상자. 상자가 달라지면 카메라를 다시 맞춘다.
    pub bounds: Option<([f32; 3], [f32; 3])>,
    /// 조작하는 동안 그림이 바뀌는 간격[ms]
    pub interval_ms: Option<f32>,
}

impl Default for View3d {
    fn default() -> Self {
        Self {
            camera: OrbitCamera::default(),
            mode: DisplayMode::default(),
            threshold: 0.5,
            opacity: 0.3,
            cut: None,
            texture: None,
            unavailable: false,
            wanted: [0, 0],
            interacting: false,
            bounds: None,
            interval_ms: None,
        }
    }
}

/// 판독 도구(UI-09)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// 누른 자리로 커서를 옮긴다.
    #[default]
    Cursor,
    Point,
    Distance,
    Box,
    Curve,
}

impl Tool {
    pub const ALL: [Self; 5] = [
        Self::Cursor,
        Self::Point,
        Self::Distance,
        Self::Box,
        Self::Curve,
    ];
}

/// 분석 화면이 보는 데이터
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Subject {
    /// 고른 스캔을 재구성한 볼륨
    #[default]
    Scan,
    /// 맵의 합성 볼륨
    Map,
}

/// 분석 화면의 상태(UI-09)
pub struct AnalysisPanel {
    pub subject: Subject,
    pub tool: Tool,
    /// 점을 찍을 때 둘레의 가장 큰 값에 맞춘다.
    pub snap: bool,
    /// 새 주석에 붙일 종류
    pub kind: contomo_core::AnnotationKind,
    /// 찍고 있는 점들. 도구가 필요한 만큼 모이면 주석이 된다.
    pub pending: Vec<Position>,
    /// 목록에서 고른 주석
    pub selected: Option<usize>,
    /// 고른 주석의 메모. 편집 중인 글이다.
    pub note: String,
    /// 커서가 가리키는 복셀
    pub cursor: [u32; 3],
    /// B(X–Z), C(X–Y), D(Y–Z) 단면 그림
    pub images: [Option<SliceImage>; 3],
    pub textures: [Option<(u64, eframe::egui::TextureHandle)>; 3],
    /// 그림을 다시 만들 때마다 오른다.
    pub version: u64,
    /// 그림을 만든 조건. 달라지면 다시 만든다.
    built: Option<((u8, u64), [u32; 3], DisplayParams)>,
}

impl Default for AnalysisPanel {
    fn default() -> Self {
        Self {
            subject: Subject::default(),
            tool: Tool::default(),
            snap: true,
            kind: contomo_core::AnnotationKind::default(),
            pending: Vec::new(),
            selected: None,
            note: String::new(),
            cursor: [0; 3],
            images: [None, None, None],
            textures: [None, None, None],
            version: 0,
            built: None,
        }
    }
}

/// 점을 찍을 때 봉우리를 찾는 범위[복셀]
const SNAP_REACH: u32 = 3;

/// 격자의 칸(열, 행)
pub type CellAt = (u32, u32);

/// 두께 지도와 그 격자, 열을 덮은 칸의 수
pub type ThicknessSource = (
    contomo_core::VolumeGrid,
    Arc<contomo_dsp::ThicknessMap>,
    Option<Arc<Vec<u8>>>,
);

/// 맵 화면의 상태(UI-08)
#[derive(Default)]
pub struct MapPanel {
    /// 편집 중인 격자 정의
    pub spec: MapSpec,
    /// 엔진이 알려 준 맵의 상태
    pub view: Option<Arc<MapView>>,
    /// 다시 합성하는 중이면 `(넣은 칸, 전체 칸)`
    pub progress: Option<(usize, usize)>,
    /// 두께 지도 그림
    pub thickness: Option<ThicknessImage>,
    /// 지금 칸을 지나는 X–Z 단면 그림
    pub section: Option<SliceImage>,
    /// 그림을 다시 만들 때마다 오른다.
    pub version: u64,
    /// 화면이 올려 둔 텍스처(두께 지도, 단면)와 그때의 `version`
    pub textures: [Option<(u64, eframe::egui::TextureHandle)>; 2],
}

impl MapPanel {
    /// 지금 칸의 가운데 좌표
    pub fn current_center(&self) -> Option<(Meters, Meters)> {
        let view = self.view.as_ref()?;
        let at = view.map.placement(view.current.0, view.current.1).ok()?;
        Some((at.x, at.y))
    }

    /// 좌표가 들어 있는 칸. 격자 밖이면 `None`이다.
    pub fn cell_at(&self, x: Meters, y: Meters) -> Option<(u32, u32)> {
        let map = &self.view.as_ref()?.map;
        let (origin, step) = (map.origin(), map.step());
        let col = ((x - origin.0) / step.0 + 0.5).floor();
        let row = ((y - origin.1) / step.1 + 0.5).floor();
        let inside =
            col >= 0.0 && row >= 0.0 && col < f64::from(map.cols()) && row < f64::from(map.rows());
        inside.then_some((col as u32, row as u32))
    }

    /// 재는 순서에서 지금 칸의 앞 칸과 뒤 칸
    pub fn neighbors_in_path(&self) -> (Option<CellAt>, Option<CellAt>) {
        let Some(view) = &self.view else {
            return (None, None);
        };
        let mut previous = None;
        let mut at = Some((0, 0));
        while let Some(cell) = at {
            if cell == view.current {
                return (previous, view.map.next_in_path(cell.0, cell.1));
            }
            previous = Some(cell);
            at = view.map.next_in_path(cell.0, cell.1);
        }
        (None, None)
    }

    /// 지금 칸 가운데의 두께 판독
    pub fn current_reading(&self) -> Option<Reading> {
        let view = self.view.as_ref()?;
        let (x, y) = self.current_center()?;
        let grid = view.volume.as_ref()?.grid();
        let [ix, iy, _] = grid.nearest(Position {
            x,
            y,
            z: Meters::ZERO,
        });
        view.thickness.as_ref()?.at(ix, iy).map(|c| c.reading)
    }
}

/// 글꼴을 어디서 얻었는지
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontSource {
    /// `assets/fonts`에 넣은 파일
    Bundled(String),
    /// 운영체제의 글꼴
    System(String),
    Missing,
}

pub struct AppState {
    pub settings: Settings,
    pub tab: Tab,
    pub status: Status,
    pub font: FontSource,

    pub source: Option<PathBuf>,
    pub scans: Vec<ScanSummary>,
    pub readings: Vec<ScanReading>,
    pub half_spacing: Meters,
    pub trace: Option<Arc<TraceView>>,
    pub selected: usize,
    pub playing: bool,
    pub rate_hz: f64,

    pub device: DeviceKind,
    /// 장치가 알려 준 이름
    pub device_model: String,
    pub acquisition: AcquisitionParams,
    /// 장치가 받는 수집 조건의 범위
    pub limits: AcquisitionLimits,
    pub display: DisplayParams,
    pub live: LiveView,
    pub map: MapPanel,
    pub view3d: View3d,
    /// 프로젝트의 주석(UI-09)
    pub annotations: Vec<contomo_core::Annotation>,
    pub analysis: AnalysisPanel,
    /// 화살표 키가 움직이는 뷰
    pub focus: ViewFocus,
    /// 실시간과 분석 화면의 뷰 배치(UI-11). 설정과 함께 저장한다.
    pub views: crate::ui::tiles::ViewTree,
    /// 동작 기록 폴더. 기록하지 못하면 없다.
    pub log_dir: Option<PathBuf>,
    /// 보고서에 담은 그림. 프로젝트 파일에는 저장하지 않는다.
    pub figures: Vec<Figure>,
    /// 소자별 신호 수준(DEV-07)
    pub elements: Option<Arc<crate::engine::ElementStatus>>,
    /// 전체 파형 모아 보기(UI-12)
    pub gather: GatherPanel,
    /// 장치의 배터리와 온도
    pub health: Option<contomo_device::Health>,
    /// 프로젝트 정보와 교정 기록. 보고서에 쓴다.
    pub details: Arc<crate::engine::ProjectDetails>,
    /// 설정 화면에서 편집 중인 프로젝트 정보
    pub info_input: contomo_core::ProjectInfo,
    pub backend: Option<Backend>,
    /// 자동 교정이 값을 내지 못한 이유. 앞의 교정값을 그대로 쓰고 있다.
    pub calibration_warning: Option<Message>,
    /// 지금 쓰는 교정의 기록(방법, 자리, 시각)
    pub calibration_record: Option<CalibrationRecord>,
    /// 설정 화면에서 편집 중인 장치 주소
    pub address_input: String,
    /// 작업 폴더에 저장한 스캔의 수
    pub stored_scans: usize,
    /// 받는 프레임을 모두 저장하는 중인지
    pub recording: bool,
    /// 장치와의 연결에 마지막으로 생긴 일(DEV-06)
    pub link: Option<LinkState>,
    pub link_stats: LinkStats,
    pub disk: DiskState,
    /// 저장하지 않은 측정을 옮겨 둔 파일과 그 스캔 수
    pub recovered: Option<(PathBuf, usize)>,

    pub calibration: Calibration,
    /// 편집 중인 음속[m/s]과 영점 시간[µs]. 범위 안이면 교정값이 된다.
    pub velocity_input: f64,
    pub zero_time_input_us: f64,
    pub references: [ReferenceSlot; 2],
    pub processing: ProcessingParams,

    pub layers: Layers,
    pub gates: [Gate; 2],
    /// 플롯 위 포인터의 시각[µs]
    pub cursor_us: Option<f64>,
    /// 고른 스캔의 메모. 편집 중인 글이다.
    pub note: String,

    /// 이번 프레임에 화면이 낸 요청. 그린 뒤에 앱이 비워 간다.
    pub outbox: Vec<Action>,
}

impl AppState {
    pub fn new(settings: Settings, font: FontSource) -> Self {
        let calibration = Calibration::nominal();
        let gate = |start_us: f64| Gate {
            start: Seconds::from_micros(start_us),
            width: Seconds::from_micros(100.0),
            peak: None,
        };
        Self {
            settings,
            tab: Tab::default(),
            status: Status::NoData,
            font,
            source: None,
            scans: Vec::new(),
            readings: Vec::new(),
            half_spacing: Meters::ZERO,
            trace: None,
            selected: 0,
            playing: false,
            rate_hz: DEFAULT_RATE_HZ,
            device: DeviceKind::None,
            device_model: String::new(),
            acquisition: AcquisitionParams::default(),
            limits: AcquisitionLimits::default(),
            display: DisplayParams::default(),
            live: LiveView::default(),
            map: MapPanel::default(),
            view3d: View3d::default(),
            annotations: Vec::new(),
            analysis: AnalysisPanel::default(),
            focus: ViewFocus::default(),
            views: crate::ui::tiles::preset(settings.layout),
            log_dir: None,
            figures: Vec::new(),
            elements: None,
            gather: GatherPanel::default(),
            health: None,
            details: Arc::default(),
            info_input: contomo_core::ProjectInfo::default(),
            backend: None,
            calibration_warning: None,
            calibration_record: None,
            address_input: DEFAULT_ADDRESS.to_owned(),
            stored_scans: 0,
            recording: false,
            link: None,
            link_stats: LinkStats::default(),
            disk: DiskState::Ok,
            recovered: None,
            calibration,
            velocity_input: calibration.velocity().value(),
            zero_time_input_us: calibration.zero_time().as_micros(),
            references: [ReferenceSlot {
                scan: None,
                thickness: Meters::from_mm(300.0),
            }; 2],
            processing: ProcessingParams::default(),
            layers: Layers {
                raw: false,
                rectified: true,
                envelope: true,
            },
            gates: [gate(0.0), gate(150.0)],
            cursor_us: None,
            note: String::new(),
            outbox: Vec::new(),
        }
    }

    pub fn send(&mut self, command: Command) {
        self.outbox.push(Action::Engine(command));
    }

    /// 처리 스레드가 알린 일을 상태에 반영한다.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Loaded {
                source,
                scans,
                half_spacing,
            } => {
                self.source = Some(source);
                self.device = DeviceKind::Replay;
                self.device_model.clear();
                self.close_map();
                self.elements = None;
                self.gather.shown = None;
                self.health = None;
                self.link = None;
                self.link_stats = LinkStats::default();
                self.live = LiveView::default();
                self.calibration_warning = None;
                self.scans = scans;
                self.half_spacing = half_spacing;
                self.readings.clear();
                self.trace = None;
                self.selected = 0;
                self.playing = false;
                self.references.iter_mut().for_each(|r| r.scan = None);
                self.note = self
                    .scans
                    .first()
                    .map(|s| s.note.clone())
                    .unwrap_or_default();
                self.status = Status::Info(Key::StatusPaused);
                self.tab = Tab::Waveform;
            }
            Event::Readings(readings) => self.readings = readings,
            Event::Trace(trace) => {
                if trace.index != self.selected {
                    self.select_locally(trace.index);
                }
                self.trace = Some(trace);
                self.refresh_gates();
            }
            Event::Simulating {
                probe,
                model,
                n_pairs,
                limits,
                acquisition,
            } => {
                self.start_live(DeviceKind::Simulator(probe), model, n_pairs);
                self.limits = limits;
                self.acquisition = acquisition;
            }
            Event::Connected {
                address,
                model,
                n_pairs,
                limits,
                acquisition,
            } => {
                self.start_live(DeviceKind::Tcp, model, n_pairs);
                self.address_input = address;
                self.limits = limits;
                self.acquisition = acquisition;
            }
            Event::Link(state) => self.link = Some(state),
            Event::LinkStats(stats) => self.link_stats = stats,
            Event::Stored { scans } => self.stored_scans = scans,
            Event::Recording(on) => self.recording = on,
            Event::Disk(state) => self.disk = state,
            Event::Recovered { path, scans, .. } => self.recovered = Some((path, scans)),
            Event::Map(view) => {
                self.map.view = Some(view);
                self.refresh_map();
            }
            Event::Annotations(notes) => {
                // 고른 주석이 지워졌으면 고르기를 푼다
                if self.analysis.selected.is_some_and(|i| i >= notes.len()) {
                    self.analysis.selected = None;
                }
                self.annotations = notes;
            }
            Event::MapProgress(progress) => self.map.progress = progress,
            Event::Elements(status) => self.elements = Some(status),
            Event::Gather(gather) => self.gather.shown = Some(gather),
            Event::Details(details) => {
                self.info_input = details.info.clone();
                self.details = details;
            }
            Event::Health(health) => self.health = Some(health),
            Event::Volume(view) => self.accept_volume(view),
            Event::CalibrationWarning(warning) => self.calibration_warning = warning,
            Event::Backend(backend) => self.backend = Some(backend),
            Event::Calibrated(record) => {
                let calibration = record.calibration;
                self.calibration_record = Some(record);
                self.calibration = calibration;
                self.velocity_input = calibration.velocity().value();
                self.zero_time_input_us = calibration.zero_time().as_micros();
            }
            Event::Playback {
                playing,
                position,
                finished,
            } => {
                self.playing = playing;
                if position != self.selected {
                    self.select_locally(position);
                }
                // 오류가 떠 있으면 재생 상태로 덮어쓰지 않는다
                if !matches!(self.status, Status::Error(_)) {
                    self.status = Status::Info(if finished {
                        Key::StatusFinished
                    } else if playing {
                        Key::StatusPlaying
                    } else {
                        Key::StatusPaused
                    });
                }
            }
            Event::Saved(path) => self.status = Status::Saved(path),
            Event::Failed(reason) => self.status = Status::Error(reason),
        }
    }

    /// 맵을 닫는다. 장치를 바꾸거나 다른 파일을 열 때 부른다. 편집 중인 격자 정의는 둔다.
    fn close_map(&mut self) {
        self.map = MapPanel {
            spec: self.map.spec,
            ..MapPanel::default()
        };
    }

    /// 맵 화면의 그림(두께 지도, 지금 칸의 단면)을 다시 만든다.
    pub fn refresh_map(&mut self) {
        let Some(view) = self.map.view.clone() else {
            return;
        };
        self.map.thickness = view
            .thickness
            .as_ref()
            .map(|map| thickness_image(map, &view.coverage));
        self.map.section = match (&view.volume, self.map.current_center()) {
            (Some(volume), Some((x, y))) => {
                let iy = volume.grid().nearest(Position {
                    x,
                    y,
                    z: Meters::ZERO,
                })[1];
                Some(slice(volume, Plane::Xz, iy, &self.display))
            }
            _ => None,
        };
        self.map.version += 1;
    }

    /// 분석 화면이 보는 볼륨. 맵을 골랐는데 맵이 없으면 스캔의 볼륨이다.
    pub fn analysis_shown(&self) -> Option<Shown3d> {
        if self.analysis.subject == Subject::Map
            && let Some(view) = &self.map.view
            && let Some(volume) = &view.volume
        {
            return Some(Shown3d::Map(Arc::clone(volume), view.version));
        }
        let version = self.live.volume_version;
        self.live
            .volume
            .clone()
            .map(|view| Shown3d::Live(view, version))
    }

    /// 분석 화면에서 새 주석이 붙을 데이터
    pub fn analysis_target(&self) -> Option<contomo_core::AnnotationTarget> {
        match self.analysis_shown()? {
            Shown3d::Map(..) => Some(contomo_core::AnnotationTarget::Map(0)),
            Shown3d::Live(..) => Some(contomo_core::AnnotationTarget::Scan(self.selected)),
        }
    }

    /// 분석 화면의 단면 그림을 조건이 바뀌었을 때만 다시 만든다.
    pub fn refresh_analysis(&mut self) {
        let Some(shown) = self.analysis_shown() else {
            self.analysis.images = [None, None, None];
            self.analysis.built = None;
            return;
        };
        let grid = *shown.volume().grid();
        let limit = [grid.nx() - 1, grid.ny() - 1, grid.nz() - 1];
        // 다른 데이터로 바뀌었으면 커서를 가운데에 둔다
        let same_source = self
            .analysis
            .built
            .is_some_and(|(key, _, _)| key.0 == shown.key().0);
        if !same_source || (0..3).any(|axis| self.analysis.cursor[axis] > limit[axis]) {
            self.analysis.cursor = [grid.nx() / 2, grid.ny() / 2, grid.nz() / 2];
        }
        let wanted = (shown.key(), self.analysis.cursor, self.display);
        if self.analysis.built == Some(wanted) {
            return;
        }
        let [ix, iy, iz] = self.analysis.cursor;
        let volume = shown.volume();
        self.analysis.images = [
            Some(slice(volume, Plane::Xz, iy, &self.display)),
            Some(slice(volume, Plane::Xy, iz, &self.display)),
            Some(slice(volume, Plane::Yz, ix, &self.display)),
        ];
        self.analysis.version += 1;
        self.analysis.built = Some(wanted);
    }

    /// 분석 화면의 커서가 가리키는 좌표
    pub fn analysis_cursor(&self) -> Option<Position> {
        let shown = self.analysis_shown()?;
        let [ix, iy, iz] = self.analysis.cursor;
        let grid = shown.volume().grid();
        let at = [
            ix.min(grid.nx() - 1),
            iy.min(grid.ny() - 1),
            iz.min(grid.nz() - 1),
        ];
        Some(grid.position(at[0], at[1], at[2]))
    }

    /// 분석 화면의 한 단면에서 고른 자리를 처리한다. `plane`의 두 좌표는 고른 자리에서,
    /// 나머지 하나는 커서에서 가져온다. 커서 도구이거나 끄는 중이면 커서를 옮기고, 아니면
    /// 판독 도구의 점으로 쓴다.
    pub fn analysis_pick(&mut self, plane: Plane, at: (Meters, Meters), clicked: bool) {
        let (Some(shown), Some(mut point)) = (self.analysis_shown(), self.analysis_cursor()) else {
            return;
        };
        match plane {
            Plane::Xz => (point.x, point.z) = at,
            Plane::Xy => (point.x, point.y) = at,
            Plane::Yz => (point.y, point.z) = at,
        }
        let volume = shown.volume();
        if self.analysis.tool == Tool::Cursor || !clicked {
            self.analysis.cursor = volume.grid().nearest(point);
            return;
        }
        if self.analysis.tool == Tool::Point && self.analysis.snap {
            point = contomo_dsp::snap_to_peak(volume, point, SNAP_REACH);
        }
        self.analysis.pending.push(point);
        use contomo_core::AnnotationShape as Shape;
        let points = &self.analysis.pending;
        let shape = match (self.analysis.tool, points.as_slice()) {
            (Tool::Point, [p]) => Some(Shape::Point(*p)),
            (Tool::Distance, [a, b]) => Some(Shape::Distance(*a, *b)),
            (Tool::Box, [a, b]) => Some(Shape::boxed(*a, *b)),
            // 곡선은 사람이 끝낼 때까지 점을 모은다
            _ => None,
        };
        if let Some(shape) = shape {
            self.add_annotation(shape);
        }
    }

    /// 찍던 점들로 곡선을 만든다. 점이 둘보다 적으면 아무 일도 하지 않는다.
    pub fn finish_curve(&mut self) {
        if self.analysis.tool == Tool::Curve && self.analysis.pending.len() >= 2 {
            let points = std::mem::take(&mut self.analysis.pending);
            self.add_annotation(contomo_core::AnnotationShape::Curve(points));
        }
    }

    fn add_annotation(&mut self, shape: contomo_core::AnnotationShape) {
        self.analysis.pending.clear();
        let Some(target) = self.analysis_target() else {
            return;
        };
        let note = contomo_core::Annotation {
            kind: self.analysis.kind,
            shape,
            note: String::new(),
            target,
            placed_with: self.calibration,
        };
        self.send(Command::AddAnnotation(Box::new(note)));
    }

    /// 분석 화면이 보는 데이터에 붙은 주석과 그 번호
    pub fn shown_annotations(&self) -> Vec<(usize, &contomo_core::Annotation)> {
        let target = self.analysis_target();
        self.annotations
            .iter()
            .enumerate()
            .filter(|(_, note)| Some(note.target) == target)
            .collect()
    }

    /// 목록에서 주석을 고른다. 커서가 그 주석으로 간다.
    pub fn select_annotation(&mut self, index: usize) {
        let Some(note) = self.annotations.get(index) else {
            return;
        };
        self.analysis.selected = Some(index);
        self.analysis.note = note.note.clone();
        let anchor = note.shape_under(&self.calibration).anchor();
        if let Some(shown) = self.analysis_shown() {
            self.analysis.cursor = shown.volume().grid().nearest(anchor);
        }
    }

    /// 주석의 측정값. 지금의 교정에서의 모양으로 잰다.
    pub fn measure_of(&self, index: usize) -> Option<contomo_dsp::Measure> {
        let note = self.annotations.get(index)?;
        let shown = self.analysis_shown()?;
        let shape = note.shape_under(&self.calibration);
        Some(contomo_dsp::measure_shape(&shape, shown.volume()))
    }

    /// 지금 보는 볼륨의 두께 지도: 격자, 열마다의 판독, 열을 덮은 칸의 수(맵일 때만)
    pub fn thickness_source(&self) -> Option<ThicknessSource> {
        match self.shown_3d()? {
            Shown3d::Live(view, _) => Some((*view.volume.grid(), Arc::new(view.map.clone()), None)),
            Shown3d::Map(volume, _) => {
                let view = self.map.view.as_ref()?;
                Some((
                    *volume.grid(),
                    Arc::clone(view.thickness.as_ref()?),
                    Some(Arc::clone(&view.coverage)),
                ))
            }
        }
    }

    /// 3D 뷰에 보일 볼륨. 맵 화면에서는 합성 볼륨, 그 밖에서는 실시간 볼륨이다.
    pub fn shown_3d(&self) -> Option<Shown3d> {
        if self.tab == Tab::Analysis {
            return self.analysis_shown();
        }
        if self.tab == Tab::Map {
            let view = self.map.view.as_ref()?;
            return Some(Shown3d::Map(
                Arc::clone(view.volume.as_ref()?),
                view.version,
            ));
        }
        let version = self.live.volume_version;
        self.live
            .volume
            .clone()
            .map(|view| Shown3d::Live(view, version))
    }

    /// 3D 뷰에 표식으로 보일 커서의 좌표. 맵 화면에서는 지금 칸의 가운데다.
    pub fn cursor_3d(&self) -> Option<Position> {
        if self.tab == Tab::Analysis {
            return self.analysis_cursor();
        }
        if self.tab != Tab::Map {
            return self.cursor_position();
        }
        let (x, y) = self.map.current_center()?;
        let view = self.map.view.as_ref()?;
        let (min, max) = view.volume.as_ref()?.grid().bounds();
        // 깊이는 그 칸의 두께, 읽지 못했으면 볼륨의 가운데
        let z = self
            .map
            .current_reading()
            .and_then(Reading::thickness)
            .unwrap_or((min.z + max.z) * 0.5);
        Some(Position { x, y, z })
    }

    /// 편집한 프로젝트 정보를 엔진에 보낸다. 바뀐 것이 없으면 보내지 않는다.
    pub fn commit_info(&mut self) {
        if self.info_input != self.details.info {
            self.send(Command::SetProjectInfo(self.info_input.clone()));
        }
    }

    /// 격자 정의를 쓸 수 있는 범위로 자른다.
    pub fn commit_map_spec(&mut self) {
        let spec = &mut self.map.spec;
        spec.cols = spec.cols.clamp(1, contomo_core::MAX_CELLS_PER_SIDE);
        spec.rows = spec.rows.clamp(1, contomo_core::MAX_CELLS_PER_SIDE);
        let clamp = |step: Meters| Meters::new(step.value().clamp(0.010, 1.000));
        spec.step_x = clamp(spec.step_x);
        spec.step_y = clamp(spec.step_y);
    }

    /// 실시간 측정을 새 장치로 시작할 때 앞의 데이터와 표시를 비운다.
    fn start_live(&mut self, device: DeviceKind, model: String, n_pairs: u32) {
        self.device = device;
        self.device_model = model;
        self.close_map();
        self.annotations.clear();
        self.analysis = AnalysisPanel::default();
        self.elements = None;
        self.gather.shown = None;
        self.health = None;
        self.source = None;
        self.scans.clear();
        self.readings.clear();
        self.trace = None;
        self.live = LiveView::default();
        self.calibration_warning = None;
        self.link = None;
        self.link_stats = LinkStats::default();
        self.stored_scans = 0;
        self.recording = false;
        self.selected = 0;
        self.playing = false;
        self.note.clear();
        self.status = Status::Info(Key::StatusPaused);
        // 어레이는 영상을, 탐촉자 한 쌍은 파형을 본다
        self.tab = if n_pairs > 1 {
            Tab::Live
        } else {
            Tab::Waveform
        };
    }

    /// 고른 스캔이 바뀌었을 때 메모 칸을 그 스캔의 것으로 바꾼다.
    fn select_locally(&mut self, index: usize) {
        self.selected = index;
        self.note = self
            .scans
            .get(index)
            .map(|s| s.note.clone())
            .unwrap_or_default();
    }

    /// 화면에서 스캔을 고른다.
    pub fn select(&mut self, index: usize) {
        if index < self.scans.len() && index != self.selected {
            self.select_locally(index);
            self.send(Command::Select(index));
        }
    }

    /// 메모를 고쳤다.
    pub fn commit_note(&mut self) {
        if let Some(scan) = self.scans.get_mut(self.selected) {
            scan.note.clone_from(&self.note);
            self.send(Command::SetNote(self.selected, self.note.clone()));
        }
    }

    /// 편집 칸의 값으로 교정을 바꾼다(CAL-01). 범위를 벗어난 값은 받지 않고 `false`를 돌려준다.
    pub fn commit_calibration(&mut self) -> bool {
        let result = Calibration::manual(
            MetersPerSecond::new(self.velocity_input),
            Seconds::from_micros(self.zero_time_input_us),
        );
        match result {
            Ok(calibration) => {
                if calibration != self.calibration {
                    self.calibration = calibration;
                    self.send(Command::SetCalibration(calibration));
                }
                true
            }
            Err(_) => {
                self.velocity_input = self.calibration.velocity().value();
                self.zero_time_input_us = self.calibration.zero_time().as_micros();
                false
            }
        }
    }

    /// 처리 조건을 바꿨다.
    pub fn commit_processing(&mut self) {
        self.send(Command::SetProcessing(self.processing));
    }

    /// 모아 보기를 켜거나 끄고 송신 소자를 바꾼다. 엔진이 지금 프레임의 모아 보기를 보낸다.
    pub fn set_gather(&mut self, on: bool, tx: u16) {
        self.gather.on = on;
        self.gather.tx = tx;
        if !on {
            self.gather.shown = None;
        }
        self.send(Command::SetGather(on.then_some(tx)));
    }

    /// 기준 A 하나로 음속만 다시 구하게 한다(CAL-05). 영점 시간은 지금 값을 그대로 둔다.
    pub fn request_one_thickness(&mut self) -> bool {
        let a = self.references[0];
        match a.scan {
            Some(scan) => {
                self.send(Command::CalibrateOneThickness(scan, a.thickness));
                true
            }
            None => false,
        }
    }

    /// 두 기준이 모두 담겼으면 두 두께 교정을 요청한다(CAL-02).
    pub fn request_two_thickness(&mut self) -> bool {
        let [a, b] = self.references;
        match (a.scan, b.scan) {
            (Some(first), Some(second)) => {
                self.send(Command::CalibrateTwoThickness([
                    (first, a.thickness),
                    (second, b.thickness),
                ]));
                true
            }
            _ => false,
        }
    }

    /// 고른 스캔의 판독
    pub fn reading(&self) -> Option<Reading> {
        self.readings.get(self.selected).map(|r| r.reading)
    }

    /// 고른 스캔의 에코 후보
    pub fn echo(&self) -> Option<Echo> {
        self.readings
            .get(self.selected)
            .and_then(|r| r.candidate)
            .map(|c| c.echo)
    }

    /// 지금의 불감대로 잴 수 있는 가장 얇은 두께
    pub fn min_thickness(&self) -> Meters {
        min_measurable_thickness(
            self.processing.dead_time,
            &self.calibration,
            self.half_spacing,
        )
    }

    /// 저면 에코를 찾기 시작하는 시각
    pub fn search_start(&self) -> Seconds {
        self.calibration.zero_time() + self.processing.dead_time
    }

    /// 게이트의 최댓값을 다시 찾는다(UI-02). 파형이나 게이트가 바뀌면 부른다.
    pub fn refresh_gates(&mut self) {
        for gate in &mut self.gates {
            gate.peak = self.trace.as_ref().and_then(|trace| {
                peak_between(&trace.envelope, trace.sample_rate, gate.start, gate.end())
            });
        }
    }

    /// 두 게이트의 최댓값 사이의 시간
    pub fn gate_difference(&self) -> Option<Seconds> {
        Some(self.gates[1].peak?.time - self.gates[0].peak?.time)
    }

    /// 포인터가 가리키는 시각의 포락선 값[dB]. 16 bit 최대 진폭이 0 dB다.
    pub fn amplitude_db_at(&self, time_us: f64) -> Option<f64> {
        let trace = self.trace.as_ref()?;
        let index = (Seconds::from_micros(time_us) * trace.sample_rate).round();
        if index < 0.0 {
            return None;
        }
        let value = *trace.envelope.get(index as usize)?;
        Some(20.0 * (value.max(1.0e-12) / f64::from(i16::MAX)).log10())
    }

    /// 새 볼륨을 받는다. 처음이거나 격자가 바뀌었으면 커서를 가운데로 옮긴다.
    fn accept_volume(&mut self, view: Arc<VolumeView>) {
        let grid = *view.volume.grid();
        let same_grid = self
            .live
            .volume
            .as_ref()
            .is_some_and(|old| *old.volume.grid() == grid);
        if !same_grid {
            // 깊이는 영역의 두께가 있으면 거기, 없으면 가운데
            let depth = view.map.median().map_or(grid.nz() / 2, |d| {
                grid.nearest(Position {
                    z: d,
                    ..Position::default()
                })[2]
            });
            self.live.cursor = [grid.nx() / 2, grid.ny() / 2, depth];
        }
        let now = std::time::Instant::now();
        if let Some(before) = self.live.last_volume_at.replace(now)
            && self.playing
        {
            self.live.interval_s = Some((now - before).as_secs_f32());
        }
        self.live.volume = Some(view);
        self.live.volume_version += 1;
        self.refresh_slices();
    }

    /// 커서를 옮긴다(UI-05). 격자 밖이면 가장자리로 자른다. 모든 단면이 다시 그려진다.
    pub fn set_cursor(&mut self, cursor: [u32; 3]) {
        let Some(view) = &self.live.volume else {
            return;
        };
        let grid = view.volume.grid();
        let clamped = [
            cursor[0].min(grid.nx() - 1),
            cursor[1].min(grid.ny() - 1),
            cursor[2].min(grid.nz() - 1),
        ];
        if clamped != self.live.cursor {
            self.live.cursor = clamped;
            self.refresh_slices();
        }
    }

    /// 고른 단면에서 커서를 화면 방향으로 옮긴다(설계 문서 7.3절의 화살표 키). `right`는
    /// 오른쪽이 +, `up`은 위가 +인 복셀 수다. 깊이 단면은 위가 측정면 쪽이다. 실시간과 분석
    /// 화면에서만 움직이고, 옮겼으면 `true`다.
    pub fn step_cursor(&mut self, right: i32, up: i32) -> bool {
        // 단면의 가로·세로가 X, Y, 깊이 가운데 무엇인가
        let delta = match self.focus {
            ViewFocus::B => [right, 0, -up],
            ViewFocus::C => [right, up, 0],
            ViewFocus::D => [0, right, -up],
            ViewFocus::View3d => return false,
        };
        let moved = |cursor: [u32; 3], grid: &contomo_core::VolumeGrid| {
            let size = [grid.nx(), grid.ny(), grid.nz()];
            std::array::from_fn(|axis| {
                let at = i64::from(cursor[axis]) + i64::from(delta[axis]);
                at.clamp(0, i64::from(size[axis]) - 1) as u32
            })
        };
        match self.tab {
            Tab::Live => {
                let Some(view) = &self.live.volume else {
                    return false;
                };
                let (before, next) = (
                    self.live.cursor,
                    moved(self.live.cursor, view.volume.grid()),
                );
                self.set_cursor(next);
                self.live.cursor != before
            }
            Tab::Analysis => {
                let Some(shown) = self.analysis_shown() else {
                    return false;
                };
                let next = moved(self.analysis.cursor, shown.volume().grid());
                let changed = next != self.analysis.cursor;
                self.analysis.cursor = next;
                changed
            }
            _ => false,
        }
    }

    /// 실시간 측정에서 지금 보는 프레임을 저장할 수 있는가
    pub fn can_save_frame(&self) -> bool {
        self.is_live() && (self.live.volume.is_some() || self.trace.is_some())
    }

    /// 단면 그림을 다시 만든다. 볼륨, 커서, 표시 조건이 바뀌면 부른다.
    pub fn refresh_slices(&mut self) {
        let Some(view) = &self.live.volume else {
            return;
        };
        let [ix, iy, iz] = self.live.cursor;
        self.live.images = [
            Some(slice(&view.volume, Plane::Xz, iy, &self.display)),
            Some(slice(&view.volume, Plane::Xy, iz, &self.display)),
            Some(slice(&view.volume, Plane::Yz, ix, &self.display)),
        ];
        self.live.version += 1;
    }

    /// 커서가 가리키는 자리의 좌표
    pub fn cursor_position(&self) -> Option<Position> {
        let view = self.live.volume.as_ref()?;
        let [ix, iy, iz] = self.live.cursor;
        Some(view.volume.grid().position(ix, iy, iz))
    }

    /// 커서 자리의 볼륨 값[dB]. 볼륨의 최댓값이 0 dB이고 디지털 이득을 더한 값이다.
    pub fn cursor_amplitude_db(&self) -> Option<f32> {
        let view = self.live.volume.as_ref()?;
        let [ix, iy, iz] = self.live.cursor;
        let value = view.volume.at(ix, iy, iz);
        Some(amplitude_db(value, view.volume.max()) + self.display.digital_gain_db)
    }

    /// 커서가 있는 열의 두께 판독
    pub fn live_reading(&self) -> Option<Reading> {
        let view = self.live.volume.as_ref()?;
        let [ix, iy, _] = self.live.cursor;
        view.map.at(ix, iy).map(|c| c.reading)
    }

    /// 수집 조건을 장치의 범위 안으로 자르고 장치에 보낸다(UI-06).
    pub fn commit_acquisition(&mut self) {
        self.acquisition = self.limits.clamp(&self.acquisition);
        self.send(Command::SetAcquisition(self.acquisition));
    }

    /// 표시 조건을 바꿨다. 다시 계산하지 않고 그림만 다시 만든다.
    pub fn commit_display(&mut self) {
        self.display.digital_gain_db = self.display.digital_gain_db.clamp(-10.0, 60.0);
        self.display.range_db = self.display.range_db.clamp(10.0, 60.0);
        self.refresh_slices();
        self.refresh_map();
    }

    /// 실시간으로 받는 장치인가. 저장한 데이터에서는 수집 조건을 바꿀 수 없다.
    pub fn is_live(&self) -> bool {
        matches!(self.device, DeviceKind::Simulator(_) | DeviceKind::Tcp)
    }

    /// 포화한 표본이 있는가
    pub fn saturated(&self) -> bool {
        self.trace.as_ref().is_some_and(|t| t.saturated > 0)
    }

    /// 파형의 표본화 주파수
    pub fn sample_rate(&self) -> Option<Hertz> {
        self.trace.as_ref().map(|t| t.sample_rate)
    }
}

#[cfg(test)]
mod tests {
    use contomo_core::Hertz;

    use super::*;

    fn state() -> AppState {
        AppState::new(Settings::default(), FontSource::Missing)
    }

    fn summaries(n: usize) -> Vec<ScanSummary> {
        (0..n)
            .map(|i| ScanSummary {
                label: format!("스캔 {i}"),
                placement: None,
                note: format!("메모 {i}"),
            })
            .collect()
    }

    /// 표본 `at`번에 높이 `height`의 봉우리가 있는 파형
    fn trace(index: usize, peaks: &[(usize, f64)]) -> Arc<TraceView> {
        let mut envelope = vec![1.0; 4000];
        for &(at, height) in peaks {
            envelope[at - 1] = 0.6 * height;
            envelope[at] = height;
            envelope[at + 1] = 0.6 * height;
        }
        Arc::new(TraceView {
            index,
            sample_rate: Hertz::new(2.0e6),
            raw: vec![0; 4000],
            filtered: vec![0.0; 4000],
            envelope,
            saturated: 0,
        })
    }

    #[test]
    fn cal_01_out_of_range_velocity_is_refused_and_the_old_value_stays() {
        let mut s = state();
        s.velocity_input = 2758.0;
        s.zero_time_input_us = 29.2;
        assert!(s.commit_calibration());
        assert_eq!(s.calibration.velocity().value(), 2758.0);
        assert_eq!(s.outbox.len(), 1, "값이 바뀌면 다시 계산을 요청한다");
        assert!(matches!(
            s.outbox[0],
            Action::Engine(Command::SetCalibration(_))
        ));

        for bad in [999.0, 4001.0, f64::NAN] {
            s.velocity_input = bad;
            assert!(!s.commit_calibration(), "{bad}");
            assert_eq!(s.calibration.velocity().value(), 2758.0);
            assert_eq!(s.velocity_input, 2758.0, "편집 칸이 앞의 값으로 돌아간다");
        }
        assert_eq!(s.outbox.len(), 1, "받지 않은 값으로는 요청하지 않는다");
    }

    #[test]
    fn cal_02_two_thickness_needs_both_references() {
        let mut s = state();
        assert!(!s.request_two_thickness());
        s.references[0] = ReferenceSlot {
            scan: Some(12),
            thickness: Meters::from_mm(569.9),
        };
        assert!(!s.request_two_thickness());
        s.references[1] = ReferenceSlot {
            scan: Some(170),
            thickness: Meters::from_mm(210.3),
        };
        assert!(s.request_two_thickness());
        assert_eq!(
            s.outbox,
            [Action::Engine(Command::CalibrateTwoThickness([
                (12, Meters::from_mm(569.9)),
                (170, Meters::from_mm(210.3)),
            ]))]
        );
    }

    #[test]
    fn ui_02_gates_report_peak_times_and_their_difference() {
        let mut s = state();
        // 게이트 1은 0–100 µs, 게이트 2는 150–250 µs. 표본 100번은 50 µs, 400번은 200 µs다.
        s.apply(Event::Trace(trace(
            0,
            &[(100, 50.0), (400, 20.0), (1000, 90.0)],
        )));
        let first = s.gates[0].peak.unwrap();
        let second = s.gates[1].peak.unwrap();
        assert!((first.time.as_micros() - 50.0).abs() < 1e-9);
        assert!((second.time.as_micros() - 200.0).abs() < 1e-9);
        assert!((s.gate_difference().unwrap().as_micros() - 150.0).abs() < 1e-9);

        // 게이트를 옮기면 그 구간의 최댓값으로 바뀐다
        s.gates[1].start = Seconds::from_micros(450.0);
        s.refresh_gates();
        assert_eq!(s.gates[1].peak.unwrap().index, 1000);
        assert!((s.gate_difference().unwrap().as_micros() - 450.0).abs() < 1e-9);

        // 파형이 없으면 값도 없다
        let empty = state();
        assert_eq!(empty.gate_difference(), None);
    }

    #[test]
    fn ui_01_loading_data_switches_to_the_waveform_tab_and_resets_selection() {
        let mut s = state();
        s.tab = Tab::Settings;
        s.selected = 7;
        s.apply(Event::Loaded {
            source: PathBuf::from("줄.csv"),
            scans: summaries(3),
            half_spacing: Meters::ZERO,
        });
        assert_eq!(s.tab, Tab::Waveform);
        assert_eq!(s.selected, 0);
        assert_eq!(s.note, "메모 0");
        assert_eq!(s.scans.len(), 3);
    }

    #[test]
    fn dev_02_playback_events_move_the_selection_and_the_note_follows() {
        let mut s = state();
        s.apply(Event::Loaded {
            source: PathBuf::from("줄.csv"),
            scans: summaries(5),
            half_spacing: Meters::ZERO,
        });
        s.apply(Event::Playback {
            playing: true,
            position: 3,
            finished: false,
        });
        assert!(s.playing);
        assert_eq!(s.selected, 3);
        assert_eq!(s.note, "메모 3");
        assert_eq!(s.status, Status::Info(Key::StatusPlaying));

        s.apply(Event::Playback {
            playing: false,
            position: 4,
            finished: true,
        });
        assert_eq!(s.status, Status::Info(Key::StatusFinished));

        // 화면에서 고르면 재생을 멈추고 그 스캔을 보여 달라고 요청한다
        s.outbox.clear();
        s.select(1);
        assert_eq!(s.outbox, [Action::Engine(Command::Select(1))]);
        s.select(99);
        assert_eq!(s.outbox.len(), 1, "없는 스캔은 고르지 않는다");
    }

    #[test]
    fn ui_04_note_edits_are_kept_per_scan_and_sent_to_the_engine() {
        let mut s = state();
        s.apply(Event::Loaded {
            source: PathBuf::from("줄.csv"),
            scans: summaries(2),
            half_spacing: Meters::ZERO,
        });
        s.note = "덕트 위, 다시 잴 것".to_owned();
        s.commit_note();
        assert_eq!(
            s.outbox,
            [Action::Engine(Command::SetNote(
                0,
                "덕트 위, 다시 잴 것".to_owned()
            ))]
        );
        s.select(1);
        assert_eq!(s.note, "메모 1");
        s.select(0);
        assert_eq!(s.note, "덕트 위, 다시 잴 것");
    }

    #[test]
    fn ui_03_length_unit_formats_millimetres_and_inches() {
        let d = Meters::from_mm(254.0);
        assert_eq!(LengthUnit::Millimeter.format(d), "254.0 mm");
        assert_eq!(LengthUnit::Inch.format(d), "10.00 in");
        assert_eq!(Density::Field.target_height(), 44.0);
        assert_eq!(Density::Office.target_height(), 24.0);
    }

    #[test]
    fn prc_04_min_thickness_follows_dead_time_and_calibration() {
        let mut s = state();
        s.velocity_input = 2758.0;
        s.zero_time_input_us = 29.2;
        assert!(s.commit_calibration());
        assert!((s.min_thickness().as_mm() - 206.85).abs() < 0.01);
        assert!((s.search_start().as_micros() - 179.2).abs() < 1e-9);
    }
}
