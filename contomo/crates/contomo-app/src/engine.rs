//! 화면 뒤에서 도는 스레드(설계 문서 3.3절).
//!
//! 화면 스레드는 [`Command`]를 보내고 [`Event`]를 받기만 한다. 파일 읽기, 신호처리,
//! 재구성, 재생 시간 맞추기는 모두 여기서 한다.
//!
//! - 처리 스레드: 프로젝트나 실시간 측정을 쥐고 명령을 처리하며 파형, 두께, 볼륨을 계산한다.
//! - 장치 스레드: 파일 재생이나 시뮬레이터에서 프레임을 받아 처리 스레드로 넘긴다.
//!
//! 스레드 사이에는 채널로만 데이터를 넘긴다. 재구성은 처리 스레드가 따로 만든 GPU
//! 장치에서 하고 볼륨을 CPU 배열로 화면에 넘긴다(0단계 기록 5절).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use contomo_core::{
    AnalyticFrame, Annotation, AnnotationKind, Calibration, CalibrationRecord, Explain, Hertz,
    Message, Meters, ProbeGeometry, Project, ProjectInfo, RawFrame, ScanPlacement, Seconds,
    ThicknessReference, Volume, VolumeGrid,
};
use contomo_device::{
    AcqMode, AcquisitionLimits, AcquisitionParams, Device, DeviceError, DeviceInfo, Health,
    LinkDevice, LinkStats, ReplayDevice, SimDevice, SimProbe, SimScene,
};
use contomo_dsp::{
    DirectMute, ElementLevels, FrameParams, PreprocessParams, Preprocessor, ScanReading,
    SurfaceMute, SurfaceWaveParams, ThicknessMap, ThicknessParams, VolumeThicknessParams,
    calibrate_one_thickness, calibrate_surface_wave, calibrate_two_thickness, candidate,
    element_levels, find_echo, half_spacing_of, mute_direct, preprocess_frame, read_scans,
    read_single, reconstruct_cpu, thickness_map,
};
use contomo_recon::{DEFAULT_SLABS, GpuReconstructor};
use crossbeam_channel::{Receiver, Sender, TryRecvError, TrySendError, bounded, select, unbounded};

use crate::storage::{DiskState, Storage, StoreCommand};

mod mapping;

pub use contomo_recon::Compound;
pub use mapping::{MapSpec, MapView};

/// 처음 켰을 때의 재생 속도[프레임/초]
pub const DEFAULT_RATE_HZ: f64 = 10.0;
/// 재구성 영역의 가로와 세로(설계 문서 6.3절)
const GRID_WIDTH: Meters = Meters::new(0.400);
const GRID_HEIGHT: Meters = Meters::new(0.200);

/// 다시 계산할 때 쓰는 처리 조건(설계 문서 7.2절의 "다시 계산" 항목)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessingParams {
    /// 통과 대역의 중심
    pub center: Hertz,
    /// 필터 대역폭. 대역은 중심 ± 대역폭의 절반이다.
    pub bandwidth: Hertz,
    /// 탐촉자 한 쌍 데이터의 불감대
    pub dead_time: Seconds,
    /// 표면파 억제
    pub surface_mute: bool,
    /// 복셀 크기
    pub voxel: Meters,
    /// 음속을 표면 직접파에서 자동으로 구한다(어레이 장치만)
    pub auto_velocity: bool,
}

impl Default for ProcessingParams {
    fn default() -> Self {
        Self {
            center: Hertz::new(50.0e3),
            bandwidth: Hertz::new(50.0e3),
            dead_time: ThicknessParams::default().dead_time,
            surface_mute: true,
            voxel: Meters::new(0.005),
            auto_velocity: true,
        }
    }
}

impl ProcessingParams {
    fn band(&self) -> PreprocessParams {
        let half = self.bandwidth / 2.0;
        let low = (self.center - half).value().max(1.0e3);
        PreprocessParams {
            band_low: Hertz::new(low),
            band_high: self.center + half,
            order: 4,
            surface_mute: None,
        }
    }

    /// 탐촉자 한 쌍 파형의 전처리 조건. 표면파 억제는 영점 시간부터 불감대의 절반까지다.
    fn single_band(&self, calibration: &Calibration) -> PreprocessParams {
        PreprocessParams {
            surface_mute: self.surface_mute.then(|| SurfaceMute {
                end: calibration.zero_time() + self.dead_time / 2.0,
                taper: self.center.period(),
            }),
            ..self.band()
        }
    }

    /// 어레이 프레임의 직접파 억제 조건
    fn direct_mute(&self, calibration: &Calibration) -> Option<DirectMute> {
        // 억제하는 구간은 1.75주기다. 2.5주기로 두면 깊이 120 mm의 반사체가 7.5 mm 깊게
        // 보였다. 얕은 에코의 앞부분이 억제 창에 잘려 포락선의 봉우리가 뒤로 밀리기 때문이다
        // (`contomo-cli bench map --mute-tail-us 50`으로 다시 볼 수 있다).
        self.surface_mute.then(|| DirectMute {
            velocity: calibration.velocity(),
            zero_time: calibration.zero_time(),
            tail: self.center.period() * 1.75,
            taper: self.center.period(),
        })
    }

    fn thickness(&self) -> ThicknessParams {
        ThicknessParams {
            dead_time: self.dead_time,
            ..ThicknessParams::default()
        }
    }
}

/// 연결이 끊겼을 때 다시 연결해 보는 횟수(DEV-06)
pub const RECONNECT_ATTEMPTS: u32 = 3;

/// 엔진을 띄울 때 정하는 것
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineOptions {
    /// GPU 재구성을 시도할지. 끄면 처음부터 CPU로 재구성한다.
    pub allow_gpu: bool,
    /// 측정 중에 스캔을 풀어 쓰는 작업 폴더들을 두는 곳. 없으면 저장하지 못한다.
    pub work_root: Option<PathBuf>,
    /// 다시 연결하기 전에 기다리는 시간
    pub reconnect_wait: Duration,
    /// 시험용. 저장 공간이 이만큼 남은 것으로 본다.
    pub free_space: Option<u64>,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            allow_gpu: true,
            work_root: None,
            reconnect_wait: Duration::from_secs(1),
            free_space: None,
        }
    }
}

/// 작업 폴더들을 두는 기본 위치. 환경 변수 `CONTOMO_WORK_DIR`로 바꿀 수 있다.
pub fn default_work_root() -> PathBuf {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = var("CONTOMO_WORK_DIR") {
        return dir;
    }
    if let Some(dir) = var("LOCALAPPDATA") {
        return dir.join("ConTomo").join("work");
    }
    if let Some(dir) = var("XDG_STATE_HOME") {
        return dir.join("contomo").join("work");
    }
    if let Some(dir) = var("HOME") {
        return dir
            .join(".local")
            .join("state")
            .join("contomo")
            .join("work");
    }
    std::env::temp_dir().join("contomo-work")
}

/// 장치와의 연결에 생긴 일(DEV-06)
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// 연결이 끊겼다. 다시 연결하는 중이다.
    Lost(Message),
    /// 몇 번째 시도에 다시 연결됐다.
    Restored { attempt: u32 },
    /// 정한 횟수만큼 해 보았으나 연결하지 못했다.
    GaveUp(Message),
}

/// 사람이 한 조작을 동작 기록에 남긴다(NFR-13). 파일은 이름만, 프로젝트 정보와 메모는 글
/// 없이 적는다. 값을 끌어 바꾸는 명령(처리 조건, 고른 스캔 등)은 너무 잦아 남기지 않는다.
fn log_command(command: &Command) {
    use crate::activity::file_name;
    match command {
        Command::Open(path) => tracing::info!("열기: {}", file_name(path)),
        Command::Save(path) => tracing::info!("저장: {}", file_name(path)),
        Command::UseSimulator(probe) => tracing::info!("시뮬레이터: {probe:?}"),
        Command::Connect(address) => tracing::info!("장치 연결: {address}"),
        Command::SaveFrame => tracing::info!("프레임 저장"),
        Command::Record(on) => tracing::info!("모두 저장: {on}"),
        Command::Play => tracing::info!("측정 시작"),
        Command::Pause => tracing::info!("측정 정지"),
        Command::CalibrateTwoThickness(_) => tracing::info!("두 두께 교정"),
        Command::CalibrateOneThickness(..) => tracing::info!("한 두께 교정"),
        Command::AutoCalibrate => tracing::info!("자동 교정"),
        Command::DefineMap(_) => tracing::info!("맵 격자 정의"),
        Command::MapMeasure => tracing::info!("맵 칸 측정"),
        Command::AddAnnotation(_) => tracing::info!("주석 추가"),
        Command::DeleteAnnotation(_) => tracing::info!("주석 삭제"),
        Command::SetProjectInfo(_) => tracing::info!("프로젝트 정보 바꿈"),
        _ => {}
    }
}

