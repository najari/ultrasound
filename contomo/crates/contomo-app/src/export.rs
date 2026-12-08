//! 내보내기(DAT-06): 두께 지도 CSV, 볼륨 npy, 그림 PNG.
//!
//! 프로그램 밖에서 다시 분석하거나 문서에 붙일 수 있는 형식으로 쓴다.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use contomo_core::{Message, Volume, VolumeGrid};
use contomo_dsp::{Reading, ThicknessMap, Unreadable};

use crate::slices::SliceImage;
use crate::state::Figure;

/// 보고서를 PDF로 쓴다(RPT-02). 화면과 같은 한글 글꼴을 찾아 넣는다.
///
/// 쓴 자리와, 글꼴에 없는 글자를 다른 표시로 바꾸었으면 그 경고를 돌려준다.
pub fn write_report(
    report: &contomo_io::report::Report,
    path: &Path,
) -> Result<(PathBuf, Option<Message>), Message> {
    use crate::i18n::{Key, Lang, tr};
    let both = |key| Message::new(tr(Lang::Ko, key), tr(Lang::En, key));
    let (_, bytes) = crate::fonts::load();
    let Some(bytes) = bytes else {
        return Err(both(Key::ReportFontMissing));
    };
    let font = contomo_io::report::ReportFont {
        bytes: &bytes,
        index: 0,
    };
    let rendered = contomo_io::report::render_report(report, font).map_err(|e| Message::of(&e))?;
    rendered.save(path).map_err(|e| Message::of(&e))?;
    if rendered.missing_chars.is_empty() {
        return Ok((path.to_owned(), None));
    }
    let chars: String = rendered.missing_chars.iter().collect();
    Ok((
        path.to_owned(),
        Some(both(Key::ReportMissingChars).then(&Message::same(chars))),
    ))
}

/// 두께 지도 CSV의 머리 줄. X, Y, 두께, 신뢰도다(PRD의 DAT-06).
pub const THICKNESS_HEADER: &str = "x_mm,y_mm,thickness_mm,reliability";

/// 신뢰도 열의 값. 두께가 읽혔으면 `ok`, 아니면 읽지 못한 까닭이다.
fn reliability(reading: Reading) -> &'static str {
    match reading {
        Reading::Thickness(_) => "ok",
        Reading::Unreadable(Unreadable::NoEcho) => "no_echo",
        Reading::Unreadable(Unreadable::LowContrast) => "low_contrast",
        Reading::Unreadable(Unreadable::Ambiguous) => "ambiguous",
        Reading::Unreadable(Unreadable::Discontinuous) => "discontinuous",
    }
}

/// 두께 지도를 CSV 글로 만든다. 열(X, Y)마다 한 줄이다.
///
/// 판독 불가인 열은 두께 칸을 비우고 신뢰도 칸에 까닭을 적는다. `coverage`가 있으면 아무
/// 칸도 덮지 않은 열을 `not_measured`로 적는다. 순서는 `[y][x]`다.
pub fn thickness_csv(grid: &VolumeGrid, map: &ThicknessMap, coverage: Option<&[u8]>) -> String {
    let mut text = String::with_capacity(32 * map.columns().len() + 64);
    text.push_str(THICKNESS_HEADER);
    text.push('\n');
    for (index, column) in map.columns().iter().enumerate() {
        let (ix, iy) = (index as u32 % map.nx(), index as u32 / map.nx());
        let at = grid.position(ix, iy, 0);
        let covered = coverage.is_none_or(|c| c.get(index).is_some_and(|&count| count > 0));
        let (thickness, state) = match column.reading {
            _ if !covered => (String::new(), "not_measured"),
            Reading::Thickness(d) => (format!("{:.1}", d.as_mm()), "ok"),
            other => (String::new(), reliability(other)),
        };
        let _ = writeln!(
            text,
            "{:.1},{:.1},{thickness},{state}",
            at.x.as_mm(),
            at.y.as_mm()
        );
    }
    text
}

/// 볼륨을 npy 파일로 쓴다. 모양은 `(nz, ny, nx)`, 자료형은 `<f4`다.
pub fn write_volume_npy(path: &Path, volume: &Volume) -> Result<(), Message> {
    let grid = volume.grid();
    let file = std::fs::File::create(path)
        .map_err(|e| Message::prefixed(path.display(), &Message::of(&e)))?;
    let mut out = std::io::BufWriter::new(file);
    contomo_io::npy::write_f32_3d(
        &mut out,
        [grid.nz() as usize, grid.ny() as usize, grid.nx() as usize],
        volume.data(),
    )
    .map_err(|e| Message::prefixed(path.display(), &Message::of(&e)))?;
    std::io::Write::flush(&mut out).map_err(|e| Message::prefixed(path.display(), &Message::of(&e)))
}

/// 그림 하나를 PNG로 쓴다.
pub fn write_png(path: &Path, image: &SliceImage) -> Result<(), Message> {
    image::RgbaImage::from_raw(image.width as u32, image.height as u32, image.rgba.clone())
        .ok_or_else(|| {
            Message::new(
                "그림의 크기와 화소 수가 맞지 않는다",
                "the image size does not match its pixel count",
            )
        })
        .and_then(|png| {
            png.save(path)
                .map_err(|e| Message::prefixed(path.display(), &Message::same(e.to_string())))
        })
}

