//! A1040 MIRA 3D 측정 폴더 가져오기(DAT-05).
//!
//! 근거는 ACS의 「A1040 MIRA 3D operation manual」 Rev 1.0.9 하나다. 쪽 번호는 그 PDF의 쪽
//! 머리에 찍힌 번호다. 실제 장비가 저장한 폴더로는 확인하지 못했다. 아래에서 설명서가 정한
//! 것과 이 모듈이 가정한 것을 나누어 적는다.
//!
//! # 설명서가 정한 것
//!
//! 폴더(26.1절, 87쪽). 측정 하나가 사용자가 이름을 붙인 폴더 하나다.
//!
//! | 이름 | 내용 |
//! |---|---|
//! | `reporting` | 보고서에 쓰는 파일을 담은 폴더. 보고서는 `report.pdf`다 |
//! | `config.m3d` | JSON 형식의 주 설정 파일. 안의 항목은 설명서에 없다 |
//! | `params.txt` | ASCII 글로 적은 B-스캔 매개변수 |
//! | `raw_data.bin` | 원시 측정 데이터 |
//! | `saft_data.bin` | 재구성한 데이터 |
//! | `vel_data.bin` | 음속을 추정하는 데 쓰는 원시 데이터 |
//!
//! `params.txt`(87–88쪽). 표의 각 행이 `이름 [단위] : 값` 꼴이다. 첫 행이 `version : 1.1`이고
//! "형식은 바뀔 수 있으니 version을 먼저 읽고 그에 맞추어 읽으라"고 한다. 표에 나오는 이름과
//! 보기 값은 다음과 같다.
//!
//! ```text
//! version : 1.1
//! analog gain [dB] : 10
//! operating frequency [kHz] : 50
//! period count : 1.0
//! tgc [dB/mus] : 0.00
//! tgc delay [mus] : 0
//! material velocity [m/s] : 2600
//! dpy delay [mus] : 35
//! filter bandwidth [kHz] : 25
//! sw compensation : true
//! compute velocity : true
//! image smoothing : medium
//! color gain [dB] : 15
//! frame width [pt] : 928
//! frame height [pt] : 416
//! frame count : 21
//! frame step [mm] : 5.0
//! frame left [mm] : -1116.00
//! frame right [mm] : 1115.00
//! frame top [mm] : 0.00
//! frame bottom [mm] : 1000.00
//! computed velocity [m/s] : 2860
//! computed delay [smp] : 30
//! (1,1) computed velocity [m/s] : 1370
//! (1,1) computed delay [smp] : 35
//! ```
//!
//! `frame count`와 `frame step`은 배열 모드가 행렬일 때의 B-스캔 수와 간격이다. `(X,Y)`로
//! 시작하는 두 행은 MAP 모드에만 있고 맵 위치마다 하나씩 있다.
//!
//! `raw_data.bin`(88–89쪽의 MATLAB 코드). `fopen(fpath, 'r', 'l')`과 `fread(fid, 'int16')`으로
//! 읽으므로 리틀 엔디언 16 bit 부호 있는 정수다. `reshape(bscan, 4096, N)'`으로 나누므로 파형
//! 하나가 4,096표본이고, 파일에는 첫 파형의 표본 4,096개, 다음 파형의 표본 4,096개 순서로
//! 들어 있다. 파형 수 N은 파일 크기로 가린다.
//!
//! | 파일 크기 | 배열 모드 | 장비 구성 |
//! |---|---|---|
//! | 4096 × 28 × 2 | linear | A1040 MIRA 3D |
//! | 4096 × 496 × 2 | matrix | A1040 MIRA 3D |
//! | 4096 × 120 × 2 | linear | A1040 MIRA 3D PRO |
//! | 4096 × 2016 × 2 | matrix | A1040 MIRA 3D PRO |
//!
//! `vel_data.bin`(90쪽). 같은 방법으로 읽는다. A1040 MIRA 3D는 배열 모드와 상관없이 파형이
//! 28개이고 PRO는 120개다.
//!
//! `saft_data.bin`(89–90쪽). 리틀 엔디언 32 bit 실수다. 선형 모드는
//! `reshape(bscan, frame_width, frame_height)`인 B-스캔 하나이고, 행렬 모드는
//! `reshape(bscan, frame_width, frame_height, n)`인 B-스캔 여러 장이다.
//!
//! 모드(26.2절, 90–91쪽). B-Scan과 C-Det 모드의 폴더는 위와 같다. MAP 모드의 폴더에는
//! `reporting`, `config.m3d`, `params.txt`와 `X_Y`(X, Y = 1, 2, …) 이름의 하위 폴더가 있고,
//! 하위 폴더마다 그 위치의 `raw_data.bin`, `saft_data.bin`, `vel_data.bin`이 있다.
//!
//! 탐촉자(21.1절, 60–62쪽). A1040 MIRA 3D의 탐촉자는 32개이고 그림 9에서 8열 4행이다. 주소는
//! `열.행`이고 1.1이 장비의 왼쪽 위다. 열 번호는 왼쪽에서 오른쪽으로, 행 번호는 위에서 아래로
//! 커진다. 선형 모드에서는 한 열의 네 개가 함께 송신하고 행렬 모드에서는 하나가 송신한다.
//!
//! # 설명서에 없어서 가정한 것
//!
//! 호출하는 쪽이 값을 주어야 하는 것([`MiraAssumptions`]). 기본값은 두지 않았다.
//!
//! - 표본화 주파수. 설명서는 기술 사양을 보증서 3장 "Main Technical Specifications"에
//!   미룬다(14장, 37쪽).
//! - 열 사이와 행 사이의 간격.
//! - 파의 종류.
//! - 행렬 모드에서 소자에 번호를 매기는 순서([`MiraElementOrder`]).
//!
//! 이 모듈이 정해 둔 것([`FIXED_ASSUMPTIONS`]).
//!
//! - 파형 수 28과 496을 각각 8개 열과 32개 소자에서 서로 다른 둘을 고르는 조합의 수로 보았다.
//!   설명서는 파형 수만 적는다.
//! - 파형이 놓인 순서를 송신 번호가 작은 쌍부터, 같은 송신 안에서는 수신 번호가 작은 쌍부터로
//!   보았다([`PairSet::UpperTriangle`]).
//! - 선형 모드에서 한 열을 그 열의 가운데에 놓인 소자 하나로 보았다.
//! - 열 번호가 커지는 쪽을 +X, 행 번호가 커지는 쪽을 +Y로 놓았다.
//! - 첫 표본의 시각을 송신한 시각으로 보았다. 트리거 지연이 0이다.
//!
//! `params.txt`를 읽을 때의 가정.
//!
//! - 표의 한 행이 파일의 한 줄이다. 줄 끝은 LF와 CRLF를 모두 받는다.
//! - 이름과 값은 첫 `:`에서 나눈다. 이름과 단위는 대소문자를 가리지 않는다.
//! - 참과 거짓은 `true`와 `false`다. 설명서에는 `true`만 나온다.
//! - 표에 없는 이름은 버리지 않고 글 그대로 [`MiraSettings::extra`]에 둔다.
//! - 단위가 설명서와 다르면 읽지 않는다. 장비 앱에 미터법과 그 밖의 단위를 바꾸는 설정이
//!   있는데(23장, 69쪽) 그때 파일이 어떻게 달라지는지 설명서에 없다.
//!
//! 그 밖의 가정.
//!
//! - `config.m3d`는 없어도 된다. 있으면 JSON인지만 확인하고 글 그대로 돌려준다.
//! - `vel_data.bin`은 없어도 된다.
//! - 한 폴더에 `raw_data.bin`과 `X_Y` 하위 폴더가 함께 있으면 읽지 않는다.
//!
//! # 읽지 않는 것
//!
//! - `version`이 [`SUPPORTED_VERSIONS`]에 없는 폴더.
//! - A1040 MIRA 3D PRO 구성(파형 120개와 2,016개). 설명서가 두 대를 이은 배열의 배치를 알려
//!   주지 않고, 이 구성을 "지금은 쓸 수 없다"고 적는다(23장, 68쪽).
//! - `saft_data.bin`과 `reporting` 폴더. 원시 파형에서 다시 만들 수 있는 결과다.
//!
//! MAP 모드의 측정 간격(Step X, Step Y; 19.1절, 54쪽)은 `params.txt`의 표에 없다. 그래서 맵
//! 위치의 번호만 돌려주고 스캔의 자리는 비워 둔다.

use std::path::{Path, PathBuf};

use contomo_core::{
    Element, Explain, Hertz, Message, Meters, MetersPerSecond, PairSet, Position, ProbeGeometry,
    RawFrame, Scan, Seconds, WaveMode,
};

/// 읽을 수 있는 형식 버전. 설명서 87쪽에 나오는 값이다.
pub const SUPPORTED_VERSIONS: &[&str] = &["1.1"];

/// 파형 하나의 표본 수(설명서 89쪽)
pub const SAMPLES_PER_WAVEFORM: u32 = 4096;

/// 탐촉자 배열의 열 수(설명서 61쪽 그림 9)
pub const COLUMNS: u16 = 8;

/// 탐촉자 배열의 행 수(설명서 61쪽 그림 9)
pub const ROWS: u16 = 4;

/// 호출하는 쪽이 고를 수 없게 이 모듈이 정해 둔 가정
pub const FIXED_ASSUMPTIONS: &[&str] = &[
    "파형 수 28과 496을 8개 열과 32개 소자에서 서로 다른 둘을 고르는 조합의 수로 보았다.",
    "파형의 순서를 송신 번호가 작은 쌍부터, 같은 송신 안에서는 수신 번호가 작은 쌍부터로 보았다.",
    "선형 모드에서 한 열을 그 열의 가운데에 놓인 소자 하나로 보았다.",
    "열 번호가 커지는 쪽을 +X, 행 번호가 커지는 쪽을 +Y로 놓았다.",
    "첫 표본의 시각을 송신한 시각으로 보았다.",
];

