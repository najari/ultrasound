# 프로젝트 파일 형식

ConTomo 프로젝트 파일(`.contomo`)의 형식 버전 2를 정한다. 구현은 `crates/contomo-io/src/project.rs`와 `npy.rs`다. 형식을 바꾸면 이 문서를 같은 변경에서 고친다(PRD 7.4절).

지금 형식은 2단계까지 쓰는 것만 담는다. 맵, 볼륨, 주석, 썸네일(설계 문서 5.2절)은 해당 기능을 만드는 단계에서 더한다.

| 버전 | 바뀐 것 |
| --- | --- |
| 1 | 처음 형식(1단계) |
| 2 | 교정에 구한 자리(`placement`)와 시각(`recorded_at_unix_s`)을 더했다. 교정 방법에 `surface_wave`를 더했다(2단계, CAL-03과 CAL-04) |

## 1. 그릇

- 프로젝트 파일은 ZIP 하나다. 모든 항목을 압축 없이 저장한다(stored).
- 글은 UTF-8, 숫자는 리틀 엔디언이다.
- 구조가 NumPy의 `.npz`와 같아서 `numpy.load`로 열린다. `.npy` 항목은 배열로, 나머지는 바이트로 나온다.

```python
import json, numpy as np
project = np.load("pier-3.contomo")
manifest = json.loads(bytes(project["manifest.json"]))
raw = project["scans/0001/raw"]        # numpy는 .npy 확장자를 뗀 이름으로 찾는다
```

## 2. 항목

```text
manifest.json            형식 버전, 프로젝트 정보, 교정과 스캔 목록
calibration/0001.json    교정 하나
scans/0001/meta.json     스캔 하나의 조건
scans/0001/raw.npy       그 스캔의 원시 파형
```

번호는 1부터 네 자리로 매긴다. 읽을 때는 번호를 추측하지 않고 `manifest.json`에 적힌 경로를 따른다.

## 3. manifest.json

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `format` | 문자열 | 항상 `"contomo-project"` |
| `format_version` | 정수 | 이 문서의 형식은 `2` |
| `created_with` | 문자열 | 파일을 쓴 프로그램과 버전. 참고용이며 읽을 때 쓰지 않는다 |
| `project.name` | 문자열 | 프로젝트 이름 |
| `project.structure` | 문자열 | 구조물 |
| `project.inspector` | 문자열 | 검사자 |
| `project.note` | 문자열 | 비고 |
| `calibrations` | 문자열 배열 | 교정 파일의 경로. 순서가 교정 번호다 |
| `scans` | 문자열 배열 | 스캔 폴더의 경로. 순서가 스캔 순서다 |

## 4. calibration/NNNN.json

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `velocity_m_per_s` | 실수 | 음속. 1,000–4,000 |
| `zero_time_s` | 실수 | 영점 시간. 크기 1 ms 이하 |
| `method.kind` | 문자열 | `"manual"`, `"two_thickness"`, `"surface_wave"` |
| `placement` | 객체 또는 null | 교정할 때 탐촉자를 댄 자리. `x_m`, `y_m`, `rotation_deg`. 버전 2부터 |
| `recorded_at_unix_s` | 정수 또는 null | 교정한 시각. 1970-01-01 00:00:00 UTC부터의 초. 버전 2부터 |

`method.kind`가 `"two_thickness"`면 아래 필드가 더 있다.

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `method.references` | 길이 2의 배열 | 기준 두 곳. 각각 `thickness_m`(기준 두께)과 `echo_time_s`(저면 에코 시각, 표본 0번 기준) |
| `method.half_spacing_m` | 실수 | 계산에 쓴 탐촉자 간격의 절반 |

`method.kind`가 `"surface_wave"`(표면 직접파로 한 자동 교정, 버전 2부터)면 아래 필드가 더 있다.

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `method.residual_s` | 실수 | 간격–시각 직선에서 벗어난 정도(제곱평균제곱근) |
| `method.pairs_used` | 정수 | 직선을 맞추는 데 쓴 쌍의 수 |

## 5. scans/NNNN/meta.json

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `label` | 문자열 | 스캔 이름 |
| `note` | 문자열 | 메모 |
| `calibration` | 정수 또는 null | 이 스캔이 쓰는 교정의 번호. `calibration/0001.json`이 1이다 |
| `placement` | 객체 또는 null | 탐촉자를 댄 자리. `x_m`, `y_m`, `rotation_deg` |
| `frame.seq` | 정수 | 수집할 때의 프레임 번호 |
| `frame.n_pairs` | 정수 | 송수신 쌍의 수 |
| `frame.n_samples` | 정수 | 쌍마다의 표본 수 |
| `frame.sample_rate_hz` | 실수 | 표본화 주파수 |
| `frame.trigger_delay_s` | 실수 | 송신 트리거부터 첫 표본까지의 지연 |
| `frame.gain_db` | 실수 | 수집할 때의 아날로그 이득 |
| `geometry.wave` | 문자열 | `"shear"` 또는 `"longitudinal"` |
| `geometry.nominal_freq_hz` | 실수 | 탐촉자의 공칭 중심 주파수 |
| `geometry.elements_m` | `[x, y, z]`의 배열 | 소자 좌표. X가 배열의 긴 방향, Z가 깊이 |
| `geometry.pairs.kind` | 문자열 | `"full_matrix"`, `"upper_triangle"`, `"fixed"` |
| `geometry.pairs.list` | `[송신, 수신]`의 배열 | `kind`가 `"fixed"`일 때만 있다 |

