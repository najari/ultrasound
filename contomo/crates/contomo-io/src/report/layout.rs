//! 쪽 배치. 글자 너비는 [`Measure`]로만 재므로 글꼴 파일 없이 시험할 수 있다.
//!
//! 길이의 단위는 포인트(1/72인치)이고 원점은 쪽의 왼쪽 위, y는 아래로 자란다.

use super::text::{Line, Measure, normalize, text_width, wrap};
use super::{Report, ReportError, ReportFigure, ReportTable};

const POINTS_PER_MM: f32 = 72.0 / 25.4;

const TITLE_SIZE: f32 = 20.0;
const HEADING_SIZE: f32 = 13.0;
const BODY_SIZE: f32 = 10.0;
const SMALL_SIZE: f32 = 9.0;
const FOOTER_SIZE: f32 = 8.5;
/// 줄 높이를 글자 크기로 나눈 값
const LEADING: f32 = 1.5;
/// 줄의 가운데에서 기준선까지를 글자 크기로 나눈 값. 한글이 줄의 가운데에 놓인다.
const BASELINE_DROP: f32 = 0.35;

const BLACK: f32 = 0.0;
/// 이름 칸과 쪽 번호의 글자 밝기
const DIM: f32 = 0.35;
/// 표 머리 행의 바탕 밝기
const HEADER_FILL: f32 = 0.92;

/// 제목과 그 아래 내용 사이
const HEADING_GAP: f32 = 5.0;
/// 표와 표, 그림과 그림 사이
const SECTION_GAP: f32 = 20.0;
/// 내용을 놓을 자리의 가장 작은 너비와 높이
const MIN_CONTENT: f32 = 140.0;
/// 한 쪽보다 긴 행을 나눌 때 앞쪽에 남기는 가장 적은 줄 수
const MIN_SPLIT_LINES: usize = 2;
const EPS: f32 = 0.01;

/// 쪽에 놓은 것 하나
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Item {
    Text {
        x: f32,
        baseline: f32,
        size: f32,
        gray: f32,
        text: String,
        width: f32,
    },
    /// 표의 선
    Rule { x1: f32, y1: f32, x2: f32, y2: f32 },
    /// 채운 사각형
    Fill {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        gray: f32,
    },
    /// `Report::figures`의 `figure`번째 그림
    Image {
        figure: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
}

/// 배치를 마친 보고서
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layout {
    pub width: f32,
    pub height: f32,
    pub pages: Vec<Vec<Item>>,
}

/// 표를 그리는 방식
#[derive(Debug, Clone, Copy)]
struct GridStyle {
    size: f32,
    pad_x: f32,
    pad_y: f32,
    /// 선을 긋고 열을 쪽 너비에 맞춘다. 아니면 (이름, 값) 목록으로 그린다.
    ruled: bool,
}

const TABLE: GridStyle = GridStyle {
    size: SMALL_SIZE,
    pad_x: 5.0,
    pad_y: 3.0,
    ruled: true,
};
const INFO: GridStyle = GridStyle {
    size: BODY_SIZE,
    pad_x: 7.0,
    pad_y: 1.5,
    ruled: false,
};
const CONDITIONS: GridStyle = GridStyle {
    size: SMALL_SIZE,
    pad_x: 6.0,
    pad_y: 0.5,
    ruled: false,
};

/// 열 너비를 정하고 칸마다 줄을 나눈 표
struct Grid {
    style: GridStyle,
    /// 첫 열의 왼쪽 끝
    x: f32,
    widths: Vec<f32>,
    /// 쪽마다 다시 그리는 머리 행
    header: Option<Vec<Vec<Line>>>,
    rows: Vec<Vec<Vec<Line>>>,
}

impl Grid {
    fn line_height(&self) -> f32 {
        self.style.size * LEADING
    }

    fn band_height(&self, lines: usize) -> f32 {
        lines as f32 * self.line_height() + 2.0 * self.style.pad_y
    }

    fn header_height(&self) -> f32 {
        self.header
            .as_ref()
            .map_or(0.0, |cells| self.band_height(line_count(cells)))
    }

    /// 쪽을 넘기지 않고 한 번에 놓을 때의 높이
    fn height(&self) -> f32 {
        let rows: f32 = self
            .rows
            .iter()
            .map(|cells| self.band_height(line_count(cells)))
            .sum();
        self.header_height() + rows
    }
}

/// 행의 줄 수. 빈 행도 한 줄을 차지한다.
fn line_count(cells: &[Vec<Line>]) -> usize {
    cells.iter().map(Vec::len).max().unwrap_or(0).max(1)
}

/// 열의 본래 너비 `natural`을 `available`에 맞춘다.
///
/// 다 들어가면 본래 너비에 비례해 늘린다. 넘치면 좁은 열은 본래 너비를 지키고 넓은 열끼리
/// 남은 너비를 똑같이 나눈다.
fn fit_columns(natural: &[f32], available: f32) -> Vec<f32> {
    let count = natural.len();
    let total: f32 = natural.iter().sum();
    if total <= EPS {
        return vec![available / count.max(1) as f32; count];
    }
    if total <= available {
        return natural.iter().map(|w| w * available / total).collect();
    }
    let mut widths = vec![0.0; count];
    let mut settled = vec![false; count];
    let mut left = available;
    let mut open = count;
    loop {
        let share = left / open as f32;
        let mut changed = false;
        for i in 0..count {
            if !settled[i] && natural[i] <= share {
                widths[i] = natural[i];
                settled[i] = true;
                left -= natural[i];
                open -= 1;
                changed = true;
            }
        }
        if open == 0 {
            break;
        }
        if !changed {
            for i in 0..count {
                if !settled[i] {
                    widths[i] = left / open as f32;
                }
            }
            break;
        }
    }
    widths
}

/// 내용을 위에서 아래로 놓아 가는 자리
struct Flow<'a> {
    m: &'a dyn Measure,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    y: f32,
    pages: Vec<Vec<Item>>,
}

