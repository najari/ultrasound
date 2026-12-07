//! PDF 보고서(RPT-02). 만든 PDF를 다른 크레이트(lopdf)로 다시 읽어 한글이 글로 남았는지,
//! 그림과 글꼴이 들어갔는지 본다.
//!
//! 한글 글꼴은 저장소에 두지 않는다. 이 컴퓨터에 깔린 글꼴을 찾아 쓰고, 없으면 그 시험은
//! 까닭을 적고 건너뛴다.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use contomo_io::report::{
    PageSetup, RenderedReport, Report, ReportError, ReportFigure, ReportFont, ReportTable,
    render_pdf, render_report, write_pdf,
};
use lopdf::{Dictionary, Document, Object};

/// (파일, 모음 파일 안의 번호)
type Candidate = (&'static str, u32);

/// TrueType 윤곽선의 한글 글꼴
const TRUETYPE: &[Candidate] = &[
    (r"C:\Windows\Fonts\malgun.ttf", 0),
    ("/usr/share/fonts/truetype/nanum/NanumGothic.ttf", 0),
    ("/usr/share/fonts/nanum/NanumGothic.ttf", 0),
    ("/usr/share/fonts/truetype/unfonts-core/UnDotum.ttf", 0),
    ("/Library/Fonts/NanumGothic.ttf", 0),
    ("/System/Library/Fonts/Supplemental/AppleGothic.ttf", 0),
];

/// 모음 파일. 0번이 아닌 글꼴을 골라 번호가 쓰이는지 본다.
const COLLECTION: &[Candidate] = &[
    (r"C:\Windows\Fonts\gulim.ttc", 2),
    (r"C:\Windows\Fonts\batang.ttc", 1),
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 1),
    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 1),
    (
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        1,
    ),
    ("/System/Library/Fonts/AppleSDGothicNeo.ttc", 2),
];

/// CFF 윤곽선의 한글 글꼴
const CFF: &[Candidate] = &[
    (
        r"C:\Program Files\Adobe\Acrobat DC\Resource\CIDFont\AdobeGothicStd-Light.otf",
        0,
    ),
    (
        r"C:\Program Files\Adobe\Acrobat DC\Resource\CIDFont\AdobeMyungjoStd-Medium.otf",
        0,
    ),
    (
        "/usr/share/fonts/opentype/noto/NotoSansCJKkr-Regular.otf",
        0,
    ),
    ("/usr/share/fonts/opentype/noto/NotoSansKR-Regular.otf", 0),
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 1),
    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 1),
    (
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        1,
    ),
];

struct FoundFont {
    path: &'static str,
    bytes: Vec<u8>,
    index: u32,
}

impl FoundFont {
    fn font(&self) -> ReportFont<'_> {
        ReportFont {
            bytes: &self.bytes,
            index: self.index,
        }
    }
}

/// 후보 가운데 이 컴퓨터에 있는 첫 글꼴. 없으면 건너뛴다고 적고 `None`을 돌려준다.
fn find_font(test: &str, groups: &[&[Candidate]]) -> Option<FoundFont> {
    let found = groups.iter().copied().flatten().find_map(|&(path, index)| {
        let bytes = std::fs::read(path).ok()?;
        Some(FoundFont { path, bytes, index })
    });
    match &found {
        Some(font) => eprintln!("{test}: 글꼴 {} #{}", font.path, font.index),
        None => eprintln!("{test}: 건너뜀. 이 컴퓨터에 시험할 한글 글꼴이 없다"),
    }
    found
}

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn row(cells: &[&str]) -> Vec<String> {
    cells.iter().map(|cell| (*cell).to_owned()).collect()
}

/// 단면 영상을 흉내 낸 불투명한 그림
fn section_image(width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 - width as f32 * 0.6;
            let dy = y as f32 - height as f32 * 0.45;
            let echo = (-(dx * dx + dy * dy) / 900.0).exp();
            let back_wall = if (height * 3 / 4..height * 3 / 4 + 4).contains(&y) {
                0.8
            } else {
                0.0
            };
            let v = (echo + back_wall).min(1.0);
            rgba.extend_from_slice(&[
                (255.0 * v) as u8,
                (200.0 * v * v) as u8,
                (80.0 + 120.0 * (1.0 - v)) as u8,
                255,
            ]);
        }
    }
    rgba
}

