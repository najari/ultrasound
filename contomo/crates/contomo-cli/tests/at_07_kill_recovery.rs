//! AT-07 강제 종료 복구: 기록 중인 프로세스를 강제로 끝내고 작업 폴더에서 복구한다.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use contomo_device::{SimProbe, SimScene, SimServer};

const CLI: &str = env!("CARGO_BIN_EXE_contomo-cli");

/// 시험이 끝나면 지우는 임시 폴더
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("contomo-cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `recv 12`나 `saved 12` 줄에서 번호를 꺼낸다.
fn number(line: &str, word: &str) -> Option<u64> {
    line.strip_prefix(word)?.trim().parse().ok()
}

#[test]
fn at_07_frames_received_before_a_kill_are_recovered_ten_times() {
    let server = SimServer::bind("127.0.0.1:0", SimProbe::Linear12, SimScene::default(), 40.0)
        .unwrap()
        .spawn()
        .unwrap();
    let addr = server.addr.to_string();
    let dir = TempDir::new("at07");
    let mut in_flight_total = 0;

    for round in 0..10u64 {
        let work = dir.0.join(format!("work-{round}"));
        let mut child = Command::new(CLI)
            .args(["record", "--connect", &addr, "--work"])
            .arg(&work)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

        // 저장한 프레임이 몇 개 쌓이면 조금 더 기다렸다가 강제로 끝낸다. 기다리는
        // 시간을 바꿔 가며 쓰는 도중의 여러 시점에 끊는다.
        let (mut received, mut saved) = (BTreeSet::new(), BTreeSet::new());
        let enough = 4 + 3 * round as usize;
        for line in lines.by_ref() {
            let line = line.unwrap();
            if let Some(seq) = number(&line, "recv") {
                received.insert(seq);
            }
            if let Some(seq) = number(&line, "saved") {
                saved.insert(seq);
            }
            if saved.len() >= enough {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(3 + 7 * round));
        child.kill().unwrap();
        child.wait().unwrap();
        // 죽기 전에 적은 줄을 마저 읽는다
        for line in lines.map_while(Result::ok) {
            if let Some(seq) = number(&line, "recv") {
                received.insert(seq);
            }
            if let Some(seq) = number(&line, "saved") {
                saved.insert(seq);
            }
        }
        assert!(saved.len() >= enough, "{round}회: 저장 {}개", saved.len());

        let recovered = contomo_io::recover_work(&work).unwrap();
        let back: BTreeSet<u64> = recovered
            .project
            .scans
            .iter()
            .map(|s| s.frame.seq())
            .collect();
        // 디스크에 내려썼다고 알린 프레임은 모두 돌아온다
        assert!(saved.is_subset(&back), "{round}회: {saved:?} / {back:?}");
        // 받지 않은 프레임이 생기지도 않는다
        assert!(
            back.is_subset(&received),
            "{round}회: {back:?} / {received:?}"
        );
        assert_eq!(back.len(), recovered.project.scans.len());
        for scan in &recovered.project.scans {
            assert_eq!(scan.frame.n_pairs(), 66);
            assert!(scan.frame.samples().iter().any(|&s| s != 0));
        }
        // 받았으나 쓰는 중이던 프레임은 잃을 수 있다. 한 번에 하나를 넘지 않는다.
        let in_flight = received.difference(&back).count();
        assert!(in_flight <= 1, "{round}회: 받고 잃은 프레임 {in_flight}개");
        in_flight_total += in_flight;
        println!(
            "{round}회: 받음 {}, 저장 알림 {}, 복구 {}, 쓰다 만 것 {}",
            received.len(),
            saved.len(),
            back.len(),
            recovered.incomplete
        );

        // 마지막 회는 복구 명령으로 프로젝트 파일까지 만든다
        if round == 9 {
            let file = dir.0.join("recovered.contomo");
            let status = Command::new(CLI)
                .arg("recover")
                .arg(&work)
                .arg("-o")
                .arg(&file)
                .stdout(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            assert_eq!(contomo_io::open_project(&file).unwrap(), recovered.project);
        }
    }
    println!("10회 동안 받았으나 복구되지 않은 프레임: {in_flight_total}개");
}

#[test]
fn cli_02_record_survives_three_disconnects_without_losing_frames() {
    let server = SimServer::bind(
        "127.0.0.1:0",
        SimProbe::SinglePair,
        SimScene::default(),
        50.0,
    )
    .unwrap()
    .spawn()
    .unwrap();
    let dir = TempDir::new("links");
    let work = dir.0.join("work");
    let mut child = Command::new(CLI)
        .args([
            "record",
            "--connect",
            &server.addr.to_string(),
            "--frames",
            "120",
            "--work",
        ])
        .arg(&work)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();

    // 프레임을 스무 개 받을 때마다 연결을 끊는다. 세 번 끊는다.
    let (mut saved, mut cuts, mut reconnected) = (Vec::new(), 0, 0);
    let mut summary = String::new();
    for line in lines.map_while(Result::ok) {
        if let Some(seq) = number(&line, "saved") {
            saved.push(seq);
            if saved.len() % 20 == 0 && cuts < 3 {
                cuts += 1;
                server
                    .faults
                    .disconnect_after_frames
                    .store(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        if line.starts_with("reconnected") {
            reconnected += 1;
        }
        if line.starts_with("받은 프레임") {
            summary = line;
        }
    }
    let status = child.wait().unwrap();
    println!("{summary}");
    // 누락이 없고 끊긴 연결이 모두 복구됐으면 종료 코드가 0이다
    assert!(status.success(), "{summary}");
    assert_eq!(reconnected, 3);
    assert_eq!(saved, (0..120).collect::<Vec<u64>>());
    let recovered = contomo_io::recover_work(&work).unwrap();
    assert_eq!(recovered.project.scans.len(), 120);
    assert_eq!(recovered.incomplete, 0);
}
