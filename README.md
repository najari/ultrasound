# ultrasound

초음파를 이용한 콘크리트 벽체 비파괴 측정 조사 자료와 측정 소프트웨어 설계.

## 문서

- [초음파를 이용한 콘크리트 벽체 비파괴 측정 — 원리·두께 측정·HW/SW 설계 조사](docs/ultrasonic-concrete-ndt.md)
  - 초음파 비파괴 측정 원리와 측정 방법
  - 한쪽 면에서의 두께 측정(펄스-에코, 충격-반향)
  - 하드웨어 설계와 소프트웨어 설계
  - 교정·검증, 관련 표준, 상용 장비, 오픈소스 현황
- [콘크리트 초음파 토모그래피 소프트웨어 설계 — Rust + egui](docs/contomo-software-design.md)
  - 기준 제품(ACS MIRA 3D) 소프트웨어의 기능 분석
  - 아키텍처, 장치 계층과 통신 프로토콜, 데이터 모델과 파일 형식
  - 신호처리·영상화 엔진, UI 설계, 3D 시각화
  - 성능 목표, 시험 계획, 개발 단계와 위험 요소
- [ConTomo 개발 지시서(PRD)](docs/contomo-prd.md)
  - 목표와 성공 지표, 범위와 출시 구분
  - 기능 요구사항 42건과 수용 기준, 비기능 요구사항
  - 개발 규칙, 단계별 작업 지시, 인수 시험, 미결 사항

## 소프트웨어 개발

[contomo/](contomo/)에서 ConTomo를 개발한다. 5단계(분석과 마무리)까지 만들었다. 저장한 줄 스캔 데이터에서 두께를 구하고, 시뮬레이터나 TCP·직렬로 연결한 장치의 어레이 데이터를 GPU로 재구성해 단면 영상과 3D 뷰로 본다. 격자 스캔으로 합성 볼륨과 두께 지도를 만들고, 판독한 결과를 주석으로 남겨 한글 PDF 보고서로 낸다. 실제 장치는 아직 연결해 보지 않았고 설치 파일 대신 휴대용 ZIP 묶음이 있다. 단계별 결과는 [0단계 기록](contomo/docs/spike.md), [1단계 기록](contomo/docs/phase1.md), [2단계 기록](contomo/docs/phase2.md), [3단계 기록](contomo/docs/phase3.md), [4단계 기록](contomo/docs/phase4.md), [5단계 기록](contomo/docs/phase5.md)에, 쓰는 법은 [사용 설명서](contomo/docs/manual.md)에 있다.

## 두께 산출 알고리즘 검증

조사 문서 5.5절의 펄스-에코 두께 산출 알고리즘을 BAM 공개 데이터셋(계단형 콘크리트 시편 Pk266, [doi:10.7910/DVN/NUU0WZ](https://doi.org/10.7910/DVN/NUU0WZ), CC0 1.0)으로 검증한 스크립트다. Python 3과 NumPy, SciPy가 필요하다.

```
python -I validation/fetch_bam_pk266.py data/bam-pk266
python -I -X utf8 validation/validate_bam_pk266.py data/bam-pk266 validation/results
```

- `validation/fetch_bam_pk266.py`: 횡파 측정 30줄(약 158 MB)을 `data/`에 내려받는다. `data/`는 저장소에 넣지 않는다.
- `validation/validate_bam_pk266.py`: 한 줄에서 교정하고 나머지 줄에서 기준 두께와 비교한다.
- `validation/results/pk266_profile.csv`: 위치별 추정 두께(두 점 교정, 기본 조건).
