//! 글 다듬기와 줄 나누기.

/// 글자의 너비를 재는 것. 값은 글자 크기를 1로 본 비율이다.
pub(crate) trait Measure {
    fn advance(&self, c: char) -> f32;
}

/// 나눈 줄 하나
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Line {
    pub text: String,
    /// 줄 끝의 빈칸을 뺀 너비
    pub width: f32,
}

/// 줄을 나누지 않았을 때의 너비
pub(crate) fn text_width(text: &str, size: f32, m: &dyn Measure) -> f32 {
    text.chars().map(|c| m.advance(c)).sum::<f32>() * size
}

/// 글을 그릴 수 있는 꼴로 다듬는다.
///
/// - 풀어 쓴 한글 자모(초성, 중성, 종성)는 음절 하나로 합친다. macOS의 파일 이름에서 온 글이 이렇다.
/// - 줄 바꿈은 `\n` 하나로 맞추고 탭은 빈칸으로 바꾼다.
/// - 그 밖의 제어 문자와 너비가 없는 문자는 버린다.
pub(crate) fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\t' => out.push(' '),
            c if c.is_control() || is_invisible(c) => {}
            '\u{1100}'..='\u{1112}' => {
                let Some(vowel) = chars.next_if(|v| ('\u{1161}'..='\u{1175}').contains(v)) else {
                    out.push(c);
                    continue;
                };
                let mut code = 0xAC00 + ((c as u32 - 0x1100) * 21 + (vowel as u32 - 0x1161)) * 28;
                if let Some(tail) = chars.next_if(|t| ('\u{11A8}'..='\u{11C2}').contains(t)) {
                    code += tail as u32 - 0x11A7;
                }
                out.push(char::from_u32(code).unwrap_or(c));
            }
            c => out.push(c),
        }
    }
    out
}

/// 너비도 모양도 없는 문자
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
    )
}

/// 낱말 사이가 아니어도 글자마다 줄을 나눌 수 있는 글자(한글, 한자, 가나, 전각 기호)
fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{1100}'..='\u{11FF}'
            | '\u{2E80}'..='\u{303F}'
            | '\u{3040}'..='\u{30FF}'
            | '\u{3130}'..='\u{318F}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7A3}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF00}'..='\u{FFEF}'
    )
}

/// 줄의 처음에 오면 안 되는 글자
fn no_break_before(c: char) -> bool {
    matches!(
        c,
        ')' | ']'
            | '}'
            | ','
            | '.'
            | ':'
            | ';'
            | '!'
            | '?'
            | '%'
            | '‰'
            | '°'
            | '′'
            | '″'
            | '…'
            | '·'
            | '〉'
            | '》'
            | '」'
            | '』'
            | '】'
            | '〕'
            | '、'
            | '。'
            | '’'
            | '”'
            | '）'
            | '，'
            | '．'
    )
}

/// 줄의 끝에 오면 안 되는 글자
fn no_break_after(c: char) -> bool {
    matches!(
        c,
        '(' | '[' | '{' | '〈' | '《' | '「' | '『' | '【' | '〔' | '‘' | '“' | '（'
    )
}

fn can_break(before: char, after: char) -> bool {
    !no_break_after(before) && !no_break_before(after)
}

/// 글을 너비 `max_width`에 맞춰 줄로 나눈다. `text`는 [`normalize`]를 거친 글이다.
///
/// 빈칸에서 나누는 것이 먼저다. 한 줄에 빈칸이 없으면 한글이나 한자의 글자 사이에서 나누고,
/// 그것도 없으면 아무 글자 사이에서나 나눈다. 닫는 괄호나 마침표가 줄의 처음에 오지 않게 한다.
/// 글자 하나가 `max_width`보다 넓어도 한 줄에 한 글자는 놓는다.
pub(crate) fn wrap(text: &str, size: f32, max_width: f32, m: &dyn Measure) -> Vec<Line> {
    let text = text.trim_end_matches('\n');
    let mut lines = Vec::new();
    if text.is_empty() {
        return lines;
    }
    for paragraph in text.split('\n') {
        wrap_paragraph(paragraph, size, max_width, m, &mut lines);
    }
    lines
}

fn wrap_paragraph(
    paragraph: &str,
    size: f32,
    max_width: f32,
    m: &dyn Measure,
    lines: &mut Vec<Line>,
) {
    let chars: Vec<char> = paragraph.chars().collect();
    let widths: Vec<f32> = chars.iter().map(|&c| m.advance(c) * size).collect();
    if chars.is_empty() {
        lines.push(Line {
            text: String::new(),
            width: 0.0,
        });
        return;
    }
    // 실수 오차로 꼭 맞는 줄이 넘친 것으로 보이지 않게 한다
    let limit = max_width + 0.001;

    let mut start = 0;
    while start < chars.len() {
        let mut end = start;
        let mut width = 0.0;
        while end < chars.len() {
            // 줄 끝의 빈칸은 너비에 넣지 않으므로 넘쳐도 줄에 둔다
            if width + widths[end] > limit && end > start && chars[end] != ' ' {
                break;
            }
            width += widths[end];
            end += 1;
        }
        let cut = if end == chars.len() {
            end
        } else {
            break_before(&chars, start, end)
        };

        let mut last = cut;
        while last > start && chars[last - 1] == ' ' {
            last -= 1;
        }
        lines.push(Line {
            text: chars[start..last].iter().collect(),
            width: widths[start..last].iter().sum(),
        });

        start = cut;
        // 줄을 나눈 자리의 빈칸은 다음 줄로 넘기지 않는다
        while start < chars.len() && chars[start] == ' ' {
            start += 1;
        }
    }
}

