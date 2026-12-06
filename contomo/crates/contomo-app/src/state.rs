//! 화면 스레드가 쥐는 상태(설계 문서 3.4절).
//!
//! 상태는 한 방향으로 흐른다. 화면이 [`Action`]을 내고, 처리 스레드가 [`Event`]로 답하며,
//! [`AppState`]는 화면 스레드만 고친다.

use std::path::PathBuf;
use std::sync::Arc;

use contomo_core::{Calibration, Hertz, Meters, MetersPerSecond, Seconds};
use contomo_dsp::{Echo, Reading, ScanReading, min_measurable_thickness, peak_between};
use serde::{Deserialize, Serialize};

use crate::engine::{Command, DEFAULT_RATE_HZ, Event, ProcessingParams, ScanSummary, TraceView};
use crate::i18n::{Key, Lang};

/// 화면
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
    /// 처리 스레드가 알린 오류. 글은 오류를 낸 쪽이 만든 것이다.
    Error(String),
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
            Event::Calibrated(calibration) => {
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