const PARAMS_FILE: &str = "params.txt";
const CONFIG_FILE: &str = "config.m3d";
const RAW_FILE: &str = "raw_data.bin";
const VELOCITY_FILE: &str = "vel_data.bin";

/// `vel_data.bin`의 파형 수. A1040 MIRA 3D는 배열 모드와 상관없이 같다(설명서 90쪽).
const VELOCITY_WAVEFORMS: u32 = 28;
/// A1040 MIRA 3D PRO의 `raw_data.bin` 파형 수(설명서 89쪽)
const PRO_WAVEFORMS: [u32; 2] = [120, 2016];

#[derive(Debug, thiserror::Error)]
pub enum MiraError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: 폴더가 아니다. MIRA 3D가 측정 하나를 저장한 폴더를 고른다")]
    NotAFolder { path: PathBuf },
    #[error(
        "{path}: 파일이 없다. MIRA 3D가 저장한 측정 폴더를 빠진 파일 없이 통째로 옮겼는지 확인한다"
    )]
    MissingFile { path: PathBuf },
    #[error(
        "{path}: raw_data.bin도 X_Y 꼴 이름의 맵 위치 폴더도 없다. MIRA 3D 측정 폴더가 아니거나 원시 파형이 빠졌다"
    )]
    NoRawData { path: PathBuf },
    #[error("{path}: 글로 읽을 수 없다. ASCII나 UTF-8이 아니다")]
    NotText { path: PathBuf },
    #[error(
        "{path}: version 줄이 없어 형식 버전을 알 수 없다. 읽을 수 있는 버전은 {supported}이다"
    )]
    MissingVersion { path: PathBuf, supported: String },
    #[error(
        "{path}: 형식 버전 \"{found}\"는 읽지 않는다. 읽을 수 있는 버전은 {supported}이다. 버전이 다르면 값의 뜻이 다를 수 있어 열지 않았다"
    )]
    UnsupportedVersion {
        path: PathBuf,
        found: String,
        supported: String,
    },
    #[error("{path}: {line}번째 줄 \"{text}\"가 \"이름 : 값\" 꼴이 아니다")]
    BadParamLine {
        path: PathBuf,
        line: usize,
        text: String,
    },
    #[error("{path}: {line}번째 줄 {name}의 값 \"{value}\"는 {expected}로 읽을 수 없다")]
    BadParamValue {
        path: PathBuf,
        line: usize,
        name: String,
        value: String,
        expected: &'static str,
    },
    #[error(
        "{path}: {line}번째 줄 {name}의 단위 표기가 \"{found}\"인데 설명서에는 \"{expected}\"로 나온다. 장비 앱의 단위 설정이 미터법이 아니면 미터법으로 바꾸어 다시 저장한다"
    )]
    UnexpectedUnit {
        path: PathBuf,
        line: usize,
        name: String,
        found: String,
        expected: &'static str,
    },
    #[error("{path}: {line}번째 줄의 {name}은 앞에서 이미 나왔다")]
    DuplicateParam {
        path: PathBuf,
        line: usize,
        name: String,
    },
    #[error(
        "{path}: operating frequency [kHz] 값이 없거나 0 이하여서 배열의 공칭 주파수를 정할 수 없다"
    )]
    MissingFrequency { path: PathBuf },
    #[error("{path}: JSON으로 읽을 수 없다({source})")]
    ConfigJson {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error(
        "{path}: 크기가 {bytes} byte다. 원시 파형 파일은 4,096표본 16 bit 파형 28개(선형 모드, 229,376 byte)나 496개(행렬 모드, 4,063,232 byte)여야 한다. 파일이 잘렸거나 다른 형식이다"
    )]
    BadRawSize { path: PathBuf, bytes: u64 },
    #[error(
        "{path}: 크기가 {bytes} byte다. 음속 측정 파형 파일은 4,096표본 16 bit 파형 28개(229,376 byte)여야 한다. 파일이 잘렸거나 다른 형식이다"
    )]
    BadVelocitySize { path: PathBuf, bytes: u64 },
    #[error(
        "{path}: 파형이 {waveforms}개인 A1040 MIRA 3D PRO 구성의 파일이다. 두 대를 이은 배열의 배치가 설명서에 없어 읽지 않는다"
    )]
    UnsupportedInstrument { path: PathBuf, waveforms: u32 },
    #[error("가정한 값을 쓸 수 없다: {reason}")]
    BadAssumption { reason: Message },
    #[error("{path}: {reason}")]
    Invalid { path: PathBuf, reason: Message },
}

/// `BadParamValue`의 `expected`(읽으려던 꼴)의 영어
fn expected_english(expected: &str) -> &'static str {
    match expected {
        "수" => "a number",
        "0 이상의 정수" => "a non-negative integer",
        "true나 false" => "true or false",
        "글" => "text",
        _ => "the expected kind of value",
    }
}

impl Explain for MiraError {
    fn english(&self) -> String {
        match self {
            Self::Io { path, source } => format!("{}: {}", path.display(), source.english()),
            Self::NotAFolder { path } => format!(
                "{}: this is not a folder. Choose a folder in which MIRA 3D saved one measurement.",
                path.display()
            ),
            Self::MissingFile { path } => format!(
                "{}: the file is missing. Check that the measurement folder saved by MIRA 3D was copied whole, with no files left out.",
                path.display()
            ),
            Self::NoRawData { path } => format!(
                "{}: there is neither raw_data.bin nor a map position folder named like X_Y. This is not a MIRA 3D measurement folder, or the raw waveforms are missing.",
                path.display()
            ),
            Self::NotText { path } => format!(
                "{}: cannot be read as text. It is neither ASCII nor UTF-8.",
                path.display()
            ),
            Self::MissingVersion { path, supported } => format!(
                "{}: the format version is unknown because there is no version line. Readable versions: {supported}.",
                path.display()
            ),
            Self::UnsupportedVersion {
                path,
                found,
                supported,
            } => format!(
                "{}: format version \"{found}\" is not read. Readable versions: {supported}. The file was not opened because values may mean something else in another version.",
                path.display()
            ),
            Self::BadParamLine { path, line, text } => format!(
                "{}: line {line} \"{text}\" is not of the form \"name : value\".",
                path.display()
            ),
            Self::BadParamValue {
                path,
                line,
                name,
                value,
                expected,
            } => format!(
                "{}: the value \"{value}\" of {name} on line {line} cannot be read as {}.",
                path.display(),
                expected_english(expected)
            ),
            Self::UnexpectedUnit {
                path,
                line,
                name,
                found,
                expected,
            } => format!(
                "{}: the unit of {name} on line {line} is \"{found}\", but the manual gives \"{expected}\". If the unit setting of the instrument app is not metric, switch it to metric and save again.",
                path.display()
            ),
            Self::DuplicateParam { path, line, name } => format!(
                "{}: {name} on line {line} already appeared earlier.",
                path.display()
            ),
            Self::MissingFrequency { path } => format!(
                "{}: the operating frequency [kHz] value is missing or not above 0, so the nominal frequency of the array cannot be set.",
                path.display()
            ),
            Self::ConfigJson { path, source } => {
                format!("{}: cannot be read as JSON ({source})", path.display())
            }
            Self::BadRawSize { path, bytes } => format!(
                "{}: the size is {bytes} bytes. A raw waveform file must hold 28 (linear mode, 229,376 bytes) or 496 (matrix mode, 4,063,232 bytes) 16-bit waveforms of 4,096 samples. The file is truncated or in another format.",
                path.display()
            ),
            Self::BadVelocitySize { path, bytes } => format!(
                "{}: the size is {bytes} bytes. A velocity waveform file must hold 28 16-bit waveforms of 4,096 samples (229,376 bytes). The file is truncated or in another format.",
                path.display()
            ),
            Self::UnsupportedInstrument { path, waveforms } => format!(
                "{}: this file is from an A1040 MIRA 3D PRO configuration with {waveforms} waveforms. It is not read because the manual does not describe the layout of an array made of two joined units.",
                path.display()
            ),
            Self::BadAssumption { reason } => {
                format!("The assumed value cannot be used: {}", reason.en)
            }
            Self::Invalid { path, reason } => format!("{}: {}", path.display(), reason.en),
        }
    }
}

/// 배열 모드. `raw_data.bin`의 크기로 가린다(설명서 89쪽).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiraArrayMode {
    /// 한 열의 네 개가 함께 송신한다. 파형이 28개다.
    Linear,
    /// 하나씩 송신한다. 파형이 496개다.
    Matrix,
}

impl MiraArrayMode {
    /// `raw_data.bin`에 든 파형의 수
    pub const fn waveforms(self) -> u32 {
        match self {
            Self::Linear => 28,
            Self::Matrix => 496,
        }
    }

    /// 화면과 기록에 쓰는 이름
    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "선형",
            Self::Matrix => "행렬",
        }
    }
}

/// MAP 모드의 측정 위치. 하위 폴더 이름 `X_Y`의 두 수이며 1부터 센다(설명서 91쪽).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MiraMapPosition {
    pub x: u32,
    pub y: u32,
}

/// MAP 모드에서 `params.txt`가 위치마다 적어 둔 값(설명서 88쪽)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MiraMapResult {
    pub position: MiraMapPosition,
    /// `(X,Y) computed velocity [m/s]`
    pub computed_velocity: Option<MetersPerSecond>,
    /// `(X,Y) computed delay [smp]`. 단위가 표본이다.
    pub computed_delay_samples: Option<f64>,
}

/// 설명서의 표에 없는 `params.txt`의 줄. 뜻을 모르므로 글 그대로 둔다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MiraExtraParam {
    /// 1부터 세는 줄 번호
    pub line: usize,
    /// `:` 앞의 글
    pub key: String,
    /// `:` 뒤의 글
    pub value: String,
}