/// 화면이 보내는 명령
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// 프로젝트 파일을 열거나 공개 데이터를 가져온다.
    Open(PathBuf),
    Save(PathBuf),
    /// 시뮬레이터를 장치로 쓴다.
    UseSimulator(SimProbe),
    /// `주소:포트`의 장치에 TCP로 연결한다(DEV-04).
    Connect(String),
    /// 지금 보는 프레임을 스캔으로 저장한다(UI-05).
    SaveFrame,
    /// 받는 프레임을 모두 저장할지
    Record(bool),
    Play,
    Pause,
    Restart,
    /// 스캔 하나를 골라 보여 준다. 재생은 멈춘다.
    Select(usize),
    SetRate(f64),
    /// 고른 스캔이 쓰는 교정을 고친다. 그 교정을 쓰는 스캔이 모두 다시 계산된다(CAL-04).
    SetCalibration(Calibration),
    /// 두 두께 교정. `(스캔 번호, 기준 두께)` 둘을 준다.
    CalibrateTwoThickness([(usize, Meters); 2]),
    /// 스캔 하나와 그 두께로 음속만 다시 구한다. 영점 시간은 그대로다(CAL-05).
    CalibrateOneThickness(usize, Meters),
    SetProcessing(ProcessingParams),
    /// 장치에 보내는 수집 조건
    SetAcquisition(AcquisitionParams),
    /// 시뮬레이터의 가상 시편을 바꾼다.
    SetScene(Box<SimScene>),
    SetNote(usize, String),
    /// 새 격자 스캔을 시작한다(UI-08).
    DefineMap(MapSpec),
    /// 잴 칸을 고른다.
    MapSelect {
        col: u32,
        row: u32,
    },
    /// 지금 칸을 잰다. 한 프레임을 받아 그 칸에 넣고 다음 칸으로 간다.
    MapMeasure,
    /// 칸을 지운다. 그 칸을 다시 잴 수 있다.
    MapDelete {
        col: u32,
        row: u32,
    },
    /// 겹치는 칸을 합치는 방법
    SetCompound(Compound),
    /// 맵을 다시 합성하는 일을 그만둔다.
    CancelRebuild,
    /// 고른 스캔의 음속과 영점 시간을 표면 직접파로 다시 구한다(CAL-03). 어레이 스캔에서만 된다.
    AutoCalibrate,
    /// 주석을 더한다(UI-09).
    AddAnnotation(Box<Annotation>),
    /// 주석의 종류와 메모를 고친다.
    UpdateAnnotation {
        index: usize,
        kind: AnnotationKind,
        note: String,
    },
    DeleteAnnotation(usize),
    /// 프로젝트 정보(이름, 구조물, 검사자, 비고)를 고친다. 보고서의 첫 쪽에 들어간다.
    SetProjectInfo(ProjectInfo),
    /// 전체 파형 모아 보기(UI-12)의 송신 소자. `None`이면 모아 보기를 끈다.
    SetGather(Option<u16>),
}

/// 스캔 목록에 보여 줄 정보
#[derive(Clone, Debug, PartialEq)]
pub struct ScanSummary {
    pub label: String,
    pub placement: Option<ScanPlacement>,
    pub note: String,
}

/// 화면에 그릴 파형 하나
#[derive(Clone, Debug, PartialEq)]
pub struct TraceView {
    pub index: usize,
    pub sample_rate: Hertz,
    pub raw: Vec<i16>,
    /// 대역통과한 파형
    pub filtered: Vec<f64>,
    pub envelope: Vec<f64>,
    /// 포화한 표본의 수
    pub saturated: usize,
}

/// 재구성한 곳
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    /// GPU와 백엔드의 이름
    Gpu(String),
    /// GPU를 쓸 수 없어 CPU로 격자를 줄여 계산한다(PRC-06)
    Cpu,
}

/// 재구성한 볼륨과 그에서 구한 값
#[derive(Clone, Debug, PartialEq)]
pub struct VolumeView {
    /// 프레임 번호
    pub seq: u64,
    pub volume: Volume,
    pub map: ThicknessMap,
    /// 재구성에 쓴 교정
    pub calibration: Calibration,
    pub on_gpu: bool,
    pub preprocess_ms: f32,
    pub recon_ms: f32,
}

/// 처리 스레드가 화면에 알리는 일
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Loaded {
        source: PathBuf,
        scans: Vec<ScanSummary>,
        /// 탐촉자 간격의 절반
        half_spacing: Meters,
    },
    /// 시뮬레이터를 장치로 쓰기 시작했다.
    Simulating {
        probe: SimProbe,
        model: String,
        n_pairs: u32,
        limits: AcquisitionLimits,
        acquisition: AcquisitionParams,
    },
    /// 모든 스캔의 판독. 교정이나 처리 조건이 바뀔 때마다 다시 온다.
    Readings(Vec<ScanReading>),
    Trace(Arc<TraceView>),
    Volume(Arc<VolumeView>),
    /// 고른 스캔(실시간이면 지금의 측정)이 쓰는 교정 기록
    Calibrated(CalibrationRecord),
    /// 자동 교정이 값을 내지 못해 앞의 값을 그대로 쓴다. `None`이면 경고가 풀렸다.
    CalibrationWarning(Option<Message>),
    Backend(Backend),
    Playback {
        playing: bool,
        position: usize,
        /// 끝까지 재생해서 멈췄다
        finished: bool,
    },
    /// TCP 장치에 연결했다.
    Connected {
        address: String,
        model: String,
        n_pairs: u32,
        limits: AcquisitionLimits,
        acquisition: AcquisitionParams,
    },
    Link(LinkState),
    LinkStats(LinkStats),
    /// 작업 폴더에 저장한 스캔의 수
    Stored {
        scans: usize,
    },
    /// 받는 프레임을 모두 저장하는 중인지
    Recording(bool),
    Disk(DiskState),
    /// 저장하지 않고 남은 측정을 프로젝트 파일로 옮겨 두었다(DAT-03).
    Recovered {
        path: PathBuf,
        scans: usize,
        /// 쓰다 만 스캔의 수. 버렸다.
        incomplete: usize,
    },
    /// 프로젝트의 주석 전체. 바뀔 때마다 다시 온다.
    Annotations(Vec<Annotation>),
    /// 프로젝트 정보와 교정 기록. 열거나 교정을 고치거나 정보를 고칠 때 온다.
    Details(Arc<ProjectDetails>),
    /// 소자별 신호 수준(DEV-07)
    Elements(Arc<ElementStatus>),
    /// 전체 파형 모아 보기(UI-12). 모아 보기를 켰을 때 프레임마다 온다.
    Gather(Arc<contomo_dsp::Gather>),
    /// 장치의 배터리와 온도
    Health(Health),
    /// 맵의 상태가 바뀌었다.
    Map(Arc<MapView>),
    /// 맵을 다시 합성하는 중이면 `(넣은 칸, 전체 칸)`, 끝났으면 `None`
    MapProgress(Option<(usize, usize)>),
    Saved(PathBuf),
    Failed(Message),
}

/// 보고서에 넣을 프로젝트의 정보
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectDetails {
    pub info: ProjectInfo,
    /// 교정 기록. 실시간 측정이면 지금 쓰는 교정 하나다.
    pub calibrations: Vec<CalibrationRecord>,
    /// 스캔마다 이름과 그 스캔이 쓰는 교정의 번호(0부터)
    pub scans: Vec<(String, Option<usize>)>,
    /// 실시간 측정이면 장치의 모델과 펌웨어 버전. 저장한 파일에는 이 정보가 없다.
    pub device: Option<String>,
}

/// 소자의 자리와 신호 수준. 배열 그림을 그리는 데 쓴다.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementStatus {
    /// 소자의 X, Y 좌표. 순서는 배열 기하의 소자 순서다.
    pub positions: Vec<(Meters, Meters)>,
    pub levels: ElementLevels,
}

/// 화면이 쥐는 채널의 끝
pub struct EngineHandle {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
}

