//! PDF 보고서(RPT-02, 설계 문서 9.3절).
//!
//! 보고서는 제목, 프로젝트 정보, 표, 그림의 차례로 쪽에 흘려 넣는다. 글은 호출하는 쪽이
//! 화면 언어로 이미 만든 문자열이고 여기서는 배치만 한다.
//!
//! - 줄은 빈칸에서 먼저 나눈다. 한 줄에 빈칸이 없으면 한글이나 한자의 글자 사이에서 나눈다.
//!   수와 단위처럼 떨어지면 안 되는 자리에는 줄 바꿈 없는 빈칸(U+00A0)을 쓴다.
//! - 표는 칸 안에서 줄을 바꾸고, 쪽을 넘어가면 머리 행을 다시 그린다.
//! - 그림은 쪽 너비에 맞추되 가로세로 비율을 지킨다. 제목, 그림, 설명, 조건을 한 쪽에 둔다.
//! - 글은 그림이 아니라 글로 들어간다. PDF에서 고르고 찾을 수 있다.
//! - 글꼴은 호출하는 쪽이 준 파일에서 쓴 글자만 골라 넣는다. 윤곽선이 TrueType이든 CFF든
//!   되고, 모음 파일(`.ttc`)은 `index`로 고른다. 가변 CFF2 글꼴은 다루지 못한다.
//! - 글꼴에 없는 글자는 대체 글자로 그리고 [`RenderedReport::missing_chars`]에 적는다.
//!
//! 글자는 글꼴의 글자 표와 너비만으로 놓는다. 커닝, 합자, 오른쪽에서 왼쪽으로 쓰는 글,
//! 세로쓰기는 하지 않는다. 풀어 쓴 한글 자모(NFD)는 음절로 합친다.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use contomo_core::{Explain, Message};

mod layout;
mod pdf;
mod text;

/// 보고서에 넣는 그림 하나. 담은 뷰나 두께 지도다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReportFigure {
    pub title: String,
    pub description: String,
    /// 담을 때 기록한 측정 조건과 커서 값. (이름, 값)이며 값은 이미 글로 만든 것이다.
    pub conditions: Vec<(String, String)>,
    pub width: u32,
    pub height: u32,
    /// RGBA8. 위에서 아래로 행 순서이며 길이는 `width * height * 4`다. 알파는 곱하지 않은 값이다.
    pub rgba: Vec<u8>,
}

/// 제목이 붙은 표. 교정 기록이나 주석 표다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReportTable {
    pub title: String,
    /// 머리 행. 비어 있으면 그리지 않는다.
    pub headers: Vec<String>,
    /// 행마다 칸의 수가 달라도 된다. 모자라는 칸은 비운다.
    pub rows: Vec<Vec<String>>,
}

/// 쪽의 크기와 여백
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSetup {
    pub width_mm: f32,
    pub height_mm: f32,
    /// 네 변에 똑같이 두는 여백
    pub margin_mm: f32,
    /// 쪽마다 아래에 "쪽 / 전체 쪽"을 적는다
    pub page_numbers: bool,
}

impl PageSetup {
    /// A4 세로
    pub const A4: Self = Self {
        width_mm: 210.0,
        height_mm: 297.0,
        margin_mm: 18.0,
        page_numbers: true,
    };
}

impl Default for PageSetup {
    fn default() -> Self {
        Self::A4
    }
}

/// 보고서의 내용. 제목과 정보, 표, 그림의 차례로 나온다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub title: String,
    /// 첫 쪽에 적는 항목(구조물, 검사자, 날짜, 장치, 펌웨어, 프로그램 버전 등). (이름, 값)이다.
    pub info: Vec<(String, String)>,
    /// 교정 기록, 주석 표 등
    pub tables: Vec<ReportTable>,
    /// 담은 뷰와 두께 지도
    pub figures: Vec<ReportFigure>,
    pub page: PageSetup,
}

/// 보고서에 쓸 글꼴 파일
#[derive(Debug, Clone, Copy)]
pub struct ReportFont<'a> {
    /// `.ttf`, `.otf`, `.ttc` 파일의 내용
    pub bytes: &'a [u8],
    /// 모음 파일(`.ttc`) 안의 글꼴 번호. `.ttf`와 `.otf`는 0이다.
    pub index: u32,
}

