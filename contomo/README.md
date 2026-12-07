# ConTomo

콘크리트 초음파 토모그래피 소프트웨어(가칭). Rust와 egui로 만든다.

- 설계: [소프트웨어 설계 문서](../docs/contomo-software-design.md)
- 요구사항과 작업 순서: [개발 지시서(PRD)](../docs/contomo-prd.md)

## 지금 상태

5단계(분석과 마무리)까지 만들었다. 저장한 줄 스캔 데이터를 열어 파형을 보고 두께를 구한다. 시뮬레이터나 TCP·직렬로 연결한 장치의 어레이 데이터를 GPU로 재구성해 단면 영상과 3D 뷰로 보고, 측정을 저장한다. 격자를 정해 칸마다 재면 합성 볼륨과 두께 지도가 나온다. 연 프로젝트를 다시 교정해 재처리하고, 반사체에 주석을 붙이고, 한글 PDF 보고서를 만든다. TCP와 직렬 연결은 장치 흉내 서버로만 확인했다(직렬은 메모리 통로로). 실제 장치에 연결해 본 적이 없다. 설치 파일은 없고 휴대용 ZIP 묶음을 만든다. 쓰는 법은 [사용 설명서](docs/manual.md)에 있다.

| 단계 | 기록 | 관문 |
| --- | --- | --- |
| 0단계 기술 확인 | [docs/spike.md](docs/spike.md) | 열려 있다. 기준 장비 측정과 사람이 할 확인이 남았다 |
| 1단계 오프라인 뷰어 | [docs/phase1.md](docs/phase1.md) | AT-01, AT-02 통과. 다 채우지 못한 요구사항 둘이 있다 |
| 2단계 재구성 엔진 | [docs/phase2.md](docs/phase2.md) | AT-03, AT-05 통과. AT-04(성능)는 개발 장비에서 통과, 기준 장비 측정이 남았다. 볼륨의 신뢰도 지표가 목표에 못 미친다 |
| 3단계 실시간 측정 | [docs/phase3.md](docs/phase3.md) | AT-06(8시간)은 돌리지 않았다. AT-07은 저장을 마친 프레임을 모두 복구하나 쓰는 중이던 프레임 하나를 잃을 수 있다 |
| 4단계 맵과 3D | [docs/phase4.md](docs/phase4.md) | AT-08은 개발 장비에서 기준을 채웠으나 Y 방향에 여유가 없다. AT-09(3D 표시 속도)는 개발 장비의 창에서 초당 88–90장이다. 기준 장비 측정이 남았다 |
| 5단계 분석과 마무리 | [docs/phase5.md](docs/phase5.md) | 관문(인수 시험 전체)은 닫히지 않았다. 사람이 하는 시나리오 시험(AT-10), 8시간 시험(AT-06), 실제 장치 시험(AT-12)이 남았다. P2 항목 셋(UI-11, UI-12, CAL-05)은 했다. 설치 파일 대신 휴대용 묶음이 있다 |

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

ConTomo 프로젝트(`.contomo`)와 BAM Pk266 줄 스캔(`.csv`, `.npy`)을 연다. 파일은 설정 화면에서도 열 수 있다. 설정 화면에서 시뮬레이터(탐촉자 한 쌍, 선형 12소자, 행렬 32소자)를 장치로 고르거나 TCP 장치의 주소나 직렬 포트(`COM3`, `/dev/ttyACM0`)를 넣어 연결하면 실시간 화면에서 측정을 시작할 수 있다. 실시간 화면의 "저장"으로 저장한 스캔은 설정 화면의 "프로젝트 저장"으로 파일이 된다. 맵 화면에서는 격자를 만들고 "이 칸 측정"으로 칸마다 잰다. 3D 뷰는 끌면 돌고, 휠이나 두 손가락 벌리기로 확대하고, 오른쪽 단추나 두 손가락으로 끌면 옮겨진다.

측정 중에 저장한 스캔은 작업 폴더에 풀어 쓴다. 위치는 환경 변수 `CONTOMO_WORK_DIR`, 없으면 Windows의 `%LOCALAPPDATA%\ConTomo\work`, Linux의 `~/.local/state/contomo/work`다. 저장하지 않고 끝난 측정은 다음에 시작할 때 그 아래 `recovered` 폴더의 프로젝트 파일로 옮겨진다.

## 명령줄 도구

```text
cargo run --release -p contomo-cli -- regress pk266 --data ../data/bam-pk266
cargo run --release -p contomo-cli -- import pk266 <CSV 파일들> -o <프로젝트.contomo>
cargo run --release -p contomo-cli -- import mira <측정 폴더> -o <프로젝트.contomo> --sample-rate-khz <값> --column-pitch-mm <값> --row-pitch-mm <값>
cargo run --release -p contomo-cli -- thickness <프로젝트.contomo> --velocity 2757 --zero-time-us 29.2
cargo run --release -p contomo-cli -- bench recon
cargo run --release -p contomo-cli -- bench map
cargo run --release -p contomo-cli -- sim-server --probe matrix --rate 5
cargo run --release -p contomo-cli -- sim-server --serial COM5 --probe single
cargo run --release -p contomo-cli -- record --connect 127.0.0.1:7340 --work <작업 폴더> --seconds 60
cargo run --release -p contomo-cli -- recover <작업 폴더> -o <프로젝트.contomo>
```

