//! 화면 뒤에서 도는 스레드(설계 문서 3.3절).
//!
//! 화면 스레드는 [`Command`]를 보내고 [`Event`]를 받기만 한다. 파일 읽기, 신호처리,
//! 재생 시간 맞추기는 모두 여기서 한다.
//!
//! - 처리 스레드: 프로젝트를 쥐고 명령을 처리하며 파형과 두께를 계산한다.
//! - 장치 스레드: [`ReplayDevice`]에서 프레임을 받아 처리 스레드로 넘긴다.
//!
//! 스레드 사이에는 채널로만 데이터를 넘긴다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use contomo_core::{
    Calibration, Hertz, Meters, Project, ProjectInfo, RawFrame, ScanPlacement, Seconds,
    ThicknessReference,
};
use contomo_device::{AcqMode, Device, DeviceError, ReplayDevice};
use contomo_dsp::{
    PreprocessParams, Preprocessor, ScanReading, SurfaceMute, ThicknessParams,
    calibrate_two_thickness, find_echo, half_spacing_of, read_scans,
};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, select, unbounded};

/// 처음 켰을 때의 재생 속도[프레임/초]
pub const DEFAULT_RATE_HZ: f64 = 10.0;

/// 다시 계산할 때 쓰는 처리 조건
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessingParams {
    /// 통과 대역의 중심. 대역은 이 값의 0.5–1.5배다.
    pub center: Hertz,
    /// 불감대
    pub dead_time: Seconds,
    /// 표면파 억제 구간의 끝. `None`이면 억제하지 않는다.
    pub surface_mute: Option<Seconds>,
}

impl Default for ProcessingParams {
    fn default() -> Self {
        Self {
            center: Hertz::new(50.0e3),
            dead_time: ThicknessParams::default().dead_time,
            surface_mute: None,
        }
    }
}

impl ProcessingParams {
    fn band(&self) -> PreprocessParams {
        PreprocessParams {
            surface_mute: self.surface_mute.map(|end| SurfaceMute {
                end,
                // 한 주기에 걸쳐 올린다
                taper: self.center.period(),
            }),
            ..PreprocessParams::around(self.center)
        }
    }

    fn thickness(&self) -> ThicknessParams {
        ThicknessParams {
            dead_time: self.dead_time,
            ..ThicknessParams::default()
        }
    }
}

/// 화면이 보내는 명령
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// 프로젝트 파일을 열거나 공개 데이터를 가져온다.
    Open(PathBuf),
    Save(PathBuf),
    Play,
    Pause,
    Restart,
    /// 스캔 하나를 골라 보여 준다. 재생은 멈춘다.
    Select(usize),
    SetRate(f64),
    SetCalibration(Calibration),
    /// 두 두께 교정. `(스캔 번호, 기준 두께)` 둘을 준다.
    CalibrateTwoThickness([(usize, Meters); 2]),
    SetProcessing(ProcessingParams),
    SetNote(usize, String),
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

/// 처리 스레드가 화면에 알리는 일
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Loaded {
        source: PathBuf,
        scans: Vec<ScanSummary>,
        /// 탐촉자 간격의 절반
        half_spacing: Meters,
    },
    /// 모든 스캔의 판독. 교정이나 처리 조건이 바뀔 때마다 다시 온다.
    Readings(Vec<ScanReading>),
    Trace(Arc<TraceView>),
    Calibrated(Calibration),
    Playback {
        playing: bool,
        position: usize,
        /// 끝까지 재생해서 멈췄다
        finished: bool,
    },
    Saved(PathBuf),
    Failed(String),
}

/// 화면이 쥐는 채널의 끝
pub struct EngineHandle {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
}

/// 처리 스레드와 장치 스레드를 띄운다. `wake`는 화면을 깨우는 함수다.
pub fn spawn(wake: impl Fn() + Send + 'static) -> std::io::Result<EngineHandle> {
    let (command_tx, command_rx) = unbounded();
    let (event_tx, event_rx) = unbounded();
    let (device_tx, device_rx) = unbounded();
    // 용량 2: 처리가 밀리면 가장 오래된 프레임을 버린다
    let (frame_tx, frame_rx) = bounded(2);

    let drop_rx = frame_rx.clone();
    std::thread::Builder::new()
        .name("contomo-device".to_owned())
        .spawn(move || device_thread(&device_rx, &frame_tx, &drop_rx))?;
    std::thread::Builder::new()
        .name("contomo-processing".to_owned())
        .spawn(move || {
            let mut engine = Processing::new(event_tx, device_tx, Box::new(wake));
            engine.run(&command_rx, &frame_rx);
        })?;
    Ok(EngineHandle {
        commands: command_tx,
        events: event_rx,
    })
}