쌍의 순서는 이렇게 정한다. `raw.npy`의 행 번호가 이 순서의 색인이다.

- `full_matrix`: 송신 0번부터, 각 송신에서 수신 0번부터. 같은 소자의 송수신도 넣는다. 소자가 n개면 n²쌍
- `upper_triangle`: 송신 0번부터, 각 송신에서 그보다 번호가 큰 수신만. n(n−1)/2쌍
- `fixed`: `list`에 적힌 순서

## 6. scans/NNNN/raw.npy

- NumPy `.npy` 형식 버전 1.0
- 자료형 `<i2`(부호 있는 16 bit 정수, 리틀 엔디언), C 순서
- 모양 `(n_pairs, n_samples)`. `meta.json`의 값과 같아야 한다
- 머리말은 64바이트 경계까지 빈칸으로 채운다

원시 파형은 저장한 뒤 고치지 않는다. 다시 저장해도 비트 단위로 같다.

## 7. 읽고 쓰는 규칙

- **버전**: `format_version`이 프로그램이 아는 값보다 크면 열지 않고 사용자에게 알린다. 작으면 최신 구조로 바꿔 연다. 버전 1의 교정에는 자리와 시각이 없으므로 둘을 null로 읽는다.
- **검사**: 연 뒤에 값의 범위(음속, 영점 시간), 배열 모양, 스캔이 가리키는 교정의 존재, 쌍 수의 일치를 확인한다. 하나라도 어긋나면 어느 항목이 왜 틀렸는지 담은 오류를 낸다.
- **쓰기**: 같은 폴더에 `<이름>.partial`로 다 쓰고 디스크에 내린 뒤 이름을 바꾼다. 쓰는 도중에 멈춰도 원래 파일은 그대로 남는다.
- **실수**: JSON의 실수는 쓴 값 그대로 다시 읽힌다(serde\_json의 `float_roundtrip`).

## 8. 작업 폴더

측정 중에 저장하는 스캔은 ZIP으로 묶지 않고 폴더에 풀어 쓴다(DAT-03). 구현은 `crates/contomo-io/src/project/workdir.rs`다.

```text
<작업 폴더>/
├─ manifest.json            형식 버전과 프로젝트 정보. 목록 둘은 비워 둔다
├─ lock                     화면 프로그램이 쓰는 동안 잠가 두는 빈 파일. 명령줄 도구는 만들지 않는다
├─ calibration/0001.json    4절과 같다
└─ scans/0001/
   ├─ raw.npy               6절과 같다
   └─ meta.json             5절과 같다
```

- 항목의 내용은 프로젝트 파일 안의 것과 같다. `manifest.json`의 `calibrations`와 `scans`는 적지 않고, 읽을 때 번호 순서대로 있는 것을 읽는다.
- 스캔 하나는 `raw.npy`, `meta.json`의 순서로 쓰고 그 뒤에 둘을 디스크에 내린다. 파일은 `<이름>.partial`로 쓴 뒤 이름을 바꾸므로 제 이름의 파일은 언제나 온전하다.
- `meta.json`이 있고 `raw.npy`의 모양이 그것과 맞으면 다 쓴 스캔이다. 아니면 쓰다 만 것으로 보고 버린다.
- 프로젝트로 저장하면 폴더의 내용을 ZIP으로 묶고 폴더를 지운다.
- 프로그램이 비정상으로 끝나면 폴더가 남는다. 다음에 시작할 때 잠기지 않은 폴더를 찾아 `<작업 폴더들을 두는 곳>/recovered/<폴더 이름>.contomo`로 묶고 폴더를 지운다. 잠긴 폴더는 다른 프로그램이 쓰는 중이므로 건드리지 않는다.
- 작업 폴더들을 두는 곳은 환경 변수 `CONTOMO_WORK_DIR`, 없으면 Windows의 `%LOCALAPPDATA%\ConTomo\work`, Linux의 `$XDG_STATE_HOME/contomo/work`(없으면 `~/.local/state/contomo/work`)다.

## 9. 정하지 않은 것

- 4 GB를 넘는 파일(ZIP64). 지금 구현은 다루지 않는다. 맵을 만드는 4단계에서 정한다.
- 수집 조건(동작 주파수, 평균 횟수 등)의 저장. 아직 `meta.json`에 넣지 않았다. 프레임에 적용한 이득만 들어간다.
- 포화한 프레임의 표시(설계 문서 10.3절). 아직 저장하지 않는다.
