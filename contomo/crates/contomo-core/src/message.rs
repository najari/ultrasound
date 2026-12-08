//! 두 언어로 적은 문장(NFR-10, NFR-11).
//!
//! 오류형의 `Display`는 한국어 한 문장이다. 같은 오류의 영어 문장은 [`Explain::english`]가
//! 만든다. 화면은 두 문장을 [`Message`]로 받아 고른 언어의 것을 보여 준다.

use std::fmt;

/// 한국어와 영어로 적은 한 문장
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub ko: String,
    pub en: String,
}

impl Message {
    pub fn new(ko: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            ko: ko.into(),
            en: en.into(),
        }
    }

    /// 언어와 상관없는 글. 경로, 주소, 운영체제가 만든 오류 문장 같은 것이다.
    pub fn same(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            ko: text.clone(),
            en: text,
        }
    }

    /// 오류의 두 문장
    pub fn of(error: &(impl Explain + ?Sized)) -> Self {
        Self {
            ko: error.to_string(),
            en: error.english(),
        }
    }

    /// 앞에 언어와 상관없는 머리(경로, 주소 등)를 붙인다: "머리: 문장"
    pub fn prefixed(head: impl fmt::Display, inner: &Self) -> Self {
        Self {
            ko: format!("{head}: {}", inner.ko),
            en: format!("{head}: {}", inner.en),
        }
    }

    /// 뒤에 다른 문장을 붙인다: "문장: 뒤"
    pub fn then(&self, tail: &Self) -> Self {
        Self {
            ko: format!("{}: {}", self.ko, tail.ko),
            en: format!("{}: {}", self.en, tail.en),
        }
    }

    /// 영어를 고르면 영어 문장, 아니면 한국어 문장
    pub fn pick(&self, english: bool) -> &str {
        if english { &self.en } else { &self.ko }
    }
}

/// 한국어 문장이다.
impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.ko)
    }
}

impl std::error::Error for Message {}

/// 오류의 영어 문장. `Display`가 한국어 문장이다.
pub trait Explain: fmt::Display {
    fn english(&self) -> String;
}

impl Explain for Message {
    fn english(&self) -> String {
        self.en.clone()
    }
}

/// 운영체제가 만든 문장은 그대로 쓴다.
impl Explain for std::io::Error {
    fn english(&self) -> String {
        self.to_string()
    }
}

/// 글에 한글이 들어 있는가. 영어 문장을 검사하는 시험에서 쓴다.
pub fn has_hangul(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, '\u{AC00}'..='\u{D7A3}' | '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfr_11_a_message_carries_both_languages() {
        let inner = Message::new("파일이 없다", "the file is missing");
        let message = Message::prefixed("a.contomo", &inner);
        assert_eq!(message.pick(false), "a.contomo: 파일이 없다");
        assert_eq!(message.pick(true), "a.contomo: the file is missing");
        assert_eq!(message.to_string(), "a.contomo: 파일이 없다");
        assert!(has_hangul(&message.ko) && !has_hangul(&message.en));
        let io = std::io::Error::other("disk full");
        assert_eq!(Message::of(&io), Message::same("disk full"));
    }
}
