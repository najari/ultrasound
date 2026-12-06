//! ConTomo 명령줄 도구(CLI-01). 화면 없이 가져오기, 두께 산출, 회귀 시험, 성능 측정을 한다.

#![forbid(unsafe_code)]

mod batch;
mod bench;
mod pk266;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use contomo_core::{Calibration, Meters, MetersPerSecond, Seconds};
use contomo_dsp::{Reading, ThicknessParams};

#[derive(Parser)]
#[command(name = "contomo-cli", version, about = "ConTomo 명령줄 도구")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 회귀 시험을 돌린다. 통과하면 종료 코드 0, 실패하면 1이다.
    Regress {
        /// 시험 대상
        target: RegressTarget,
        /// 데이터 폴더
        #[arg(long, default_value = "data/bam-pk266")]
        data: PathBuf,
        /// 위치별 추정값을 쓸 CSV 파일
        #[arg(long)]
        csv: Option<PathBuf>,
    },
    /// 성능을 잰다. 기준 안이면 종료 코드 0, 아니면 1이다.
    Bench {
        /// 재는 대상
        target: BenchTarget,
        /// 되풀이 횟수
        #[arg(long, default_value_t = 100)]
        runs: usize,
        /// 볼륨을 나눠 제출하는 조각 수
        #[arg(long, default_value_t = contomo_recon::DEFAULT_SLABS)]
        slabs: u32,
        /// CPU 재구성 시간도 잰다
        #[arg(long)]
        cpu: bool,
    },
    /// 공개 데이터를 가져와 프로젝트 파일로 저장한다.
    Import {
        /// 데이터의 종류
        kind: ImportKind,
        /// 가져올 파일들
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// 저장할 프로젝트 파일(.contomo)
        #[arg(short, long)]
        output: PathBuf,
        /// 송신과 수신 소자의 간격[mm]
        #[arg(long, default_value_t = 0.0)]
        spacing_mm: f64,
    },
    /// 프로젝트의 모든 스캔에서 두께를 구한다.
    Thickness {
        /// 프로젝트 파일(.contomo)
        project: PathBuf,
        /// 음속[m/s]. 1,000–4,000
        #[arg(long)]
        velocity: f64,
        /// 영점 시간[µs]
        #[arg(long, default_value_t = 0.0)]
        zero_time_us: f64,
        /// 불감대[µs]
        #[arg(long, default_value_t = 150.0)]
        dead_time_us: f64,
        /// 결과를 쓸 CSV 파일. 주지 않으면 화면에 쓴다.
        #[arg(long)]
        csv: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum RegressTarget {
    /// BAM 계단형 시편 Pk266의 횡파 30줄(AT-01)
    Pk266,
}

#[derive(Clone, Copy, ValueEnum)]
enum BenchTarget {
    /// 행렬 32소자, 64만 복셀 재구성(AT-04)
    Recon,
}

#[derive(Clone, Copy, ValueEnum)]
enum ImportKind {
    /// BAM 계단형 시편 Pk266의 횡파 줄 스캔 CSV
    Pk266,
}

/// 종료 코드: 0 성공, 1 회귀 시험이나 성능 기준 실패, 2 실행하지 못함
fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(reason) => {
            eprintln!("오류: {reason}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<bool, String> {
    match cli.command {
        Command::Regress {
            target: RegressTarget::Pk266,
            data,
            csv,
        } => {
            if !data.is_dir() {
                return Err(format!(
                    "데이터 폴더 {}가 없다. 저장소 루트에서 \
                     `python -I validation/fetch_bam_pk266.py data/bam-pk266`으로 받은 뒤 \
                     --data로 그 폴더를 준다",
                    data.display()
                ));
            }
            let report = pk266::run(&data)?;
            report.print();
            if let Some(path) = csv {
                report.write_csv(&path)?;
                println!("위치별 추정값: {}", path.display());
            }
            Ok(report.passed())
        }
        Command::Bench {
            target: BenchTarget::Recon,
            runs,
            slabs,
            cpu,
        } => bench::recon(runs, slabs, cpu),
        Command::Import {
            kind: ImportKind::Pk266,
            inputs,
            output,
            spacing_mm,
        } => {
            let count = batch::import_pk266(&inputs, &output, Meters::from_mm(spacing_mm))?;
            println!(
                "파일 {}개에서 스캔 {count}개를 가져와 {}에 저장했다",
                inputs.len(),
                output.display()
            );
            Ok(true)
        }
        Command::Thickness {
            project,
            velocity,
            zero_time_us,
            dead_time_us,
            csv,
        } => {
            let calibration = Calibration::manual(
                MetersPerSecond::new(velocity),
                Seconds::from_micros(zero_time_us),
            )
            .map_err(|e| e.to_string())?;
            let params = ThicknessParams {
                dead_time: Seconds::from_micros(dead_time_us),
                ..ThicknessParams::default()
            };
            let loaded = contomo_io::open_project(&project).map_err(|e| e.to_string())?;
            let readings = batch::thickness(&loaded, &calibration, &params)?;
            let text = batch::to_csv(&readings);
            match csv {
                Some(path) => {
                    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
                    let readable = readings
                        .iter()
                        .filter(|r| matches!(r.reading, Reading::Thickness(_)))
                        .count();
                    println!(
                        "스캔 {}개 가운데 {readable}개에서 두께를 냈고 {}개는 판독 불가다. 결과: {}",
                        readings.len(),
                        readings.len() - readable,
                        path.display()
                    );
                }
                None => print!("{text}"),
            }
            Ok(true)
        }
    }
}