/// 처리 스레드가 장치 스레드에 보내는 명령
enum DeviceCommand {
    Load(Box<ReplayDevice>),
    Play,
    Pause,
    Seek(usize),
    SetRate(f64),
}

/// 장치 스레드가 처리 스레드에 보내는 것
enum DeviceMessage {
    Frame(RawFrame),
    /// 끝까지 재생했다
    Finished,
    Failed(String),
}

fn device_thread(
    commands: &Receiver<DeviceCommand>,
    frames: &Sender<DeviceMessage>,
    oldest: &Receiver<DeviceMessage>,
) {
    let mut device: Option<Box<ReplayDevice>> = None;
    let mut playing = false;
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
            commands.try_recv().ok()
        } else {
            match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => return,
            }
        };
        if let Some(command) = next {
            match command {
                DeviceCommand::Load(loaded) => {
                    device = Some(loaded);
                    playing = false;
                }
                DeviceCommand::Play => {
                    if let Some(dev) = device.as_mut() {
                        if dev.position() >= dev.len() {
                            dev.rewind();
                        }
                        playing = dev.start(AcqMode::Continuous).is_ok();
                    }
                }
                DeviceCommand::Pause => playing = false,
                DeviceCommand::Seek(position) => {
                    if let Some(dev) = device.as_mut() {
                        dev.seek(position);
                    }
                }
                DeviceCommand::SetRate(rate) => {
                    if let Some(dev) = device.as_mut()
                        && let Err(e) = dev.set_rate(rate)
                        && !send(DeviceMessage::Failed(e.to_string()))
                    {
                        return;
                    }
                }
            }
            continue;
        }

        let Some(dev) = device.as_mut() else {
            playing = false;
            continue;
        };
        let message = match dev.next_frame(Duration::from_millis(20)) {
            Ok(frame) => DeviceMessage::Frame(frame),
            Err(DeviceError::Timeout) => continue,
            Err(DeviceError::EndOfData) => {
                playing = false;
                DeviceMessage::Finished
            }
            Err(e) => {
                playing = false;
                DeviceMessage::Failed(e.to_string())
            }
        };
        if !send(message) {
            return;
        }
    }
}

struct Processing {
    events: Sender<Event>,
    device: Sender<DeviceCommand>,
    wake: Box<dyn Fn() + Send>,
    project: Option<Project>,
    calibration: Calibration,
    params: ProcessingParams,
    selected: usize,
    playing: bool,
    rate_hz: f64,
    /// 화면이 사라져 더 보낼 곳이 없다
    closed: bool,
}

impl Processing {
    fn new(
        events: Sender<Event>,
        device: Sender<DeviceCommand>,
        wake: Box<dyn Fn() + Send>,
    ) -> Self {
        Self {
            events,
            device,
            wake,
            project: None,
            calibration: Calibration::nominal(),
            params: ProcessingParams::default(),
            selected: 0,
            playing: false,
            rate_hz: DEFAULT_RATE_HZ,
            closed: false,
        }
    }

    fn emit(&mut self, event: Event) {
        if self.events.send(event).is_err() {
            self.closed = true;
        }
        (self.wake)();
    }

    fn fail(&mut self, reason: impl ToString) {
        self.emit(Event::Failed(reason.to_string()));
    }

    fn run(&mut self, commands: &Receiver<Command>, frames: &Receiver<DeviceMessage>) {
        while !self.closed {
            select! {
                recv(commands) -> command => match command {
                    Ok(command) => self.handle(command, commands),
                    Err(_) => return,
                },
                recv(frames) -> message => match message {
                    Ok(message) => self.on_device(message),
                    Err(_) => return,
                },
            }
        }
    }

