//! ConTomo 명령줄 도구(CLI-01). 화면 없이 가져오기, 두께 산출, 회귀 시험, 성능 측정을 한다.

#![forbid(unsafe_code)]

mod batch;
mod bench;
mod link;
mod pk266;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use contomo_core::{Calibration, Meters, MetersPerSecond, Seconds};
use contomo_device::SimProbe;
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
        /// recon: CPU 재구성 시간도 잰다. map: GPU 대신 CPU로 재구성한다
        #[arg(long)]
        cpu: bool,
        /// map: 격자의 열 수
        #[arg(long, default_value_t = 20)]
        cols: u32,
        /// map: 격자의 행 수
        #[arg(long, default_value_t = 10)]
        rows: u32,
        /// map: 칸 간격[mm]
        #[arg(long, default_value_t = 100.0)]
        step_mm: f64,
        /// map: 복셀 크기[mm]
        #[arg(long, default_value_t = 5.0)]
        voxel_mm: f64,
        /// map: 표면파를 억제하는 구간[µs]. 직접파가 닿은 뒤 이만큼을 지운다. 음수면 끈다
        #[arg(long, default_value_t = 35.0, allow_negative_numbers = true)]
        mute_tail_us: f64,
    },
    /// 다른 곳의 데이터를 가져와 프로젝트 파일로 저장한다.
    Import {
        /// 데이터의 종류
        kind: ImportKind,
        /// 가져올 파일들. mira는 측정 폴더 하나
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// 저장할 프로젝트 파일(.contomo)
        #[arg(short, long)]
        output: PathBuf,
        /// pk266: 송신과 수신 소자의 간격[mm]
        #[arg(long, default_value_t = 0.0)]
        spacing_mm: f64,
        /// mira: 파형의 표본화 주파수[kHz]. 설명서에 없어 장비의 보증서에서 찾아 준다
        #[arg(long)]
        sample_rate_khz: Option<f64>,
        /// mira: 이웃한 열 사이의 간격[mm]. 설명서에 없다
        #[arg(long)]
        column_pitch_mm: Option<f64>,
        /// mira: 이웃한 행 사이의 간격[mm]. 설명서에 없다
        #[arg(long)]
        row_pitch_mm: Option<f64>,
        /// mira: 종파로 잰 데이터다. 주지 않으면 횡파로 본다
        #[arg(long)]
        longitudinal: bool,
        /// mira: 행렬 모드의 소자 번호가 열을 따라(1.1, 1.2, …) 매겨졌다. 주지 않으면 행을 따라(1.1, 2.1, …)
        #[arg(long)]
        column_major: bool,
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
    /// 장치 흉내 서버. 시뮬레이터의 프레임을 프로토콜대로 TCP나 직렬 포트로 보낸다.
    SimServer {
        /// 기다릴 주소
        #[arg(long, default_value = "127.0.0.1:7340")]
        listen: String,
        /// TCP 대신 이 직렬 포트로 보낸다(COM5, /dev/ttyS1, 뒤에 @속도). 가상 직렬 포트
        /// 한 쌍의 한쪽을 준다
        #[arg(long)]
        serial: Option<String>,
        #[arg(long, value_enum, default_value = "matrix")]
        probe: ProbeKind,
        /// 초당 프레임 수
        #[arg(long, default_value_t = 5.0)]
        rate: f64,
        /// 이 간격[초]으로 연결을 끊는다. 연결 복구 시험용
        #[arg(long)]
        disconnect_every_s: Option<f64>,
    },
    /// 장치에 연결해 받는 프레임을 작업 폴더에 기록한다.
    Record {
        /// 장치의 주소. `COM3`, `/dev/ttyACM0`처럼 적으면 직렬 포트다
        #[arg(long, default_value = "127.0.0.1:7340")]
        connect: String,
        /// 작업 폴더. 없거나 비어 있어야 한다.
        #[arg(long)]
        work: PathBuf,
        /// 이만큼 받으면 끝낸다.
        #[arg(long)]
        frames: Option<u64>,
        /// 이 시간[초]이 지나면 끝낸다.
        #[arg(long)]
        seconds: Option<f64>,
        /// 프레임 몇 개마다 하나를 저장할지
        #[arg(long, default_value_t = 1)]
        keep_every: u64,
    },
    /// 작업 폴더에서 프로젝트를 복구해 파일로 저장한다.
    Recover {
        /// 작업 폴더
        work: PathBuf,
        /// 저장할 프로젝트 파일(.contomo)
        #[arg(short, long)]
        output: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ProbeKind {
    /// 탐촉자 한 쌍
    Single,
    /// 선형 12소자
    Linear,
    /// 행렬 32소자
    Matrix,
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
    /// 2 × 1 m 격자 스캔과 맵 볼륨 합성(AT-08)
    Map,
}

#[derive(Clone, Copy, ValueEnum)]
enum ImportKind {
    /// BAM 계단형 시편 Pk266의 횡파 줄 스캔 CSV
    Pk266,
    /// A1040 MIRA 3D의 측정 폴더(DAT-05)
    Mira,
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
            ..
        } => bench::recon(runs, slabs, cpu),
        Command::Bench {
            target: BenchTarget::Map,
            cpu,
            cols,
            rows,
            step_mm,
            voxel_mm,
            mute_tail_us,
            ..
        } => bench::map(
            cols,
            rows,
            Meters::from_mm(step_mm),
            Meters::from_mm(voxel_mm),
            Seconds::from_micros(mute_tail_us),
            cpu,
        ),
        Command::Import {
            kind: ImportKind::Mira,
            inputs,
            output,
            sample_rate_khz,
            column_pitch_mm,
            row_pitch_mm,
            longitudinal,
            column_major,
            ..
        } => {
            let [folder] = inputs.as_slice() else {
                return Err("MIRA 3D 측정 폴더는 하나만 준다".to_owned());
            };
            // 설명서에 없는 값은 짐작하지 않는다. 사용자가 주어야 한다.
            let need = |value: Option<f64>, name: &str| {
                value.ok_or_else(|| {
                    format!("{name}을(를) 주어야 한다. 설명서에 없는 값이어서 기본값을 두지 않았다")
                })
            };
            let assumptions = contomo_io::MiraAssumptions {
                sample_rate: contomo_core::Hertz::from_khz(need(
                    sample_rate_khz,
                    "--sample-rate-khz",
                )?),
                column_pitch: Meters::from_mm(need(column_pitch_mm, "--column-pitch-mm")?),
                row_pitch: Meters::from_mm(need(row_pitch_mm, "--row-pitch-mm")?),
                wave: if longitudinal {
                    contomo_core::WaveMode::Longitudinal
                } else {
                    contomo_core::WaveMode::Shear
                },
                element_order: if column_major {
                    contomo_io::MiraElementOrder::ColumnMajor
                } else {
                    contomo_io::MiraElementOrder::RowMajor
                },
            };
            let report = batch::import_mira(folder, &output, &assumptions)?;
            print!("{report}");
            Ok(true)
        }
        Command::Import {
            kind: ImportKind::Pk266,
            inputs,
            output,
            spacing_mm,
            ..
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
        Command::SimServer {
            listen,
            serial,
            probe,
            rate,
            disconnect_every_s,
        } => {
            let probe = match probe {
                ProbeKind::Single => SimProbe::SinglePair,
                ProbeKind::Linear => SimProbe::Linear12,
                ProbeKind::Matrix => SimProbe::Matrix4x8,
            };
            let every = match disconnect_every_s {
                Some(s) if s.is_finite() && s > 0.0 => Some(Duration::from_secs_f64(s)),
                Some(s) => return Err(format!("끊는 간격 {s}초는 쓸 수 없다")),
                None => None,
            };
            match serial {
                Some(port) => link::sim_serial(&port, probe, rate),
                None => link::sim_server(&listen, probe, rate, every),
            }
        }
        Command::Record {
            connect,
            work,
            frames,
            seconds,
            keep_every,
        } => link::record(&connect, &work, frames, seconds, keep_every),
        Command::Recover { work, output } => link::recover(&work, &output),
    }
}