- `regress pk266`: 공개 데이터 회귀 시험(AT-01). 통과하면 종료 코드 0, 실패하면 1이다. 데이터는 저장소 루트에서 `python -I validation/fetch_bam_pk266.py data/bam-pk266`으로 받는다(약 158 MB).
- `import pk266`: Pk266의 CSV를 프로젝트 파일로 만든다.
- `import mira`: A1040 MIRA 3D가 저장한 측정 폴더를 프로젝트 파일로 만든다(DAT-05). 표본화 주파수와 소자 간격은 장비 설명서에 없어 사용자가 준다. 가정한 것을 출력한다. 실제 장비의 폴더로는 확인하지 못했다.
- `thickness`: 프로젝트의 모든 스캔에서 두께를 구해 CSV로 낸다. 믿기 어려운 값은 숫자 대신 이유를 적는다.
- `bench recon`: 재구성 성능 측정(AT-04). 64만 복셀, 496쌍의 중앙값이 50 ms 이하면 종료 코드 0이다. 어댑터를 연결하고 잰다.
- `bench map`: 격자 스캔과 맵 볼륨 합성(AT-08). 시뮬레이터로 2 × 1 m를 20 × 10칸으로 재서 합성하고, 시편에 둔 점 반사체가 모두 1복셀 안에 있으면 종료 코드 0이다. 격자와 복셀 크기, 표면파 억제 구간을 바꿔 볼 수 있다.
- `sim-server`: 장치 흉내 서버(CLI-02). 시뮬레이터의 프레임을 프로토콜대로 TCP로 보낸다. `--serial <포트>`를 주면 TCP 대신 그 직렬 포트로 보낸다(가상 직렬 포트 한 쌍의 한쪽을 준다). 기본 주소는 `127.0.0.1:7340`이고 화면 프로그램의 주소 칸에도 같은 값이 들어 있다. `--disconnect-every-s`로 연결을 주기적으로 끊을 수 있다. 인증이 없으므로 다른 장비에서 붙게 하려면 믿을 수 있는 망에서만 연다.
- `record`: 장치에 연결해 받는 프레임을 작업 폴더에 기록한다. `--connect`에 직렬 포트를 적을 수 있다. 끊기면 세 번까지 다시 연결한다. 프레임 누락이 없고 끊긴 연결이 모두 복구됐으면 종료 코드 0이다. 32소자 프레임은 하나가 2 MB이므로 오래 돌릴 때는 `--keep-every`로 저장 간격을 둔다.
- `recover`: 작업 폴더에서 프로젝트를 복구해 파일로 저장한다(DAT-03).

## 휴대용 묶음

```text
pwsh tools/package.ps1
```

릴리스 빌드를 하고 `target/package/ConTomo-<판>-<운영체제>.zip`을 만든다. 실행 파일 둘, 사용 설명서, 외부 크레이트와 라이선스 목록(`THIRD-PARTY.txt`)이 들어 있다. 풀어서 바로 실행하며 네트워크가 필요 없다. 설치 파일(NFR-12)은 아니다. 라이선스 전문은 아직 넣지 않는다.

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
│  ├─ contomo-core/      단위, 배열 기하, 프레임, 교정, 격자 스캔, 프로젝트 자료형
│  ├─ contomo-dsp/       전처리, 두께와 신뢰도, 교정, CPU 재구성, 판독 도구의 측정값, 소자 신호 수준
│  ├─ contomo-recon/     GPU 재구성, 맵 볼륨 합성
│  ├─ contomo-render/    3D 뷰의 렌더링
│  ├─ contomo-device/    장치 추상화, 파일 재생, 시뮬레이터, 프로토콜, TCP·직렬 장치, 장치 흉내 서버
│  ├─ contomo-io/        프로젝트 파일, 작업 폴더, 가져오기(Pk266, MIRA 3D), PDF 보고서
│  ├─ contomo-app/       화면
│  └─ contomo-cli/       명령줄 도구
├─ assets/
│  ├─ i18n/              한국어와 영어 문자열
│  └─ fonts/             넣을 한글 글꼴(아직 없음)
├─ testdata/             작은 기준 벡터
├─ tools/                기준 벡터 생성, 프로젝트 파일 확인(Python), 휴대용 묶음(PowerShell)
└─ docs/                 단계별 기록, 파일 형식 명세, 프로토콜 명세 초안
```

## 문서

- [사용 설명서](docs/manual.md): 화면과 명령줄 도구를 쓰는 법
- [파일 형식 명세](docs/file-format.md): 프로젝트 파일 형식 버전 5
- [프로토콜 명세 초안](docs/protocol.md): 장치 통신 버전 1.0. 펌웨어 쪽과 합의하기 전이다. PC 쪽 구현과 장치 흉내 서버가 이 문서대로 통신한다

`contomo-recon`과 `contomo-render`의 `spike` 모듈, `contomo-app`의 예제 `spike_bench`와 `spike_window`는 0단계 확인용이다. 제품 코드는 쓰지 않는다. 0단계의 측정 프로그램이 아직 쓰므로 0단계 관문을 닫을 때 지운다.