/// 처리 스레드와 장치 스레드를 띄운다. `wake`는 화면을 깨우는 함수다.
pub fn spawn(wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<EngineHandle> {
    spawn_with(EngineOptions::default(), wake)
}

pub fn spawn_with(
    options: EngineOptions,
    wake: impl Fn() + Send + Sync + 'static,
) -> std::io::Result<EngineHandle> {
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
    let (command_tx, command_rx) = unbounded();
    let (event_tx, event_rx) = unbounded();
    let (device_tx, device_rx) = unbounded();
    // 용량 2: 처리가 밀리면 가장 오래된 프레임을 버린다
    let (frame_tx, frame_rx) = bounded(2);
    // 연결 상태는 버리면 안 되므로 프레임과 다른 길로 보낸다
    let (note_tx, note_rx) = unbounded();
    // 저장할 프레임은 하나도 버리지 않는다
    let (store_tx, store_rx) = unbounded();
    let recording = Arc::new(AtomicBool::new(false));

    let mut storage = Storage::new(
        options.work_root.clone(),
        options.free_space,
        event_tx.clone(),
        Arc::clone(&wake),
        Arc::clone(&recording),
    );
    std::thread::Builder::new()
        .name("contomo-storage".to_owned())
        .spawn(move || storage.run(&store_rx))?;
    let link = DeviceLink {
        frames: frame_tx,
        oldest: frame_rx.clone(),
        notes: note_tx,
        store: store_tx.clone(),
        recording: Arc::clone(&recording),
        reconnect_wait: options.reconnect_wait,
    };
    std::thread::Builder::new()
        .name("contomo-device".to_owned())
        .spawn(move || device_thread(&device_rx, &link))?;
    std::thread::Builder::new()
        .name("contomo-processing".to_owned())
        .spawn(move || {
            let mut engine =
                Processing::new(options, event_tx, device_tx, store_tx, recording, wake);
            engine.run(&command_rx, &frame_rx, &note_rx);
        })?;
    Ok(EngineHandle {
        commands: command_tx,
        events: event_rx,
    })
}

/// 장치 스레드가 쥐는 데이터 원천
enum Source {
    Replay(ReplayDevice),
    Sim(SimDevice),
    Link(LinkDevice),
}

impl Source {
    fn device(&mut self) -> &mut dyn Device {
        match self {
            Self::Replay(d) => d,
            Self::Sim(d) => d,
            Self::Link(d) => d,
        }
    }

    /// 지금 재는 것인가. 저장한 데이터의 재생은 아니다.
    fn is_live(&self) -> bool {
        !matches!(self, Self::Replay(_))
    }
}

/// 처리 스레드가 장치 스레드에 보내는 명령
enum DeviceCommand {
    Load(Box<Source>),
    Play,
    Pause,
    Seek(usize),
    SetRate(f64),
    Configure(AcquisitionParams),
    SetScene(Box<SimScene>),
    /// 시뮬레이터의 탐촉자를 시편 위의 이 자리로 옮긴다.
    Place(Option<ScanPlacement>),
    /// 한 프레임만 잰다. 결과는 [`DeviceNote::Shot`]으로 온다.
    Shot,
}

/// 장치 스레드가 처리 스레드에 보내는 것
/// 장치 스레드가 내보내는 길
struct DeviceLink {
    frames: Sender<DeviceMessage>,
    /// `frames`의 받는 쪽. 가득 차면 가장 오래된 것을 여기서 꺼내 버린다.
    oldest: Receiver<DeviceMessage>,
    notes: Sender<DeviceNote>,
    store: Sender<StoreCommand>,
    /// 받는 프레임을 모두 저장하는 중인지
    recording: Arc<AtomicBool>,
    reconnect_wait: Duration,
}

/// 버리면 안 되는 알림
enum DeviceNote {
    Link(LinkState),
    Stats(LinkStats),
    Health(Health),
    /// 한 프레임 측정의 결과
    Shot(Arc<RawFrame>),
    ShotFailed(Message),
}

/// 장치의 배터리와 온도를 묻는 간격
const HEALTH_INTERVAL: Duration = Duration::from_secs(2);

/// 한 프레임을 받는 데 기다리는 시간
const SHOT_TIMEOUT: Duration = Duration::from_secs(5);

/// 한 프레임만 재서 돌려준다. 연결이 끊겨 있으면 다시 연결해 본다.
fn take_shot(src: &mut Source, reconnect_wait: Duration) -> Result<RawFrame, DeviceError> {
    if !src.is_live() {
        return Err(DeviceError::Unsupported("한 프레임 측정"));
    }
    let mut started = src.device().start(AcqMode::Single);
    if matches!(started, Err(DeviceError::Disconnected(_)))
        && let Source::Link(tcp) = src
    {
        started = tcp
            .recover(RECONNECT_ATTEMPTS, reconnect_wait)
            .and_then(|_| tcp.start(AcqMode::Single));
    }
    started?;
    let deadline = Instant::now() + SHOT_TIMEOUT;
    loop {
        match src.device().next_frame(Duration::from_millis(100)) {
            Err(DeviceError::Timeout) if Instant::now() < deadline => {}
            other => return other,
        }
    }
}

enum DeviceMessage {
    Frame(Arc<RawFrame>),
    /// 끝까지 재생했다
    Finished,
    Failed(Message),
}

fn device_thread(commands: &Receiver<DeviceCommand>, link: &DeviceLink) {
    let (frames, oldest) = (&link.frames, &link.oldest);
    let mut source: Option<Box<Source>> = None;
    let mut playing = false;
    let mut stats = LinkStats::default();
    // 배터리와 온도는 가끔만 묻는다
    let mut health_asked: Option<Instant> = None;
    // 처리가 밀려 채널이 차 있으면 가장 오래된 것을 버리고 넣는다
    let send = |message: DeviceMessage| -> bool {
        match frames.try_send(message) {
            Ok(()) => true,
            Err(TrySendError::Disconnected(_)) => false,
            Err(TrySendError::Full(message)) => {
                let _ = oldest.try_recv();
                !matches!(frames.try_send(message), Err(TrySendError::Disconnected(_)))
            }
        }
    };

    loop {
        // 재생 중이 아니면 명령을 기다리고, 재생 중이면 밀린 명령만 처리한다
        let next = if playing {
            match commands.try_recv() {
                Ok(command) => Some(command),
                Err(TryRecvError::Empty) => None,
                // 처리 스레드가 끝났다. 측정 중이어도 여기서 끝낸다.
                Err(TryRecvError::Disconnected) => return,
            }
        } else {
            match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => return,
            }
        };
        if let Some(command) = next {
            let result = match (command, source.as_deref_mut()) {
                (DeviceCommand::Load(loaded), _) => {
                    source = Some(loaded);
                    playing = false;
                    Ok(())
                }
                (DeviceCommand::Play, Some(src)) => {
                    if let Source::Replay(replay) = src
                        && replay.position() >= replay.len()
                    {
                        replay.rewind();
                    }
                    let mut started = src.device().start(AcqMode::Continuous);
                    // 멈춰 있는 동안 끊겼으면 다시 연결하고 시작한다
                    if matches!(started, Err(DeviceError::Disconnected(_)))
                        && let Source::Link(tcp) = src
                    {
                        started = tcp
                            .recover(RECONNECT_ATTEMPTS, link.reconnect_wait)
                            .and_then(|_| tcp.start(AcqMode::Continuous));
                    }
                    playing = started.is_ok();
                    started
                }
                (DeviceCommand::Pause, src) => {
                    playing = false;
                    // 장치가 계속 보내지 않게 한다. 끊겨 있으면 다음에 시작할 때 다시 연결한다.
                    if let Some(Source::Link(tcp)) = src {
                        let _ = tcp.stop();
                    }
                    Ok(())
                }
                (DeviceCommand::Seek(position), Some(Source::Replay(replay))) => {
                    replay.seek(position);
                    Ok(())
                }
                (DeviceCommand::SetRate(rate), Some(Source::Replay(replay))) => {
                    replay.set_rate(rate)
                }
                (DeviceCommand::SetRate(rate), Some(Source::Sim(sim))) => sim.set_rate(rate),
                (DeviceCommand::Configure(params), Some(src)) => src.device().configure(&params),
                (DeviceCommand::SetScene(scene), Some(Source::Sim(sim))) => {
                    *sim.scene_mut() = *scene;
                    Ok(())
                }
                (DeviceCommand::Place(placement), Some(Source::Sim(sim))) => {
                    sim.set_placement(placement);
                    Ok(())
                }
                (DeviceCommand::Shot, src) => {
                    playing = false;
                    let note = match src.map(|src| take_shot(src, link.reconnect_wait)) {
                        Some(Ok(frame)) => DeviceNote::Shot(Arc::new(frame)),
                        Some(Err(e)) => DeviceNote::ShotFailed(Message::of(&e)),
                        None => DeviceNote::ShotFailed(Message::of(&DeviceError::NotStarted)),
                    };
                    if link.notes.send(note).is_err() {
                        return;
                    }
                    Ok(())
                }
                _ => Ok(()),
            };
            if let Err(e) = result
                && !send(DeviceMessage::Failed(Message::of(&e)))
            {
                return;
            }
            continue;
        }

        let Some(src) = source.as_deref_mut() else {
            playing = false;
            continue;
        };
        let message = match src.device().next_frame(Duration::from_millis(20)) {
            Ok(frame) => {
                let frame = Arc::new(frame);
                // 저장 스레드에는 하나도 빠뜨리지 않고 보낸다
                if src.is_live()
                    && link.recording.load(Ordering::SeqCst)
                    && link
                        .store
                        .send(StoreCommand::Frame(Arc::clone(&frame)))
                        .is_err()
                {
                    return;
                }
                if src.is_live() && health_asked.is_none_or(|at| at.elapsed() >= HEALTH_INTERVAL) {
                    health_asked = Some(Instant::now());
                    if let Ok(health) = src.device().health()
                        && link.notes.send(DeviceNote::Health(health)).is_err()
                    {
                        return;
                    }
                }
                if let Source::Link(tcp) = src
                    && tcp.stats() != stats
                {
                    stats = tcp.stats();
                    if link.notes.send(DeviceNote::Stats(stats)).is_err() {
                        return;
                    }
                }
                DeviceMessage::Frame(frame)
            }
            Err(DeviceError::Timeout) => continue,
            // 연결이 끊기면 세 번까지 다시 연결한다(DEV-06). 그때까지 받은 프레임은 이미
            // 저장 스레드로 갔다.
            Err(DeviceError::Disconnected(reason)) if matches!(src, Source::Link(_)) => {
                let Source::Link(tcp) = src else {
                    continue;
                };
                let lost = DeviceNote::Link(LinkState::Lost(reason));
                let after = match tcp.recover(RECONNECT_ATTEMPTS, link.reconnect_wait) {
                    Ok(attempt) => LinkState::Restored { attempt },
                    Err(e) => {
                        playing = false;
                        LinkState::GaveUp(Message::of(&e))
                    }
                };
                stats = tcp.stats();
                let sent = [lost, DeviceNote::Link(after), DeviceNote::Stats(stats)]
                    .into_iter()
                    .all(|note| link.notes.send(note).is_ok());
                if !sent {
                    return;
                }
                continue;
            }
            Err(DeviceError::EndOfData) => {
                playing = false;
                DeviceMessage::Finished
            }
            Err(e) => {
                playing = false;
                DeviceMessage::Failed(Message::of(&e))
            }
        };
        if !send(message) {
            return;
        }
    }
}