impl Flow<'_> {
    fn width(&self) -> f32 {
        self.right - self.left
    }

    fn height(&self) -> f32 {
        self.bottom - self.top
    }

    fn remaining(&self) -> f32 {
        self.bottom - self.y
    }

    fn at_top(&self) -> bool {
        self.y <= self.top + EPS
    }

    fn new_page(&mut self) {
        self.pages.push(Vec::new());
        self.y = self.top;
    }

    fn push(&mut self, item: Item) {
        if let Some(page) = self.pages.last_mut() {
            page.push(item);
        }
    }

    /// 높이 `height`가 남은 자리에 들어가지 않으면 다음 쪽으로 넘어간다
    fn keep(&mut self, height: f32) {
        if height > self.remaining() + EPS && !self.at_top() {
            self.new_page();
        }
    }

    /// 쪽의 맨 위가 아니면 `height`만큼 띄운다
    fn gap(&mut self, height: f32) {
        if !self.at_top() {
            self.y = (self.y + height).min(self.bottom);
        }
    }

    fn text(&mut self, line: &Line, x: f32, top: f32, size: f32, gray: f32) {
        if line.text.is_empty() {
            return;
        }
        self.push(Item::Text {
            x,
            baseline: top + size * (LEADING / 2.0 + BASELINE_DROP),
            size,
            gray,
            text: line.text.clone(),
            width: line.width,
        });
    }

    /// 줄을 차례로 놓는다. 자리가 모자라면 줄 사이에서 쪽을 넘긴다.
    fn lines(&mut self, lines: &[Line], size: f32, gray: f32) {
        let line_height = size * LEADING;
        for line in lines {
            self.keep(line_height);
            self.text(line, self.left, self.y, size, gray);
            self.y += line_height;
        }
    }

    fn lines_height(lines: &[Line], size: f32) -> f32 {
        lines.len() as f32 * size * LEADING
    }

    fn wrap(&self, text: &str, size: f32) -> Vec<Line> {
        wrap(&normalize(text), size, self.width(), self.m)
    }

    /// 열 너비를 정하고 칸의 글을 줄로 나눈다. 열이 하나도 없으면 `None`이다.
    fn grid(&self, headers: &[String], rows: &[Vec<String>], style: GridStyle) -> Option<Grid> {
        let columns = rows
            .iter()
            .map(Vec::len)
            .chain([headers.len()])
            .max()
            .unwrap_or(0);
        if columns == 0 {
            return None;
        }
        let headers: Vec<String> = headers.iter().map(|cell| normalize(cell)).collect();
        let rows: Vec<Vec<String>> = rows
            .iter()
            .map(|row| row.iter().map(|cell| normalize(cell)).collect())
            .collect();

        let mut natural = vec![0.0_f32; columns];
        for row in rows.iter().chain([&headers]) {
            for (width, cell) in natural.iter_mut().zip(row) {
                let widest = cell
                    .split('\n')
                    .map(|part| text_width(part, style.size, self.m))
                    .fold(0.0, f32::max);
                *width = width.max(widest + 2.0 * style.pad_x);
            }
        }
        let (x, widths) = if style.ruled {
            (self.left, fit_columns(&natural, self.width()))
        } else {
            // 글이 여백의 선에 맞게 놓이도록 바깥쪽 안여백만큼 내어 그린다. 이름 열은
            // 너비의 4할을 넘지 않고 마지막 열이 나머지를 다 쓴다.
            let available = self.width() + 2.0 * style.pad_x;
            let mut widths = vec![0.0; columns];
            let mut left = available;
            for i in 0..columns - 1 {
                widths[i] = natural[i].min(0.4 * available / (columns - 1) as f32);
                left -= widths[i];
            }
            widths[columns - 1] = left;
            (self.left - style.pad_x, widths)
        };

        let cells = |row: &[String]| -> Vec<Vec<Line>> {
            widths
                .iter()
                .enumerate()
                .map(|(i, width)| {
                    let text = row.get(i).map_or("", String::as_str);
                    wrap(
                        text,
                        style.size,
                        (width - 2.0 * style.pad_x).max(1.0),
                        self.m,
                    )
                })
                .collect()
        };
        let mut header = (!headers.is_empty()).then(|| cells(&headers));
        let mut rows: Vec<Vec<Vec<Line>>> = rows.iter().map(|row| cells(row)).collect();

        // 머리 행이 쪽의 큰 부분을 차지하면 쪽마다 다시 그리지 않고 첫 행으로만 둔다
        let line_height = style.size * LEADING;
        if let Some(cells) = header.take_if(|cells| {
            line_count(cells) as f32 * line_height + 2.0 * style.pad_y > 0.4 * self.height()
        }) {
            rows.insert(0, cells);
        }
        Some(Grid {
            style,
            x,
            widths,
            header,
            rows,
        })
    }

    /// 표의 머리 행과 첫 행을 함께 놓는 데 드는 높이
    fn grid_lead_height(&self, grid: &Grid) -> f32 {
        let fresh = self.fresh_lines(grid);
        let first = grid
            .rows
            .first()
            .map_or(0.0, |cells| grid.band_height(line_count(cells).min(fresh)));
        grid.header_height() + first
    }

    /// 새 쪽에서 머리 행 아래에 놓을 수 있는 줄 수
    fn fresh_lines(&self, grid: &Grid) -> usize {
        let room = self.height() - grid.header_height() - 2.0 * grid.style.pad_y;
        ((room + EPS) / grid.line_height()).floor().max(1.0) as usize
    }

    /// 지금 자리에 놓을 수 있는 줄 수
    fn room_lines(&self, grid: &Grid) -> usize {
        let room = self.remaining() - 2.0 * grid.style.pad_y;
        ((room + EPS) / grid.line_height()).floor().max(0.0) as usize
    }

    /// 표를 놓는다. 행이 남은 자리에 들어가지 않으면 다음 쪽으로 넘기고 머리 행을 다시 그린다.
    /// 한 쪽보다 긴 행은 줄 단위로 나눈다.
    fn place_grid(&mut self, grid: &Grid) {
        let fresh = self.fresh_lines(grid);
        self.keep(self.grid_lead_height(grid));
        // 이 쪽에서 표가 시작하는 높이. 여기에 윗선을 긋는다.
        let mut table_top = self.y;
        // 이 쪽에 머리 행 말고는 아무것도 없다. 이때는 자리가 모자라도 행을 놓아야 끝이 난다.
        let mut empty = self.at_top();
        if let Some(header) = &grid.header {
            self.band(grid, header, 0, line_count(header), true, table_top);
        }

        for cells in &grid.rows {
            let total = line_count(cells);
            let mut from = 0;
            while from < total {
                let rest = total - from;
                let room = self.room_lines(grid);
                let take = if room >= rest {
                    rest
                } else if empty {
                    room.max(1)
                } else if rest > fresh && room >= MIN_SPLIT_LINES {
                    room
                } else {
                    0
                };
                if take == 0 {
                    self.new_page();
                    table_top = self.y;
                    if let Some(header) = &grid.header {
                        self.band(grid, header, 0, line_count(header), true, table_top);
                    }
                    empty = true;
                    continue;
                }
                self.band(grid, cells, from, take, false, table_top);
                from += take;
                empty = false;
            }
        }
    }

    /// 행의 `from`번째 줄부터 `count`줄을 지금 자리에 그린다
    fn band(
        &mut self,
        grid: &Grid,
        cells: &[Vec<Line>],
        from: usize,
        count: usize,
        header: bool,
        table_top: f32,
    ) {
        let style = grid.style;
        let top = self.y;
        let height = grid.band_height(count);
        let width: f32 = grid.widths.iter().sum();
        if header && style.ruled {
            self.push(Item::Fill {
                x: grid.x,
                y: top,
                w: width,
                h: height,
                gray: HEADER_FILL,
            });
        }

        let mut x = grid.x;
        for (column, (lines, column_width)) in cells.iter().zip(&grid.widths).enumerate() {
            // 선이 없는 목록에서는 마지막 열이 값이고 그 앞은 이름이다
            let gray = if !style.ruled && column + 1 < grid.widths.len() {
                DIM
            } else {
                BLACK
            };
            for (row, line) in lines.iter().skip(from).take(count).enumerate() {
                let line_top = top + style.pad_y + row as f32 * grid.line_height();
                self.text(line, x + style.pad_x, line_top, style.size, gray);
            }
            x += column_width;
        }

        if style.ruled {
            let bottom = top + height;
            let right = grid.x + width;
            if (top - table_top).abs() < EPS {
                self.push(Item::Rule {
                    x1: grid.x,
                    y1: top,
                    x2: right,
                    y2: top,
                });
            }
            self.push(Item::Rule {
                x1: grid.x,
                y1: bottom,
                x2: right,
                y2: bottom,
            });
            let mut x = grid.x;
            for column_width in grid.widths.iter().chain([&0.0]) {
                self.push(Item::Rule {
                    x1: x,
                    y1: top,
                    x2: x,
                    y2: bottom,
                });
                x += column_width;
            }
        }
        self.y = top + height;
    }

    fn pairs(&self, pairs: &[(String, String)], style: GridStyle) -> Option<Grid> {
        let rows: Vec<Vec<String>> = pairs
            .iter()
            .map(|(name, value)| vec![name.clone(), value.clone()])
            .collect();
        self.grid(&[], &rows, style)
    }

    fn table(&mut self, table: &ReportTable) {
        let title = self.wrap(&table.title, HEADING_SIZE);
        let grid = self.grid(&table.headers, &table.rows, TABLE);
        let title_height = Self::lines_height(&title, HEADING_SIZE) + HEADING_GAP;
        // 표의 제목을 머리 행과 첫 행에서 떼어 놓지 않는다
        let lead = grid.as_ref().map_or(0.0, |g| self.grid_lead_height(g));
        self.keep(title_height + lead);
        self.lines(&title, HEADING_SIZE, BLACK);
        self.gap(HEADING_GAP);
        if let Some(grid) = &grid {
            self.place_grid(grid);
        }
    }

    /// 그림을 제목, 그림, 설명, 조건의 차례로 놓는다. 한 쪽에 다 들어가게 그림을 줄이고,
    /// 남은 자리에 들어가지 않으면 다음 쪽에서 시작한다.
    fn figure(&mut self, index: usize, figure: &ReportFigure) {
        let title = self.wrap(&figure.title, HEADING_SIZE);
        let description = self.wrap(&figure.description, BODY_SIZE);
        let conditions = self.pairs(&figure.conditions, CONDITIONS);

        let title_height = Self::lines_height(&title, HEADING_SIZE) + HEADING_GAP;
        let description_height = Self::lines_height(&description, BODY_SIZE);
        let conditions_height = conditions.as_ref().map_or(0.0, Grid::height);
        let below = 2.0 * HEADING_GAP + description_height + conditions_height;

        let aspect = figure.height as f32 / figure.width.max(1) as f32;
        let full_height = self.width() * aspect;
        let room = self.height() - title_height - below;
        let whole = room >= full_height.min(0.3 * self.height());
        let image_height = if whole {
            full_height.min(room)
        } else {
            // 글이 길어 한 쪽에 다 들어가지 않는다. 제목과 그림만 한 쪽에 묶고 글은 이어서 흘린다.
            let limit = (self.height() - title_height).max(0.3 * self.height());
            full_height.min(limit).min(self.height())
        };
        let image_width = image_height / aspect.max(f32::MIN_POSITIVE);

        self.keep(title_height + image_height + if whole { below } else { 0.0 });
        self.lines(&title, HEADING_SIZE, BLACK);
        self.gap(HEADING_GAP);
        self.keep(image_height);
        self.push(Item::Image {
            figure: index,
            x: self.left + (self.width() - image_width) / 2.0,
            y: self.y,
            w: image_width,
            h: image_height,
        });
        self.y += image_height;
        self.gap(HEADING_GAP);
        self.lines(&description, BODY_SIZE, BLACK);
        self.gap(HEADING_GAP);
        if let Some(conditions) = &conditions {
            self.place_grid(conditions);
        }
    }
}

