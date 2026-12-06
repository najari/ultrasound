//! 한국어와 영어 표시(UI-04, NFR-11).
//!
//! 화면 문자열은 코드에 직접 쓰지 않고 [`Key`]로 가리킨다. 번역은 `assets/i18n/`의
//! JSON 파일에 있고 실행 파일에 넣는다. 두 파일이 모든 키를 빠짐없이 갖는지는
//! 시험이 확인한다.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// 표시 언어
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    #[default]
    Ko,
    En,
}

macro_rules! keys {
    ($($variant:ident => $id:literal,)*) => {
        /// 화면 문자열의 이름
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Key {
            $($variant,)*
        }

        impl Key {
            pub const ALL: &'static [Key] = &[$(Key::$variant,)*];

            /// 번역 파일에서 쓰는 이름
            pub const fn id(self) -> &'static str {
                match self {
                    $(Key::$variant => $id,)*
                }
            }
        }
    };
}

keys! {
    TabLive => "tab.live",
    TabMap => "tab.map",
    TabWaveform => "tab.waveform",
    TabAnalysis => "tab.analysis",
    TabSettings => "tab.settings",
    LaterMap => "screen.map_later",
    LaterAnalysis => "screen.analysis_later",
    ReadScan => "readout.scan",
    ReadPosition => "readout.position",
    ReadCursor => "readout.cursor",
    ReadAmplitude => "readout.amplitude",
    ReadDepth => "readout.depth",
    ReadVelocity => "readout.velocity",
    ReadZeroTime => "readout.zero_time",
    ReadThickness => "readout.thickness",
    Unreadable => "readout.unreadable",
    NoValue => "readout.none",
    ReasonNoEcho => "reason.no_echo",
    ReasonLowContrast => "reason.low_contrast",
    ReasonAmbiguous => "reason.ambiguous",
    ReasonDiscontinuous => "reason.discontinuous",
    SecPlayback => "section.playback",
    Play => "playback.play",
    Pause => "playback.pause",
    Restart => "playback.restart",
    Rate => "playback.rate",
    ScanNumber => "playback.scan_number",
    SecCalibration => "section.calibration",
    Velocity => "cal.velocity",
    ZeroTime => "cal.zero_time",
    TwoThickness => "cal.two_thickness",
    RefA => "cal.reference_a",
    RefB => "cal.reference_b",
    Capture => "cal.capture",
    NotCaptured => "cal.not_captured",
    KnownThickness => "cal.known_thickness",
    Compute => "cal.compute",
    SecProcessing => "section.processing",
    CenterFreq => "proc.center",
    DeadTime => "proc.dead_time",
    MinThickness => "proc.min_thickness",
    SurfaceMute => "proc.surface_mute",
    SecDisplay => "section.display",
    ShowRaw => "display.raw",
    ShowRectified => "display.rectified",
    ShowEnvelope => "display.envelope",
    SecGates => "section.gates",
    Gate1 => "gate.one",
    Gate2 => "gate.two",
    GateStart => "gate.start",
    GateWidth => "gate.width",
    GatePeak => "gate.peak",
    GateDifference => "gate.difference",
    SecNote => "section.note",
    NoteHint => "note.hint",
    AxisTime => "axis.time",
    AxisAmplitude => "axis.amplitude",
    MarkSearchStart => "mark.search_start",
    MarkEcho => "mark.echo",
    StatusNoData => "status.no_data",
    StatusScans => "status.scans",
    StatusSaturated => "status.saturated",
    StatusSaved => "status.saved",
    StatusError => "status.error",
    StatusPlaying => "status.playing",
    StatusPaused => "status.paused",
    StatusFinished => "status.finished",
    SetDevice => "settings.device",
    DeviceReplay => "device.replay",
    DeviceReal => "device.real",
    OpenFile => "settings.open",
    OpenHint => "settings.open_hint",
    SaveProject => "settings.save",
    CurrentFile => "settings.current_file",
    SetUnits => "settings.units",
    UnitMm => "unit.mm",
    UnitInch => "unit.inch",
    SetLanguage => "settings.language",
    LangKo => "lang.ko",
    LangEn => "lang.en",
    SetDensity => "settings.density",
    DensityField => "density.field",
    DensityOffice => "density.office",
    SetFont => "settings.font",
    FontBundled => "font.bundled",
    FontSystem => "font.system",
    FontMissing => "font.missing",
    ReadGain => "readout.gain",
    ReadRate => "readout.rate",
    ViewB => "view.b",
    ViewC => "view.c",
    ViewD => "view.d",
    AxisX => "axis.x",
    AxisY => "axis.y",
    AxisDepth => "axis.depth",
    MeasureStart => "live.start",
    MeasureStop => "live.stop",
    SecAcquisition => "section.acquisition",
    AcqFrequency => "acq.frequency",
    AcqHalfCycles => "acq.half_cycles",
    AcqGain => "acq.gain",
    AcqTgcSlope => "acq.tgc_slope",
    AcqTgcDelay => "acq.tgc_delay",
    AcqAverages => "acq.averages",
    AcqDepth => "acq.depth",
    ProcAutoVelocity => "proc.auto_velocity",
    ProcBandwidth => "proc.bandwidth",
    ProcVoxel => "proc.voxel",
    DispGain => "disp.gain",
    DispColormap => "disp.colormap",
    DispRange => "disp.range",
    DispSmoothing => "disp.smoothing",
    ColorHeat => "color.heat",
    ColorGray => "color.gray",
    ColorViridis => "color.viridis",
    ColorJet => "color.jet",
    SmoothOff => "smooth.off",
    SmoothWeak => "smooth.weak",
    SmoothMedium => "smooth.medium",
    SmoothStrong => "smooth.strong",
    CalMethod => "cal.method",
    MethodManual => "method.manual",
    MethodTwoThickness => "method.two_thickness",
    MethodSurfaceWave => "method.surface_wave",
    CalResidual => "cal.residual",
    CalWarning => "cal.warning",
    BackendCpu => "backend.cpu",
    StatusNoVolume => "status.no_volume",
    DeviceSimPair => "device.sim_pair",
    DeviceSimLinear => "device.sim_linear",
    DeviceSimMatrix => "device.sim_matrix",
    DeviceTcp => "device.tcp",
    DeviceAddress => "device.address",
    DeviceConnect => "device.connect",
    SaveFrame => "live.save",
    RecordAll => "live.record_all",
    StoredScans => "live.stored",
    LinkLost => "link.lost",
    LinkRestored => "link.restored",
    LinkGaveUp => "link.gave_up",
    LinkDropped => "link.dropped",
    LinkRejected => "link.rejected",
    DiskLow => "disk.low",
    DiskFull => "disk.full",
    Recovered => "status.recovered",
}

