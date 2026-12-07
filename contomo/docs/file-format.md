# 프로젝트 파일 형식

ConTomo 프로젝트 파일(`.contomo`)의 형식 버전 5를 정한다. 구현은 `crates/contomo-io/src/project.rs`와 `npy.rs`다. 형식을 바꾸면 이 문서를 같은 변경에서 고친다(PRD 7.4절).

지금 형식은 5단계까지 쓰는 것만 담는다. 설계 문서 5.2절의 볼륨 캐시와 썸네일은 넣지 않았다(11절).

| 버전 | 바뀐 것 |
| --- | --- |
| 1 | 처음 형식(1단계) |
| 2 | 교정에 구한 자리(`placement`)와 시각(`recorded_at_unix_s`)을 더했다. 교정 방법에 `surface_wave`를 더했다(2단계, CAL-03과 CAL-04) |
| 3 | 격자 스캔(`maps/NNNN/map.json`)과 `manifest.json`의 `maps`를 더했다(4단계, UI-08) |
| 4 | 주석(`annotations.json`)을 더했다(5단계, UI-09) |
| 5 | 교정 방법에 `one_thickness`를 더했다(5단계, CAL-05) |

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
maps/0001/map.json       격자 스캔 하나의 격자와 칸별 스캔 번호
annotations.json         주석 전체. 주석이 없으면 이 항목도 없다
```

번호는 1부터 네 자리로 매긴다. 읽을 때는 번호를 추측하지 않고 `manifest.json`에 적힌 경로를 따른다.

## 3. manifest.json

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `format` | 문자열 | 항상 `"contomo-project"` |
| `format_version` | 정수 | 이 문서의 형식은 `5` |
| `created_with` | 문자열 | 파일을 쓴 프로그램과 버전. 참고용이며 읽을 때 쓰지 않는다 |
| `project.name` | 문자열 | 프로젝트 이름 |
| `project.structure` | 문자열 | 구조물 |
| `project.inspector` | 문자열 | 검사자 |
| `project.note` | 문자열 | 비고 |
| `calibrations` | 문자열 배열 | 교정 파일의 경로. 순서가 교정 번호다 |
| `scans` | 문자열 배열 | 스캔 폴더의 경로. 순서가 스캔 순서다 |
| `maps` | 문자열 배열 | 맵 폴더의 경로. 버전 3부터. 없으면 맵이 없는 것이다 |

## 4. calibration/NNNN.json

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `velocity_m_per_s` | 실수 | 음속. 1,000–4,000 |
| `zero_time_s` | 실수 | 영점 시간. 크기 1 ms 이하 |
| `method.kind` | 문자열 | `"manual"`, `"two_thickness"`, `"surface_wave"`, `"one_thickness"` |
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

`method.kind`가 `"one_thickness"`(한 두께 교정, 버전 5부터)면 아래 필드가 더 있다. 영점 시간은 구한 값이 아니라 교정할 때 주어진 값이다.

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `method.reference` | 객체 | 기준 한 곳. `thickness_m`(기준 두께)과 `echo_time_s`(저면 에코 시각, 표본 0번 기준) |
| `method.half_spacing_m` | 실수 | 계산에 쓴 탐촉자 간격의 절반 |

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

## 7. maps/NNNN/map.json

격자 스캔 하나다(버전 3부터). 측정면에 격자를 정하고 칸마다 한 번씩 잰 것이며, 칸은 스캔을 번호로 가리킨다. 합성 볼륨은 저장하지 않는다. 열 때 칸의 스캔에서 다시 만든다.

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `name` | 문자열 | 맵의 이름 |
| `origin_m` | 길이 2의 배열 | 칸 (0, 0) 가운데의 `[x, y]` |
| `step_m` | 길이 2의 배열 | 칸 간격 `[x, y]`. 0보다 크다 |
| `cols`, `rows` | 정수 | X와 Y 방향의 칸 수. 각각 1–200 |
| `cells` | 길이 `cols` × `rows`의 배열 | 칸마다의 스캔 번호. `scans/0001`이 1이고, 재지 않은 칸은 null이다. 순서는 행 우선(`[행][열]`)이다 |

- 칸 (열, 행)의 가운데는 `origin_m + step_m × (열, 행)`이다.
- 칸이 가리키는 스캔에는 `placement`가 있어야 한다. 합성할 때는 격자에서 계산한 자리가 아니라 스캔의 `placement`를 쓴다.
- 칸을 지우고 다시 재면 앞의 스캔은 파일에 남고 칸만 새 스캔을 가리킨다.

## 8. annotations.json

판독한 결과(주석)다(버전 4부터). `{ "annotations": [ … ] }` 꼴이고 배열의 순서가 주석 번호다. 주석이 하나도 없으면 항목을 쓰지 않으며, 항목이 없는 파일은 주석이 없는 것으로 읽는다.

| 필드 | 형 | 내용 |
| --- | --- | --- |
| `kind` | 문자열 | `"rebar"`, `"duct"`, `"void"`, `"delamination"`, `"back_wall"`, `"other"` |
| `note` | 문자열 | 메모 |
| `target` | 객체 | 주석이 붙은 데이터. `{"scan": n}`은 `scans/n`(1부터)을 재구성한 볼륨, `{"map": n}`은 `maps/n`의 합성 볼륨이다 |
| `placed_with.velocity_m_per_s` | 실수 | 표식을 찍을 때 쓰던 음속 |
| `placed_with.zero_time_s` | 실수 | 표식을 찍을 때 쓰던 영점 시간 |
| `shape` | 객체 | 표식의 모양. `type`으로 가린다 |

`shape`의 꼴이다. 좌표는 `[x, y, z]`이고 단위는 m다. 스캔에 붙은 주석은 탐촉자 기준 좌표, 맵에 붙은 주석은 시편 기준 좌표다.

| `type` | 나머지 필드 |
| --- | --- |
| `"point"` | `at_m` |
| `"distance"` | `from_m`, `to_m` |
| `"box"` | `min_m`, `max_m`. 읽을 때 두 꼭짓점을 축마다 작은 쪽과 큰 쪽으로 다시 맞춘다 |
| `"curve"` | `points_m`. 점이 둘 이상이어야 한다 |

- 깊이(z)는 `placed_with`의 교정으로 구한 값이다. 교정이 바뀌면 프로그램이 같은 도달 시각의 깊이로 옮겨 보인다. 파일의 값은 바꾸지 않는다.
- `placed_with`에는 교정의 방법을 적지 않는다. 다시 읽으면 수동 교정으로 읽힌다.
- 없는 스캔이나 맵을 가리키는 주석, 범위 밖의 음속, 유한하지 않은 좌표는 읽지 않고 오류로 알린다.

## 9. 읽고 쓰는 규칙

- **버전**: `format_version`이 프로그램이 아는 값보다 크면 열지 않고 사용자에게 알린다. 작으면 최신 구조로 바꿔 연다. 버전 1의 교정에는 자리와 시각이 없으므로 둘을 null로 읽는다. 버전 1과 2에는 맵이, 버전 1–3에는 주석이, 버전 1–4에는 한 두께 교정이 없다.
- **검사**: 연 뒤에 값의 범위(음속, 영점 시간), 배열 모양, 스캔이 가리키는 교정의 존재, 쌍 수의 일치, 맵의 칸이 가리키는 스캔의 존재와 그 스캔의 자리를 확인한다. 하나라도 어긋나면 어느 항목이 왜 틀렸는지 담은 오류를 낸다.
- **쓰기**: 같은 폴더에 `<이름>.partial`로 다 쓰고 디스크에 내린 뒤 이름을 바꾼다. 쓰는 도중에 멈춰도 원래 파일은 그대로 남는다.
- **실수**: JSON의 실수는 쓴 값 그대로 다시 읽힌다(serde\_json의 `float_roundtrip`).

## 10. 작업 폴더

측정 중에 저장하는 스캔은 ZIP으로 묶지 않고 폴더에 풀어 쓴다(DAT-03). 구현은 `crates/contomo-io/src/project/workdir.rs`다.

```text
<작업 폴더>/
├─ manifest.json            형식 버전과 프로젝트 정보. 목록 둘은 비워 둔다
├─ lock                     화면 프로그램이 쓰는 동안 잠가 두는 빈 파일. 명령줄 도구는 만들지 않는다
├─ calibration/0001.json    4절과 같다
├─ scans/0001/
│  ├─ raw.npy               6절과 같다
│  └─ meta.json             5절과 같다
└─ maps/0001/map.json       7절과 같다. 칸을 재거나 지울 때마다 다시 쓴다
```

- 항목의 내용은 프로젝트 파일 안의 것과 같다. `manifest.json`의 `calibrations`와 `scans`는 적지 않고, 읽을 때 번호 순서대로 있는 것을 읽는다.
- 스캔 하나는 `raw.npy`, `meta.json`의 순서로 쓰고 그 뒤에 둘을 디스크에 내린다. 파일은 `<이름>.partial`로 쓴 뒤 이름을 바꾸므로 제 이름의 파일은 언제나 온전하다.
- `meta.json`이 있고 `raw.npy`의 모양이 그것과 맞으면 다 쓴 스캔이다. 아니면 쓰다 만 것으로 보고 버린다.
- 맵의 칸은 작업 폴더의 스캔 번호를 가리킨다. 복구할 때 버린 스캔이 있으면 뒤 스캔의 번호가 당겨지므로 칸의 번호를 맞추고, 버린 스캔을 가리키던 칸은 비운다.
- 프로젝트로 저장하면 폴더의 내용을 ZIP으로 묶고 폴더를 지운다. 이때 설정 화면에서 적은 프로젝트 정보를 `manifest.json`에 쓴다.
- 주석(8절)은 작업 폴더에 쓰지 않는다. 주석은 연 프로젝트에 붙인다.
- 프로그램이 비정상으로 끝나면 폴더가 남는다. 다음에 시작할 때 잠기지 않은 폴더를 찾아 `<작업 폴더들을 두는 곳>/recovered/<폴더 이름>.contomo`로 묶고 폴더를 지운다. 잠긴 폴더는 다른 프로그램이 쓰는 중이므로 건드리지 않는다.
- 작업 폴더들을 두는 곳은 환경 변수 `CONTOMO_WORK_DIR`, 없으면 Windows의 `%LOCALAPPDATA%\ConTomo\work`, Linux의 `$XDG_STATE_HOME/contomo/work`(없으면 `~/.local/state/contomo/work`)다.

## 11. 정하지 않은 것

- 4 GB를 넘는 파일(ZIP64). 지금 구현은 다루지 않는다. 20 × 10칸의 32소자 맵은 원시 파형이 약 0.4 GB여서 아직 걸리지 않는다.
- 합성 볼륨의 캐시(`maps/NNNN/volume.npy`, 설계 문서 5.2절). 넣지 않았다. 맵을 다시 열면 칸마다 전처리와 재구성을 다시 한다. 칸 하나에 약 55 ms가 들어 20 × 10칸이면 11초쯤이다(칸마다 잰 시간에서 계산한 값).
- 수집 조건(동작 주파수, 평균 횟수 등)의 저장. 아직 `meta.json`에 넣지 않았다. 프레임에 적용한 이득만 들어간다.
- 포화한 프레임의 표시(설계 문서 10.3절). 아직 저장하지 않는다.