/// 보고서에 담은 그림들을 폴더에 `figure-01.png`, `figure-02.png`, …로 쓴다. 쓴 파일들을
/// 돌려준다.
pub fn write_figures(dir: &Path, figures: &[Figure]) -> Result<Vec<PathBuf>, Message> {
    std::fs::create_dir_all(dir).map_err(|e| Message::prefixed(dir.display(), &Message::of(&e)))?;
    figures
        .iter()
        .enumerate()
        .map(|(index, figure)| {
            let path = dir.join(format!("figure-{:02}.png", index + 1));
            write_png(&path, &figure.image).map(|()| path)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use contomo_core::{Meters, Position};
    use contomo_dsp::{VolumeThicknessParams, thickness_map};

    use super::*;

    /// 3 × 2열, 깊이 60복셀(5 mm). 첫 두 열은 200 mm에 저면이 있고 셋째 열은 비어 있다.
    fn sample() -> (Volume, ThicknessMap) {
        let origin = Position {
            x: Meters::from_mm(-5.0),
            y: Meters::from_mm(10.0),
            z: Meters::from_mm(2.5),
        };
        let grid = VolumeGrid::new(3, 2, 60, Meters::from_mm(5.0), origin).unwrap();
        let mut data = vec![0.001f32; grid.voxel_count()];
        for iy in 0..2 {
            for ix in 0..2 {
                data[grid.index(ix, iy, 40)] = 1.0;
            }
        }
        let volume = Volume::new(grid, data).unwrap();
        let params = VolumeThicknessParams {
            neighbors: 0,
            ..VolumeThicknessParams::default()
        };
        let map = thickness_map(&volume, &params);
        (volume, map)
    }

    #[test]
    fn dat_06_thickness_csv_has_x_y_thickness_and_reliability_columns() {
        let (volume, map) = sample();
        // 마지막 열(둘째 줄의 셋째)은 아무 칸도 덮지 않았다
        let coverage = [1u8, 1, 1, 1, 1, 0];
        let text = thickness_csv(volume.grid(), &map, Some(&coverage));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "x_mm,y_mm,thickness_mm,reliability");
        assert_eq!(lines.len(), 1 + 6);
        // 열마다 X, Y와 두께, 신뢰도
        let first: Vec<&str> = lines[1].split(',').collect();
        assert_eq!(&first[..2], ["-5.0", "10.0"]);
        let thickness: f64 = first[2].parse().unwrap();
        assert!((thickness - 202.5).abs() <= 5.0, "{thickness}");
        assert_eq!(first[3], "ok");
        // 읽지 못한 열은 두께가 비고 까닭이 적힌다
        assert_eq!(lines[3], "5.0,10.0,,no_echo");
        assert_eq!(lines[4].split(',').next_back(), Some("ok"));
        assert_eq!(lines[6], "5.0,15.0,,not_measured");
        // 덮은 칸의 정보가 없으면 모든 열을 잰 것으로 본다
        let all = thickness_csv(volume.grid(), &map, None);
        assert!(all.lines().last().unwrap().ends_with("no_echo"));
    }

    #[test]
    fn dat_06_volume_and_figures_are_written_as_npy_and_png() {
        let dir = std::env::temp_dir().join(format!("contomo-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (volume, _) = sample();
        let path = dir.join("volume.npy");
        write_volume_npy(&path, &volume).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        // numpy.load로 열리는지 밖에서 확인할 때 쓴다: 이 환경 변수에 적은 자리에 사본을 둔다
        if let Some(keep) = std::env::var_os("CONTOMO_KEEP_EXPORT") {
            std::fs::copy(&path, keep).unwrap();
        }
        // npy 1.0: 마법 수, 머리말, 그 뒤에 리틀 엔디언 32 bit 실수
        assert_eq!(&bytes[..6], b"\x93NUMPY");
        let header_len = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
        let header = std::str::from_utf8(&bytes[10..10 + header_len]).unwrap();
        assert!(header.contains("'descr': '<f4'"), "{header}");
        assert!(header.contains("'shape': (60, 2, 3)"), "{header}");
        assert_eq!((10 + header_len) % 64, 0);
        let body = &bytes[10 + header_len..];
        assert_eq!(body.len(), volume.data().len() * 4);
        let at = volume.grid().index(1, 1, 40) * 4;
        assert_eq!(
            f32::from_le_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]),
            1.0
        );

        // 그림은 PNG로, 순서대로 번호를 붙여 쓴다
        let figure = |shade: u8| Figure {
            title: String::new(),
            description: String::new(),
            conditions: Vec::new(),
            image: SliceImage {
                width: 4,
                height: 3,
                rgba: [shade, 0, 0, 255].repeat(12),
            },
        };
        let written = write_figures(&dir.join("figures"), &[figure(10), figure(200)]).unwrap();
        assert_eq!(written.len(), 2);
        assert!(written[1].ends_with("figure-02.png"));
        let back = image::open(&written[1]).unwrap().to_rgba8();
        assert_eq!((back.width(), back.height()), (4, 3));
        assert_eq!(back.get_pixel(3, 2).0, [200, 0, 0, 255]);
        // 화소 수가 맞지 않는 그림은 쓰지 않는다
        let mut broken = figure(1);
        broken.image.rgba.pop();
        assert!(write_png(&dir.join("broken.png"), &broken.image).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