/// 실시간 측정(시뮬레이터)의 상태
struct Live {
    geometry: ProbeGeometry,
    /// 마지막으로 받은 프레임. 조건이 바뀌면 이것을 다시 처리한다(PRC-07).
    raw: Option<Arc<RawFrame>>,
    record: CalibrationRecord,
    /// 자동 교정 경고가 떠 있는가
    warned: bool,
}

/// GPU 재구성기의 상태
enum Gpu {
    Untried,
    Ready(Box<GpuReconstructor>),
    Unavailable,
}

struct Processing {
    options: EngineOptions,
    events: Sender<Event>,
    device: Sender<DeviceCommand>,
    store: Sender<StoreCommand>,
    /// 받는 프레임을 모두 저장하는 중인지. 장치 스레드가 본다.
    recording: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
    project: Option<Project>,
    live: Option<Live>,
    /// 격자 스캔과 합성 볼륨
    map: Option<mapping::MapSession>,
    /// 실시간 측정의 프로젝트 정보. 프로젝트로 저장할 때 쓴다.
    live_info: ProjectInfo,
    /// 실시간 측정의 장치 모델과 펌웨어 버전
    live_device: String,
    /// 전체 파형 모아 보기의 송신 소자
    gather: Option<u16>,
    params: ProcessingParams,
    acquisition: AcquisitionParams,
    selected: usize,
    playing: bool,
    rate_hz: f64,
    gpu: Gpu,
    /// 화면이 사라져 더 보낼 곳이 없다
    closed: bool,
}

fn now_unix_s() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// 연달아 온 설정 명령에서 종류마다 마지막 것만 남긴다(PRC-07).
fn coalesce(commands: Vec<Command>) -> Vec<Command> {
    let kind = |c: &Command| match c {
        Command::SetCalibration(_) => 1,
        Command::SetProcessing(_) => 2,
        Command::SetAcquisition(_) => 3,
        Command::SetRate(_) => 4,
        _ => 0,
    };
    let keep: Vec<bool> = (0..commands.len())
        .map(|i| {
            let k = kind(&commands[i]);
            k == 0 || !commands[i + 1..].iter().any(|later| kind(later) == k)
        })
        .collect();
    commands
        .into_iter()
        .zip(keep)
        .filter_map(|(command, keep)| keep.then_some(command))
        .collect()
}

