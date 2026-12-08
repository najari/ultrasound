//! 동작 기록(설계 문서 10절, NFR-13).
//!
//! `tracing`으로 프로그램이 한 일을 기록 폴더의 `contomo.log`에 남긴다. 파일이 [`MAX_BYTES`]를
//! 넘으면 `contomo.1.log`로 돌리고 새로 쓴다. 그래서 기록은 많아야 두 파일이다.
//!
//! 기록에는 측정 데이터(파형, 볼륨, 두께 값), 프로젝트 정보(구조물, 검사자, 메모), 파일의
//! 전체 경로를 넣지 않는다. 파일은 이름만 적는다([`file_name`]). 오류 문장에 경로가 들어
//! 있으면 사용자 폴더를 `~`로 바꾼다([`scrub`]).
//!
//! 설정 화면에서 기록 묶음(ZIP)을 내보낸다. 묶음에는 기록 파일과 프로그램·운영체제·GPU의
//! 이름을 적은 `system.txt`가 들어간다.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

/// 지금 쓰는 기록 파일
pub const LOG_FILE: &str = "contomo.log";
/// 앞의 기록 파일
pub const OLD_LOG_FILE: &str = "contomo.1.log";
/// 기록 파일 하나의 최대 크기
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// 기록 폴더. `CONTOMO_LOG_DIR`가 있으면 그곳이고, 없으면 작업 폴더 옆의 `logs`다.
pub fn default_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CONTOMO_LOG_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let work = crate::engine::default_work_root();
    match work.parent() {
        Some(parent) => parent.join("logs"),
        None => work.join("logs"),
    }
}

/// 크기가 넘으면 앞 파일로 돌리는 기록 파일
struct Rolling {
    dir: PathBuf,
    file: File,
    written: u64,
    limit: u64,
}

impl Rolling {
    fn open(dir: &Path, limit: u64) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join(LOG_FILE);
        let written = fs::metadata(&path).map_or(0, |m| m.len());
        let mut rolling = Self {
            dir: dir.to_owned(),
            file: OpenOptions::new().create(true).append(true).open(&path)?,
            written,
            limit,
        };
        if rolling.written >= limit {
            rolling.roll()?;
        }
        Ok(rolling)
    }

    fn roll(&mut self) -> io::Result<()> {
        let (path, old) = (self.dir.join(LOG_FILE), self.dir.join(OLD_LOG_FILE));
        self.file.flush()?;
        // Windows에서는 열린 파일의 이름을 바꿀 수 있으나 지울 수는 없다. 앞 파일을 먼저 지운다.
        match fs::remove_file(&old) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        fs::rename(&path, &old)?;
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)?;
        self.written = 0;
        Ok(())
    }
}

impl Write for Rolling {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written + buf.len() as u64 > self.limit && self.written > 0 {
            self.roll()?;
        }
        let n = self.file.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// 기록을 시작한다. ConTomo의 크레이트는 정보 수준부터, 다른 크레이트(wgpu, winit 등)는
/// 경고 수준부터 남긴다. 이미 기록하고 있으면(시험에서 두 번 부를 때) 아무것도 하지 않는다.
pub fn start(dir: &Path) -> io::Result<()> {
    start_with(dir, MAX_BYTES)
}

fn start_with(dir: &Path, limit: u64) -> io::Result<()> {
    let writer = Mutex::new(Rolling::open(dir, limit)?);
    let filter = Targets::new()
        .with_default(LevelFilter::WARN)
        .with_target("contomo", LevelFilter::INFO)
        .with_target("contomo_app", LevelFilter::INFO)
        .with_target("contomo_device", LevelFilter::INFO)
        .with_target("contomo_io", LevelFilter::INFO);
    let layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(writer);
    // 이미 기록기가 있으면 그것을 쓴다
    let _ = tracing_subscriber::registry()
        .with(layer)
        .with(filter)
        .try_init();
    install_panic_hook();
    Ok(())
}

/// 멈춤(panic)도 기록에 남긴다. 측정 코드는 panic을 쓰지 않지만 라이브러리 안에서 날 수 있다.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(target: "contomo", "멈춤: {}", scrub(&info.to_string()));
        previous(info);
    }));
}