/// 두께 지도를 흉내 낸 그림. 재지 않은 칸은 투명하다.
fn map_image(cols: u32, rows: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((cols * rows * 4) as usize);
    for y in 0..rows {
        for x in 0..cols {
            let t = (x + y) as f32 / (cols + rows) as f32;
            let measured = (x + 2 * y) % 7 != 0;
            rgba.extend_from_slice(&[
                (255.0 * t) as u8,
                (255.0 * (1.0 - (2.0 * t - 1.0).abs())) as u8,
                (255.0 * (1.0 - t)) as u8,
                if measured { 255 } else { 0 },
            ]);
        }
    }
    rgba
}

const DESCRIPTION: &str = "기초 윗면에서 잰 단면이다. 깊이 182 mm에 철근으로 보이는 반사가 있고 그 아래 540 mm에서 바닥면 반사가 뚜렷하다. 바닥면 반사가 끊기는 구간은 없다.";
const LONG_MEMO: &str = "피복 두께가 설계값보다 작다. 인접한 두 줄에서도 같은 깊이에 반사가 이어지므로 철근으로 판단한다. 코어를 뽑아 확인할 것을 권한다.";

fn sample_report() -> Report {
    Report {
        title: "콘크리트 초음파 검사 보고서".to_owned(),
        info: pairs(&[
            ("구조물", "한강대교 P3 교각 기초"),
            ("검사자", "홍길동"),
            ("날짜", "2026-12-07"),
            ("장치", "A1040 MIRA, 펌웨어 3.2.1"),
            ("프로그램", "ConTomo 0.4.0"),
            // 풀어 쓴 자모. "측정 메모"로 합쳐져야 한다.
            (
                "\u{110E}\u{1173}\u{11A8}\u{110C}\u{1165}\u{11BC} \u{1106}\u{1166}\u{1106}\u{1169}",
                "표면이 젖어 있었다. 온도 18–22 °C",
            ),
        ]),
        tables: vec![
            ReportTable {
                title: "교정 기록".to_owned(),
                headers: row(&["번호", "방법", "음속", "영점 시간", "잔차"]),
                rows: vec![
                    row(&["1", "두 두께", "2 650 m/s ± 15 m/s", "12.5 µs", "0.8 µs"]),
                    row(&["2", "표면파", "2 702 m/s", "11.9 µs", "–"]),
                ],
            },
            ReportTable {
                title: "주석 표".to_owned(),
                headers: row(&["번호", "위치", "깊이", "종류", "메모"]),
                rows: vec![
                    row(&["1", "x 0.35 m, y 1.20 m", "182 mm", "철근", LONG_MEMO]),
                    row(&[
                        "2",
                        "x 0.90 m, y 1.20 m",
                        "540 mm",
                        "바닥면",
                        "두께 540 mm ± 8 mm",
                    ]),
                    row(&[
                        "3",
                        "x 1.45 m, y 0.60 m",
                        "310 mm",
                        "공극 의심",
                        "크기 약 60 mm × 40 mm",
                    ]),
                ],
            },
        ],
        figures: vec![
            ReportFigure {
                title: "그림 1. 단면 영상(B-스캔)".to_owned(),
                description: DESCRIPTION.to_owned(),
                conditions: pairs(&[
                    ("중심 주파수", "50 kHz"),
                    ("음속", "2 650 m/s"),
                    ("입사각", "45°"),
                    ("커서", "x 0.35 m, z 182 mm, 12.5 µs"),
                ]),
                width: 320,
                height: 200,
                rgba: section_image(320, 200),
            },
            ReportFigure {
                title: "그림 2. 두께 지도".to_owned(),
                description: "격자 0.1 m × 0.1 m로 잰 두께다. 빈칸은 재지 않은 칸이다.".to_owned(),
                conditions: pairs(&[("격자", "12 × 8칸"), ("두께 범위", "512–548 mm")]),
                width: 12,
                height: 8,
                rgba: map_image(12, 8),
            },
        ],
        page: PageSetup::A4,
    }
}

/// 보고서에 넣은 글 가운데 PDF에서 다시 읽혀야 하는 것
const EXPECTED: &[&str] = &[
    "콘크리트 초음파 검사 보고서",
    "구조물",
    "한강대교 P3 교각 기초",
    "홍길동",
    "2026-12-07",
    "A1040 MIRA, 펌웨어 3.2.1",
    "측정 메모",
    "온도 18–22 °C",
    "교정 기록",
    "영점 시간",
    "2 650 m/s ± 15 m/s",
    "12.5 µs",
    "주석 표",
    "공극 의심",
    LONG_MEMO,
    "크기 약 60 mm × 40 mm",
    "그림 1. 단면 영상(B-스캔)",
    DESCRIPTION,
    "입사각",
    "45°",
    "그림 2. 두께 지도",
    "512–548 mm",
];