/// `params.txt`의 매개변수(설명서 87–88쪽). 파일에 없는 값은 `None`이다.
///
/// 설명서는 여러 값의 뜻을 47쪽(B-Scan의 주 매개변수)으로 미루는데, 그 표(48쪽)에 풀이가 없는
/// 값은 아래에 "풀이가 없다"고 적었다.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MiraSettings {
    /// `analog gain [dB]`. A/D 변환 앞에서 건 이득이다.
    pub analog_gain_db: Option<f64>,
    /// `operating frequency [kHz]`. 송신 펄스의 주파수다.
    pub operating_frequency: Option<Hertz>,
    /// `period count`. 설명서 48쪽의 "Transmitter pulse sequence"로 보이나 풀이가 없다.
    pub period_count: Option<f64>,
    /// `tgc [dB/mus]`. 아날로그 TGC의 기울기이며 단위가 dB/µs다.
    pub tgc_db_per_us: Option<f64>,
    /// `tgc delay [mus]`. TGC 곡선이 시작하는 시각이다.
    pub tgc_delay: Option<Seconds>,
    /// `material velocity [m/s]`. 사용자가 넣은 음속이다.
    pub material_velocity: Option<MetersPerSecond>,
    /// `dpy delay [mus]`. 설명서는 "DPY-delay in µs"라고만 적는다.
    pub dpy_delay: Option<Seconds>,
    /// `filter bandwidth [kHz]`. 중심이 동작 주파수인 디지털 필터의 대역폭이다.
    pub filter_bandwidth: Option<Hertz>,
    /// `sw compensation`. 풀이가 없다.
    pub sw_compensation: Option<bool>,
    /// `compute velocity`. 풀이가 없다.
    pub compute_velocity: Option<bool>,
    /// `image smoothing`. 보기 값은 `medium`이다. 풀이가 없어 글 그대로 둔다.
    pub image_smoothing: Option<String>,
    /// `color gain [dB]`. 풀이가 없다.
    pub color_gain_db: Option<f64>,
    /// `frame width [pt]`. B-스캔의 가로 화소 수다.
    pub frame_width_px: Option<u32>,
    /// `frame height [pt]`. B-스캔의 세로 화소 수다.
    pub frame_height_px: Option<u32>,
    /// `frame count`. 행렬 모드에서 B-스캔의 수다.
    pub frame_count: Option<u32>,
    /// `frame step [mm]`. 행렬 모드에서 B-스캔 사이의 간격이다.
    pub frame_step: Option<Meters>,
    /// `frame left [mm]`. B-스캔의 왼쪽 끝이다.
    pub frame_left: Option<Meters>,
    /// `frame right [mm]`. B-스캔의 오른쪽 끝이다.
    pub frame_right: Option<Meters>,
    /// `frame top [mm]`. B-스캔의 위쪽 끝이다.
    pub frame_top: Option<Meters>,
    /// `frame bottom [mm]`. B-스캔의 아래쪽 끝이다.
    pub frame_bottom: Option<Meters>,
    /// `computed velocity [m/s]`. 장비가 추정한 음속이다.
    pub computed_velocity: Option<MetersPerSecond>,
    /// `computed delay [smp]`. 설명서는 "DPY-delay in samples"라고만 적는다.
    pub computed_delay_samples: Option<f64>,
    /// MAP 모드에서 위치마다 적힌 값. 파일에 나온 순서다.
    pub map_results: Vec<MiraMapResult>,
    /// 설명서의 표에 없는 줄
    pub extra: Vec<MiraExtraParam>,
}

impl MiraSettings {
    /// 맵 위치 하나에 적힌 값
    pub fn map_result(&self, position: MiraMapPosition) -> Option<&MiraMapResult> {
        self.map_results.iter().find(|r| r.position == position)
    }

    fn map_result_mut(&mut self, position: MiraMapPosition) -> &mut MiraMapResult {
        let index = match self.map_results.iter().position(|r| r.position == position) {
            Some(index) => index,
            None => {
                self.map_results.push(MiraMapResult {
                    position,
                    computed_velocity: None,
                    computed_delay_samples: None,
                });
                self.map_results.len() - 1
            }
        };
        &mut self.map_results[index]
    }
}

/// 한 자리에서 잰 원시 데이터. 설명서가 정한 대로만 읽은 것이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MiraRawRecord {
    /// MAP 모드의 위치. B-Scan과 C-Det 모드에서는 `None`이다.
    pub position: Option<MiraMapPosition>,
    pub array_mode: MiraArrayMode,
    /// `raw_data.bin`의 표본. `[파형][표본]` 순서이고 파형 하나가 4,096표본이다.
    pub raw: Vec<i16>,
    /// `vel_data.bin`의 표본. 파형 28개이며 파일이 없으면 `None`이다.
    pub velocity: Option<Vec<i16>>,
}

/// 설명서가 정한 대로만 읽은 측정 폴더. 가정한 값이 들어 있지 않다.
#[derive(Clone, Debug, PartialEq)]
pub struct MiraFolder {
    pub path: PathBuf,
    /// `params.txt`의 `version`
    pub version: String,
    pub settings: MiraSettings,
    /// `config.m3d`의 글. 항목이 설명서에 없어 풀지 않는다. 파일이 없으면 `None`이다.
    pub config_m3d: Option<String>,
    /// B-Scan과 C-Det 모드는 하나, MAP 모드는 위치마다 하나다. 맵은 X, Y 순으로 늘어놓는다.
    pub records: Vec<MiraRawRecord>,
}

/// 행렬 모드에서 소자에 번호를 매기는 순서. 설명서에 없다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiraElementOrder {
    /// 1.1, 2.1, …, 8.1, 1.2, … 순서. 한 행을 다 센 뒤 다음 행으로 간다.
    RowMajor,
    /// 1.1, 1.2, 1.3, 1.4, 2.1, … 순서. 한 열을 다 센 뒤 다음 열로 간다.
    ColumnMajor,
}

/// 설명서에 없어서 호출하는 쪽이 정해 주어야 하는 값.
///
/// 장비의 값은 보증서 3장 "Main Technical Specifications"나 제조사 자료에서 확인한다(설명서
/// 37쪽). 근거 없이 채운 값으로 만든 영상은 깊이와 위치가 틀린다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MiraAssumptions {
    /// 파형의 표본화 주파수
    pub sample_rate: Hertz,
    /// 이웃한 열 사이의 간격
    pub column_pitch: Meters,
    /// 이웃한 행 사이의 간격. 선형 모드에서는 쓰지 않는다.
    pub row_pitch: Meters,
    /// 파의 종류
    pub wave: WaveMode,
    /// 행렬 모드의 소자 번호 순서. 선형 모드에서는 쓰지 않는다.
    pub element_order: MiraElementOrder,
}

impl MiraAssumptions {
    fn validate(&self) -> Result<(), MiraError> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        let bad = |ko: &str, en: &str, value: f64| MiraError::BadAssumption {
            reason: Message::new(
                format!("{ko} 값이 {value}이다. 0보다 큰 유한한 값이어야 한다"),
                format!("the {en} is {value}. It must be a finite value greater than 0"),
            ),
        };
        if !positive(self.sample_rate.value()) {
            return Err(bad(
                "표본화 주파수[Hz]",
                "sampling rate [Hz]",
                self.sample_rate.value(),
            ));
        }
        if !positive(self.column_pitch.value()) {
            return Err(bad(
                "열 간격[m]",
                "column pitch [m]",
                self.column_pitch.value(),
            ));
        }
        if !positive(self.row_pitch.value()) {
            return Err(bad("행 간격[m]", "row pitch [m]", self.row_pitch.value()));
        }
        Ok(())
    }

    /// 배열 모드에 맞는 배열 기하. 쌍의 수가 그 모드의 파형 수와 같다.
    pub fn geometry(
        &self,
        array_mode: MiraArrayMode,
        nominal_freq: Hertz,
    ) -> Result<ProbeGeometry, MiraError> {
        self.validate()?;
        let geometry = match (array_mode, self.element_order) {
            (MiraArrayMode::Linear, _) => {
                ProbeGeometry::linear(COLUMNS, self.column_pitch, self.wave, nominal_freq)
            }
            (MiraArrayMode::Matrix, MiraElementOrder::RowMajor) => ProbeGeometry::matrix(
                COLUMNS,
                ROWS,
                self.column_pitch,
                self.row_pitch,
                self.wave,
                nominal_freq,
            ),
            (MiraArrayMode::Matrix, MiraElementOrder::ColumnMajor) => {
                let centered = |i: u16, n: u16, pitch: Meters| {
                    pitch * (f64::from(i) - 0.5 * (f64::from(n) - 1.0))
                };
                let elements = (0..COLUMNS)
                    .flat_map(|column| {
                        (0..ROWS).map(move |row| Element {
                            position: Position {
                                x: centered(column, COLUMNS, self.column_pitch),
                                y: centered(row, ROWS, self.row_pitch),
                                z: Meters::ZERO,
                            },
                        })
                    })
                    .collect();
                ProbeGeometry::new(elements, PairSet::UpperTriangle, self.wave, nominal_freq)
            }
        };
        geometry.map_err(|e| MiraError::BadAssumption {
            reason: Message::of(&e),
        })
    }
}

/// 한 자리에서 잰 측정. 프레임의 표본화 주파수와 배열 기하는 가정한 값으로 만들었다.
#[derive(Clone, Debug, PartialEq)]
pub struct MiraRecord {
    /// MAP 모드의 위치. B-Scan과 C-Det 모드에서는 `None`이다.
    pub position: Option<MiraMapPosition>,
    pub array_mode: MiraArrayMode,
    /// `raw_data.bin`의 파형. 표본은 파일의 값 그대로다.
    pub frame: RawFrame,
    /// 가정한 값으로 만든 배열 기하
    pub geometry: ProbeGeometry,
    /// `vel_data.bin`의 파형 28개. 어느 쌍의 파형인지는 설명서에 없다.
    pub velocity_frame: Option<RawFrame>,
}