    fn handle(&mut self, command: Command, pending: &Receiver<Command>) {
        // 데이터가 없으면 재생과 고르기는 할 일이 없다
        let needs_data = matches!(
            command,
            Command::Play | Command::Pause | Command::Restart | Command::Select(_)
        );
        if needs_data && self.project.is_none() {
            return;
        }
        match command {
            Command::Open(path) => self.open(&path),
            Command::Save(path) => self.save(&path),
            Command::Play => {
                self.playing = true;
                self.tell_device(DeviceCommand::Play);
                self.emit_playback(false);
            }
            Command::Pause => self.pause(),
            Command::Restart => {
                self.tell_device(DeviceCommand::Seek(0));
                self.selected = 0;
                self.show_selected();
                self.emit_playback(false);
            }
            Command::Select(index) => {
                self.pause();
                let last = self.scan_count().saturating_sub(1);
                self.selected = index.min(last);
                self.tell_device(DeviceCommand::Seek(self.selected));
                self.show_selected();
                self.emit_playback(false);
            }
            Command::SetRate(rate) => {
                self.rate_hz = rate;
                self.tell_device(DeviceCommand::SetRate(rate));
            }
            Command::SetCalibration(mut calibration) => {
                // 값을 끌어 바꾸면 명령이 연달아 온다. 마지막 것만 계산한다.
                let mut later = Vec::new();
                while let Ok(next) = pending.try_recv() {
                    match next {
                        Command::SetCalibration(newer) => calibration = newer,
                        other => later.push(other),
                    }
                }
                self.calibration = calibration;
                self.emit(Event::Calibrated(calibration));
                self.recompute();
                for command in later {
                    self.handle(command, pending);
                }
            }
            Command::CalibrateTwoThickness(references) => self.calibrate(references),
            Command::SetProcessing(mut params) => {
                let mut later = Vec::new();
                while let Ok(next) = pending.try_recv() {
                    match next {
                        Command::SetProcessing(newer) => params = newer,
                        other => later.push(other),
                    }
                }
                self.params = params;
                self.recompute();
                self.show_selected();
                for command in later {
                    self.handle(command, pending);
                }
            }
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

    fn open(&mut self, path: &Path) {
        let project = match load(path) {
            Ok(project) => project,
            Err(reason) => return self.fail(reason),
        };
        let Some(first) = project.scans.first() else {
            return self.fail(format!("{}: 스캔이 없다", path.display()));
        };
        let frames = project.scans.iter().map(|s| s.frame.clone()).collect();
        let device = match ReplayDevice::new(frames, first.geometry.clone(), self.rate_hz) {
            Ok(device) => device,
            // 모양이 다른 스캔이 섞여 있으면 재생은 못 해도 하나씩 골라 볼 수는 있다
            Err(reason) => {
                self.fail(reason);
                return;
            }
        };

        self.params.center = first.geometry.nominal_freq();
        // 파일에 교정이 있으면 첫 스캔이 가리키는 것을 쓴다
        if let Some(saved) = first.calibration.and_then(|i| project.calibrations.get(i)) {
            self.calibration = *saved;
        }
        let half_spacing = half_spacing_of(first);
        let scans = project
            .scans
            .iter()
            .map(|s| ScanSummary {
                label: s.label.clone(),
                placement: s.placement,
                note: s.note.clone(),
            })
            .collect();
        self.project = Some(project);
        self.selected = 0;
        self.playing = false;
        self.tell_device(DeviceCommand::Load(Box::new(device)));
        self.emit(Event::Loaded {
            source: path.to_owned(),
            scans,
            half_spacing,
        });
        self.emit(Event::Calibrated(self.calibration));
        self.recompute();
        self.show_selected();
        self.emit_playback(false);
    }

    fn save(&mut self, path: &Path) {
        let Some(project) = self.project.as_mut() else {
            return self.fail("저장할 데이터가 없다");
        };
        // 지금의 교정을 파일에 남기고 모든 스캔이 그것을 가리키게 한다
        project.calibrations = vec![self.calibration];
        for scan in &mut project.scans {
            scan.calibration = Some(0);
        }
        match contomo_io::save_project(path, project) {
            Ok(()) => self.emit(Event::Saved(path.to_owned())),
            Err(reason) => self.fail(reason),
        }
    }

    /// 모든 스캔의 판독을 다시 계산한다.
    fn recompute(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        let band = self.params.band();
        let result = read_scans(
            &project.scans,
            |_| band,
            &self.calibration,
            &self.params.thickness(),
        );
        match result {
            Ok(readings) => self.emit(Event::Readings(readings)),
            Err(reason) => self.fail(reason),
        }
    }

    fn trace_of(&self, index: usize, raw: &[i16], sample_rate: Hertz) -> Result<TraceView, String> {
        let mut pre = Preprocessor::new(raw.len(), sample_rate, &self.params.band())
            .map_err(|e| e.to_string())?;
        let trace = pre.process(raw).map_err(|e| e.to_string())?;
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
        match self.trace_of(self.selected, raw, scan.frame.sample_rate()) {
            Ok(view) => self.emit(Event::Trace(Arc::new(view))),
            Err(reason) => self.fail(reason),
        }
    }

    fn on_device(&mut self, message: DeviceMessage) {
        match message {
            DeviceMessage::Frame(frame) => {
                // 멈춘 뒤에 늦게 도착한 프레임은 버린다
                if !self.playing {
                    return;
                }
                self.selected = frame.seq() as usize;
                let Some(raw) = frame.pair(0) else {
                    return;
                };
                match self.trace_of(self.selected, raw, frame.sample_rate()) {
                    Ok(view) => self.emit(Event::Trace(Arc::new(view))),
                    Err(reason) => self.fail(reason),
                }
                self.emit_playback(false);
            }
            DeviceMessage::Finished => {
                self.playing = false;
                self.emit_playback(true);
            }
            DeviceMessage::Failed(reason) => {
                self.playing = false;
                self.fail(reason);
                self.emit_playback(false);
            }
        }
    }

    /// 두 스캔의 저면 에코 시각으로 두 두께 교정을 한다(CAL-02).
    fn calibrate(&mut self, references: [(usize, Meters); 2]) {
        let Some(project) = &self.project else {
            return self.fail("교정할 데이터가 없다");
        };
        let band = self.params.band();
        let dead_time = self.params.dead_time;
        let mut found = Vec::with_capacity(2);
        for (index, thickness) in references {
            let Some(scan) = project.scans.get(index) else {
                return self.fail(format!("스캔 {}이 없다", index + 1));
            };
            let echo = scan
                .frame
                .pair(0)
                .ok_or_else(|| "파형이 없다".to_owned())
                .and_then(|raw| {
                    let mut pre = Preprocessor::new(raw.len(), scan.frame.sample_rate(), &band)
                        .map_err(|e| e.to_string())?;
                    let envelope = pre.process(raw).map_err(|e| e.to_string())?.envelope();
                    // 영점 시간을 아직 모르므로 표본 0번에서 불감대만큼 지난 뒤부터 찾는다
                    find_echo(
                        &envelope,
                        scan.frame.sample_rate(),
                        Seconds::ZERO,
                        dead_time,
                    )
                    .ok_or_else(|| "불감대 뒤에 에코가 없다".to_owned())
                });
            match echo {
                Ok(echo) => found.push((
                    ThicknessReference {
                        thickness,
                        echo_time: echo.time,
                    },
                    half_spacing_of(scan),
                )),
                Err(reason) => return self.fail(format!("{}: {reason}", scan.label)),
            }
        }
        let half_spacing = found[0].1;
        match calibrate_two_thickness([found[0].0, found[1].0], half_spacing) {
            Ok(calibration) => {
                self.calibration = calibration;
                self.emit(Event::Calibrated(calibration));
                self.recompute();
            }
            Err(reason) => self.fail(reason),
        }
    }
}

/// 파일을 읽어 프로젝트로 만든다. 확장자로 종류를 가린다.
fn load(path: &Path) -> Result<Project, String> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("contomo") => contomo_io::open_project(path).map_err(|e| e.to_string()),
        Some("csv" | "npy") => {
            let scans = contomo_io::pk266::import(path, Meters::ZERO).map_err(|e| e.to_string())?;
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
            })
        }
        _ => Err(format!(
            "{}: .contomo, .csv, .npy 파일만 열 수 있다",
            path.display()
        )),
    }
}