struct Table {
    ko: Vec<String>,
    en: Vec<String>,
}

fn load(json: &str) -> Vec<String> {
    // 번역 파일은 실행 파일에 넣은 것이어서 깨져 있을 수 없다. 그래도 깨졌거나 키가
    // 빠졌으면 키 이름을 그대로 보여 주어 화면에서 바로 드러나게 한다.
    let map: HashMap<String, String> = serde_json::from_str(json).unwrap_or_default();
    Key::ALL
        .iter()
        .map(|key| {
            map.get(key.id())
                .cloned()
                .unwrap_or_else(|| key.id().to_owned())
        })
        .collect()
}

const KO_JSON: &str = include_str!("../../../assets/i18n/ko.json");
const EN_JSON: &str = include_str!("../../../assets/i18n/en.json");

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| Table {
        ko: load(KO_JSON),
        en: load(EN_JSON),
    })
}

/// 키의 문자열을 고른 언어로 돌려준다.
pub fn tr(lang: Lang, key: Key) -> &'static str {
    let table = table();
    let list = match lang {
        Lang::Ko => &table.ko,
        Lang::En => &table.en,
    };
    &list[key as usize]
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn keys_of(json: &str) -> HashSet<String> {
        let map: HashMap<String, String> = serde_json::from_str(json).unwrap();
        map.into_keys().collect()
    }

    #[test]
    fn ui_04_both_languages_have_exactly_the_keys_the_code_uses() {
        let wanted: HashSet<String> = Key::ALL.iter().map(|k| k.id().to_owned()).collect();
        assert_eq!(wanted.len(), Key::ALL.len(), "키 이름이 겹친다");
        for (name, json) in [("ko.json", KO_JSON), ("en.json", EN_JSON)] {
            let found = keys_of(json);
            let missing: Vec<_> = wanted.difference(&found).collect();
            let extra: Vec<_> = found.difference(&wanted).collect();
            assert!(missing.is_empty(), "{name}에 없는 키: {missing:?}");
            assert!(extra.is_empty(), "{name}에만 있는 키: {extra:?}");
        }
    }

    #[test]
    fn ui_04_no_translation_is_empty_and_korean_is_korean() {
        for &key in Key::ALL {
            assert!(!tr(Lang::Ko, key).trim().is_empty(), "{}", key.id());
            assert!(!tr(Lang::En, key).trim().is_empty(), "{}", key.id());
        }
        assert_eq!(tr(Lang::Ko, Key::TabWaveform), "파형");
        assert_eq!(tr(Lang::En, Key::TabWaveform), "Waveform");
        // 영어 문자열에 한글이 섞여 있지 않다. 언어 이름 "한국어"만 예외다.
        for &key in Key::ALL {
            let hangul = tr(Lang::En, key)
                .chars()
                .any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c));
            assert!(!hangul || key == Key::LangKo, "{}", key.id());
        }
    }
}