/// `chars[start..end]`가 한 줄에 들어가는 만큼일 때 줄을 나눌 자리를 고른다.
/// 돌려주는 값 `cut`은 `start < cut <= end`이며 `chars[cut]`이 다음 줄의 첫 글자다.
fn break_before(chars: &[char], start: usize, end: usize) -> usize {
    // 줄 머리의 빈칸(들여쓰기) 뒤에서는 나누지 않는다. 빈 줄이 생긴다.
    let first = (start..end).find(|&i| chars[i] != ' ').unwrap_or(start);
    let candidates = || ((first + 1)..=end).rev();

    if let Some(cut) = candidates().find(|&cut| chars[cut - 1] == ' ') {
        return cut;
    }
    if let Some(cut) = candidates().find(|&cut| {
        (is_cjk(chars[cut - 1]) || is_cjk(chars[cut])) && can_break(chars[cut - 1], chars[cut])
    }) {
        return cut;
    }
    candidates()
        .find(|&cut| can_break(chars[cut - 1], chars[cut]))
        .unwrap_or(end)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 한글과 한자는 1 em, 나머지는 0.5 em으로 재는 가짜 글꼴
    pub(crate) struct FakeMeasure;

    impl Measure for FakeMeasure {
        fn advance(&self, c: char) -> f32 {
            if is_cjk(c) { 1.0 } else { 0.5 }
        }
    }

    fn texts(lines: &[Line]) -> Vec<&str> {
        lines.iter().map(|line| line.text.as_str()).collect()
    }

    #[test]
    fn normalize_composes_decomposed_hangul() {
        // "한글"을 초성, 중성, 종성으로 풀어 쓴 것
        let decomposed = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}";
        assert_eq!(normalize(decomposed), "한글");
        // 종성이 없는 음절과 혼자 남은 초성
        assert_eq!(normalize("\u{1100}\u{1161}\u{1100}"), "가\u{1100}");
    }

    #[test]
    fn normalize_unifies_line_breaks_and_drops_controls() {
        assert_eq!(
            normalize("a\r\nb\rc\td\u{0007}e\u{200B}f\u{FEFF}"),
            "a\nb\nc def"
        );
    }

    #[test]
    fn korean_without_spaces_wraps_between_syllables() {
        let text = "콘크리트구조물의두께를초음파로재어기록한다".repeat(5);
        let lines = wrap(&text, 10.0, 95.0, &FakeMeasure);
        assert!(lines.len() > 5);
        for line in &lines {
            assert!(line.width <= 95.0, "{} > 95", line.width);
            assert_eq!(line.width, text_width(&line.text, 10.0, &FakeMeasure));
        }
        // 9글자씩 꽉 채우고 글자를 잃지 않는다
        assert_eq!(lines[0].text.chars().count(), 9);
        assert_eq!(texts(&lines).concat(), text);
    }

    #[test]
    fn words_are_kept_whole_when_a_space_is_available() {
        let lines = wrap("측정 조건은 다음과 같다", 10.0, 60.0, &FakeMeasure);
        assert_eq!(texts(&lines), ["측정 조건은", "다음과 같다"]);
        // 줄 끝의 빈칸은 너비에 들지 않는다
        assert_eq!(lines[0].width, 55.0);
    }

    #[test]
    fn mixed_text_with_symbols_stays_inside_the_width() {
        let text = "음속 2 650 m/s ± 15 m/s, 영점 시간 12.5 µs, 격자 0.1 m × 0.1 m, 온도 18–22 °C";
        let lines = wrap(text, 10.0, 80.0, &FakeMeasure);
        assert!(lines.len() >= 4);
        for line in &lines {
            assert!(line.width <= 80.0, "{:?} {}", line.text, line.width);
            assert!(!line.text.starts_with(' ') && !line.text.ends_with(' '));
        }
        let joined = texts(&lines).join(" ");
        assert_eq!(joined, text);
    }

    #[test]
    fn closing_punctuation_does_not_start_a_line() {
        // 다섯 글자 너비에서 "가나다라(마)."를 나누면 '(' 뒤나 ')' 앞에서 끊기지 않아야 한다
        let lines = wrap("가나다라(마).", 10.0, 50.0, &FakeMeasure);
        for line in &lines {
            let first = line.text.chars().next().unwrap();
            let last = line.text.chars().last().unwrap();
            assert!(!no_break_before(first), "{:?}", texts(&lines));
            assert!(!no_break_after(last), "{:?}", texts(&lines));
        }
        assert_eq!(texts(&lines).concat(), "가나다라(마).");
    }

    #[test]
    fn long_latin_token_is_broken_when_nothing_else_fits() {
        let lines = wrap("ABCDEFGHIJKLMNOPQRST", 10.0, 30.0, &FakeMeasure);
        assert_eq!(texts(&lines), ["ABCDEF", "GHIJKL", "MNOPQR", "ST"]);
    }

    #[test]
    fn width_narrower_than_a_character_still_makes_progress() {
        let lines = wrap("한글 ab", 10.0, 1.0, &FakeMeasure);
        assert_eq!(texts(&lines), ["한", "글", "a", "b"]);
    }

    #[test]
    fn paragraphs_and_blank_lines_are_kept() {
        let lines = wrap("첫 줄\n\n셋째 줄\n", 10.0, 500.0, &FakeMeasure);
        assert_eq!(texts(&lines), ["첫 줄", "", "셋째 줄"]);
        assert!(wrap("", 10.0, 500.0, &FakeMeasure).is_empty());
    }
}