impl Processing {
    fn new(
        options: EngineOptions,
        events: Sender<Event>,
        device: Sender<DeviceCommand>,
        store: Sender<StoreCommand>,
        recording: Arc<AtomicBool>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            options,
            events,
            device,
            store,
            recording,
            wake,
            project: None,
            live: None,
            map: None,
            live_info: ProjectInfo::default(),
            live_device: String::new(),
            gather: None,
            params: ProcessingParams::default(),
            acquisition: AcquisitionParams::default(),
            selected: 0,
            playing: false,
            rate_hz: DEFAULT_RATE_HZ,
            gpu: Gpu::Untried,
            closed: false,
        }
    }

    fn emit(&mut self, event: Event) {
        if self.events.send(event).is_err() {
            self.closed = true;
        }
        (self.wake)();
    }

    fn fail(&mut self, reason: impl Explain) {
        let reason = Message::of(&reason);
        tracing::warn!("실패: {}", crate::activity::scrub(&reason.ko));
        self.emit(Event::Failed(reason));
    }

    fn run(
        &mut self,
        commands: &Receiver<Command>,
        frames: &Receiver<DeviceMessage>,
        notes: &Receiver<DeviceNote>,
    ) {
        while !self.closed {
            // 맵을 다시 합성하는 중이면 칸 하나를 넣고, 그사이에 온 명령과 알림을 먼저 본다.
            // 맵을 고치는 명령이 오면 처음부터 다시 하게 된다.
            if self.rebuilding() {
                self.rebuild_step();
                let batch: Vec<Command> = commands.try_iter().collect();
                for command in coalesce(batch) {
                    self.handle(command);
                }
                let pending: Vec<DeviceNote> = notes.try_iter().collect();
                for note in pending {
                    self.on_note(note);
                }
                while let Ok(message) = frames.try_recv() {
                    self.on_device(message);
                }
                continue;
            }
            select! {
                recv(commands) -> command => match command {
                    Ok(first) => {
                        // 값을 끌어 바꾸면 명령이 연달아 온다. 밀린 것을 모아 종류마다
                        // 마지막 것만 한다.
                        let mut batch = vec![first];
                        batch.extend(commands.try_iter());
                        for command in coalesce(batch) {
                            self.handle(command);
                        }
                    }
                    Err(_) => return,
                },
                recv(frames) -> message => match message {
                    Ok(message) => self.on_device(message),
                    Err(_) => return,
                },
                recv(notes) -> note => match note {
                    Ok(note) => self.on_note(note),
                    Err(_) => return,
                },
            }
        }
    }

    fn on_note(&mut self, note: DeviceNote) {
        match note {
            DeviceNote::Stats(stats) => self.emit(Event::LinkStats(stats)),
            DeviceNote::Health(health) => self.emit(Event::Health(health)),
            DeviceNote::Link(state) => {
                tracing::info!("장치 연결: {state:?}");
                let gave_up = matches!(state, LinkState::GaveUp(_));
                self.emit(Event::Link(state));
                if gave_up {
                    // 장치 스레드는 이미 멈췄다
                    self.playing = false;
                    self.emit_playback(false);
                }
            }
            DeviceNote::Shot(frame) => self.on_shot(frame),
            DeviceNote::ShotFailed(reason) => self.shot_failed(reason),
        }
    }

    fn handle(&mut self, command: Command) {
        let has_data = self.project.is_some() || self.live.is_some();
        let needs_data = matches!(
            command,
            Command::Play | Command::Pause | Command::Restart | Command::Select(_)
        );
        if needs_data && !has_data {
            return;
        }
        log_command(&command);
        match command {
            Command::Open(path) => self.open(&path),
            Command::Save(path) => self.save(&path),
            Command::UseSimulator(probe) => self.use_simulator(probe),
            Command::Connect(address) => self.connect(&address),
            Command::SaveFrame => self.save_frame(),
            Command::Record(on) => self.record(on),
            Command::Play => {
                self.playing = true;
                self.tell_device(DeviceCommand::Play);
                self.emit_playback(false);
            }
            Command::Pause => self.pause(),
            Command::Restart => {
                if self.project.is_some() {
                    self.tell_device(DeviceCommand::Seek(0));
                    self.selected = 0;
                    self.show_selected();
                    self.emit_calibrated();
                }
                self.emit_playback(false);
            }
            Command::Select(index) => {
                if self.project.is_none() {
                    return;
                }
                self.pause();
                let last = self.scan_count().saturating_sub(1);
                self.selected = index.min(last);
                self.tell_device(DeviceCommand::Seek(self.selected));
                self.show_selected();
                self.emit_calibrated();
                self.emit_playback(false);
            }
            Command::SetRate(rate) => {
                self.rate_hz = rate;
                self.tell_device(DeviceCommand::SetRate(rate));
            }
            Command::SetCalibration(calibration) => {
                self.set_calibration(calibration);
                // 연 프로젝트의 맵은 스캔이 가리키는 교정으로 합성한다
                self.start_rebuild();
            }
            Command::CalibrateTwoThickness(references) => self.calibrate(references),
            Command::CalibrateOneThickness(index, thickness) => {
                self.calibrate_one(index, thickness)
            }
            Command::SetProcessing(params) => {
                self.params = params;
                self.recompute();
                self.show_selected();
                self.reprocess_live();
                self.start_rebuild();
            }
            Command::DefineMap(spec) => self.define_map(spec),
            Command::MapSelect { col, row } => self.map_select(col, row),
            Command::MapMeasure => self.map_measure(),
            Command::MapDelete { col, row } => self.map_delete(col, row),
            Command::SetCompound(compound) => self.set_compound(compound),
            Command::CancelRebuild => self.cancel_rebuild(),
            Command::AutoCalibrate => self.auto_calibrate(),
            Command::AddAnnotation(note) => self.edit_annotations(|notes| notes.push(*note)),
            Command::UpdateAnnotation { index, kind, note } => self.edit_annotations(|notes| {
                if let Some(found) = notes.get_mut(index) {
                    found.kind = kind;
                    found.note = note;
                }
            }),
            Command::DeleteAnnotation(index) => self.edit_annotations(|notes| {
                if index < notes.len() {
                    notes.remove(index);
                }
            }),
            Command::SetGather(tx) => {
                self.gather = tx;
                self.emit_current_gather();
            }
            Command::SetProjectInfo(info) => {
                match &mut self.project {
                    Some(project) => project.info = info,
                    None => self.live_info = info,
                }
                self.emit_details();
            }
            Command::SetAcquisition(params) => {
                self.acquisition = params;
                self.tell_device(DeviceCommand::Configure(params));
            }
            Command::SetScene(scene) => self.tell_device(DeviceCommand::SetScene(scene)),
            Command::SetNote(index, note) => {
                if let Some(scan) = self.project.as_mut().and_then(|p| p.scans.get_mut(index)) {
                    scan.note = note;
                }
            }
        }
    }

    fn scan_count(&self) -> usize {
        self.project.as_ref().map_or(0, |p| p.scans.len())
    }

    fn tell_device(&mut self, command: DeviceCommand) {
        if self.device.send(command).is_err() {
            self.closed = true;
        }
    }

    fn tell_store(&mut self, command: StoreCommand) {
        if self.store.send(command).is_err() {
            self.closed = true;
        }
    }

    fn pause(&mut self) {
        if self.playing {
            self.playing = false;
            self.tell_device(DeviceCommand::Pause);
            self.emit_playback(false);
        }
    }

    fn emit_playback(&mut self, finished: bool) {
        self.emit(Event::Playback {
            playing: self.playing,
            position: self.selected,
            finished,
        });
    }

    /// 고른 스캔이 가리키는 교정 기록의 번호
    fn record_index(&self) -> Option<usize> {
        let project = self.project.as_ref()?;
        project.scans.get(self.selected)?.calibration
    }

    /// 지금 쓰는 교정 기록. 실시간이면 측정의 것, 프로젝트면 고른 스캔의 것이다.
    fn current_record(&self) -> Option<CalibrationRecord> {
        if let Some(live) = &self.live {
            return Some(live.record);
        }
        let project = self.project.as_ref()?;
        project.calibrations.get(self.record_index()?).copied()
    }

    fn current_calibration(&self) -> Calibration {
        self.current_record()
            .map_or_else(Calibration::nominal, |r| r.calibration)
    }

    fn emit_calibrated(&mut self) {
        if let Some(record) = self.current_record() {
            // 연속 저장하는 프레임에 붙일 교정을 저장 스레드도 알아야 한다
            if self.live.is_some() {
                self.tell_store(StoreCommand::Calibration(record));
            }
            self.emit(Event::Calibrated(record));
        }
    }

    fn open(&mut self, path: &Path) {
        let mut project = match load(path) {
            Ok(project) => project,
            Err(reason) => return self.fail(reason),
        };
        let Some(first) = project.scans.first() else {
            return self.fail(Message::prefixed(
                path.display(),
                &Message::new("스캔이 없다", "the file has no scans"),
            ));
        };
        let frames = project.scans.iter().map(|s| s.frame.clone()).collect();
        let device = match ReplayDevice::new(frames, first.geometry.clone(), self.rate_hz) {
            Ok(device) => device,
            Err(reason) => return self.fail(reason),
        };
        self.params.center = first.geometry.nominal_freq();
        let half_spacing = half_spacing_of(first);

        // 교정을 가리키지 않는 스캔은 임시 교정 하나를 같이 쓰게 한다. 그래야 교정을 고쳤을 때
        // 어느 스캔이 다시 계산되는지가 분명하다(CAL-04).
        if project.scans.iter().any(|s| s.calibration.is_none()) {
            project
                .calibrations
                .push(CalibrationRecord::bare(Calibration::nominal()));
            let shared = project.calibrations.len() - 1;
            for scan in &mut project.scans {
                scan.calibration.get_or_insert(shared);
            }
        }
        let scans: Vec<ScanSummary> = project
            .scans
            .iter()
            .map(|s| ScanSummary {
                label: s.label.clone(),
                placement: s.placement,
                note: s.note.clone(),
            })
            .collect();
        self.project = Some(project);
        self.live = None;
        self.map = None;
        self.selected = 0;
        self.playing = false;
        self.stop_recording();
        self.tell_device(DeviceCommand::Load(Box::new(Source::Replay(device))));
        tracing::info!("열었다: 스캔 {}개", scans.len());
        self.emit(Event::Loaded {
            source: path.to_owned(),
            scans,
            half_spacing,
        });
        self.emit_calibrated();
        self.recompute();
        self.show_selected();
        self.emit_playback(false);
        let notes = self
            .project
            .as_ref()
            .map(|p| p.annotations.clone())
            .unwrap_or_default();
        self.emit(Event::Annotations(notes));
        self.emit_details();
        self.open_maps();
    }

    fn use_simulator(&mut self, probe: SimProbe) {
        let mut device = SimDevice::new(probe, SimScene::default());
        if let Err(reason) = device.set_rate(self.rate_hz) {
            return self.fail(reason);
        }
        let info = device.info().clone();
        self.acquisition = info.limits.clamp(&self.acquisition);
        if let Err(reason) = device.configure(&self.acquisition) {
            return self.fail(reason);
        }
        self.begin_live(&info);
        self.tell_device(DeviceCommand::Load(Box::new(Source::Sim(device))));
        self.emit(Event::Simulating {
            probe,
            model: info.model,
            n_pairs: info.geometry.pair_count() as u32,
            limits: info.limits,
            acquisition: self.acquisition,
        });
        self.emit_details();
        self.emit_calibrated();
        self.emit_playback(false);
    }

    /// 실시간 측정을 새 장치로 시작할 준비를 한다.
    fn begin_live(&mut self, info: &DeviceInfo) {
        self.params.center = info.geometry.nominal_freq();
        self.project = None;
        self.live = Some(Live {
            geometry: info.geometry.clone(),
            raw: None,
            record: CalibrationRecord::bare(Calibration::nominal()),
            warned: false,
        });
        self.map = None;
        self.selected = 0;
        self.playing = false;
        self.stop_recording();
        self.tell_store(StoreCommand::Begin {
            geometry: Box::new(info.geometry.clone()),
            name: info.model.clone(),
        });
        // 장치를 알리는 일(Simulating, Connected) 뒤에 프로젝트 정보를 알린다
        self.live_device = format!("{} · {}", info.model, info.firmware);
    }

    fn stop_recording(&mut self) {
        if self.recording.swap(false, Ordering::SeqCst) {
            self.emit(Event::Recording(false));
        }
    }

    /// TCP 장치(DEV-04)나 직렬 장치(DEV-05)에 연결한다. `COM3`, `/dev/ttyACM0`처럼 적으면
    /// 직렬이다. 응답이 없으면 몇 초 기다린 뒤 실패한다.
    fn connect(&mut self, address: &str) {
        let mut device = match LinkDevice::connect(address) {
            Ok(device) => device,
            Err(reason) => return self.fail(Message::prefixed(address, &Message::of(&reason))),
        };
        let address = &device.address();
        let info = device.info().clone();
        self.acquisition = info.limits.clamp(&self.acquisition);
        if let Err(reason) = device.configure(&self.acquisition) {
            return self.fail(reason);
        }
        self.begin_live(&info);
        self.tell_device(DeviceCommand::Load(Box::new(Source::Link(device))));
        tracing::info!(
            "연결했다: {} · 쌍 {}",
            info.model,
            info.geometry.pair_count()
        );
        self.emit(Event::Connected {
            address: address.to_owned(),
            model: info.model,
            n_pairs: info.geometry.pair_count() as u32,
            limits: info.limits,
            acquisition: self.acquisition,
        });
        self.emit_details();
        self.emit_calibrated();
        self.emit_playback(false);
    }

    /// 지금 보는 프레임을 그때의 교정과 함께 스캔으로 저장한다(UI-05).
    fn save_frame(&mut self) {
        let Some(live) = &self.live else {
            return self.fail(Message::new(
                "실시간 측정에서만 프레임을 저장한다",
                "Frames are saved only during live measurement",
            ));
        };
        let Some(frame) = live.raw.clone() else {
            return self.fail(Message::new(
                "저장할 프레임이 아직 없다. 측정을 시작한 뒤 저장한다",
                "There is no frame to save yet. Start measuring, then save",
            ));
        };
        let record = live.record;
        self.tell_store(StoreCommand::Scan { frame, record });
    }

    /// 받는 프레임을 모두 저장하기 시작하거나 그만둔다.
    fn record(&mut self, on: bool) {
        let Some(record) = self.live.as_ref().map(|live| live.record) else {
            return self.fail(Message::new(
                "실시간 측정에서만 프레임을 저장한다",
                "Frames are saved only during live measurement",
            ));
        };
        self.tell_store(StoreCommand::Calibration(record));
        if self.recording.swap(on, Ordering::SeqCst) != on {
            self.emit(Event::Recording(on));
        }
    }

    fn save(&mut self, path: &Path) {
        if self.live.is_some() {
            // 측정 중에 저장한 스캔은 저장 스레드가 작업 폴더에서 묶는다
            self.tell_store(StoreCommand::Pack {
                path: path.to_owned(),
                info: self.live_info.clone(),
            });
            return self.redefine_map_for_store();
        }
        let Some(project) = &self.project else {
            return self.fail(Message::new(
                "저장할 프로젝트가 없다",
                "There is no project to save",
            ));
        };
        match contomo_io::save_project(path, project) {
            Ok(()) => {
                tracing::info!("저장했다");
                self.emit(Event::Saved(path.to_owned()))
            }
            Err(reason) => self.fail(reason),
        }
    }

    /// 지금 쓰는 교정을 고친다(CAL-01, CAL-04). 구한 자리와 시각을 함께 남긴다.
    fn set_calibration(&mut self, calibration: Calibration) {
        let now = now_unix_s();
        if let Some(live) = &mut self.live {
            live.record = CalibrationRecord {
                calibration,
                placement: None,
                recorded_at_unix_s: now,
            };
        } else if let Some(index) = self.record_index() {
            let placement = self
                .project
                .as_ref()
                .and_then(|p| p.scans.get(self.selected))
                .and_then(|s| s.placement);
            if let Some(record) = self
                .project
                .as_mut()
                .and_then(|p| p.calibrations.get_mut(index))
            {
                *record = CalibrationRecord {
                    calibration,
                    placement,
                    recorded_at_unix_s: now,
                };
            }
        } else {
            return;
        }
        self.emit_calibrated();
        self.emit_details();
        self.recompute();
        self.show_selected();
        self.reprocess_live();
    }

    /// 프로젝트 정보와 교정 기록을 화면에 알린다.
    fn emit_details(&mut self) {
        let details = match (&self.project, &self.live) {
            (Some(project), _) => ProjectDetails {
                info: project.info.clone(),
                calibrations: project.calibrations.clone(),
                scans: project
                    .scans
                    .iter()
                    .map(|scan| (scan.label.clone(), scan.calibration))
                    .collect(),
                device: None,
            },
            (None, Some(live)) => ProjectDetails {
                info: self.live_info.clone(),
                calibrations: vec![live.record],
                scans: Vec::new(),
                device: Some(self.live_device.clone()),
            },
            (None, None) => ProjectDetails::default(),
        };
        self.emit(Event::Details(Arc::new(details)));
    }

    /// 모든 스캔의 판독을 다시 계산한다. 스캔마다 자기가 가리키는 교정을 쓴다.
    fn recompute(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        let thickness = self.params.thickness();
        let mut readings = Vec::with_capacity(project.scans.len());
        let mut start = 0;
        let mut failure = None;
        while start < project.scans.len() {
            // 같은 교정을 가리키는 스캔을 한 묶음으로 처리한다
            let index = project.scans[start].calibration;
            let mut end = start + 1;
            while end < project.scans.len() && project.scans[end].calibration == index {
                end += 1;
            }
            let calibration = index
                .and_then(|i| project.calibrations.get(i))
                .map_or_else(Calibration::nominal, |r| r.calibration);
            let band = self.params.single_band(&calibration);
            let scans = &project.scans[start..end];
            match read_scans(scans, |_| band, &calibration, &thickness) {
                Ok(part) => readings.extend(part),
                Err(reason) => {
                    failure = Some(Message::of(&reason));
                    break;
                }
            }
            start = end;
        }
        match failure {
            None => self.emit(Event::Readings(readings)),
            Some(reason) => self.fail(reason),
        }
    }

    fn trace_of(
        &self,
        index: usize,
        raw: &[i16],
        sample_rate: Hertz,
        calibration: &Calibration,
    ) -> Result<TraceView, Message> {
        let band = self.params.single_band(calibration);
        let mut pre =
            Preprocessor::new(raw.len(), sample_rate, &band).map_err(|e| Message::of(&e))?;
        let trace = pre.process(raw).map_err(|e| Message::of(&e))?;
        Ok(TraceView {
            index,
            sample_rate,
            raw: raw.to_vec(),
            filtered: trace.analytic().iter().map(|c| c.re).collect(),
            envelope: trace.envelope(),
            saturated: trace.saturated_samples(),
        })
    }

    /// 고른 스캔의 파형을 화면에 보낸다.
    fn show_selected(&mut self) {
        let calibration = self.current_calibration();
        let Some(scan) = self
            .project
            .as_ref()
            .and_then(|p| p.scans.get(self.selected))
        else {
            return;
        };
        let Some(raw) = scan.frame.pair(0) else {
            return;
        };
        match self.trace_of(self.selected, raw, scan.frame.sample_rate(), &calibration) {
            Ok(view) => self.emit(Event::Trace(Arc::new(view))),
            Err(reason) => self.fail(reason),
        }
        self.show_selected_volume();
        self.emit_current_gather();
    }

    /// 모아 보기를 켰으면 프레임 하나의 모아 보기를 화면에 보낸다(UI-12).
    fn emit_gather(&mut self, raw: &RawFrame, geometry: &ProbeGeometry) {
        /// 소자 하나에 그리는 점의 수
        const POINTS: usize = 240;
        let Some(tx) = self.gather else {
            return;
        };
        if raw.n_pairs() < 2 {
            return;
        }
        let tx = tx.min(geometry.elements().len().saturating_sub(1) as u16);
        if let Some(gather) =
            contomo_dsp::common_source_gather(raw, geometry, tx, &self.params.band(), POINTS)
        {
            self.emit(Event::Gather(Arc::new(gather)));
        }
    }

    /// 지금 보고 있는 프레임(실시간의 마지막 프레임이나 고른 스캔)의 모아 보기를 보낸다.
    fn emit_current_gather(&mut self) {
        if self.gather.is_none() {
            return;
        }
        let current = match (&self.live, &self.project) {
            (Some(live), _) => live
                .raw
                .as_ref()
                .map(|raw| (RawFrame::clone(raw), live.geometry.clone())),
            (None, Some(project)) => project
                .scans
                .get(self.selected)
                .map(|scan| (scan.frame.clone(), scan.geometry.clone())),
            (None, None) => None,
        };
        if let Some((raw, geometry)) = current {
            self.emit_gather(&raw, &geometry);
        }
    }

    /// 고른 스캔이 어레이로 잰 것이면 볼륨을 재구성해 화면에 보낸다. 교정이나 처리 조건을
    /// 바꾸면 다시 불려 재처리한 결과가 나온다(UI-09).
    fn show_selected_volume(&mut self) {
        let calibration = self.current_calibration();
        let Some((frame, geometry)) = self
            .project
            .as_ref()
            .and_then(|p| p.scans.get(self.selected))
            .filter(|scan| scan.frame.n_pairs() > 1)
            .map(|scan| (scan.frame.clone(), scan.geometry.clone()))
        else {
            return;
        };
        let started = Instant::now();
        match self.cell_volume(&frame, &geometry, &calibration) {
            Ok(volume) => {
                let map = thickness_map(&volume, &VolumeThicknessParams::default());
                self.emit(Event::Volume(Arc::new(VolumeView {
                    seq: self.selected as u64,
                    volume,
                    map,
                    calibration,
                    on_gpu: matches!(self.gpu, Gpu::Ready(_)),
                    preprocess_ms: 0.0,
                    recon_ms: started.elapsed().as_secs_f32() * 1e3,
                })));
            }
            Err(reason) => self.fail(reason),
        }
    }

    /// 고른 어레이 스캔의 교정을 표면 직접파로 다시 구한다. 잔차가 크면 값을 쓰지 않는다.
    fn auto_calibrate(&mut self) {
        let Some((frame, geometry)) = self
            .project
            .as_ref()
            .and_then(|p| p.scans.get(self.selected))
            .filter(|scan| scan.frame.n_pairs() > 1)
            .map(|scan| (scan.frame.clone(), scan.geometry.clone()))
        else {
            return self.fail(Message::new("자동 교정은 어레이로 잰 스캔에서만 한다. 스캔을 고른 뒤 다시 한다", "Automatic calibration needs a scan measured with an array. Choose such a scan and try again"));
        };
        let plain = FrameParams {
            band: self.params.band(),
            direct_mute: None,
        };
        let found = preprocess_frame(&frame, &geometry, &plain)
            .map_err(|e| Message::of(&e))
            .and_then(|analytic| {
                calibrate_surface_wave(&analytic, &geometry, &SurfaceWaveParams::default())
                    .map_err(|e| Message::of(&e))
            });
        match found {
            Ok(calibration) => {
                self.set_calibration(calibration);
                self.start_rebuild();
            }
            Err(reason) => self.fail(
                Message::new(
                    "자동 교정이 값을 내지 못했다",
                    "Automatic calibration gave no value",
                )
                .then(&reason),
            ),
        }
    }

    /// 프로젝트의 주석을 고치고 화면에 알린다.
    fn edit_annotations(&mut self, edit: impl FnOnce(&mut Vec<Annotation>)) {
        let Some(project) = &mut self.project else {
            return self.fail(Message::new("주석은 연 프로젝트에 붙인다. 측정을 프로젝트로 저장한 뒤 연다", "Annotations belong to an open project. Save the measurement as a project, then open it"));
        };
        let before = project.annotations.clone();
        edit(&mut project.annotations);
        // 없는 스캔이나 맵에 붙인 주석은 받지 않는다
        if let Err(reason) = project.validate() {
            project.annotations = before;
            return self.fail(reason);
        }
        let notes = project.annotations.clone();
        self.emit(Event::Annotations(notes));
    }

    fn on_device(&mut self, message: DeviceMessage) {
        match message {
            DeviceMessage::Frame(frame) => {
                // 멈춘 뒤에 늦게 도착한 프레임은 버린다
                if !self.playing {
                    return;
                }
                if self.live.is_some() {
                    self.process_live(&frame);
                    if let Some(live) = &mut self.live {
                        live.raw = Some(frame);
                    }
                    return;
                }
                let previous = self.record_index();
                self.selected = frame.seq() as usize;
                let Some(raw) = frame.pair(0) else {
                    return;
                };
                let calibration = self.current_calibration();
                match self.trace_of(self.selected, raw, frame.sample_rate(), &calibration) {
                    Ok(view) => self.emit(Event::Trace(Arc::new(view))),
                    Err(reason) => self.fail(reason),
                }
                if self.record_index() != previous {
                    self.emit_calibrated();
                }
                self.emit_playback(false);
            }
            DeviceMessage::Finished => {
                self.playing = false;
                self.emit_playback(true);
            }
            DeviceMessage::Failed(reason) => self.fail(reason),
        }
    }

    /// 소자별 신호 수준을 구해 화면에 보낸다(DEV-07).
    fn emit_elements(&mut self, raw: &RawFrame, geometry: &ProbeGeometry) {
        if let Some(levels) = element_levels(raw, geometry) {
            let positions = geometry
                .elements()
                .iter()
                .map(|e| (e.position.x, e.position.y))
                .collect();
            self.emit(Event::Elements(Arc::new(ElementStatus {
                positions,
                levels,
            })));
        }
    }

    /// 조건이 바뀌었을 때 마지막 프레임을 다시 처리한다(PRC-07).
    fn reprocess_live(&mut self) {
        if let Some(raw) = self.live.as_ref().and_then(|l| l.raw.clone()) {
            self.process_live(&raw);
        }
    }

    /// 실시간 프레임 하나를 처리한다.
    fn process_live(&mut self, raw: &RawFrame) {
        if let Err(reason) = self.try_process_live(raw) {
            self.fail(reason);
        }
    }

    fn try_process_live(&mut self, raw: &RawFrame) -> Result<(), Message> {
        let Some(geometry) = self.live.as_ref().map(|l| l.geometry.clone()) else {
            return Ok(());
        };
        if raw.n_pairs() == 1 {
            return self.process_live_pair(raw, &geometry);
        }
        self.emit_elements(raw, &geometry);
        self.emit_gather(raw, &geometry);
        let started = Instant::now();
        let plain = FrameParams {
            band: self.params.band(),
            direct_mute: None,
        };
        let mut frame = preprocess_frame(raw, &geometry, &plain).map_err(|e| Message::of(&e))?;

        // 자동 교정(CAL-03): 값을 내지 못하면 앞의 값을 그대로 쓰고 경고한다
        if self.params.auto_velocity {
            match calibrate_surface_wave(&frame, &geometry, &SurfaceWaveParams::default()) {
                Ok(calibration) => {
                    let cleared = self.live.as_mut().is_some_and(|live| {
                        live.record = CalibrationRecord {
                            calibration,
                            placement: None,
                            recorded_at_unix_s: now_unix_s(),
                        };
                        std::mem::take(&mut live.warned)
                    });
                    self.emit_calibrated();
                    if cleared {
                        self.emit(Event::CalibrationWarning(None));
                    }
                }
                Err(reason) => {
                    if let Some(live) = &mut self.live {
                        live.warned = true;
                    }
                    self.emit(Event::CalibrationWarning(Some(Message::of(&reason))));
                }
            }
        }
        let calibration = self.current_calibration();
        if let Some(mute) = self.params.direct_mute(&calibration) {
            mute_direct(&mut frame, &geometry, &mute).map_err(|e| Message::of(&e))?;
        }
        let preprocess_ms = started.elapsed().as_secs_f32() * 1e3;

        // 파형 화면에는 첫 쌍을 보여 준다
        if let Some(first) = raw.pair(0) {
            let view = self.trace_of(0, first, raw.sample_rate(), &calibration)?;
            self.emit(Event::Trace(Arc::new(view)));
        }

        let started = Instant::now();
        let first_y = geometry.elements()[0].position.y;
        let planar = geometry.elements().iter().any(|e| e.position.y != first_y);
        let (volume, on_gpu) = self.reconstruct(&frame, &geometry, &calibration, planar)?;
        let recon_ms = started.elapsed().as_secs_f32() * 1e3;
        let map = thickness_map(&volume, &VolumeThicknessParams::default());
        self.emit(Event::Volume(Arc::new(VolumeView {
            seq: raw.seq(),
            volume,
            map,
            calibration,
            on_gpu,
            preprocess_ms,
            recon_ms,
        })));
        Ok(())
    }

    /// GPU로 재구성하고, GPU를 쓸 수 없으면 격자를 줄여 CPU로 한다(PRC-06).
    fn reconstruct(
        &mut self,
        frame: &AnalyticFrame,
        geometry: &ProbeGeometry,
        calibration: &Calibration,
        planar: bool,
    ) -> Result<(Volume, bool), Message> {
        if matches!(self.gpu, Gpu::Untried) {
            let made = if self.options.allow_gpu {
                GpuReconstructor::new().ok()
            } else {
                None
            };
            let backend = match made {
                Some(gpu) => {
                    let name = gpu.adapter().to_owned();
                    self.gpu = Gpu::Ready(Box::new(gpu));
                    Backend::Gpu(name)
                }
                None => {
                    self.gpu = Gpu::Unavailable;
                    Backend::Cpu
                }
            };
            self.emit(Event::Backend(backend));
        }
        let depth = self.acquisition.depth_range;
        let grid_of = |voxel: Meters| {
            // 선형 어레이는 Y 방향을 가르지 못한다. 얇은 한 장만 계산한다.
            let height = if planar { GRID_HEIGHT } else { voxel * 2.0 };
            VolumeGrid::covering(GRID_WIDTH, height, depth, voxel).map_err(|e| Message::of(&e))
        };
        if let Gpu::Ready(gpu) = &mut self.gpu {
            let grid = grid_of(self.params.voxel)?;
            match gpu.reconstruct(frame, geometry, calibration, &grid, DEFAULT_SLABS) {
                Ok(volume) => return Ok((volume, true)),
                Err(reason) => {
                    // GPU가 도중에 실패하면 CPU로 넘어간다
                    self.gpu = Gpu::Unavailable;
                    self.emit(Event::Backend(Backend::Cpu));
                    self.fail(reason);
                }
            }
        }
        // CPU는 느려서 복셀을 두 배로 키운다. 복셀 수는 8분의 1이 된다.
        let coarse = Meters::new((self.params.voxel.value() * 2.0).max(0.010));
        let grid = grid_of(coarse)?;
        reconstruct_cpu(frame, geometry, calibration, &grid)
            .map(|volume| (volume, false))
            .map_err(|e| Message::of(&e))
    }

    /// 탐촉자 한 쌍의 실시간 프레임: 파형과 두께 판독 하나를 낸다.
    fn process_live_pair(
        &mut self,
        raw: &RawFrame,
        geometry: &ProbeGeometry,
    ) -> Result<(), Message> {
        let calibration = self.current_calibration();
        let Some(samples) = raw.pair(0) else {
            return Ok(());
        };
        let view = self.trace_of(0, samples, raw.sample_rate(), &calibration)?;
        let params = self.params.thickness();
        let found = candidate(&view.envelope, raw.sample_rate(), &calibration, &params);
        let half = geometry
            .pair_list()
            .first()
            .and_then(|p| geometry.half_spacing(*p))
            .unwrap_or(Meters::ZERO);
        let reading = read_single(found.as_ref(), &calibration, half, &params);
        self.emit(Event::Trace(Arc::new(view)));
        self.emit(Event::Readings(vec![ScanReading {
            candidate: found,
            reading,
        }]));
        Ok(())
    }

    /// 저장한 스캔 하나의 저면 에코 시각을 찾아 기준점으로 만든다. 탐촉자 간격의 절반도
    /// 함께 돌려준다.
    fn reference_of(
        &self,
        index: usize,
        thickness: Meters,
    ) -> Result<(ThicknessReference, Meters), Message> {
        let Some(project) = &self.project else {
            return Err(Message::new(
                "교정은 저장한 스캔으로 한다",
                "Calibration uses saved scans",
            ));
        };
        let Some(scan) = project.scans.get(index) else {
            return Err(Message::new(
                format!("스캔 {}이 없다", index + 1),
                format!("There is no scan {}", index + 1),
            ));
        };
        let band = self.params.band();
        let echo = scan
            .frame
            .pair(0)
            .ok_or_else(|| Message::new("파형이 없다", "there is no waveform"))
            .and_then(|raw| {
                let mut pre = Preprocessor::new(raw.len(), scan.frame.sample_rate(), &band)
                    .map_err(|e| Message::of(&e))?;
                let envelope = pre.process(raw).map_err(|e| Message::of(&e))?.envelope();
                // 영점 시간을 모르는 것으로 보고 표본 0번에서 불감대만큼 지난 뒤부터 찾는다
                find_echo(
                    &envelope,
                    scan.frame.sample_rate(),
                    Seconds::ZERO,
                    self.params.dead_time,
                )
                .ok_or_else(|| {
                    Message::new(
                        "불감대 뒤에 에코가 없다",
                        "there is no echo after the dead time",
                    )
                })
            })
            .map_err(|reason| Message::prefixed(&scan.label, &reason))?;
        Ok((
            ThicknessReference {
                thickness,
                echo_time: echo.time,
            },
            half_spacing_of(scan),
        ))
    }

    /// 두 스캔의 저면 에코 시각으로 두 두께 교정을 한다(CAL-02).
    fn calibrate(&mut self, references: [(usize, Meters); 2]) {
        let found = references.map(|(index, thickness)| self.reference_of(index, thickness));
        let [first, second] = match found {
            [Ok(first), Ok(second)] => [first, second],
            [Err(reason), _] | [_, Err(reason)] => return self.fail(reason),
        };
        match calibrate_two_thickness([first.0, second.0], first.1) {
            Ok(calibration) => self.set_calibration(calibration),
            Err(reason) => self.fail(reason),
        }
    }

    /// 스캔 하나의 저면 에코 시각으로 음속만 구한다(CAL-05). 영점 시간은 지금 쓰는
    /// 교정의 값을 그대로 둔다.
    fn calibrate_one(&mut self, index: usize, thickness: Meters) {
        let (reference, half_spacing) = match self.reference_of(index, thickness) {
            Ok(found) => found,
            Err(reason) => return self.fail(reason),
        };
        let zero_time = self.current_calibration().zero_time();
        match calibrate_one_thickness(reference, zero_time, half_spacing) {
            Ok(calibration) => self.set_calibration(calibration),
            Err(reason) => self.fail(reason),
        }
    }
}

