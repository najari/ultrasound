# ConTomo

콘크리트 초음파 토모그래피 소프트웨어(가칭). Rust와 egui로 만든다.

- 설계: [소프트웨어 설계 문서](../docs/contomo-software-design.md)
- 요구사항과 작업 순서: [개발 지시서(PRD)](../docs/contomo-prd.md)

## 지금 상태

0단계(기술 확인)를 진행하고 있다. 워크스페이스와 확인용 프로그램 두 개가 있고, 제품 기능은 아직 없다. 측정 결과와 남은 일은 [0단계 기술 확인 기록](docs/spike.md)에 있다.

## 빌드와 검사

Rust 1.100.0이 필요하다(`rust-toolchain.toml`). 변경을 병합하려면 아래 넷이 통과해야 한다(PRD 7.4절).

```text
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

## 확인용 프로그램

```text
cargo run --release -p contomo-app --example spike_bench
cargo run --release -p contomo-app --example spike_window
```

- `spike_bench`: 창 없이 GPU 기능과 재구성 시간, 3D 표시 시간을 재서 Markdown 표로 출력한다.
- `spike_window`: 재구성한 볼륨을 3D 뷰와 단면으로 보여 주고, 한글 입력과 터치 조작을 확인하는 칸을 둔다.

환경 변수는 [기록 문서의 2절](docs/spike.md#2-측정-환경과-실행-방법)에 있다.

## 구조

```text
contomo/
├─ Cargo.toml            워크스페이스와 의존 버전
├─ deny.toml             cargo-deny 설정
├─ crates/
│  ├─ contomo-core/      자료형과 단위
│  ├─ contomo-dsp/       신호처리, 교정, 두께
│  ├─ contomo-recon/     GPU 재구성
│  ├─ contomo-render/    단면과 3D 렌더링
│  ├─ contomo-device/    장치, 프로토콜, 시뮬레이터
│  ├─ contomo-io/        파일, 가져오기, 내보내기, 보고서
│  ├─ contomo-app/       화면
│  └─ contomo-cli/       명령줄 도구
├─ assets/fonts/         넣을 한글 글꼴(아직 없음)
└─ docs/                 측정 기록, 이후 프로토콜과 파일 형식 명세
```

`contomo-recon`과 `contomo-render`의 `spike` 모듈은 0단계 확인용이다. 해당 요구사항을 구현하는 단계에서 지운다.
