# ConTomo

콘크리트 초음파 토모그래피 소프트웨어(가칭). Rust와 egui로 만든다.

- 설계: [소프트웨어 설계 문서](../docs/contomo-software-design.md)
- 요구사항과 작업 순서: [개발 지시서(PRD)](../docs/contomo-prd.md)

## 지금 상태

2단계(재구성 엔진)까지 만들었다. 저장한 줄 스캔 데이터를 열어 파형을 보고 두께를 구한다. 시뮬레이터를 장치로 골라 어레이 데이터를 GPU로 재구성하고 단면 영상을 본다. 실제 장치 연결, 측정의 저장, 맵, 3D 뷰는 아직 없다.

| 단계 | 기록 | 관문 |
| --- | --- | --- |
| 0단계 기술 확인 | [docs/spike.md](docs/spike.md) | 열려 있다. 기준 장비 측정과 사람이 할 확인이 남았다 |
| 1단계 오프라인 뷰어 | [docs/phase1.md](docs/phase1.md) | AT-01, AT-02 통과. 다 채우지 못한 요구사항 둘이 있다 |
| 2단계 재구성 엔진 | [docs/phase2.md](docs/phase2.md) | AT-03, AT-05 통과. AT-04(성능)는 판정 보류. 볼륨의 신뢰도 지표가 목표에 못 미친다 |

## 빌드와 검사

Rust 1.100.0이 필요하다(`rust-toolchain.toml`). 변경을 병합하려면 아래 넷이 통과해야 한다(PRD 7.4절).

```text
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

## 화면 프로그램

```text
cargo run --release -p contomo-app -- [열 파일]
```

ConTomo 프로젝트(`.contomo`)와 BAM Pk266 줄 스캔(`.csv`, `.npy`)을 연다. 파일은 설정 화면에서도 열 수 있다. 설정 화면에서 시뮬레이터(탐촉자 한 쌍, 선형 12소자, 행렬 32소자)를 장치로 고르면 실시간 화면에서 측정을 시작할 수 있다.

## 명령줄 도구

```text
cargo run --release -p contomo-cli -- regress pk266 --data ../data/bam-pk266
cargo run --release -p contomo-cli -- import pk266 <CSV 파일들> -o <프로젝트.contomo>
cargo run --release -p contomo-cli -- thickness <프로젝트.contomo> --velocity 2757 --zero-time-us 29.2
cargo run --release -p contomo-cli -- bench recon
```

- `regress pk266`: 공개 데이터 회귀 시험(AT-01). 통과하면 종료 코드 0, 실패하면 1이다. 데이터는 저장소 루트에서 `python -I validation/fetch_bam_pk266.py data/bam-pk266`으로 받는다(약 158 MB).
- `import pk266`: Pk266의 CSV를 프로젝트 파일로 만든다.
- `thickness`: 프로젝트의 모든 스캔에서 두께를 구해 CSV로 낸다. 믿기 어려운 값은 숫자 대신 이유를 적는다.
- `bench recon`: 재구성 성능 측정(AT-04). 64만 복셀, 496쌍의 중앙값이 50 ms 이하면 종료 코드 0이다. 어댑터를 연결하고 잰다.

## 도구(Python)

NumPy와 SciPy가 필요하다.

```text
python -I tools/make_reference_vectors.py testdata/prc01_reference.json
python -I tools/check_project_numpy.py <프로젝트.contomo> [<원본 CSV>]
```

- `make_reference_vectors.py`: 전처리(PRC-01)의 기준 벡터를 SciPy로 만든다.
- `check_project_numpy.py`: 프로젝트 파일이 `numpy.load`로 열리는지 확인한다(AT-02).

## 구조

```text
contomo/
├─ Cargo.toml            워크스페이스와 의존 버전
├─ deny.toml             cargo-deny 설정
├─ crates/
│  ├─ contomo-core/      단위, 배열 기하, 프레임, 교정, 프로젝트 자료형
│  ├─ contomo-dsp/       전처리, 두께와 신뢰도, 교정, CPU 재구성
│  ├─ contomo-recon/     GPU 재구성
│  ├─ contomo-render/    단면과 3D 렌더링(0단계 확인용 코드만 있다)
│  ├─ contomo-device/    장치 추상화, 파일 재생, 시뮬레이터
│  ├─ contomo-io/        프로젝트 파일, 줄 스캔 가져오기
│  ├─ contomo-app/       화면
│  └─ contomo-cli/       명령줄 도구
├─ assets/
│  ├─ i18n/              한국어와 영어 문자열
│  └─ fonts/             넣을 한글 글꼴(아직 없음)
├─ testdata/             작은 기준 벡터
├─ tools/                기준 벡터 생성, 프로젝트 파일 확인(Python)
└─ docs/                 단계별 기록, 파일 형식 명세, 프로토콜 명세 초안
```

## 문서

- [파일 형식 명세](docs/file-format.md): 프로젝트 파일 형식 버전 2
- [프로토콜 명세 초안](docs/protocol.md): 장치 통신. 합의 전이며 구현이 없다

`contomo-recon`과 `contomo-render`의 `spike` 모듈, `contomo-app`의 예제 `spike_bench`와 `spike_window`는 0단계 확인용이다. 해당 요구사항을 구현하는 단계에서 지운다.
