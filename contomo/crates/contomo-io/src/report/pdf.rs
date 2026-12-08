//! 글꼴 읽기와 PDF 쓰기.
//!
//! 글꼴은 CID 글꼴(Type 0, Identity-H)로 넣는다. 쓴 글자의 글리프만 골라 새 번호를 매기고
//! 그 번호를 그대로 글자 코드로 쓴다. 글리프 번호에서 유니코드로 가는 표(ToUnicode)를 함께
//! 넣으므로 PDF에서 글을 고르고 찾을 수 있다.

use std::collections::{BTreeMap, BTreeSet};

use contomo_core::Message;
use miniz_oxide::deflate::compress_to_vec_zlib;
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use skrifa::charmap::Charmap;
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::GlyphMetrics;
use skrifa::string::StringId;
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};
use subsetter::GlyphRemapper;

use super::layout::{Item, Layout};
use super::text::Measure;
use super::{Report, ReportError, ReportFont};

const FONT_NAME: Name<'static> = Name(b"F1");
const SYSTEM_INFO: SystemInfo<'static> = SystemInfo {
    registry: Str(b"Adobe"),
    ordering: Str(b"Identity"),
    supplement: 0,
};
/// 표의 선
const RULE_WIDTH: f32 = 0.5;
const RULE_GRAY: f32 = 0.55;
const COMPRESSION: u8 = 6;

/// 읽은 글꼴. 글자의 글리프와 너비를 알려 준다.
pub(crate) struct Face<'a> {
    data: &'a [u8],
    index: u32,
    font: FontRef<'a>,
    charmap: Charmap<'a>,
    glyph_metrics: GlyphMetrics<'a>,
    units_per_em: f32,
    /// 윤곽선이 CFF다. 아니면 TrueType이다.
    cff: bool,
    space: Option<u16>,
    /// 글꼴에 없는 글자 대신 그리는 글리프
    fallback: u16,
}

impl<'a> Face<'a> {
    pub(crate) fn new(font: ReportFont<'a>) -> Result<Self, ReportError> {
        let face = FontRef::from_index(font.bytes, font.index).map_err(|error| {
            let index = font.index;
            ReportError::Font(Message::new(
                format!("글꼴 파일이 아니거나 {index}번 글꼴이 없다({error})"),
                format!("this is not a font file, or it has no font number {index} ({error})"),
            ))
        })?;
        let has = |tag: &[u8; 4]| face.table_data(Tag::new(tag)).is_some();
        let cff = if has(b"glyf") {
            false
        } else if has(b"CFF ") {
            true
        } else if has(b"CFF2") {
            return Err(ReportError::Font(Message::new(
                "가변 CFF2 글꼴은 다루지 못한다. TrueType이나 CFF 글꼴을 써야 한다",
                "variable CFF2 fonts are not supported. Use a TrueType or CFF font",
            )));
        } else {
            return Err(ReportError::Font(Message::new(
                "글자의 윤곽선(glyf, CFF)이 없는 글꼴이다",
                "the font has no glyph outlines (glyf, CFF)",
            )));
        };
        let charmap = face.charmap();
        if !charmap.has_map() {
            return Err(ReportError::Font(Message::new(
                "유니코드 글자 표(cmap)가 없는 글꼴이다",
                "the font has no Unicode character map (cmap)",
            )));
        }
        let units_per_em = face
            .metrics(Size::unscaled(), LocationRef::default())
            .units_per_em;
        if units_per_em == 0 {
            return Err(ReportError::Font(Message::new(
                "글꼴의 단위(unitsPerEm)가 0이다",
                "the font's unitsPerEm is 0",
            )));
        }

        let mut this = Self {
            data: font.bytes,
            index: font.index,
            glyph_metrics: face.glyph_metrics(Size::unscaled(), LocationRef::default()),
            font: face,
            charmap,
            units_per_em: f32::from(units_per_em),
            cff,
            space: None,
            fallback: 0,
        };
        this.space = this.glyph(' ');
        this.fallback = this.glyph('\u{FFFD}').or(this.glyph('?')).unwrap_or(0);
        Ok(this)
    }

    fn glyph(&self, c: char) -> Option<u16> {
        let glyph = self.charmap.map(c)?;
        u16::try_from(glyph.to_u32()).ok().filter(|id| *id != 0)
    }