/// 줄을 나눈 자리와 무관하게 견줄 수 있게 공백을 모두 뺀다
fn squeeze(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn page_numbers(doc: &Document) -> Vec<u32> {
    doc.get_pages().keys().copied().collect()
}

fn extract(doc: &Document) -> String {
    squeeze(&doc.extract_text(&page_numbers(doc)).unwrap())
}

fn dictionaries(doc: &Document) -> impl Iterator<Item = &Dictionary> {
    doc.objects.values().filter_map(|object| match object {
        Object::Dictionary(dict) => Some(dict),
        Object::Stream(stream) => Some(&stream.dict),
        _ => None,
    })
}

fn has_name(dict: &Dictionary, key: &[u8], name: &[u8]) -> bool {
    dict.get(key)
        .and_then(Object::as_name)
        .is_ok_and(|n| n == name)
}

fn refer<'a>(doc: &'a Document, dict: &Dictionary, key: &[u8]) -> Option<&'a Object> {
    doc.get_object(dict.get(key).ok()?.as_reference().ok()?)
        .ok()
}

/// 넣은 글꼴 파일. (FontFile2인지 FontFile3인지, 압축을 푼 내용, BaseFont)
fn embedded_font(doc: &Document) -> (&'static str, Vec<u8>, String) {
    let type0: Vec<&Dictionary> = dictionaries(doc)
        .filter(|dict| has_name(dict, b"Type", b"Font") && has_name(dict, b"Subtype", b"Type0"))
        .collect();
    assert_eq!(type0.len(), 1, "글꼴은 하나만 들어간다");
    let type0 = type0[0];
    assert!(has_name(type0, b"Encoding", b"Identity-H"));

    // 글리프 번호에서 유니코드로 가는 표가 있어야 글을 고르고 찾을 수 있다
    let to_unicode = refer(doc, type0, b"ToUnicode")
        .unwrap()
        .as_stream()
        .unwrap();
    let cmap = String::from_utf8_lossy(&to_unicode.decompressed_content().unwrap()).into_owned();
    assert!(cmap.contains("beginbfchar") || cmap.contains("beginbfrange"));

    let descendants = type0.get(b"DescendantFonts").unwrap().as_array().unwrap();
    let cid_font = doc
        .get_object(descendants[0].as_reference().unwrap())
        .unwrap()
        .as_dict()
        .unwrap();
    let base_font =
        String::from_utf8_lossy(cid_font.get(b"BaseFont").unwrap().as_name().unwrap()).into_owned();
    let descriptor = refer(doc, cid_font, b"FontDescriptor")
        .unwrap()
        .as_dict()
        .unwrap();

    let (key, file) = [("FontFile2", "CIDFontType2"), ("FontFile3", "CIDFontType0")]
        .into_iter()
        .find_map(|(key, subtype)| {
            let file = refer(doc, descriptor, key.as_bytes())?;
            assert!(has_name(cid_font, b"Subtype", subtype.as_bytes()));
            Some((key, file.as_stream().unwrap()))
        })
        .expect("글꼴이 이름으로만 적혀 있고 파일이 들어 있지 않다");
    (key, file.decompressed_content().unwrap(), base_font)
}

fn image_streams(doc: &Document) -> Vec<&Dictionary> {
    dictionaries(doc)
        .filter(|dict| has_name(dict, b"Subtype", b"Image"))
        .collect()
}

/// 쪽마다 쓰는 그림(XObject)의 수
fn images_on_pages(doc: &Document) -> Vec<usize> {
    doc.get_pages()
        .values()
        .map(|page| doc.get_page_images(*page).unwrap().len())
        .collect()
}

fn check_subset_name(base_font: &str) {
    let (tag, name) = base_font.split_once('+').expect("꼬리표가 없다");
    assert_eq!(tag.len(), 6);
    assert!(tag.bytes().all(|b| b.is_ascii_uppercase()));
    assert!(!name.is_empty());
}

