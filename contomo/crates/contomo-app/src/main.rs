//! ConTomo 화면 프로그램의 실행 파일. 첫 인수로 열 파일을 줄 수 있다.

#![forbid(unsafe_code)]

fn main() -> eframe::Result {
    let open = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    contomo_app::run(open)
}