/// 파일을 읽어 프로젝트로 만든다. 확장자로 종류를 가린다.
fn load(path: &Path) -> Result<Project, Message> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("contomo") => contomo_io::open_project(path).map_err(|e| Message::of(&e)),
        Some("csv" | "npy") => {
            let scans =
                contomo_io::pk266::import(path, Meters::ZERO).map_err(|e| Message::of(&e))?;
            Ok(Project {
                info: ProjectInfo {
                    name: path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    ..ProjectInfo::default()
                },
                calibrations: Vec::new(),
                scans,
                maps: Vec::new(),
                annotations: Vec::new(),
            })
        }
        _ => Err(Message::prefixed(
            path.display(),
            &Message::new(
                ".contomo, .csv, .npy 파일만 열 수 있다",
                "only .contomo, .csv and .npy files can be opened",
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use contomo_core::MetersPerSecond;

    use super::*;

    #[test]
    fn prc_07_coalesce_keeps_only_the_last_of_each_setting() {
        let cal = |v: f64| {
            Command::SetCalibration(
                Calibration::manual(MetersPerSecond::new(v), Seconds::ZERO).unwrap(),
            )
        };
        let batch = vec![
            cal(2000.0),
            Command::Play,
            cal(2100.0),
            Command::SetRate(5.0),
            cal(2200.0),
            Command::SetRate(8.0),
            Command::Pause,
        ];
        assert_eq!(
            coalesce(batch),
            vec![
                Command::Play,
                cal(2200.0),
                Command::SetRate(8.0),
                Command::Pause
            ]
        );
        assert_eq!(coalesce(vec![]), vec![]);
    }

    #[test]
    fn ui_06_filter_band_follows_center_and_bandwidth() {
        let p = ProcessingParams::default();
        let band = p.band();
        assert_eq!(
            (band.band_low.as_khz(), band.band_high.as_khz()),
            (25.0, 75.0)
        );
        let wide = ProcessingParams {
            center: Hertz::from_khz(20.0),
            bandwidth: Hertz::from_khz(100.0),
            ..p
        };
        // 아래 끝이 0 아래로 내려가지 않는다
        assert_eq!(wide.band().band_low.as_khz(), 1.0);
    }
}