    /// 글자를 그릴 글리프. 글꼴에 없는 글자면 대체 글리프와 `true`를 돌려준다.
    /// 모양이 같은 다른 글자가 있으면 그것으로 그리고, 글꼴에 없는 공백 문자는 빈칸으로
    /// 그린다. 둘 다 없는 글자로 치지 않는다.
    fn resolve(&self, c: char) -> (u16, bool) {
        if let Some(glyph) = self.glyph(c).or_else(|| self.glyph(twin(c)?)) {
            (glyph, false)
        } else if let Some(space) = self.space.filter(|_| c.is_whitespace()) {
            (space, false)
        } else {
            (self.fallback, true)
        }
    }

    /// 글리프의 너비. 단위는 글꼴 단위다.
    fn glyph_advance(&self, glyph: u16) -> f32 {
        self.glyph_metrics
            .advance_width(GlyphId::new(u32::from(glyph)))
            .unwrap_or(self.units_per_em)
    }

    /// PDF에 적는 글꼴 이름. 글꼴의 PostScript 이름에서 PDF 이름에 쓸 수 없는 글자를 뺀다.
    fn postscript_name(&self) -> String {
        let name: String = self
            .font
            .localized_strings(StringId::POSTSCRIPT_NAME)
            .english_or_first()
            .map(|name| {
                name.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    .take(63)
                    .collect()
            })
            .unwrap_or_default();
        if name.is_empty() {
            "ReportFont".to_owned()
        } else {
            name
        }
    }
}

/// 유니코드가 같은 글자로 치는(호환 분해가 서로 같은) 단위 기호와 그리스·라틴 글자의 짝.
/// 한글 글꼴은 둘 가운데 하나만 가진 것이 있다.
fn twin(c: char) -> Option<char> {
    Some(match c {
        'µ' => 'μ',
        'μ' => 'µ',
        '\u{2126}' => 'Ω',
        'Ω' => '\u{2126}',
        '\u{212B}' => 'Å',
        'Å' => '\u{212B}',
        '\u{212A}' => 'K',
        _ => return None,
    })
}

impl Measure for Face<'_> {
    fn advance(&self, c: char) -> f32 {
        self.glyph_advance(self.resolve(c).0) / self.units_per_em
    }
}

/// 보고서에 쓴 글리프
struct Used {
    /// 글꼴의 글리프 번호에서 PDF에 넣는 글꼴의 글리프 번호로
    remapper: GlyphRemapper,
    /// 새 글리프 번호마다의 너비. 단위는 1/1000 em이다.
    widths: Vec<f32>,
    /// 새 글리프 번호가 나타내는 글자. 뒤의 값은 글꼴에 있는 글자인지다.
    unicode: BTreeMap<u16, (char, bool)>,
    missing: BTreeSet<char>,
}

impl Used {
    fn new(face: &Face<'_>) -> Self {
        // 0번 글리프(.notdef)는 언제나 0번으로 들어간다
        Self {
            remapper: GlyphRemapper::new(),
            widths: vec![face.glyph_advance(0) * 1000.0 / face.units_per_em],
            unicode: BTreeMap::new(),
            missing: BTreeSet::new(),
        }
    }

    /// 글을 글자마다 두 바이트인 글리프 번호로 바꾼다
    fn encode(&mut self, face: &Face<'_>, text: &str) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(text.len() * 2);
        for c in text.chars() {
            let (glyph, missing) = face.resolve(c);
            if missing {
                self.missing.insert(c);
            }
            let id = self.remapper.remap(glyph);
            if usize::from(id) == self.widths.len() {
                self.widths
                    .push(face.glyph_advance(glyph) * 1000.0 / face.units_per_em);
            }
            // 한 글리프를 여러 글자가 쓰면 먼저 나온 글자로 적는다. 다만 대체 글리프가
            // 진짜 글자의 글리프이기도 하면 진짜 글자가 먼저다.
            let entry = if missing {
                ('\u{FFFD}', false)
            } else {
                (c, true)
            };
            let known = self.unicode.entry(id).or_insert(entry);
            if entry.1 && !known.1 {
                *known = entry;
            }
            bytes.extend_from_slice(&id.to_be_bytes());
        }
        bytes
    }