/// 만든 PDF와 만들면서 알게 된 것
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedReport {
    pub pdf: Vec<u8>,
    pub page_count: usize,
    /// 글꼴에 없어 대체 글자로 그린 글자. 코드 순서이며 겹치지 않는다.
    pub missing_chars: Vec<char>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("보고서 글꼴을 읽지 못했다: {0}")]
    Font(Message),
    #[error("보고서 글꼴에서 쓴 글자를 골라내지 못했다: {0}")]
    FontSubset(Message),
    #[error(
        "그림 {number}번 \"{title}\": 크기 {width}×{height}와 자료 길이 {len}바이트가 맞지 않는다"
    )]
    Figure {
        /// 1부터 센 그림 번호
        number: usize,
        title: String,
        width: u32,
        height: u32,
        len: usize,
    },
    #[error("쪽 {width_mm}×{height_mm} mm에서 여백 {margin_mm} mm를 빼면 내용을 놓을 자리가 없다")]
    Page {
        width_mm: f32,
        height_mm: f32,
        margin_mm: f32,
    },
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl Explain for ReportError {
    fn english(&self) -> String {
        match self {
            Self::Font(reason) => format!("Could not read the report font: {}", reason.en),
            Self::FontSubset(reason) => format!(
                "Could not extract the used characters from the report font: {}",
                reason.en
            ),
            Self::Figure {
                number,
                title,
                width,
                height,
                len,
            } => format!(
                "Figure {number} \"{title}\": the size {width}×{height} does not match the data length of {len} bytes."
            ),
            Self::Page {
                width_mm,
                height_mm,
                margin_mm,
            } => format!(
                "There is no room for content on a {width_mm}×{height_mm} mm page with {margin_mm} mm margins."
            ),
            Self::Io { path, source } => format!("{}: {}", path.display(), source.english()),
        }
    }
}

/// 보고서를 PDF로 만든다. 글꼴에 없던 글자를 함께 돌려준다.
pub fn render_report(report: &Report, font: ReportFont<'_>) -> Result<RenderedReport, ReportError> {
    pdf::check_figures(report)?;
    let face = pdf::Face::new(font)?;
    let layout = layout::layout(report, &face)?;
    let output = pdf::write(report, &layout, &face)?;
    Ok(RenderedReport {
        pdf: output.pdf,
        page_count: layout.pages.len(),
        missing_chars: output.missing,
    })
}

/// 보고서를 PDF 바이트로 만든다. 글꼴에 없던 글자를 알려면 [`render_report`]를 쓴다.
pub fn render_pdf(report: &Report, font: ReportFont<'_>) -> Result<Vec<u8>, ReportError> {
    render_report(report, font).map(|rendered| rendered.pdf)
}

/// 보고서를 PDF 파일로 쓴다. 글꼴에 없던 글자를 알려면 [`render_report`]와
/// [`RenderedReport::save`]를 쓴다.
pub fn write_pdf(report: &Report, font: ReportFont<'_>, path: &Path) -> Result<(), ReportError> {
    render_report(report, font)?.save(path)
}

impl RenderedReport {
    /// PDF를 파일로 쓴다. 다 쓴 뒤에 이름을 바꾸므로 쓰다 만 파일이 `path`에 남지 않는다.
    pub fn save(&self, path: &Path) -> Result<(), ReportError> {
        let mut partial = path.as_os_str().to_owned();
        partial.push(".partial");
        let partial = PathBuf::from(partial);

        let written = (|| {
            let mut file = File::create(&partial)?;
            file.write_all(&self.pdf)?;
            file.sync_all()
        })();
        if let Err(source) = written {
            // 쓰다 만 임시 파일은 남기지 않는다. 지우지 못해도 원래 오류를 알리는 것이 먼저다.
            let _ = std::fs::remove_file(&partial);
            return Err(ReportError::Io {
                path: partial,
                source,
            });
        }
        std::fs::rename(&partial, path).map_err(|source| ReportError::Io {
            path: path.to_owned(),
            source,
        })
    }
}
