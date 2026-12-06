//! 한글 글꼴(UI-04).
//!
//! egui에 든 글꼴에는 한글이 없다. `assets/fonts/`에 넣은 `.ttf`나 `.otf`가 있으면 그것을,
//! 없으면 운영체제의 한글 글꼴을 실행할 때 읽어 등록한다.
//!
//! UI-04는 글꼴을 실행 파일에 넣으라고 한다. 넣을 글꼴(SIL OFL)이 아직 정해지지 않아
//! 지금은 파일에서 읽는다. 글꼴이 정해지면 `include_bytes!`로 바꾼다.

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::state::FontSource;

/// 운영체제마다 한글 글꼴이 있는 자리
const SYSTEM_FONTS: [&str; 4] = [
    "C:/Windows/Fonts/malgun.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
];

/// 넣은 글꼴을 찾는 폴더. 실행 파일 옆의 `assets/fonts`와 개발할 때의 저장소 폴더다.
fn bundled_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::parent)
    {
        dirs.push(dir.join("assets/fonts"));
    }
    dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts"));
    dirs
}

fn font_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf"))
        })
        .collect();
    found.sort();
    found
}

fn read(path: &Path) -> Option<(String, Vec<u8>)> {
    let bytes = std::fs::read(path).ok()?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some((name, bytes))
}

/// 한글 글꼴을 찾아 읽는다.
pub fn load() -> (FontSource, Option<Vec<u8>>) {
    for dir in bundled_dirs() {
        if let Some((name, bytes)) = font_files(&dir).iter().find_map(|p| read(p)) {
            return (FontSource::Bundled(name), Some(bytes));
        }
    }
    for path in SYSTEM_FONTS {
        if let Some((name, bytes)) = read(Path::new(path)) {
            return (FontSource::System(name), Some(bytes));
        }
    }
    (FontSource::Missing, None)
}

/// 글꼴을 egui에 등록한다. 기본 글꼴에 없는 글자를 이 글꼴에서 찾는다.
pub fn install(ctx: &egui::Context, bytes: Vec<u8>) {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    let fallback = |family| InsertFontFamily {
        family,
        priority: FontPriority::Lowest,
    };
    ctx.add_font(FontInsert::new(
        "korean",
        egui::FontData::from_owned(bytes),
        vec![
            fallback(egui::FontFamily::Proportional),
            fallback(egui::FontFamily::Monospace),
        ],
    ));
}