    /// 넣는 글꼴마다 다른 여섯 글자 꼬리표. 같은 글리프를 쓰면 같은 꼬리표가 나온다.
    fn tag(&self) -> String {
        let mut hash: u32 = 0x811C_9DC5;
        for glyph in self.remapper.remapped_gids() {
            for byte in glyph.to_be_bytes() {
                hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
            }
        }
        (0..6)
            .map(|_| {
                let letter = b'A' + (hash % 26) as u8;
                hash /= 26;
                char::from(letter)
            })
            .collect()
    }
}

/// 만든 PDF와 글꼴에 없던 글자
pub(crate) struct Output {
    pub pdf: Vec<u8>,
    pub missing: Vec<char>,
}

fn compress(data: &[u8]) -> Vec<u8> {
    compress_to_vec_zlib(data, COMPRESSION)
}

fn image_name(figure: usize) -> String {
    format!("Im{}", figure + 1)
}

/// 그림의 크기와 자료 길이가 맞는지 본다. PDF에 적을 수 있는 크기를 돌려준다.
pub(crate) fn check_figures(report: &Report) -> Result<Vec<(i32, i32)>, ReportError> {
    let mut sizes = Vec::with_capacity(report.figures.len());
    for (index, figure) in report.figures.iter().enumerate() {
        let expected = u64::from(figure.width) * u64::from(figure.height) * 4;
        let size = i32::try_from(figure.width)
            .ok()
            .zip(i32::try_from(figure.height).ok())
            .filter(|_| expected != 0 && u64::try_from(figure.rgba.len()) == Ok(expected));
        let Some(size) = size else {
            return Err(ReportError::Figure {
                number: index + 1,
                title: figure.title.clone(),
                width: figure.width,
                height: figure.height,
                len: figure.rgba.len(),
            });
        };
        sizes.push(size);
    }
    Ok(sizes)
}