/// 경로에서 파일 이름만 남긴다. 기록에 사용자 폴더가 들어가지 않게 한다.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| "?".to_owned(), |n| n.to_string_lossy().into_owned())
}

/// 글 안의 사용자 폴더를 `~`로 바꾼다. 오류 문장에 경로가 들어 있을 때 쓴다.
pub fn scrub(text: &str) -> String {
    let mut out = text.to_owned();
    for var in ["USERPROFILE", "HOME"] {
        if let Some(home) = std::env::var_os(var) {
            let home = home.to_string_lossy();
            if home.len() > 3 {
                out = out.replace(home.as_ref(), "~");
                out = out.replace(&home.replace('\\', "/"), "~");
            }
        }
    }
    out
}

/// 기록 묶음(ZIP)을 `out`에 쓴다. `system`은 `system.txt`에 들어갈 글이다.
pub fn write_bundle(dir: &Path, out: &Path, system: &str) -> Result<(), contomo_core::Message> {
    // ZIP과 파일 시스템의 오류 문장은 영어 또는 운영체제의 말이다
    let fail =
        |e: &dyn std::fmt::Display| contomo_core::Message::same(format!("{}: {e}", out.display()));
    let file = File::create(out).map_err(|e| fail(&e))?;
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("system.txt", options)
        .map_err(|e| fail(&e))?;
    zip.write_all(system.as_bytes()).map_err(|e| fail(&e))?;
    // 앞 파일부터 넣어 시간 순서가 되게 한다
    for name in [OLD_LOG_FILE, LOG_FILE] {
        let Ok(bytes) = fs::read(dir.join(name)) else {
            continue;
        };
        zip.start_file(name, options).map_err(|e| fail(&e))?;
        zip.write_all(&bytes).map_err(|e| fail(&e))?;
    }
    zip.finish().map_err(|e| fail(&e))?;
    Ok(())
}

/// `system.txt`의 글: 프로그램, 운영체제, GPU, 화면 설정
pub fn system_text(gpu: Option<&str>, settings: &crate::state::Settings) -> String {
    format!(
        "ConTomo {}\nOS: {} {}\nGPU: {}\n{settings:?}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        gpu.unwrap_or("-"),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("contomo-activity-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn nfr_13_the_log_rolls_over_and_keeps_two_files() {
        let dir = temp_dir("roll");
        let mut rolling = Rolling::open(&dir, 100).unwrap();
        for _ in 0..5 {
            rolling.write_all(&[b'a'; 40]).unwrap();
        }
        rolling.flush().unwrap();
        let size = |name| fs::metadata(dir.join(name)).unwrap().len();
        assert!(size(LOG_FILE) <= 100, "{}", size(LOG_FILE));
        assert!(size(OLD_LOG_FILE) <= 100);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nfr_13_paths_lose_the_user_folder() {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap();
        let path = Path::new(&home).join("측정").join("현장.contomo");
        assert_eq!(file_name(&path), "현장.contomo");
        let text = scrub(&format!("{}: 열지 못했다", path.display()));
        assert!(!text.contains(&home), "{text}");
        assert!(text.starts_with('~'), "{text}");
    }

    #[test]
    fn nfr_13_the_bundle_holds_the_logs_and_the_system_text() {
        let dir = temp_dir("bundle");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(LOG_FILE), "새 기록\n").unwrap();
        fs::write(dir.join(OLD_LOG_FILE), "앞 기록\n").unwrap();
        let out = dir.join("bundle.zip");
        let system = system_text(Some("GPU"), &crate::state::Settings::default());
        write_bundle(&dir, &out, &system).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&out).unwrap()).unwrap();
        assert_eq!(zip.len(), 3);
        let mut text = String::new();
        io::Read::read_to_string(&mut zip.by_name(LOG_FILE).unwrap(), &mut text).unwrap();
        assert_eq!(text, "새 기록\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