/// 가져온 측정. 설명서대로 읽은 내용에 가정한 값을 입힌 것이다.
#[derive(Clone, Debug, PartialEq)]
pub struct MiraMeasurement {
    pub path: PathBuf,
    /// `params.txt`의 `version`
    pub version: String,
    pub settings: MiraSettings,
    /// `config.m3d`의 글. 파일이 없으면 `None`이다.
    pub config_m3d: Option<String>,
    /// 프레임과 배열 기하를 만드는 데 쓴 가정
    pub assumptions: MiraAssumptions,
    /// B-Scan과 C-Det 모드는 하나, MAP 모드는 위치마다 하나다.
    pub records: Vec<MiraRecord>,
}

impl MiraFolder {
    /// 가정한 값을 입혀 프레임과 배열 기하를 만든다.
    pub fn with_assumptions(
        self,
        assumptions: &MiraAssumptions,
    ) -> Result<MiraMeasurement, MiraError> {
        assumptions.validate()?;
        let nominal_freq = self
            .settings
            .operating_frequency
            .filter(|f| f.is_finite() && f.value() > 0.0)
            .ok_or_else(|| MiraError::MissingFrequency {
                path: self.path.join(PARAMS_FILE),
            })?;
        let gain_db = self.settings.analog_gain_db;
        let frame = |path: PathBuf, seq: usize, waveforms: u32, samples: Vec<i16>| {
            RawFrame::new(
                seq as u64,
                waveforms,
                SAMPLES_PER_WAVEFORM,
                assumptions.sample_rate,
                samples,
            )
            .map_err(|e| MiraError::Invalid {
                path,
                reason: Message::of(&e),
            })
        };

        let mut records = Vec::with_capacity(self.records.len());
        for (seq, record) in self.records.into_iter().enumerate() {
            let dir = record_dir(&self.path, record.position);
            let velocity_frame = record
                .velocity
                .map(|samples| frame(dir.join(VELOCITY_FILE), seq, VELOCITY_WAVEFORMS, samples))
                .transpose()?;
            let raw = frame(
                dir.join(RAW_FILE),
                seq,
                record.array_mode.waveforms(),
                record.raw,
            )?;
            records.push(MiraRecord {
                position: record.position,
                array_mode: record.array_mode,
                // analog gain은 B-스캔 매개변수다. 음속 측정 파형에도 걸렸는지는 설명서에 없다
                frame: match gain_db {
                    Some(gain) => raw.with_gain_db(gain as f32),
                    None => raw,
                },
                geometry: assumptions.geometry(record.array_mode, nominal_freq)?,
                velocity_frame,
            });
        }
        Ok(MiraMeasurement {
            path: self.path,
            version: self.version,
            settings: self.settings,
            config_m3d: self.config_m3d,
            assumptions: *assumptions,
            records,
        })
    }
}

impl MiraMeasurement {
    /// 이 측정에 들어간 가정을 모두 적은 문장. 화면과 기록에 그대로 쓴다.
    pub fn assumed(&self) -> Vec<String> {
        let a = &self.assumptions;
        let wave = match a.wave {
            WaveMode::Shear => "횡파",
            WaveMode::Longitudinal => "종파",
        };
        let order = match a.element_order {
            MiraElementOrder::RowMajor => "행을 따라(1.1, 2.1, …)",
            MiraElementOrder::ColumnMajor => "열을 따라(1.1, 1.2, …)",
        };
        let mut list = vec![
            format!(
                "표본화 주파수를 {:.3} kHz로 놓았다.",
                a.sample_rate.as_khz()
            ),
            format!(
                "열 간격을 {:.2} mm, 행 간격을 {:.2} mm로 놓았다.",
                a.column_pitch.as_mm(),
                a.row_pitch.as_mm()
            ),
            format!("파의 종류를 {wave}로 놓았다."),
            format!("행렬 모드의 소자 번호를 {order} 매겼다."),
        ];
        list.extend(FIXED_ASSUMPTIONS.iter().map(|&s| s.to_owned()));
        list
    }

    /// 다른 스캔처럼 열 수 있게 스캔으로 바꾼다. 자리와 교정은 비워 둔다.
    ///
    /// 이름은 폴더 이름이고 MAP 모드에서는 뒤에 `(X,Y)`가 붙는다. 메모에 가정한 값을 적는다.
    pub fn into_scans(self) -> Vec<Scan> {
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "MIRA 3D".to_owned());
        let a = self.assumptions;
        let version = self.version;
        self.records
            .into_iter()
            .map(|record| Scan {
                label: match record.position {
                    Some(at) => format!("{name} ({},{})", at.x, at.y),
                    None => name.clone(),
                },
                note: format!(
                    "A1040 MIRA 3D 측정 폴더에서 가져왔다(형식 버전 {version}, {} 모드). \
                     표본화 주파수 {:.3} kHz, 열 간격 {:.2} mm, 행 간격 {:.2} mm, \
                     소자와 쌍의 순서는 설명서에 없어 가정한 값이다.",
                    record.array_mode.label(),
                    a.sample_rate.as_khz(),
                    a.column_pitch.as_mm(),
                    a.row_pitch.as_mm(),
                ),
                frame: record.frame,
                geometry: record.geometry,
                placement: None,
                calibration: None,
            })
            .collect()
    }

    /// [`MiraMeasurement::into_scans`]와 같되 측정을 남겨 둔다.
    pub fn to_scans(&self) -> Vec<Scan> {
        self.clone().into_scans()
    }
}

/// 측정 폴더를 설명서가 정한 대로만 읽는다. 가정이 들어가지 않는다.
pub fn read_folder(path: &Path) -> Result<MiraFolder, MiraError> {
    if !path.is_dir() {
        return Err(MiraError::NotAFolder {
            path: path.to_owned(),
        });
    }
    let params_path = path.join(PARAMS_FILE);
    let text = into_text(&params_path, read_file(&params_path)?)?;
    // 버전을 모르면 다른 줄을 어떻게 읽을지도 모른다. 그래서 버전부터 본다
    let version = check_version(&params_path, &text)?;
    let settings = parse_params(&params_path, &text)?;
    let config_m3d = read_config(&path.join(CONFIG_FILE))?;
    let records = read_records(path)?;
    Ok(MiraFolder {
        path: path.to_owned(),
        version,
        settings,
        config_m3d,
        records,
    })
}

/// 측정 폴더를 읽고 가정한 값을 입힌다.
///
/// 표본화 주파수와 배열의 간격처럼 설명서에 없는 값은 `assumptions`로 받는다.
pub fn import_folder(
    path: &Path,
    assumptions: &MiraAssumptions,
) -> Result<MiraMeasurement, MiraError> {
    // 큰 파일을 읽기 전에 쓸 수 없는 값을 먼저 걸러 낸다
    assumptions.validate()?;
    read_folder(path)?.with_assumptions(assumptions)
}

fn record_dir(folder: &Path, position: Option<MiraMapPosition>) -> PathBuf {
    match position {
        Some(at) => folder.join(format!("{}_{}", at.x, at.y)),
        None => folder.to_owned(),
    }
}

fn io_error(path: &Path, source: std::io::Error) -> MiraError {
    if source.kind() == std::io::ErrorKind::NotFound {
        MiraError::MissingFile {
            path: path.to_owned(),
        }
    } else {
        MiraError::Io {
            path: path.to_owned(),
            source,
        }
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>, MiraError> {
    std::fs::read(path).map_err(|source| io_error(path, source))
}

fn into_text(path: &Path, bytes: Vec<u8>) -> Result<String, MiraError> {
    let text = String::from_utf8(bytes).map_err(|_| MiraError::NotText {
        path: path.to_owned(),
    })?;
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

fn supported_versions() -> String {
    SUPPORTED_VERSIONS.join(", ")
}

/// 한 줄을 첫 `:`에서 이름과 값으로 나눈다.
fn split_param(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(':')?;
    Some((key.trim(), value.trim()))
}

fn check_version(path: &Path, text: &str) -> Result<String, MiraError> {
    let found = text
        .lines()
        .filter_map(split_param)
        .find(|(key, _)| key.eq_ignore_ascii_case("version"))
        .map(|(_, value)| value)
        .ok_or_else(|| MiraError::MissingVersion {
            path: path.to_owned(),
            supported: supported_versions(),
        })?;
    if SUPPORTED_VERSIONS.contains(&found) {
        Ok(found.to_owned())
    } else {
        Err(MiraError::UnsupportedVersion {
            path: path.to_owned(),
            found: found.to_owned(),
            supported: supported_versions(),
        })
    }
}

/// 이름 앞의 `(X,Y)`를 떼어 낸다.
fn map_prefix(key: &str) -> Option<(MiraMapPosition, &str)> {
    let (inner, rest) = key.strip_prefix('(')?.split_once(')')?;
    let (x, y) = inner.split_once(',')?;
    let position = MiraMapPosition {
        x: x.trim().parse().ok()?,
        y: y.trim().parse().ok()?,
    };
    Some((position, rest.trim()))
}

/// `:` 앞의 글을 맵 위치, 이름, 단위로 나눈다. 이름은 소문자로 바꾸고 빈칸을 하나로 줄인다.
fn parse_key(key: &str) -> (Option<MiraMapPosition>, String, Option<&str>) {
    let (position, rest) = match map_prefix(key) {
        Some((position, rest)) => (Some(position), rest),
        None => (None, key),
    };
    let (name, unit) = match rest.strip_suffix(']').and_then(|r| r.rsplit_once('[')) {
        Some((name, unit)) => (name, Some(unit.trim())),
        None => (rest, None),
    };
    let name = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    (position, name, unit)
}

/// `params.txt`의 한 줄
struct Field<'a> {
    path: &'a Path,
    line: usize,
    name: &'a str,
    unit: Option<&'a str>,
    value: &'a str,
}

impl Field<'_> {
    fn check_unit(&self, expected: Option<&'static str>) -> Result<(), MiraError> {
        let same = match (self.unit, expected) {
            (None, None) => true,
            (Some(found), Some(expected)) => found.eq_ignore_ascii_case(expected),
            _ => false,
        };
        if same {
            Ok(())
        } else {
            Err(MiraError::UnexpectedUnit {
                path: self.path.to_owned(),
                line: self.line,
                name: self.name.to_owned(),
                found: self.unit.unwrap_or_default().to_owned(),
                expected: expected.unwrap_or_default(),
            })
        }
    }

    fn bad_value(&self, expected: &'static str) -> MiraError {
        MiraError::BadParamValue {
            path: self.path.to_owned(),
            line: self.line,
            name: self.name.to_owned(),
            value: self.value.chars().take(40).collect(),
            expected,
        }
    }

    fn number(&self, unit: Option<&'static str>) -> Result<f64, MiraError> {
        self.check_unit(unit)?;
        self.value
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| self.bad_value("수"))
    }

    fn count(&self, unit: Option<&'static str>) -> Result<u32, MiraError> {
        self.check_unit(unit)?;
        self.value
            .parse()
            .map_err(|_| self.bad_value("0 이상의 정수"))
    }

    fn boolean(&self) -> Result<bool, MiraError> {
        self.check_unit(None)?;
        if self.value.eq_ignore_ascii_case("true") {
            Ok(true)
        } else if self.value.eq_ignore_ascii_case("false") {
            Ok(false)
        } else {
            Err(self.bad_value("true나 false"))
        }
    }

    fn text(&self) -> Result<String, MiraError> {
        self.check_unit(None)?;
        if self.value.is_empty() {
            Err(self.bad_value("글"))
        } else {
            Ok(self.value.to_owned())
        }
    }

    fn put<T>(&self, slot: &mut Option<T>, value: T) -> Result<(), MiraError> {
        if slot.is_some() {
            return Err(MiraError::DuplicateParam {
                path: self.path.to_owned(),
                line: self.line,
                name: self.name.to_owned(),
            });
        }
        *slot = Some(value);
        Ok(())
    }
}