/// 배치한 보고서를 PDF로 쓴다
pub(crate) fn write(
    report: &Report,
    layout: &Layout,
    face: &Face<'_>,
) -> Result<Output, ReportError> {
    let sizes = check_figures(report)?;
    let mut next = Ref::new(1);
    let catalog_id = next.bump();
    let tree_id = next.bump();
    let info_id = next.bump();
    let font_id = next.bump();
    let cid_font_id = next.bump();
    let descriptor_id = next.bump();
    let font_file_id = next.bump();
    let to_unicode_id = next.bump();

    let mut pdf = Pdf::new();
    pdf.catalog(catalog_id).pages(tree_id);
    let title = super::text::normalize(&report.title).replace('\n', " ");
    let mut info = pdf.document_info(info_id);
    if !title.is_empty() {
        info.title(TextStr(&title));
    }
    info.producer(TextStr("ConTomo"));
    info.finish();

    // 그림. 알파가 있으면 따로 마스크로 넣는다.
    let mut image_ids = Vec::with_capacity(report.figures.len());
    for (figure, (width, height)) in report.figures.iter().zip(sizes) {
        let (pixels, _) = figure.rgba.as_chunks::<4>();
        let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let mask_id = if pixels.iter().any(|p| p[3] != u8::MAX) {
            let alpha: Vec<u8> = pixels.iter().map(|p| p[3]).collect();
            let id = next.bump();
            let samples = compress(&alpha);
            let mut mask = pdf.image_xobject(id, &samples);
            mask.filter(Filter::FlateDecode);
            mask.width(width);
            mask.height(height);
            mask.color_space().device_gray();
            mask.bits_per_component(8);
            Some(id)
        } else {
            None
        };
        let id = next.bump();
        let samples = compress(&rgb);
        let mut image = pdf.image_xobject(id, &samples);
        image.filter(Filter::FlateDecode);
        image.width(width);
        image.height(height);
        image.color_space().device_rgb();
        image.bits_per_component(8);
        if let Some(mask_id) = mask_id {
            image.s_mask(mask_id);
        }
        image.finish();
        image_ids.push(id);
    }

    // 쪽
    let mut used = Used::new(face);
    let mut page_ids = Vec::with_capacity(layout.pages.len());
    for items in &layout.pages {
        let page_id = next.bump();
        let content_id = next.bump();
        page_ids.push(page_id);

        let mut content = Content::new();
        let mut figures = BTreeSet::new();
        for item in items {
            match item {
                Item::Text {
                    x,
                    baseline,
                    size,
                    gray,
                    text,
                    ..
                } => {
                    let glyphs = used.encode(face, text);
                    content.set_fill_gray(*gray);
                    content.begin_text();
                    content.set_font(FONT_NAME, *size);
                    content.set_text_matrix([1.0, 0.0, 0.0, 1.0, *x, layout.height - baseline]);
                    content.show(Str(&glyphs));
                    content.end_text();
                }
                Item::Rule { x1, y1, x2, y2 } => {
                    content.set_stroke_gray(RULE_GRAY);
                    content.set_line_width(RULE_WIDTH);
                    content.move_to(*x1, layout.height - y1);
                    content.line_to(*x2, layout.height - y2);
                    content.stroke();
                }
                Item::Fill { x, y, w, h, gray } => {
                    content.set_fill_gray(*gray);
                    content.rect(*x, layout.height - y - h, *w, *h);
                    content.fill_nonzero();
                }
                Item::Image { figure, x, y, w, h } => {
                    figures.insert(*figure);
                    content.save_state();
                    content.transform([*w, 0.0, 0.0, *h, *x, layout.height - y - h]);
                    content.x_object(Name(image_name(*figure).as_bytes()));
                    content.restore_state();
                }
            }
        }
        let stream = compress(&content.finish());
        pdf.stream(content_id, &stream).filter(Filter::FlateDecode);

        let mut page = pdf.page(page_id);
        page.parent(tree_id);
        page.media_box(Rect::new(0.0, 0.0, layout.width, layout.height));
        page.contents(content_id);
        let mut resources = page.resources();
        resources.fonts().pair(FONT_NAME, font_id);
        if !figures.is_empty() {
            let mut objects = resources.x_objects();
            for figure in figures {
                if let Some(id) = image_ids.get(figure) {
                    objects.pair(Name(image_name(figure).as_bytes()), *id);
                }
            }
        }
    }
    pdf.pages(tree_id)
        .kids(page_ids.iter().copied())
        .count(i32::try_from(page_ids.len()).unwrap_or(i32::MAX));

    // 글꼴. 쓴 글리프만 남긴다.
    let subset = subsetter::subset(face.data, face.index, &used.remapper)
        .map_err(|error| ReportError::FontSubset(Message::same(error.to_string())))?;
    let base_name = format!("{}+{}", used.tag(), face.postscript_name());
    let font_file = if face.cff {
        // CFF 글꼴은 OpenType 껍데기를 벗기고 CFF 표만 넣는다
        let table = FontRef::new(&subset)
            .ok()
            .and_then(|font| font.table_data(Tag::new(b"CFF ")))
            .ok_or_else(|| {
                ReportError::FontSubset(Message::new(
                    "골라낸 글꼴에 CFF 표가 없다",
                    "the subset font has no CFF table",
                ))
            })?;
        compress(table.as_bytes())
    } else {
        compress(&subset)
    };
    let mut file = pdf.stream(font_file_id, &font_file);
    file.filter(Filter::FlateDecode);
    if face.cff {
        file.pair(Name(b"Subtype"), Name(b"CIDFontType0C"));
    } else {
        file.pair(
            Name(b"Length1"),
            i32::try_from(subset.len()).unwrap_or(i32::MAX),
        );
    }
    file.finish();

    let type0_name = if face.cff {
        format!("{base_name}-Identity-H")
    } else {
        base_name.clone()
    };
    pdf.type0_font(font_id)
        .base_font(Name(type0_name.as_bytes()))
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(cid_font_id)
        .to_unicode(to_unicode_id);

    let mut cid_font = pdf.cid_font(cid_font_id);
    cid_font.subtype(if face.cff {
        CidFontType::Type0
    } else {
        CidFontType::Type2
    });
    cid_font.base_font(Name(base_name.as_bytes()));
    cid_font.system_info(SYSTEM_INFO);
    cid_font.font_descriptor(descriptor_id);
    cid_font.default_width(1000.0);
    cid_font
        .widths()
        .consecutive(0, used.widths.iter().copied());
    if !face.cff {
        cid_font.cid_to_gid_map_predefined(Name(b"Identity"));
    }
    cid_font.finish();

    let metrics = face.font.metrics(Size::unscaled(), LocationRef::default());
    let scale = 1000.0 / face.units_per_em;
    let bbox = metrics.bounds.map_or(
        Rect::new(0.0, metrics.descent * scale, 1000.0, metrics.ascent * scale),
        |b| {
            Rect::new(
                b.x_min * scale,
                b.y_min * scale,
                b.x_max * scale,
                b.y_max * scale,
            )
        },
    );
    let mut descriptor = pdf.font_descriptor(descriptor_id);
    descriptor
        .name(Name(base_name.as_bytes()))
        .flags(FontFlags::SYMBOLIC)
        .bbox(bbox)
        .italic_angle(metrics.italic_angle)
        .ascent(metrics.ascent * scale)
        .descent(metrics.descent * scale)
        .cap_height(metrics.cap_height.unwrap_or(metrics.ascent) * scale)
        // 글꼴 파일에 없는 값이다. 글꼴을 넣으므로 보는 쪽에서 쓰이지 않는다.
        .stem_v(80.0);
    if face.cff {
        descriptor.font_file3(font_file_id);
    } else {
        descriptor.font_file2(font_file_id);
    }
    descriptor.finish();

    let mut cmap = UnicodeCmap::<u16>::new(Name(b"Custom"), SYSTEM_INFO);
    for (glyph, (c, _)) in &used.unicode {
        cmap.pair(*glyph, *c);
    }
    let cmap = compress(&cmap.finish());
    pdf.cmap(to_unicode_id, &cmap).filter(Filter::FlateDecode);

    Ok(Output {
        pdf: pdf.finish(),
        missing: used.missing.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::layout::layout;
    use super::super::layout::tests::assert_inside_margins;
    use super::super::text::text_width;
    use super::super::{ReportFigure, ReportTable};
    use super::*;

    /// 이 컴퓨터에 있는 한글 글꼴. 저장소에는 글꼴을 두지 않는다.
    fn system_font() -> Option<Vec<u8>> {
        [
            r"C:\Windows\Fonts\malgun.ttf",
            "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/System/Library/Fonts/Supplemental/AppleGothic.ttf",
        ]
        .iter()
        .find_map(|path| std::fs::read(path).ok())
    }

    #[test]
    fn twins_go_both_ways() {
        for c in ['µ', 'μ', 'Ω', '\u{2126}', 'Å', '\u{212B}'] {
            let other = twin(c).unwrap();
            assert_ne!(other, c);
            assert_eq!(twin(other), Some(c));
        }
        assert_eq!(twin('가'), None);
    }

    #[test]
    fn real_font_keeps_long_korean_text_inside_the_margins() {
        let Some(bytes) = system_font() else {
            eprintln!("건너뜀: 이 컴퓨터에 시험할 한글 글꼴이 없다");
            return;
        };
        let face = Face::new(ReportFont {
            bytes: &bytes,
            index: 0,
        })
        .unwrap();
        assert!(face.advance('가') > 0.5 && face.advance('가') <= 1.0);

        let korean = "콘크리트구조물의두께와내부결함을초음파로재어기록한다".repeat(10);
        let mixed =
            "음속 2 650 m/s ± 15 m/s, 영점 시간 12.5 µs, 격자 0.1 m × 0.1 m, 온도 18–22 °C. "
                .repeat(8);
        let report = Report {
            title: korean.clone(),
            info: vec![
                ("구조물".to_owned(), korean.clone()),
                (mixed.clone(), mixed.clone()),
            ],
            tables: vec![ReportTable {
                title: mixed.clone(),
                headers: vec!["번호".to_owned(), korean.clone(), "메모".to_owned()],
                rows: vec![vec!["1".to_owned(), mixed.clone(), korean.clone()]],
            }],
            figures: vec![ReportFigure {
                title: korean.clone(),
                description: mixed.clone(),
                conditions: vec![(korean.clone(), mixed.clone())],
                width: 4,
                height: 3,
                rgba: vec![0; 48],
            }],
            ..Report::default()
        };
        let layout = layout(&report, &face).unwrap();
        assert_inside_margins(&layout);

        // 줄마다 적어 둔 너비는 글꼴로 다시 잰 너비와 같고, 긴 글은 쪽 너비를 거의 채운다
        let content_width = layout.width - 2.0 * 18.0 * 72.0 / 25.4;
        let mut widest = 0.0_f32;
        for item in layout.pages.iter().flatten() {
            if let Item::Text {
                text, size, width, ..
            } = item
            {
                assert!((text_width(text, *size, &face) - width).abs() < 0.01);
                assert!(*width <= content_width + 0.01, "{text:?}");
                widest = widest.max(*width);
            }
        }
        assert!(widest > 0.9 * content_width);
    }
}