/// 보고서를 쪽에 배치한다
pub(crate) fn layout(report: &Report, m: &dyn Measure) -> Result<Layout, ReportError> {
    let page = report.page;
    let width = page.width_mm * POINTS_PER_MM;
    let height = page.height_mm * POINTS_PER_MM;
    let margin = page.margin_mm * POINTS_PER_MM;
    // 쪽 번호는 여백 안쪽, 내용 아래에 둔다
    let footer = if page.page_numbers {
        FOOTER_SIZE * LEADING + 6.0
    } else {
        0.0
    };
    let content_width = width - 2.0 * margin;
    let content_height = height - 2.0 * margin - footer;
    let usable = |v: f32| v.is_finite() && v >= MIN_CONTENT;
    if !(margin.is_finite() && margin >= 0.0 && usable(content_width) && usable(content_height)) {
        return Err(ReportError::Page {
            width_mm: page.width_mm,
            height_mm: page.height_mm,
            margin_mm: page.margin_mm,
        });
    }

    let mut flow = Flow {
        m,
        left: margin,
        right: width - margin,
        top: margin,
        bottom: margin + content_height,
        y: margin,
        pages: Vec::new(),
    };
    flow.new_page();

    let title = flow.wrap(&report.title, TITLE_SIZE);
    if !title.is_empty() {
        flow.lines(&title, TITLE_SIZE, BLACK);
        flow.y += 3.0;
        flow.push(Item::Rule {
            x1: flow.left,
            y1: flow.y,
            x2: flow.right,
            y2: flow.y,
        });
        flow.y += 10.0;
    }
    if let Some(info) = flow.pairs(&report.info, INFO) {
        flow.place_grid(&info);
    }
    for table in &report.tables {
        flow.gap(SECTION_GAP);
        flow.table(table);
    }
    for (index, figure) in report.figures.iter().enumerate() {
        flow.gap(SECTION_GAP);
        flow.figure(index, figure);
    }

    let mut pages = flow.pages;
    if page.page_numbers {
        let total = pages.len();
        for (index, items) in pages.iter_mut().enumerate() {
            let text = format!("{} / {}", index + 1, total);
            let text_width = text_width(&text, FOOTER_SIZE, m);
            items.push(Item::Text {
                x: (width - text_width) / 2.0,
                baseline: height - margin - FOOTER_SIZE * (LEADING / 2.0 - BASELINE_DROP),
                size: FOOTER_SIZE,
                gray: DIM,
                text,
                width: text_width,
            });
        }
    }
    Ok(Layout {
        width,
        height,
        pages,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::text::tests::FakeMeasure;
    use super::super::{PageSetup, Report, ReportFigure, ReportTable};
    use super::*;

    const A4_WIDTH: f32 = 595.2756;
    const A4_HEIGHT: f32 = 841.8898;
    const MARGIN: f32 = 18.0 * POINTS_PER_MM;

    fn texts(page: &[Item]) -> Vec<&str> {
        page.iter()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn count_text(page: &[Item], wanted: &str) -> usize {
        texts(page).iter().filter(|text| **text == wanted).count()
    }

    fn images(page: &[Item]) -> Vec<(usize, f32, f32, f32, f32)> {
        page.iter()
            .filter_map(|item| match *item {
                Item::Image { figure, x, y, w, h } => Some((figure, x, y, w, h)),
                _ => None,
            })
            .collect()
    }

    /// 모든 것이 여백 안에 있는지 본다. 쪽 번호는 내용 아래, 아래 여백 위에 있다.
    pub(crate) fn assert_inside_margins(layout: &Layout) {
        let (left, right) = (MARGIN - 0.01, layout.width - MARGIN + 0.01);
        let (top, bottom) = (MARGIN - 0.01, layout.height - MARGIN + 0.01);
        for (number, page) in layout.pages.iter().enumerate() {
            for item in page {
                let (x1, y1, x2, y2) = match *item {
                    Item::Text {
                        x,
                        baseline,
                        size,
                        width,
                        ..
                    } => (x, baseline - size, x + width, baseline + 0.3 * size),
                    Item::Rule { x1, y1, x2, y2 } => (x1, y1, x2, y2),
                    Item::Fill { x, y, w, h, .. } | Item::Image { x, y, w, h, .. } => {
                        (x, y, x + w, y + h)
                    }
                };
                assert!(
                    x1 >= left && x2 <= right && y1 >= top && y2 <= bottom,
                    "{}쪽의 {item:?}가 여백을 넘었다",
                    number + 1
                );
            }
        }
    }

    fn figure(title: &str, width: u32, height: u32) -> ReportFigure {
        ReportFigure {
            title: title.to_owned(),
            description: "단면 영상이다.".to_owned(),
            conditions: vec![("음속".to_owned(), "2 650 m/s".to_owned())],
            width,
            height,
            rgba: Vec::new(),
        }
    }

    fn long_table(rows: usize) -> ReportTable {
        ReportTable {
            title: "주석 표".to_owned(),
            headers: ["번호", "위치", "깊이", "메모"].map(str::to_owned).to_vec(),
            rows: (1..=rows)
                .map(|n| {
                    vec![
                        format!("행{n:03}"),
                        format!("x {:.2} m", n as f32 * 0.05),
                        format!("{} mm", 100 + n),
                        "철근으로 보이는 반사".to_owned(),
                    ]
                })
                .collect(),
        }
    }

    #[test]
    fn default_page_is_a4_portrait() {
        let layout = layout(&Report::default(), &FakeMeasure).unwrap();
        assert!((layout.width - A4_WIDTH).abs() < 0.01);
        assert!((layout.height - A4_HEIGHT).abs() < 0.01);
        assert_eq!(layout.pages.len(), 1);
        assert_eq!(texts(&layout.pages[0]), ["1 / 1"]);
    }

    #[test]
    fn long_table_continues_with_the_header_on_every_page() {
        let report = Report {
            title: "검사 보고서".to_owned(),
            tables: vec![long_table(120)],
            ..Report::default()
        };
        let layout = layout(&report, &FakeMeasure).unwrap();
        let pages = layout.pages.len();
        assert!(pages >= 3, "{pages}쪽");
        assert_inside_margins(&layout);

        // 머리 행은 쪽마다 한 번, 표의 제목은 첫 쪽에만 나온다
        for page in &layout.pages {
            assert_eq!(count_text(page, "번호"), 1);
            assert_eq!(count_text(page, "메모"), 1);
        }
        assert_eq!(count_text(&layout.pages[0], "주석 표"), 1);
        assert_eq!(count_text(&layout.pages[1], "주석 표"), 0);

        // 행은 빠지거나 겹치지 않고 차례대로 나온다
        let rows: Vec<&str> = layout
            .pages
            .iter()
            .flat_map(|page| texts(page))
            .filter(|text| text.starts_with('행'))
            .collect();
        let expected: Vec<String> = (1..=120).map(|n| format!("행{n:03}")).collect();
        assert_eq!(rows, expected);

        // 쪽 번호
        for (index, page) in layout.pages.iter().enumerate() {
            assert_eq!(count_text(page, &format!("{} / {pages}", index + 1)), 1);
        }
    }

    #[test]
    fn long_korean_text_wraps_inside_the_margins() {
        let long = "콘크리트구조물의두께와내부결함을초음파로재어기록한다".repeat(12);
        let report = Report {
            title: long.clone(),
            info: vec![
                ("구조물".to_owned(), long.clone()),
                (long.clone(), long.clone()),
            ],
            tables: vec![ReportTable {
                title: long.clone(),
                headers: vec!["이름".to_owned(), long.clone(), "값".to_owned()],
                rows: vec![vec![long.clone(), "짧다".to_owned(), long.clone()]],
            }],
            figures: vec![ReportFigure {
                title: long.clone(),
                description: long.clone(),
                conditions: vec![(long.clone(), long.clone())],
                width: 400,
                height: 300,
                rgba: Vec::new(),
            }],
            page: PageSetup::A4,
        };
        let layout = layout(&report, &FakeMeasure).unwrap();
        assert_inside_margins(&layout);

        // 줄을 나누면서 글자를 잃지 않는다. 설명은 본문 크기로 한 번만 나온다.
        let description: String = layout
            .pages
            .iter()
            .flatten()
            .filter_map(|item| match item {
                Item::Text { text, size, x, .. }
                    if *size == BODY_SIZE && (*x - MARGIN).abs() < 0.01 =>
                {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect();
        assert!(description.ends_with(&long));
    }

    #[test]
    fn figure_that_does_not_fit_moves_to_the_next_page() {
        let report = Report {
            title: "검사 보고서".to_owned(),
            tables: vec![long_table(20)],
            figures: vec![figure("그림 가", 800, 600), figure("그림 나", 800, 600)],
            ..Report::default()
        };
        let layout = layout(&report, &FakeMeasure).unwrap();
        assert_inside_margins(&layout);
        assert_eq!(layout.pages.len(), 3);

        // 표 아래에 남은 자리에는 그림이 들어가지 않는다. 그림은 통째로 다음 쪽에 간다.
        assert!(images(&layout.pages[0]).is_empty());
        assert_eq!(count_text(&layout.pages[0], "그림 가"), 0);
        for (page, (index, title)) in layout.pages[1..]
            .iter()
            .zip([(0, "그림 가"), (1, "그림 나")])
        {
            let placed = images(page);
            assert_eq!(placed.len(), 1);
            let (figure, x, _, w, h) = placed[0];
            assert_eq!(figure, index);
            // 쪽 너비에 맞추고 비율을 지킨다
            assert!((x - MARGIN).abs() < 0.01);
            assert!((w - (A4_WIDTH - 2.0 * MARGIN)).abs() < 0.01);
            assert!((h / w - 0.75).abs() < 1e-4);
            // 제목, 설명, 조건이 그림과 같은 쪽에 있다
            assert_eq!(count_text(page, title), 1);
            assert_eq!(count_text(page, "단면 영상이다."), 1);
            assert_eq!(count_text(page, "음속"), 1);
            assert_eq!(count_text(page, "2 650 m/s"), 1);
        }
    }

    #[test]
    fn tall_figure_is_shrunk_to_stay_on_one_page_with_its_text() {
        let report = Report {
            figures: vec![figure("세로로 긴 그림", 300, 1200)],
            ..Report::default()
        };
        let layout = layout(&report, &FakeMeasure).unwrap();
        assert_inside_margins(&layout);
        assert_eq!(layout.pages.len(), 1);
        let (_, x, _, w, h) = images(&layout.pages[0])[0];
        assert!((h / w - 4.0).abs() < 1e-3);
        assert!(w < A4_WIDTH - 2.0 * MARGIN);
        // 가운데에 놓는다
        assert!((x + w / 2.0 - A4_WIDTH / 2.0).abs() < 0.01);
        assert_eq!(count_text(&layout.pages[0], "단면 영상이다."), 1);
    }

    #[test]
    fn figure_with_text_longer_than_a_page_keeps_title_and_image_together() {
        let mut long = figure("글이 긴 그림", 800, 600);
        long.description = "설명이 아주 길다.\n".repeat(80);
        let report = Report {
            info: vec![("구조물".to_owned(), "시험체".to_owned())],
            figures: vec![long],
            ..Report::default()
        };
        let layout = layout(&report, &FakeMeasure).unwrap();
        assert_inside_margins(&layout);
        assert!(layout.pages.len() >= 2);
        let with_image: Vec<usize> = (0..layout.pages.len())
            .filter(|&page| !images(&layout.pages[page]).is_empty())
            .collect();
        assert_eq!(with_image.len(), 1);
        assert_eq!(count_text(&layout.pages[with_image[0]], "글이 긴 그림"), 1);
        let lines: usize = layout
            .pages
            .iter()
            .map(|page| count_text(page, "설명이 아주 길다."))
            .sum();
        assert_eq!(lines, 80);
    }

    #[test]
    fn row_taller_than_a_page_is_split_without_losing_lines() {
        let memo: Vec<String> = (1..=150).map(|n| format!("줄{n:03}")).collect();
        let report = Report {
            tables: vec![ReportTable {
                title: "메모".to_owned(),
                headers: vec!["번호".to_owned(), "내용".to_owned()],
                rows: vec![
                    vec!["1".to_owned(), "짧은 행".to_owned()],
                    vec!["2".to_owned(), memo.join("\n")],
                    vec!["3".to_owned(), "마지막 행".to_owned()],
                ],
            }],
            ..Report::default()
        };
        let layout = layout(&report, &FakeMeasure).unwrap();
        assert_inside_margins(&layout);
        assert!(layout.pages.len() >= 3);
        let lines: Vec<&str> = layout
            .pages
            .iter()
            .flat_map(|page| texts(page))
            .filter(|text| text.starts_with('줄'))
            .collect();
        assert_eq!(lines, memo);
        for page in &layout.pages {
            assert_eq!(count_text(page, "내용"), 1);
        }
        let last = &layout.pages[layout.pages.len() - 1];
        assert_eq!(count_text(last, "마지막 행"), 1);
    }

    #[test]
    fn ragged_rows_and_missing_headers_are_laid_out() {
        let report = Report {
            tables: vec![
                ReportTable {
                    title: "머리 행이 없는 표".to_owned(),
                    headers: Vec::new(),
                    rows: vec![
                        vec!["가".to_owned()],
                        vec!["나".to_owned(), "다".to_owned(), "라".to_owned()],
                        Vec::new(),
                    ],
                },
                ReportTable {
                    title: "빈 표".to_owned(),
                    headers: Vec::new(),
                    rows: Vec::new(),
                },
            ],
            ..Report::default()
        };
        let layout = layout(&report, &FakeMeasure).unwrap();
        assert_inside_margins(&layout);
        let page = &layout.pages[0];
        for text in ["머리 행이 없는 표", "가", "나", "다", "라", "빈 표"] {
            assert_eq!(count_text(page, text), 1, "{text}");
        }
        assert!(!page.iter().any(|item| matches!(item, Item::Fill { .. })));
    }

    #[test]
    fn columns_share_the_width() {
        // 다 들어가면 비례해서 늘린다
        assert_eq!(fit_columns(&[10.0, 30.0], 80.0), [20.0, 60.0]);
        // 넘치면 좁은 열은 그대로 두고 넓은 열끼리 나눈다
        assert_eq!(
            fit_columns(&[20.0, 500.0, 300.0], 220.0),
            [20.0, 100.0, 100.0]
        );
        assert_eq!(fit_columns(&[0.0, 0.0], 100.0), [50.0, 50.0]);
        let widths = fit_columns(&[90.0, 40.0, 200.0, 75.0], 300.0);
        assert!((widths.iter().sum::<f32>() - 300.0).abs() < 0.01);
    }

    #[test]
    fn page_without_room_for_content_is_an_error() {
        let report = Report {
            page: PageSetup {
                margin_mm: 100.0,
                ..PageSetup::A4
            },
            ..Report::default()
        };
        assert!(matches!(
            layout(&report, &FakeMeasure),
            Err(ReportError::Page { .. })
        ));
        let report = Report {
            page: PageSetup {
                width_mm: f32::NAN,
                ..PageSetup::A4
            },
            ..Report::default()
        };
        assert!(layout(&report, &FakeMeasure).is_err());
    }

    #[test]
    fn page_numbers_can_be_turned_off() {
        let report = Report {
            title: "검사 보고서".to_owned(),
            page: PageSetup {
                page_numbers: false,
                ..PageSetup::A4
            },
            ..Report::default()
        };
        let layout = layout(&report, &FakeMeasure).unwrap();
        assert_eq!(texts(&layout.pages[0]), ["검사 보고서"]);
    }
}