fn parse_params(path: &Path, text: &str) -> Result<MiraSettings, MiraError> {
    let mut s = MiraSettings::default();
    let mut version_seen = None;
    for (index, raw_line) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((key, value)) = split_param(trimmed) else {
            return Err(MiraError::BadParamLine {
                path: path.to_owned(),
                line,
                text: trimmed.chars().take(60).collect(),
            });
        };
        let (position, name, unit) = parse_key(key);
        let f = Field {
            path,
            line,
            name: &name,
            unit,
            value,
        };
        let khz = Some("kHz");
        let us = Some("mus");
        let mm = Some("mm");
        let db = Some("dB");
        let pt = Some("pt");
        let mps = Some("m/s");
        match (position, name.as_str()) {
            // 값은 check_version이 이미 확인했다
            (None, "version") => {
                f.check_unit(None)?;
                f.put(&mut version_seen, ())?;
            }
            (None, "analog gain") => f.put(&mut s.analog_gain_db, f.number(db)?)?,
            (None, "operating frequency") => {
                f.put(&mut s.operating_frequency, Hertz::from_khz(f.number(khz)?))?
            }
            (None, "period count") => f.put(&mut s.period_count, f.number(None)?)?,
            (None, "tgc") => f.put(&mut s.tgc_db_per_us, f.number(Some("dB/mus"))?)?,
            (None, "tgc delay") => {
                f.put(&mut s.tgc_delay, Seconds::from_micros(f.number(us)?))?;
            }
            (None, "material velocity") => f.put(
                &mut s.material_velocity,
                MetersPerSecond::new(f.number(mps)?),
            )?,
            (None, "dpy delay") => {
                f.put(&mut s.dpy_delay, Seconds::from_micros(f.number(us)?))?;
            }
            (None, "filter bandwidth") => {
                f.put(&mut s.filter_bandwidth, Hertz::from_khz(f.number(khz)?))?;
            }
            (None, "sw compensation") => f.put(&mut s.sw_compensation, f.boolean()?)?,
            (None, "compute velocity") => f.put(&mut s.compute_velocity, f.boolean()?)?,
            (None, "image smoothing") => f.put(&mut s.image_smoothing, f.text()?)?,
            (None, "color gain") => f.put(&mut s.color_gain_db, f.number(db)?)?,
            (None, "frame width") => f.put(&mut s.frame_width_px, f.count(pt)?)?,
            (None, "frame height") => f.put(&mut s.frame_height_px, f.count(pt)?)?,
            (None, "frame count") => f.put(&mut s.frame_count, f.count(None)?)?,
            (None, "frame step") => {
                f.put(&mut s.frame_step, Meters::from_mm(f.number(mm)?))?;
            }
            (None, "frame left") => {
                f.put(&mut s.frame_left, Meters::from_mm(f.number(mm)?))?;
            }
            (None, "frame right") => {
                f.put(&mut s.frame_right, Meters::from_mm(f.number(mm)?))?;
            }
            (None, "frame top") => f.put(&mut s.frame_top, Meters::from_mm(f.number(mm)?))?,
            (None, "frame bottom") => {
                f.put(&mut s.frame_bottom, Meters::from_mm(f.number(mm)?))?;
            }
            (None, "computed velocity") => f.put(
                &mut s.computed_velocity,
                MetersPerSecond::new(f.number(mps)?),
            )?,
            (None, "computed delay") => {
                f.put(&mut s.computed_delay_samples, f.number(Some("smp"))?)?;
            }
            (Some(at), "computed velocity") => {
                let velocity = MetersPerSecond::new(f.number(mps)?);
                f.put(&mut s.map_result_mut(at).computed_velocity, velocity)?;
            }
            (Some(at), "computed delay") => {
                let delay = f.number(Some("smp"))?;
                f.put(&mut s.map_result_mut(at).computed_delay_samples, delay)?;
            }
            _ => s.extra.push(MiraExtraParam {
                line,
                key: key.to_owned(),
                value: value.to_owned(),
            }),
        }
    }
    Ok(s)
}

fn read_config(path: &Path) -> Result<Option<String>, MiraError> {
    let bytes = match read_file(path) {
        Ok(bytes) => bytes,
        Err(MiraError::MissingFile { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let text = into_text(path, bytes)?;
    serde_json::from_str::<serde::de::IgnoredAny>(&text).map_err(|source| {
        MiraError::ConfigJson {
            path: path.to_owned(),
            source,
        }
    })?;
    Ok(Some(text))
}

/// `X_Y` 꼴 이름을 읽는다. 두 수는 1부터 세고 앞에 0을 붙이지 않는다.
fn parse_position_name(name: &str) -> Option<MiraMapPosition> {
    let (x, y) = name.split_once('_')?;
    let number = |text: &str| {
        let value: u32 = text.parse().ok()?;
        (value >= 1 && value.to_string() == text).then_some(value)
    };
    Some(MiraMapPosition {
        x: number(x)?,
        y: number(y)?,
    })
}

fn map_positions(folder: &Path) -> Result<Vec<MiraMapPosition>, MiraError> {
    let entries = std::fs::read_dir(folder).map_err(|source| io_error(folder, source))?;
    let mut positions = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| io_error(folder, source))?;
        if !entry.path().is_dir() {
            continue;
        }
        if let Some(position) = entry.file_name().to_str().and_then(parse_position_name) {
            positions.push(position);
        }
    }
    positions.sort();
    Ok(positions)
}

fn read_records(folder: &Path) -> Result<Vec<MiraRawRecord>, MiraError> {
    let raw_here = folder.join(RAW_FILE).is_file();
    let positions = map_positions(folder)?;
    match (raw_here, positions.is_empty()) {
        (true, true) => Ok(vec![read_record(folder, None)?]),
        (false, false) => positions
            .into_iter()
            .map(|at| read_record(&record_dir(folder, Some(at)), Some(at)))
            .collect(),
        (false, true) => Err(MiraError::NoRawData {
            path: folder.to_owned(),
        }),
        (true, false) => Err(MiraError::Invalid {
            path: folder.to_owned(),
            reason: Message::new(
                "raw_data.bin과 X_Y 꼴 이름의 맵 위치 폴더가 함께 있다. 설명서의 B-Scan 폴더도 MAP 폴더도 아니어서 읽지 않는다",
                "raw_data.bin and map position folders named like X_Y are both present. It is neither a B-Scan folder nor a MAP folder as described in the manual, so it is not read",
            ),
        }),
    }
}

fn waveform_bytes(waveforms: u32) -> u64 {
    u64::from(waveforms) * u64::from(SAMPLES_PER_WAVEFORM) * 2
}

/// `raw_data.bin`의 크기에서 배열 모드를 가린다.
fn classify_raw(path: &Path, bytes: u64) -> Result<MiraArrayMode, MiraError> {
    for mode in [MiraArrayMode::Linear, MiraArrayMode::Matrix] {
        if bytes == waveform_bytes(mode.waveforms()) {
            return Ok(mode);
        }
    }
    for waveforms in PRO_WAVEFORMS {
        if bytes == waveform_bytes(waveforms) {
            return Err(MiraError::UnsupportedInstrument {
                path: path.to_owned(),
                waveforms,
            });
        }
    }
    Err(MiraError::BadRawSize {
        path: path.to_owned(),
        bytes,
    })
}

fn file_len(path: &Path) -> Result<u64, MiraError> {
    std::fs::metadata(path)
        .map(|m| m.len())
        .map_err(|source| io_error(path, source))
}

/// 리틀 엔디언 16 bit 정수로 읽는다. 길이가 짝수인지는 부르는 쪽이 확인한다.
fn le_i16(bytes: &[u8]) -> Vec<i16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| i16::from_le_bytes(pair))
        .collect()
}