#[test]
fn rpt_02_korean_text_images_and_font_survive() {
    let Some(font) = find_font("rpt_02_korean", &[TRUETYPE, COLLECTION, CFF]) else {
        return;
    };
    let report = sample_report();
    let rendered = render_report(&report, font.font()).unwrap();
    assert_eq!(rendered.missing_chars, Vec::<char>::new());

    let doc = Document::load_mem(&rendered.pdf).unwrap();
    assert_eq!(doc.get_pages().len(), rendered.page_count);
    assert_eq!(rendered.page_count, 3);

    // 글이 글로 남아 있다
    let text = extract(&doc);
    for expected in EXPECTED {
        assert!(
            text.contains(&squeeze(expected)),
            "PDF에서 읽은 글에 {expected:?}가 없다:\n{text}"
        );
    }
    assert!(text.contains(&squeeze("1 / 3")) && text.contains(&squeeze("3 / 3")));

    // 그림 둘, 그리고 투명한 칸이 있는 두께 지도의 마스크 하나
    assert_eq!(images_on_pages(&doc).iter().sum::<usize>(), 2);
    let images = image_streams(&doc);
    assert_eq!(images.len(), 3);
    assert_eq!(images.iter().filter(|d| d.has(b"SMask")).count(), 1);
    let sizes: Vec<(i64, i64)> = images
        .iter()
        .filter(|d| has_name(d, b"ColorSpace", b"DeviceRGB"))
        .map(|d| {
            (
                d.get(b"Width").unwrap().as_i64().unwrap(),
                d.get(b"Height").unwrap().as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(sizes, [(320, 200), (12, 8)]);

    // 글꼴은 쓴 글자만 골라 파일째 들어 있다
    let (key, file, base_font) = embedded_font(&doc);
    check_subset_name(&base_font);
    assert!(!file.is_empty());
    assert!(
        file.len() < font.bytes.len() / 10,
        "{key} {}바이트는 원본 {}바이트에서 골라낸 것으로 보이지 않는다",
        file.len(),
        font.bytes.len()
    );
    eprintln!(
        "rpt_02_korean: PDF {}바이트, {key} {}바이트(원본 {}바이트), {base_font}",
        rendered.pdf.len(),
        file.len(),
        font.bytes.len()
    );
    assert!(rendered.pdf.len() < 400_000);

    // 같은 입력은 같은 PDF가 된다
    assert_eq!(render_pdf(&report, font.font()).unwrap(), rendered.pdf);
}

#[test]
fn rpt_02_truetype_font_is_embedded_as_truetype() {
    let Some(font) = find_font("rpt_02_truetype", &[TRUETYPE]) else {
        return;
    };
    let pdf = render_pdf(&sample_report(), font.font()).unwrap();
    let doc = Document::load_mem(&pdf).unwrap();
    let (key, file, _) = embedded_font(&doc);
    assert_eq!(key, "FontFile2");
    assert_eq!(file[..4], [0, 1, 0, 0]);
    assert!(extract(&doc).contains(&squeeze(DESCRIPTION)));
}

#[test]
fn rpt_02_font_collection_face_is_embedded() {
    let Some(font) = find_font("rpt_02_collection", &[COLLECTION]) else {
        return;
    };
    assert_eq!(font.bytes[..4], *b"ttcf");
    assert_ne!(font.index, 0);
    let rendered = render_report(&sample_report(), font.font()).unwrap();
    let doc = Document::load_mem(&rendered.pdf).unwrap();
    let (key, file, base_font) = embedded_font(&doc);
    check_subset_name(&base_font);
    assert!(file.len() < font.bytes.len() / 10);
    eprintln!(
        "rpt_02_collection: PDF {}바이트, {key} {}바이트, {base_font}, 없는 글자 {:?}",
        rendered.pdf.len(),
        file.len(),
        rendered.missing_chars
    );
    let text = extract(&doc);
    for expected in [
        "콘크리트 초음파 검사 보고서",
        "한강대교 P3 교각 기초",
        DESCRIPTION,
    ] {
        assert!(text.contains(&squeeze(expected)), "{expected:?}가 없다");
    }

    // 모음 파일에 없는 번호는 오류다
    let error = render_pdf(
        &sample_report(),
        ReportFont {
            bytes: &font.bytes,
            index: 999,
        },
    )
    .unwrap_err();
    assert!(matches!(error, ReportError::Font(_)), "{error}");
}

#[test]
fn rpt_02_cff_font_is_embedded_as_cff() {
    let Some(font) = find_font("rpt_02_cff", &[CFF]) else {
        return;
    };
    let rendered = render_report(&sample_report(), font.font()).unwrap();
    let doc = Document::load_mem(&rendered.pdf).unwrap();
    let (key, file, base_font) = embedded_font(&doc);
    assert_eq!(key, "FontFile3");
    check_subset_name(&base_font);
    // 껍데기 없는 CFF 표다. 머리의 첫 바이트는 판 번호 1이다.
    assert_eq!(file[0], 1);
    assert!(file.len() < font.bytes.len() / 10);
    eprintln!(
        "rpt_02_cff: PDF {}바이트, {key} {}바이트, {base_font}, 없는 글자 {:?}",
        rendered.pdf.len(),
        file.len(),
        rendered.missing_chars
    );
    let text = extract(&doc);
    for expected in [
        "콘크리트 초음파 검사 보고서",
        "한강대교 P3 교각 기초",
        DESCRIPTION,
    ] {
        assert!(text.contains(&squeeze(expected)), "{expected:?}가 없다");
    }
}

#[test]
fn rpt_02_missing_glyph_is_a_warning_not_an_error() {
    let Some(font) = find_font("rpt_02_missing", &[TRUETYPE, COLLECTION, CFF]) else {
        return;
    };
    // 선형문자 B와 16번 평면의 사용자 정의 글자는 한글 글꼴에 없다
    let report = Report {
        title: "없는 글자 \u{10000}와 \u{10FFFD}".to_owned(),
        info: pairs(&[("구조물", "시험체 \u{10000}")]),
        ..Report::default()
    };
    let rendered = render_report(&report, font.font()).unwrap();
    assert_eq!(rendered.missing_chars, ['\u{10000}', '\u{10FFFD}']);

    let doc = Document::load_mem(&rendered.pdf).unwrap();
    let text = extract(&doc);
    assert!(text.contains("없는글자"), "{text}");
    assert!(text.contains("시험체"), "{text}");
    assert!(!text.contains('\u{10000}'));
}

#[test]
fn rpt_02_bad_font_bytes_are_a_clear_error() {
    let report = sample_report();
    for bytes in [&b""[..], b"not a font", &[0u8; 4096]] {
        let error = render_pdf(&report, ReportFont { bytes, index: 0 }).unwrap_err();
        assert!(matches!(error, ReportError::Font(_)), "{error:?}");
        assert!(error.to_string().contains("글꼴"), "{error}");
    }
    // 글꼴 표의 목록만 있고 내용이 없는 파일
    let mut truncated = vec![0, 1, 0, 0, 0, 1, 0, 16, 0, 0, 0, 0];
    truncated.extend_from_slice(b"glyf");
    truncated.extend_from_slice(&[0; 12]);
    let error = render_pdf(
        &report,
        ReportFont {
            bytes: &truncated,
            index: 0,
        },
    )
    .unwrap_err();
    assert!(matches!(error, ReportError::Font(_)), "{error:?}");
}

#[test]
fn rpt_02_figure_with_wrong_data_length_is_an_error() {
    let mut report = sample_report();
    report.figures[1].rgba.pop();
    // 글꼴보다 그림을 먼저 보므로 글꼴이 없어도 시험할 수 있다
    let error = render_pdf(
        &report,
        ReportFont {
            bytes: b"",
            index: 0,
        },
    )
    .unwrap_err();
    match &error {
        ReportError::Figure { number, len, .. } => {
            assert_eq!(*number, 2);
            assert_eq!(*len, 12 * 8 * 4 - 1);
        }
        other => panic!("{other:?}"),
    }
    assert!(error.to_string().contains("그림 2. 두께 지도"), "{error}");

    let mut report = sample_report();
    report.figures[0].width = 0;
    report.figures[0].rgba.clear();
    assert!(matches!(
        render_pdf(
            &report,
            ReportFont {
                bytes: b"",
                index: 0
            }
        ),
        Err(ReportError::Figure { number: 1, .. })
    ));
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("contomo-report-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn rpt_02_write_pdf_saves_the_file() {
    let Some(font) = find_font("rpt_02_write", &[TRUETYPE, COLLECTION, CFF]) else {
        return;
    };
    let dir = TempDir::new("write");
    let path = dir.0.join("검사 보고서.pdf");
    write_pdf(&sample_report(), font.font(), &path).unwrap();

    let doc = Document::load(&path).unwrap();
    assert_eq!(doc.get_pages().len(), 3);
    assert!(extract(&doc).contains(&squeeze("콘크리트 초음파 검사 보고서")));
    // 쓰다 만 임시 파일이 남지 않는다
    let names: Vec<_> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["검사 보고서.pdf"]);

    // 쓸 수 없는 자리면 경로를 알려 준다
    let missing = dir.0.join("없는 폴더").join("보고서.pdf");
    let error = write_pdf(&sample_report(), font.font(), &missing).unwrap_err();
    assert!(matches!(error, ReportError::Io { .. }), "{error:?}");
}

#[test]
fn rpt_02_long_table_paginates_in_the_pdf() {
    let Some(font) = find_font("rpt_02_long_table", &[TRUETYPE, COLLECTION, CFF]) else {
        return;
    };
    let report = Report {
        title: "주석이 많은 보고서".to_owned(),
        tables: vec![ReportTable {
            title: "주석 표".to_owned(),
            headers: row(&["번호", "위치", "깊이", "메모"]),
            rows: (1..=120)
                .map(|n| {
                    vec![
                        format!("행{n:03}끝"),
                        format!("x {:.2} m", f64::from(n) * 0.05),
                        format!("{} mm", 100 + n),
                        "철근으로 보이는 반사".to_owned(),
                    ]
                })
                .collect(),
        }],
        ..Report::default()
    };
    let RenderedReport {
        pdf, page_count, ..
    } = render_report(&report, font.font()).unwrap();
    assert!(page_count >= 3);
    let doc = Document::load_mem(&pdf).unwrap();
    assert_eq!(doc.get_pages().len(), page_count);

    // 머리 행은 쪽마다 한 번씩 나오고 행은 모두 한 번씩 나온다
    let mut rows = 0;
    for number in page_numbers(&doc) {
        let text = squeeze(&doc.extract_text(&[number]).unwrap());
        assert_eq!(text.matches("깊이").count(), 1, "{number}쪽");
        assert!(text.contains(&squeeze(&format!("{number} / {page_count}"))));
        rows += text.matches("끝").count();
    }
    assert_eq!(rows, 120);
    let text = extract(&doc);
    for n in 1..=120 {
        assert_eq!(text.matches(&format!("행{n:03}끝")).count(), 1);
    }
}

/// 사람이 열어 볼 견본을 `target/report-sample.pdf`에 쓴다.
///
/// ```text
/// cargo test -p contomo-io --test report_pdf -- --ignored --nocapture sample
/// ```
///
/// 다른 글꼴로 보려면 환경 변수 `CONTOMO_REPORT_FONT`에 글꼴 파일을, 모음 파일이면
/// `CONTOMO_REPORT_FONT_INDEX`에 번호를 준다.
#[test]
#[ignore = "사람이 열어 볼 견본 PDF를 만든다"]
fn write_sample_pdf() {
    let chosen = std::env::var_os("CONTOMO_REPORT_FONT").map(|path| FoundFont {
        path: "CONTOMO_REPORT_FONT",
        bytes: std::fs::read(path).unwrap(),
        index: std::env::var("CONTOMO_REPORT_FONT_INDEX").map_or(0, |index| index.parse().unwrap()),
    });
    let found = || find_font("write_sample_pdf", &[TRUETYPE, COLLECTION, CFF]);
    let Some(font) = chosen.or_else(found) else {
        return;
    };
    let mut report = sample_report();
    // 표가 다음 쪽으로 이어지는 모습도 보이게 한다
    let annotations = &mut report.tables[1].rows;
    for n in 4..=45 {
        annotations.push(vec![
            n.to_string(),
            format!(
                "x {:.2} m, y {:.2} m",
                f64::from(n) * 0.11,
                f64::from(n % 7) * 0.2
            ),
            format!("{} mm", 150 + n * 7),
            if n % 3 == 0 { "철근" } else { "바닥면" }.to_owned(),
            if n % 5 == 0 {
                LONG_MEMO
            } else {
                "특이 사항 없음"
            }
            .to_owned(),
        ]);
    }

    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&target).unwrap();
    let path = target.join("report-sample.pdf");
    let rendered = render_report(&report, font.font()).unwrap();
    rendered.save(&path).unwrap();
    eprintln!(
        "write_sample_pdf: {} ({}바이트, {}쪽, 없는 글자 {:?})",
        path.display(),
        rendered.pdf.len(),
        rendered.page_count,
        rendered.missing_chars
    );
}