fn read_record(dir: &Path, position: Option<MiraMapPosition>) -> Result<MiraRawRecord, MiraError> {
    let raw_path = dir.join(RAW_FILE);
    // 크기가 맞지 않는 파일은 내용을 읽기 전에 거른다
    let array_mode = classify_raw(&raw_path, file_len(&raw_path)?)?;
    let bytes = read_file(&raw_path)?;
    if bytes.len() as u64 != waveform_bytes(array_mode.waveforms()) {
        return Err(MiraError::BadRawSize {
            path: raw_path,
            bytes: bytes.len() as u64,
        });
    }
    let raw = le_i16(&bytes);

    let velocity_path = dir.join(VELOCITY_FILE);
    let velocity = match read_file(&velocity_path) {
        Ok(bytes) if bytes.len() as u64 == waveform_bytes(VELOCITY_WAVEFORMS) => {
            Some(le_i16(&bytes))
        }
        Ok(bytes) => {
            return Err(MiraError::BadVelocitySize {
                path: velocity_path,
                bytes: bytes.len() as u64,
            });
        }
        Err(MiraError::MissingFile { .. }) => None,
        Err(e) => return Err(e),
    };
    Ok(MiraRawRecord {
        position,
        array_mode,
        raw,
        velocity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use contomo_core::{Pair, Project};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("contomo-mira-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// `params.txt`에 적을 값. 따로 적지 않은 값은 설명서 87–88쪽 표의 보기 값이다.
    struct Params {
        version: &'static str,
        /// 행렬 모드에만 있는 `frame count`와 `frame step`을 적는다
        matrix: bool,
        frame_width: u32,
        frame_height: u32,
        frame_count: u32,
        /// MAP 모드의 위치. 비어 있으면 B-Scan 폴더다.
        map: Vec<MiraMapPosition>,
    }

    impl Params {
        /// 설명서의 보기 값 그대로
        fn manual(matrix: bool) -> Self {
            Self {
                version: "1.1",
                matrix,
                frame_width: 928,
                frame_height: 416,
                frame_count: 21,
                map: Vec::new(),
            }
        }

        /// 시험이 `saft_data.bin`을 작게 쓰도록 화면만 줄인 값
        fn small(matrix: bool) -> Self {
            Self {
                frame_width: 16,
                frame_height: 8,
                frame_count: 3,
                ..Self::manual(matrix)
            }
        }

        fn map_velocity(at: MiraMapPosition) -> u32 {
            1370 + 10 * (at.x - 1) + (at.y - 1)
        }

        /// 설명서 표의 행 순서와 표기대로 쓴 `params.txt`
        fn text(&self) -> String {
            let mut lines = vec![
                format!("version : {}", self.version),
                "analog gain [dB] : 10".to_owned(),
                "operating frequency [kHz] : 50".to_owned(),
                "period count : 1.0".to_owned(),
                "tgc [dB/mus] : 0.00".to_owned(),
                "tgc delay [mus] : 0".to_owned(),
                "material velocity [m/s] : 2600".to_owned(),
                "dpy delay [mus] : 35".to_owned(),
                "filter bandwidth [kHz] : 25".to_owned(),
                "sw compensation : true".to_owned(),
                "compute velocity : true".to_owned(),
                "image smoothing : medium".to_owned(),
                "color gain [dB] : 15".to_owned(),
                format!("frame width [pt] : {}", self.frame_width),
                format!("frame height [pt] : {}", self.frame_height),
            ];
            if self.matrix {
                lines.push(format!("frame count : {}", self.frame_count));
                lines.push("frame step [mm] : 5.0".to_owned());
            }
            lines.extend(
                [
                    "frame left [mm] : -1116.00",
                    "frame right [mm] : 1115.00",
                    "frame top [mm] : 0.00",
                    "frame bottom [mm] : 1000.00",
                    "computed velocity [m/s] : 2860",
                    "computed delay [smp] : 30",
                ]
                .map(str::to_owned),
            );
            for &at in &self.map {
                lines.push(format!(
                    "({},{}) computed velocity [m/s] : {}",
                    at.x,
                    at.y,
                    Self::map_velocity(at)
                ));
                lines.push(format!("({},{}) computed delay [smp] : 35", at.x, at.y));
            }
            lines.join("\n") + "\n"
        }

        /// [`Params::text`]를 읽으면 나와야 하는 값
        fn expected(&self) -> MiraSettings {
            MiraSettings {
                analog_gain_db: Some(10.0),
                operating_frequency: Some(Hertz::from_khz(50.0)),
                period_count: Some(1.0),
                tgc_db_per_us: Some(0.0),
                tgc_delay: Some(Seconds::from_micros(0.0)),
                material_velocity: Some(MetersPerSecond::new(2600.0)),
                dpy_delay: Some(Seconds::from_micros(35.0)),
                filter_bandwidth: Some(Hertz::from_khz(25.0)),
                sw_compensation: Some(true),
                compute_velocity: Some(true),
                image_smoothing: Some("medium".to_owned()),
                color_gain_db: Some(15.0),
                frame_width_px: Some(self.frame_width),
                frame_height_px: Some(self.frame_height),
                frame_count: self.matrix.then_some(self.frame_count),
                frame_step: self.matrix.then(|| Meters::from_mm(5.0)),
                frame_left: Some(Meters::from_mm(-1116.0)),
                frame_right: Some(Meters::from_mm(1115.0)),
                frame_top: Some(Meters::from_mm(0.0)),
                frame_bottom: Some(Meters::from_mm(1000.0)),
                computed_velocity: Some(MetersPerSecond::new(2860.0)),
                computed_delay_samples: Some(30.0),
                map_results: self
                    .map
                    .iter()
                    .map(|&position| MiraMapResult {
                        position,
                        computed_velocity: Some(MetersPerSecond::new(f64::from(
                            Self::map_velocity(position),
                        ))),
                        computed_delay_samples: Some(35.0),
                    })
                    .collect(),
                extra: Vec::new(),
            }
        }
    }

    /// 한 자리에 쓴 파형
    struct Written {
        raw: Vec<i16>,
        velocity: Vec<i16>,
    }

    /// 값이 16 bit 범위에 고루 퍼진 파형. 씨앗이 같으면 같은 값이 나온다.
    fn noise(seed: u64, len: usize) -> Vec<i16> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 48) as u16 as i16
            })
            .collect()
    }

    fn le_bytes(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    /// 한 자리의 세 파일을 설명서의 MATLAB 코드가 읽는 모양으로 쓴다.
    fn write_position(dir: &Path, waveforms: usize, saft_values: usize, seed: u64) -> Written {
        let per = SAMPLES_PER_WAVEFORM as usize;
        let mut raw = noise(seed, waveforms * per);
        // 양 끝 값이 반드시 들어가게 한다
        raw[0] = i16::MIN;
        raw[1] = i16::MAX;
        let velocity = noise(seed + 1000, VELOCITY_WAVEFORMS as usize * per);
        let saft: Vec<u8> = (0..saft_values)
            .flat_map(|i| (i as f32).to_le_bytes())
            .collect();
        std::fs::write(dir.join("raw_data.bin"), le_bytes(&raw)).unwrap();
        std::fs::write(dir.join("vel_data.bin"), le_bytes(&velocity)).unwrap();
        std::fs::write(dir.join("saft_data.bin"), saft).unwrap();
        Written { raw, velocity }
    }

    /// 설명서 26장대로 측정 폴더를 쓴다. 쓴 파형을 `params.map`의 순서로 돌려준다.
    ///
    /// `config.m3d`의 항목은 설명서에 없어 빈 JSON 객체를 쓴다.
    fn write_measurement(dir: &Path, params: &Params, waveforms: usize) -> Vec<Written> {
        std::fs::create_dir_all(dir.join("reporting")).unwrap();
        std::fs::write(dir.join("reporting").join("report.pdf"), b"%PDF-1.4\n").unwrap();
        std::fs::write(dir.join("config.m3d"), b"{}").unwrap();
        std::fs::write(dir.join("params.txt"), params.text()).unwrap();
        let slices = if params.matrix { params.frame_count } else { 1 };
        let saft_values = (params.frame_width * params.frame_height * slices) as usize;
        if params.map.is_empty() {
            return vec![write_position(dir, waveforms, saft_values, 1)];
        }
        params
            .map
            .iter()
            .enumerate()
            .map(|(index, at)| {
                let sub = dir.join(format!("{}_{}", at.x, at.y));
                std::fs::create_dir_all(&sub).unwrap();
                write_position(&sub, waveforms, saft_values, index as u64 + 2)
            })
            .collect()
    }

    /// 시험에 쓰는 임의의 값이다. 장비의 값이 아니다.
    fn assumed(element_order: MiraElementOrder) -> MiraAssumptions {
        MiraAssumptions {
            sample_rate: Hertz::new(1.0e6),
            column_pitch: Meters::from_mm(30.0),
            row_pitch: Meters::from_mm(25.0),
            wave: WaveMode::Shear,
            element_order,
        }
    }

    fn row_major() -> MiraAssumptions {
        assumed(MiraElementOrder::RowMajor)
    }

    #[test]
    fn dat_05_helper_writes_params_as_the_manual_prints_them() {
        let mut params = Params::manual(true);
        params.map = vec![MiraMapPosition { x: 1, y: 1 }];
        let manual = "version : 1.1\n\
                      analog gain [dB] : 10\n\
                      operating frequency [kHz] : 50\n\
                      period count : 1.0\n\
                      tgc [dB/mus] : 0.00\n\
                      tgc delay [mus] : 0\n\
                      material velocity [m/s] : 2600\n\
                      dpy delay [mus] : 35\n\
                      filter bandwidth [kHz] : 25\n\
                      sw compensation : true\n\
                      compute velocity : true\n\
                      image smoothing : medium\n\
                      color gain [dB] : 15\n\
                      frame width [pt] : 928\n\
                      frame height [pt] : 416\n\
                      frame count : 21\n\
                      frame step [mm] : 5.0\n\
                      frame left [mm] : -1116.00\n\
                      frame right [mm] : 1115.00\n\
                      frame top [mm] : 0.00\n\
                      frame bottom [mm] : 1000.00\n\
                      computed velocity [m/s] : 2860\n\
                      computed delay [smp] : 30\n\
                      (1,1) computed velocity [m/s] : 1370\n\
                      (1,1) computed delay [smp] : 35\n";
        assert_eq!(params.text(), manual);

        let settings = parse_params(Path::new("params.txt"), manual).unwrap();
        assert_eq!(settings, params.expected());
        assert_eq!(
            settings.frame_bottom.map(Meters::as_mm),
            Some(1000.0),
            "깊이 범위의 끝"
        );
    }

    #[test]
    fn dat_05_matrix_folder_round_trips_waveforms_and_settings() {
        let dir = TempDir::new("matrix");
        let folder = dir.path().join("slab A");
        let params = Params::small(true);
        let written = write_measurement(&folder, &params, 496);
        // 설명서의 MATLAB 코드가 행렬 모드로 가리는 크기다
        assert_eq!(
            std::fs::metadata(folder.join("raw_data.bin"))
                .unwrap()
                .len(),
            4096 * 496 * 2
        );
        assert_eq!(
            std::fs::metadata(folder.join("saft_data.bin"))
                .unwrap()
                .len(),
            16 * 8 * 3 * 4
        );

        let measurement = import_folder(&folder, &row_major()).unwrap();
        assert_eq!(measurement.version, "1.1");
        assert_eq!(measurement.settings, params.expected());
        assert_eq!(measurement.config_m3d.as_deref(), Some("{}"));
        assert_eq!(measurement.assumptions, row_major());
        assert_eq!(measurement.records.len(), 1);

        let record = &measurement.records[0];
        assert_eq!(record.position, None);
        assert_eq!(record.array_mode, MiraArrayMode::Matrix);
        assert_eq!(record.frame.n_pairs(), 496);
        assert_eq!(record.frame.n_samples(), 4096);
        assert_eq!(record.frame.samples(), written[0].raw.as_slice());
        assert_eq!(record.frame.sample_rate(), Hertz::new(1.0e6));
        assert_eq!(record.frame.gain_db(), 10.0);
        assert_eq!(record.frame.trigger_delay(), Seconds::ZERO);
        let velocity = record.velocity_frame.as_ref().unwrap();
        assert_eq!(velocity.n_pairs(), 28);
        assert_eq!(velocity.samples(), written[0].velocity.as_slice());
        assert_eq!(velocity.gain_db(), 0.0);

        assert_eq!(record.geometry.elements().len(), 32);
        assert_eq!(record.geometry.pair_count(), 496);
        assert_eq!(record.geometry.nominal_freq(), Hertz::from_khz(50.0));
        assert_eq!(record.geometry.wave(), WaveMode::Shear);

        // 다른 스캔처럼 프로젝트에 들어간다
        let scans = measurement.to_scans();
        assert_eq!(scans.len(), 1);
        assert_eq!(scans[0].label, "slab A");
        assert_eq!(scans[0].frame, record.frame);
        assert_eq!(scans[0].placement, None);
        assert!(scans[0].note.contains("가정"), "{}", scans[0].note);
        let project = Project {
            scans,
            ..Project::default()
        };
        assert_eq!(project.validate(), Ok(()));
        assert_eq!(measurement.assumed().len(), 4 + FIXED_ASSUMPTIONS.len());
    }

    #[test]
    fn dat_05_linear_folder_round_trips_waveforms_and_settings() {
        let dir = TempDir::new("linear");
        let params = Params::small(false);
        let written = write_measurement(dir.path(), &params, 28);
        assert_eq!(
            std::fs::metadata(dir.path().join("raw_data.bin"))
                .unwrap()
                .len(),
            4096 * 28 * 2
        );

        // 가정이 없는 읽기는 파일의 값만 돌려준다
        let folder = read_folder(dir.path()).unwrap();
        assert_eq!(folder.version, "1.1");
        assert_eq!(folder.settings, params.expected());
        assert_eq!(folder.settings.frame_count, None);
        assert_eq!(folder.records.len(), 1);
        assert_eq!(folder.records[0].array_mode, MiraArrayMode::Linear);
        assert_eq!(folder.records[0].raw, written[0].raw);
        assert_eq!(
            folder.records[0].velocity.as_deref(),
            Some(written[0].velocity.as_slice())
        );

        let measurement = folder.with_assumptions(&row_major()).unwrap();
        let record = &measurement.records[0];
        assert_eq!(record.frame.n_pairs(), 28);
        assert_eq!(record.frame.n_samples(), 4096);
        assert_eq!(record.frame.samples(), written[0].raw.as_slice());
        // 여덟 열이 한 줄로 놓이고 쌍은 서로 다른 두 열의 조합이다
        assert_eq!(record.geometry.elements().len(), 8);
        assert_eq!(record.geometry.pair_count(), 28);
        assert!(
            record
                .geometry
                .elements()
                .iter()
                .all(|e| e.position.y == Meters::ZERO)
        );
        let half = record.geometry.half_spacing(Pair { tx: 0, rx: 7 }).unwrap();
        assert!((half.as_mm() - 105.0).abs() < 1e-9);

        let project = Project {
            scans: measurement.into_scans(),
            ..Project::default()
        };
        assert_eq!(project.validate(), Ok(()));
    }

    #[test]
    fn dat_05_raw_file_is_little_endian_and_waveform_by_waveform() {
        let dir = TempDir::new("layout");
        write_measurement(dir.path(), &Params::small(false), 28);
        // reshape(bscan, 4096, 28)': 표본 4,096개가 지나면 다음 파형이다
        let mut bytes = vec![0u8; 4096 * 28 * 2];
        bytes[0..2].copy_from_slice(&[0x02, 0x01]);
        bytes[2..4].copy_from_slice(&[0xFE, 0xFF]);
        bytes[4096 * 2..4096 * 2 + 2].copy_from_slice(&[0xFF, 0x7F]);
        let end = bytes.len();
        bytes[end - 2..].copy_from_slice(&[0x00, 0x80]);
        std::fs::write(dir.path().join("raw_data.bin"), &bytes).unwrap();

        let measurement = import_folder(dir.path(), &row_major()).unwrap();
        let frame = &measurement.records[0].frame;
        assert_eq!(frame.pair(0).unwrap()[..2], [0x0102, -2]);
        assert_eq!(frame.pair(1).unwrap()[0], i16::MAX);
        assert_eq!(frame.pair(27).unwrap()[4095], i16::MIN);
        assert_eq!(frame.samples().iter().filter(|&&s| s != 0).count(), 4);
    }

    #[test]
    fn dat_05_unknown_version_is_refused_and_named() {
        let dir = TempDir::new("version");
        let mut params = Params::small(false);
        params.version = "1.2";
        write_measurement(dir.path(), &params, 28);

        let error = import_folder(dir.path(), &row_major()).unwrap_err();
        assert!(
            matches!(&error, MiraError::UnsupportedVersion { found, .. } if found == "1.2"),
            "{error}"
        );
        let message = error.to_string();
        assert!(message.contains("\"1.2\""), "{message}");
        assert!(message.contains("1.1"), "{message}");
        assert!(message.contains("params.txt"), "{message}");

        // 버전을 모르면 다른 줄이 이상해도 버전을 먼저 알린다
        std::fs::write(
            dir.path().join("params.txt"),
            "version : 2.0\nsomething new\n",
        )
        .unwrap();
        assert!(matches!(
            read_folder(dir.path()),
            Err(MiraError::UnsupportedVersion { found, .. }) if found == "2.0"
        ));

        let without = Params::small(false).text().replace("version : 1.1\n", "");
        std::fs::write(dir.path().join("params.txt"), without).unwrap();
        let error = read_folder(dir.path()).unwrap_err();
        assert!(matches!(error, MiraError::MissingVersion { .. }), "{error}");
        assert!(error.to_string().contains("1.1"));
    }

    #[test]
    fn dat_05_truncated_or_mismatched_waveform_file_is_refused() {
        let dir = TempDir::new("size");
        write_measurement(dir.path(), &Params::small(true), 496);
        let raw_path = dir.path().join("raw_data.bin");
        let full = std::fs::read(&raw_path).unwrap();

        // 표본 하나가 모자란다
        std::fs::write(&raw_path, &full[..full.len() - 2]).unwrap();
        let error = import_folder(dir.path(), &row_major()).unwrap_err();
        assert!(
            matches!(&error, MiraError::BadRawSize { bytes, .. } if *bytes == 4096 * 496 * 2 - 2),
            "{error}"
        );
        assert!(error.to_string().contains("raw_data.bin"));

        // 파형 길이가 4,096이 아니다
        std::fs::write(&raw_path, &full[..2048 * 28 * 2]).unwrap();
        assert!(matches!(
            read_folder(dir.path()),
            Err(MiraError::BadRawSize { .. })
        ));
        std::fs::write(&raw_path, b"").unwrap();
        assert!(matches!(
            read_folder(dir.path()),
            Err(MiraError::BadRawSize { bytes: 0, .. })
        ));

        // PRO 구성의 크기는 알아보되 읽지 않는다
        std::fs::write(&raw_path, &full[..4096 * 120 * 2]).unwrap();
        assert!(matches!(
            read_folder(dir.path()),
            Err(MiraError::UnsupportedInstrument { waveforms: 120, .. })
        ));

        // 음속 측정 파형의 크기가 다르다
        std::fs::write(&raw_path, &full).unwrap();
        let velocity_path = dir.path().join("vel_data.bin");
        std::fs::write(&velocity_path, &full[..4096 * 27 * 2]).unwrap();
        let error = read_folder(dir.path()).unwrap_err();
        assert!(
            matches!(error, MiraError::BadVelocitySize { .. }),
            "{error}"
        );
        assert!(error.to_string().contains("vel_data.bin"));

        // 음속 측정 파형은 없어도 읽는다
        std::fs::remove_file(&velocity_path).unwrap();
        let folder = read_folder(dir.path()).unwrap();
        assert_eq!(folder.records[0].velocity, None);
        assert_eq!(folder.records[0].raw, le_i16(&full));
    }

    #[test]
    fn dat_05_missing_files_are_named() {
        let dir = TempDir::new("missing");
        write_measurement(dir.path(), &Params::small(false), 28);

        std::fs::remove_file(dir.path().join("params.txt")).unwrap();
        let error = import_folder(dir.path(), &row_major()).unwrap_err();
        assert!(
            matches!(&error, MiraError::MissingFile { path } if path.ends_with("params.txt")),
            "{error}"
        );
        assert!(error.to_string().contains("params.txt"));

        std::fs::write(dir.path().join("params.txt"), Params::small(false).text()).unwrap();
        std::fs::remove_file(dir.path().join("raw_data.bin")).unwrap();
        let error = read_folder(dir.path()).unwrap_err();
        assert!(matches!(error, MiraError::NoRawData { .. }), "{error}");
        assert!(error.to_string().contains("raw_data.bin"));

        let file = dir.path().join("params.txt");
        assert!(matches!(
            read_folder(&file),
            Err(MiraError::NotAFolder { .. })
        ));
        assert!(matches!(
            read_folder(&dir.path().join("없는 폴더")),
            Err(MiraError::NotAFolder { .. })
        ));
    }

    #[test]
    fn dat_05_config_must_be_json_when_present() {
        let dir = TempDir::new("config");
        write_measurement(dir.path(), &Params::small(false), 28);
        let config = dir.path().join("config.m3d");

        std::fs::write(&config, b"{\"mode\": ").unwrap();
        let error = read_folder(dir.path()).unwrap_err();
        assert!(matches!(error, MiraError::ConfigJson { .. }), "{error}");
        assert!(error.to_string().contains("config.m3d"));

        // 항목은 풀지 않고 글 그대로 돌려준다
        std::fs::write(&config, b"{\"anything\": [1, 2]}").unwrap();
        let folder = read_folder(dir.path()).unwrap();
        assert_eq!(folder.config_m3d.as_deref(), Some("{\"anything\": [1, 2]}"));

        std::fs::remove_file(&config).unwrap();
        assert_eq!(read_folder(dir.path()).unwrap().config_m3d, None);
    }

    #[test]
    fn dat_05_params_errors_give_the_line() {
        let path = Path::new("params.txt");
        let base = Params::manual(true).text();

        let other_unit = base.replace("material velocity [m/s]", "material velocity [in/mus]");
        let error = parse_params(path, &other_unit).unwrap_err();
        assert!(
            matches!(
                &error,
                MiraError::UnexpectedUnit { line: 7, found, expected: "m/s", .. } if found == "in/mus"
            ),
            "{error}"
        );

        let bad_number = base.replace("analog gain [dB] : 10", "analog gain [dB] : ten");
        assert!(matches!(
            parse_params(path, &bad_number),
            Err(MiraError::BadParamValue { line: 2, .. })
        ));
        let bad_flag = base.replace("sw compensation : true", "sw compensation : 1");
        assert!(matches!(
            parse_params(path, &bad_flag),
            Err(MiraError::BadParamValue { line: 10, .. })
        ));
        let bad_count = base.replace("frame width [pt] : 928", "frame width [pt] : 928.5");
        assert!(matches!(
            parse_params(path, &bad_count),
            Err(MiraError::BadParamValue { line: 14, .. })
        ));
        let no_colon = format!("{base}loose words\n");
        assert!(matches!(
            parse_params(path, &no_colon),
            Err(MiraError::BadParamLine { line: 24, .. })
        ));
        let twice = format!("{base}analog gain [dB] : 12\n");
        assert!(matches!(
            parse_params(path, &twice),
            Err(MiraError::DuplicateParam { line: 24, .. })
        ));

        // 표에 없는 줄은 글 그대로 남는다. 줄 끝이 CRLF여도, 대소문자가 달라도 읽는다
        let more = format!("{base}digital gain [dB] : 15\n")
            .replace("compute velocity : true", "Compute Velocity : FALSE")
            .replace('\n', "\r\n");
        let settings = parse_params(path, &more).unwrap();
        assert_eq!(settings.compute_velocity, Some(false));
        assert_eq!(
            settings.extra,
            vec![MiraExtraParam {
                line: 24,
                key: "digital gain [dB]".to_owned(),
                value: "15".to_owned(),
            }]
        );
        let mut expected = Params::manual(true).expected();
        expected.compute_velocity = Some(false);
        expected.extra = settings.extra.clone();
        assert_eq!(settings, expected);
    }

    #[test]
    fn dat_05_map_folder_gives_one_record_per_position() {
        let dir = TempDir::new("map");
        let mut params = Params::small(false);
        // 폴더 이름의 순서가 수의 순서와 다른 자리를 넣는다
        params.map = [(1, 1), (2, 1), (10, 1), (1, 2)]
            .map(|(x, y)| MiraMapPosition { x, y })
            .to_vec();
        let written = write_measurement(dir.path(), &params, 28);
        assert!(!dir.path().join("raw_data.bin").exists());
        assert!(dir.path().join("10_1").join("raw_data.bin").is_file());

        let measurement = import_folder(dir.path(), &row_major()).unwrap();
        assert_eq!(measurement.settings, params.expected());
        // X, Y 순으로 늘어놓는다
        let order = [(1, 1), (1, 2), (2, 1), (10, 1)];
        assert_eq!(
            measurement
                .records
                .iter()
                .map(|r| r.position.map(|p| (p.x, p.y)))
                .collect::<Vec<_>>(),
            order.map(Some)
        );
        for record in &measurement.records {
            let at = record.position.unwrap();
            let index = params.map.iter().position(|&p| p == at).unwrap();
            assert_eq!(record.frame.samples(), written[index].raw.as_slice());
            assert_eq!(
                record.velocity_frame.as_ref().unwrap().samples(),
                written[index].velocity.as_slice()
            );
            let result = measurement.settings.map_result(at).unwrap();
            assert_eq!(
                result.computed_velocity,
                Some(MetersPerSecond::new(f64::from(Params::map_velocity(at))))
            );
            assert_eq!(result.computed_delay_samples, Some(35.0));
        }
        let scans = measurement.to_scans();
        assert_eq!(scans.len(), 4);
        let name = dir.path().file_name().unwrap().to_string_lossy();
        assert_eq!(scans[3].label, format!("{name} (10,1)"));

        // 한 자리의 파형이 빠지면 그 파일을 알린다
        std::fs::remove_file(dir.path().join("2_1").join("raw_data.bin")).unwrap();
        let error = read_folder(dir.path()).unwrap_err();
        assert!(
            matches!(&error, MiraError::MissingFile { path } if path.ends_with("2_1/raw_data.bin")),
            "{error}"
        );

        // B-Scan 폴더와 MAP 폴더가 섞인 모양은 읽지 않는다
        std::fs::write(dir.path().join("raw_data.bin"), b"").unwrap();
        assert!(matches!(
            read_folder(dir.path()),
            Err(MiraError::Invalid { .. })
        ));
    }

    #[test]
    fn dat_05_position_folder_names_follow_the_manual() {
        let at = |x, y| Some(MiraMapPosition { x, y });
        assert_eq!(parse_position_name("1_1"), at(1, 1));
        assert_eq!(parse_position_name("12_3"), at(12, 3));
        for bad in [
            "reporting",
            "0_1",
            "1_0",
            "01_1",
            "1_1_1",
            "a_1",
            "1_",
            "+1_2",
        ] {
            assert_eq!(parse_position_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn dat_05_assumptions_decide_the_geometry() {
        let freq = Hertz::from_khz(50.0);
        let by_row = row_major().geometry(MiraArrayMode::Matrix, freq).unwrap();
        let by_column = assumed(MiraElementOrder::ColumnMajor)
            .geometry(MiraArrayMode::Matrix, freq)
            .unwrap();
        assert_eq!(by_row.pair_count(), 496);
        assert_eq!(by_column.pair_count(), 496);

        // 1.1은 어느 순서에서나 0번이고 왼쪽 위다
        let corner = by_row.elements()[0].position;
        assert!((corner.x.as_mm() + 105.0).abs() < 1e-9);
        assert!((corner.y.as_mm() + 37.5).abs() < 1e-9);
        assert_eq!(by_column.elements()[0].position, corner);
        // 1번 소자는 행 순서에서 2.1이고 열 순서에서 1.2다
        let second_row = by_row.elements()[1].position;
        let second_column = by_column.elements()[1].position;
        assert!((second_row.x.as_mm() + 75.0).abs() < 1e-9 && second_row.y == corner.y);
        assert!((second_column.y.as_mm() + 12.5).abs() < 1e-9 && second_column.x == corner.x);
        // 같은 소자 묶음을 번호만 달리 매긴 것이다
        assert_eq!(by_column.elements()[4], by_row.elements()[1]);
        assert_eq!(by_column.elements()[31], by_row.elements()[31]);

        for bad in [
            MiraAssumptions {
                sample_rate: Hertz::new(0.0),
                ..row_major()
            },
            MiraAssumptions {
                column_pitch: Meters::new(f64::NAN),
                ..row_major()
            },
            MiraAssumptions {
                row_pitch: Meters::from_mm(-25.0),
                ..row_major()
            },
        ] {
            assert!(matches!(
                bad.geometry(MiraArrayMode::Linear, freq),
                Err(MiraError::BadAssumption { .. })
            ));
            // 폴더를 읽기 전에 거른다
            assert!(matches!(
                import_folder(Path::new("없는 폴더"), &bad),
                Err(MiraError::BadAssumption { .. })
            ));
        }
    }

    #[test]
    fn dat_05_missing_frequency_stops_the_geometry_not_the_reading() {
        let dir = TempDir::new("freq");
        write_measurement(dir.path(), &Params::small(false), 28);
        let text = Params::small(false)
            .text()
            .replace("operating frequency [kHz] : 50\n", "");
        std::fs::write(dir.path().join("params.txt"), text).unwrap();

        let folder = read_folder(dir.path()).unwrap();
        assert_eq!(folder.settings.operating_frequency, None);
        let error = folder.with_assumptions(&row_major()).unwrap_err();
        assert!(
            matches!(error, MiraError::MissingFrequency { .. }),
            "{error}"
        );
    }
}
