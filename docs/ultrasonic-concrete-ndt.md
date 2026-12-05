# 초음파를 이용한 콘크리트 벽체 비파괴 측정 — 원리·두께 측정·HW/SW 설계 조사

작성일: 2026-12-05

한쪽 면만 접근할 수 있는 콘크리트 벽체의 두께는 50 kHz 횡파 펄스-에코법으로 잴 수 있고, 코어 대비 약 5 mm의 정확도가 보고되어 있다. 장비는 ±50–±200 V 펄서, 0–80 dB 수신 증폭, 14–16 bit·1–2 MS/s ADC로 구성하며, 소프트웨어는 음속 교정 후 저면 에코의 왕복 시간을 두께로 환산한다.

참고로 지정된 네이버 블로그 글(blog.naver.com/koseco2000/223833847594)은 접속이 차단되어 내용을 확인하지 못했다. 이 문서는 시험 표준, 제조사 자료, 부품 데이터시트, 공개 논문만을 근거로 한다.

## 1. 초음파 비파괴 측정 원리

콘크리트 초음파 시험은 탄성파가 재료를 지나는 시간과 경계면에서 되돌아오는 반사파를 재서 품질, 결함, 두께를 추정한다. 측정량은 두 가지다. 전파시간(time of flight, TOF)과 수신 파형의 진폭·주파수다.

### 1.1 탄성파의 종류

| 파 종류 | 입자 운동 | 건전한 콘크리트에서의 속도(통상 범위) | 주 용도 |
| --- | --- | --- | --- |
| P파(종파, 압축파) | 진행 방향과 평행 | 3,500–4,500 m/s | 초음파 속도법(UPV), 충격-반향법 |
| S파(횡파, 전단파) | 진행 방향과 수직 | P파의 약 0.61배 (2,100–2,700 m/s) | 펄스-에코 두께 측정, 어레이 영상화 |
| 레일리파(표면파) | 표면 근처 타원 운동 | S파의 약 0.92배 | 표면 균열, 표층 품질 평가 |

속도 비는 포아송비 0.2일 때의 값이다([Carino 2001, NIST](https://tsapps.nist.gov/publication/get_pdf.cfm?pub_id=860355)). 품질이 낮은 콘크리트까지 포함하면 P파 속도는 3,000 m/s까지 내려간다([NBSIR 86-3452](https://nvlpubs.nist.gov/nistpubs/Legacy/IR/nbsir86-3452.pdf)).

### 1.2 속도와 재료 물성

탄성파 속도는 동탄성계수 E\_d, 밀도 ρ, 포아송비 ν로 정해진다. 속도가 높을수록 조직이 치밀하고 강성이 크다. 공극, 균열, 재료 분리가 있으면 속도가 떨어진다.

```math
V_p = \sqrt{\frac{E_d\,(1-\nu)}{\rho\,(1+\nu)(1-2\nu)}}, \qquad V_s = \sqrt{\frac{E_d}{2\rho\,(1+\nu)}}
```

### 1.3 음향 임피던스와 반사

두께 측정은 벽 반대면에서 돌아오는 반사파를 이용한다. 반사의 세기는 두 매질의 음향 임피던스 Z = ρV 차이가 결정한다.

```math
R = \frac{Z_2 - Z_1}{Z_2 + Z_1}
```

| 반대면 매질 | 음향 임피던스 (10⁶ kg/m²·s) | 반사계수 R (계산값) | 의미 |
| --- | --- | --- | --- |
| 공기 | 0.0004 | 약 −1.00 | 거의 전반사. 저면 에코가 가장 뚜렷하다 |
| 흙 | 0.28–4.3 | −0.94 \~ −0.37 | 흙이 단단할수록 에코가 약해진다 |
| 물 | 1.48 | 약 −0.73 | 반사는 충분하나 진폭이 줄어든다 |
| 강재 | 46.6 | 약 +0.66 | 부호가 반대다. 철근과 공극을 위상으로 구분하는 근거다 |

반사계수는 콘크리트 임피던스를 9.4×10⁶ kg/m²·s(밀도 2,350 kg/m³, P파 속도 4,000 m/s)로 두고 계산했다. 매질별 임피던스는 [NBSIR 86-3452](https://nvlpubs.nist.gov/nistpubs/Legacy/IR/nbsir86-3452.pdf)의 값이며, 콘크리트의 범위는 6.9–10.4×10⁶ kg/m²·s다.

### 1.4 주파수 선택과 감쇠

콘크리트 시험은 통상 20–150 kHz의 저주파를 쓴다(EN 12504-4). 금속 탐상에서 쓰는 MHz 대역은 골재와 기공에서 산란되어 수 cm도 통과하지 못한다. 파장이 골재보다 짧아지면 모르타르와 골재의 임피던스 차이로 산란이 일어난다.

- 파장 λ = V / f 이다. 50 kHz에서 P파 파장은 약 80 mm, S파 파장은 약 50 mm다.
- 파장이 굵은골재 최대치수(20–25 mm)보다 충분히 커야 산란 감쇠가 줄어든다.
- 주파수를 낮추면 투과 깊이는 늘지만 분해능은 나빠진다. 분해 가능한 최소 크기는 대략 파장의 절반이다.
- 같은 주파수에서 S파는 P파보다 파장이 짧아 분해능이 좋다. 한쪽 면 펄스-에코 장비가 S파를 쓰는 이유다.

## 2. 측정 방법

초음파 속도법(UPV)은 두 탐촉자 사이의 경로 길이 L과 전파시간 T로 속도 V = L/T를 구한다. 이 속도로 균질성과 품질을 평가하고, 표면 측정으로 균열 깊이를 추정한다.

### 2.1 탐촉자 배치

| 배치 | 탐촉자 위치 | 특징 |
| --- | --- | --- |
| 직접법 | 마주 보는 두 면 | 감도가 가장 높아 우선 사용한다 |
| 반직접법 | 인접한 두 면 | 감도가 중간이다 |
| 간접법(표면법) | 같은 면 | 감도가 가장 낮다. 수신 진폭이 직접법의 2–3 % 수준이고 속도는 5–20 % 낮게 나온다 |

감도 수치는 BS 1881-203:1986에 따른 값이다. 한쪽 면만 접근할 수 있는 벽체에서는 간접법을 쓴다.

간접법에서는 송신 탐촉자를 고정하고 수신 탐촉자를 일정 간격으로 옮기며 잰다. 거리–시간 직선의 기울기가 평균 속도다. 직선이 꺾이면 표면 균열이나 품질이 낮은 표층이 있다는 뜻이다([EN 12504-4](https://knowledge.bsigroup.com/products/testing-concrete-in-structures-determination-of-ultrasonic-pulse-velocity?version=tracked) 부속서 A).

### 2.2 표준의 요구 조건

| 항목 | [ASTM C597](https://store.astm.org/c0597-22.html) | EN 12504-4 |
| --- | --- | --- |
| 대상 | 콘크리트를 지나는 종파 펄스의 속도 | 경화 콘크리트의 종파 펄스 속도 |
| 탐촉자 주파수 | 20–100 kHz | 통상 20–150 kHz, 대부분 40–60 kHz |
| 경로 길이 | 약 50 mm–15 m | 짧은 경로 50 mm부터, 긴 경로 15 m까지 |
| 최소 경로·치수 | 최소 치수가 파장보다 커야 한다 | 골재 20 mm 이하 100 mm, 20–40 mm 150 mm |
| 시간 측정 | 분해능 1 µs 이상 | ±0.1 µs, 정확도 2 % |
| 결과 표기 | 10 m/s 단위 | 0.01 km/s 단위 |
| 정밀도 | 건전한 콘크리트에서 반복성 2 % 이내 | 정밀도 데이터 없음 |

ASTM 수치는 C597-02 판, EN 수치는 2004 판 본문 기준이다. 현행판은 C597-22와 EN 12504-4:2021이며, 2021 판은 횡파 장비 사용을 선택 사항으로 추가했다.

국내 표준은 두 가지다. [KS F 2418](https://www.standard.go.kr/KSCI/standardIntro/getStandardSearchView.do?ksNo=KSF2418)은 콘크리트 중의 초음파 전달 속도 시험방법이다. [KS F 2731](https://www.standard.go.kr/KSCI/standardIntro/getStandardSearchView.do?ksNo=KSF2731)은 압축강도 추정을 위한 초음파 펄스 속도 시험방법이다.

### 2.3 속도에 따른 품질 등급

| 종파 속도 (km/s) | 콘크리트 품질 |
| --- | --- |
| 4.5 초과 | 우수 |
| 3.5–4.5 | 양호 |
| 3.0–3.5 | 보통 |
| 3.0 미만 | 의심 |

등급은 [IS 13311 (Part 1):1992](https://archive.org/stream/gov.in.is.13311.1.1992/is.13311.1.1992_djvu.txt) 표 2의 값이다. 속도와 압축강도의 관계는 배합마다 달라, 강도 추정에는 코어 강도로 만든 교정식이 필요하다.

### 2.4 균열 깊이 추정

표면 균열은 파가 균열 끝을 돌아가며 늘어난 전파시간으로 깊이를 구한다. 균열이 표면에 수직이고 공기로 차 있다고 가정한다.

Tc–To법은 균열을 가운데 두고 간격 L로 잰 시간 Tc와 건전부에서 같은 간격으로 잰 시간 To를 쓴다([KSNT 논문](https://koreascience.kr/article/JAKO200217061964137.pdf)).

```math
D = \frac{L}{2}\sqrt{\left(\frac{T_c}{T_o}\right)^2 - 1}
```

BS 1881-203 방식은 균열 양쪽으로 150 mm와 300 mm 떨어진 두 배치에서 잰 시간 t₁, t₂를 쓴다. 결과 c의 단위는 mm다.

```math
c = 150\sqrt{\frac{4t_1^2 - t_2^2}{t_2^2 - t_1^2}}
```

### 2.5 영향 인자

| 인자 | 영향 | 대응 |
| --- | --- | --- |
| 철근 | 강재 속도는 콘크리트의 1.2–1.9배다. 경로와 평행한 철근은 속도를 높게 만든다 | 철근 탐사 후 평행한 철근을 피한다. 54 kHz에서 지름 20 mm 미만의 직교 철근은 무시할 수 있다 |
| 함수 상태 | 포화 콘크리트는 건조 상태보다 최대 5 % 높게 나온다 | 함수 상태를 기록한다 |
| 온도 | 10–30 °C에서는 보정이 필요 없다 | 범위 밖에서는 보정한다. 기건 콘크리트 60 °C에서 +5 % |
| 부재 치수 | 측면 치수가 파장보다 작으면 속도가 낮게 나온다 | 54 kHz, 4.0 km/s에서 최소 74 mm |
| 균열 | 심하게 균열된 콘크리트에서는 측정 간 차이가 20 %까지 난다 | 반복 측정하고 경로를 바꿔 확인한다 |

철근 속도비는 IS 13311, 함수 상태와 균열은 ASTM C597, 온도와 치수는 EN 12504-4, 온도 보정값과 직교 철근 기준은 BS 1881-203의 값이다.

## 3. 두께 측정 방법

한쪽 면만 접근할 수 있는 벽체의 두께는 초음파 펄스-에코법과 충격-반향법(Impact-Echo) 두 가지로 잰다. 둘 다 반대면에서 돌아오는 반사를 이용하며, 음속을 먼저 알아야 두께가 나온다.

![펄스-에코 두께 측정의 기하: 송신, 반대면 반사, 수신](images/pulse-echo-geometry.svg)

송신 탐촉자가 낸 횡파는 반대면에서 반사되어 수신 탐촉자로 돌아온다. 왕복 시간 t와 횡파 속도 Cs, 탐촉자 간격 2a를 알면 두께 d가 정해진다.

### 3.1 초음파 펄스-에코법

저주파 횡파 탐촉자를 측정면에 대고 반대면 에코의 왕복 시간을 잰다. 건식 점접촉(DPC) 탐촉자를 쓰면 접촉 매질(커플런트) 없이 거친 면에서도 측정된다.

1. 철근 탐사기로 철근 위치를 표시하고 측정 격자를 정한다.
2. 횡파 속도를 교정한다. 어레이 장비는 탐촉자 쌍의 간격과 표면 직접파 도달 시간의 직선 기울기로 속도를 자동으로 구한다([Salles 외 2017](https://www.scielo.br/j/riem/a/vC5r7VvDzYVWbJfqNDh36Cz/?lang=en)). 탐촉자가 한 쌍인 장비는 두께를 아는 위치에서 역산한다.
3. 격자점마다 탐촉자 방향을 일정하게 유지하며 측정한다.
4. 저면 에코를 확인하고 두께를 계산한다.
5. 일부 지점은 코어나 개구부의 실측 두께와 대조한다.

보고된 정확도는 5 mm 안팎이다. 벨기에 도로연구소(BRRC)의 코어 27개 비교에서 평균 절대차는 4.3 mm, 최대 9.3 mm, 평균 편차는 1.85 %였다([Lybaert](https://ectri.org/static/YRS15/Documents/Papers&presentations/Session%202B%20Transport%20Civil%20&%20Road%20Engineering/Papers/Ultrasonic_tomography,_a_non-destructive_measuring_technique_for_analysis_of_concrete_roads_LYBAERT.pdf)). 제조사가 밝힌 [A1040 MIRA](https://acs-international.com/product/a1040-mira/)의 최대 오차는 ±0.1 파장이다. 50 kHz, 2,500 m/s에서 약 ±5 mm에 해당한다(계산값).

한계는 세 가지다.

- 상용 어레이의 투과 깊이는 통상 최대 1 m 정도이고, 1 cm 미만의 분해능은 기대할 수 없다([BAM 2019](https://plus.empa.ch/smar-conferences-data/SMAR_2019_Proceedings/Inhalt/tu.2.d.1.pdf)).
- 송신 펄스 직후에는 불감대가 있어 얇은 부재와 표면 근처는 측정되지 않는다([TUM](https://collab.dvb.bayern/spaces/TUMzfp/pages/70096874/Ultrasonic+Pulse-Echo+Method)).
- 반대면이 흙이나 물에 닿으면 저면 에코가 약해진다(1.3절).

### 3.2 충격-반향법 (Impact-Echo)

강구로 표면을 타격하면 P파가 두 면 사이를 여러 번 왕복하며 공진한다. 표면 변위의 주파수 스펙트럼에서 두께 주파수 f를 읽어 두께 T를 구한다([Carino 2001, NIST](https://tsapps.nist.gov/publication/get_pdf.cfm?pub_id=860355)).

```math
T = \frac{0.96\,C_p}{2f}
```

[ASTM C1383](https://store.astm.org/c1383-23.html)은 두 단계로 진행한다.

1. 절차 A: 약 300 mm 떨어진 두 센서 사이의 P파 도달 시간 차로 속도 Cp를 구한다. 타격점은 첫 센서에서 약 150 mm 떨어진 곳이다.
2. 절차 B: 센서에서 두께의 0.4배 이내를 타격하고 스펙트럼에서 두께 주파수를 읽는다.

P파 속도 4,000 m/s, 두께 300 mm인 벽의 두께 주파수는 6.4 kHz다(계산값). 적용 대상은 측면 치수가 두께의 6배 이상인 판 형상이며, 반대면과의 임피던스 차가 충분해야 한다.

정확도는 조건에 따라 차이가 크다. 제한된 코어 비교에서는 3 % 이내였다(Carino 2001). 미국 FHWA의 포장 현장 21개 지점 비교에서는 평균 11.1 mm 얇게 나왔고 표준편차는 12.6 mm였다([FHWA LTPP](https://www.fhwa.dot.gov/PAVEMENT/concrete/mcl0207.cfm)).

### 3.3 두 방법 비교

| 항목 | 초음파 펄스-에코 (횡파 어레이) | 충격-반향 |
| --- | --- | --- |
| 이용하는 파 | 횡파 펄스, 공칭 50 kHz | P파 공진, 두께 300 mm에서 약 6 kHz |
| 측정량 | 저면 에코의 왕복 시간 | 두께 공진 주파수 |
| 음속 구하는 법 | 표면 직접파의 간격–시간 기울기 | 표면 P파 속도 측정(절차 A) |
| 시험 표준 | 전용 ASTM 시험법은 확인되지 않음. DGZfP B 04, ACI 228.2R-13이 다룬다 | ASTM C1383 |
| 보고된 정확도 | 코어 대비 약 4–5 mm | 3 % 이내(제한된 비교), 현장 평균 11.1 mm 차이 사례 |
| 장점 | 단면 영상으로 철근과 공극을 함께 본다 | 장비가 단순하다 |
| 약점 | 장비가 복잡하고 투과 깊이가 약 1 m다 | 판 형상 조건이 필요하고 한 점씩 잰다 |

## 4. 하드웨어 설계

장비는 송신부, 수신부, 제어부, 전원부의 네 블록으로 나뉜다. 송신부는 고전압 펄스로 압전 소자를 구동하고, 수신부는 미약한 반사 신호를 증폭해 디지털로 바꾼다.

![하드웨어 블록도: 송신 4단, 수신 4단, 제어부, 전원부](images/hardware-block-diagram.svg)

제어부가 낸 트리거는 왼쪽 송신 경로를 따라 벽체로 들어가고, 반사파는 오른쪽 수신 경로를 거슬러 제어부로 돌아온다. 전원부는 펄서에 고전압을, 수신단에 저잡음 전원을 따로 공급한다.

### 4.1 시제품 권장 구성

탐촉자 한 쌍으로 두께와 음속을 재는 시제품은 아래 구성으로 충분하다. 값은 4.2–4.5절의 상용 장비와 공개 설계 사례에서 정한 설계 목표다.

| 블록 | 권장 사양 |
| --- | --- |
| 트랜스듀서 | 건식 점접촉(DPC) 횡파, 공칭 50 kHz, 송신·수신 각 1개 |
| 펄서 | 양극성 구형파 ±50–±200 V, 반주기 수 0.5–2 설정 |
| 수신 증폭 | 저잡음 초단 + 가변이득, 총 이득 0–80 dB |
| 필터 | 대역통과 약 10–150 kHz |
| ADC | 14–16 bit, 1–2 MS/s |
| 제어부 | MCU 타이머 트리거와 DMA 수집. 어레이로 확장하면 FPGA |

### 4.2 트랜스듀서

| 종류 | 예 | 사양 | 용도 |
| --- | --- | --- | --- |
| 압전 P파, 접촉 매질 사용 | [Controls 58-E4810](https://controls-group.com/product/ultrasonic-pulse-velocity-tester/) | 54 kHz, 지름 30 mm, 높이 50 mm | 초음파 속도법 |
| 지수형 P파 | [Proceq 54 kHz 지수형](https://www.globalgilson.com/proceq-pundit-upv-transducers) | 파장 68.5 mm, 접촉 매질 불필요 | 거친 면의 속도 측정 |
| DPC 횡파 | [ACS S1802](https://acs-international.com/instruments/transducers/low-frequency-50-to-300-khz/dry-point-contact-transducers/single/s1802/) | 공칭 50 kHz, 대역 10–100 kHz, 700 pF, 최대 400 Vpp | 펄스-에코 두께 측정 |
| DPC 종파 | [ACS S1803](https://acs-international.com/instruments/transducers/low-frequency-50-to-300-khz/dry-point-contact-transducers/single/s1803/) | 100 kHz, 대역 10–160 kHz, 950 pF, 최대 400 Vpp | 표면 P파 속도 측정 |

DPC 탐촉자는 스프링으로 눌리는 세라믹 팁이 콘크리트에 점으로 닿는다. 접촉 액체 없이 측정되므로 벽면 격자 측정이 빠르다.

### 4.3 송신부

상용 장비의 펄스 전압은 100–500 V 범위다.

| 장비 | 펄스 전압 | 수신 이득 | 대역 |
| --- | --- | --- | --- |
| [Pundit Lab](https://cdn.shopify.com/s/files/1/0037/6635/3966/files/54267_Proceq_Pundit_Lab_Ultrasonic_4c60ae4e-ca9a-46b4-9536-387f9b039f07.pdf) | 125, 250, 350, 500 V | 1, 10, 100배 | 20–500 kHz |
| [Pundit PL-200 / PL-200PE](https://www.humboldtmfg.com/pundit-ultrasonic-pulse-velocity-echo.html) | 속도법 100–450 Vpp, 에코법 100–400 Vpp | 0–80 dB | 20–500 kHz |
| [Pundit 250 Array](https://files.constantcontact.com/ee6e157b001/6d65feb9-c888-44b5-9744-547e95473d4b.pdf) | ±150 V | 0–80 dB | 15–100 kHz |
| [Pundit PD8050](https://www.humboldtmfg.com/pundit-ultrasonic-pulse-echo-pd8050.html) | ±50–±150 V | 0–80 dB | 20–80 kHz |

펄스는 탐촉자 중심 주파수에 맞춘 구형파다. 50 kHz에서 반주기는 10 µs다. 반주기 수를 늘리면 에너지는 커지지만 펄스가 길어져 깊이 분해능이 떨어진다.

S1802의 700 pF 부하를 1 µs 안에 200 V 올리는 데 필요한 전류는 0.14 A다(계산값). 2 A급 펄서면 여유가 충분하다.

| 후보 | 출력 | 비고 |
| --- | --- | --- |
| 디스크리트 풀브리지 (IR2110 + IRFBC20) | 80–160 Vpp에서 시험됨 | [Zhao 외 2021](https://pmc.ncbi.nlm.nih.gov/articles/PMC8512786)의 50 kHz 콘크리트용 FPGA 설계. 전압을 올리기 쉽다 |
| [HV7360 / HV7361](https://ww1.microchip.com/downloads/en/DeviceDoc/20005570C.pdf) | ±100 V, ±2.5 A | HV7361은 T/R 스위치 내장 |
| [MD1213 + TC6320](https://ww1.microchip.com/downloads/en/DeviceDoc/md1213db1.pdf) | ±100 V, ±2 A | 게이트 드라이버와 MOSFET 쌍 |
| [STHV748](https://www.farnell.com/datasheets/2581724.pdf) | ±90 V, ±2 A, 4채널 | T/R 스위치 내장 |
| [MAX14808](https://www.farnell.com/datasheets/2001842.pdf) | ±105 V, 2 A, 8채널 | T/R 스위치 8개 내장 |
| [TX7316](https://www.ti.com/lit/gpn/tx7316) | ±100 V, 2.4 A, 16채널 | 어레이용 |

펄서 IC는 MHz 대역 의료 초음파용으로 만들어졌다. HV7360처럼 게이트를 AC 결합으로 구동하는 부품이 10 µs 길이의 펄스를 유지하는지는 데이터시트로 확인해야 한다. BAM의 [W-Box](https://opus4.kobv.de/opus4-bam/files/54675/inventions-06-00036-v2.pdf)는 20–100 kHz에서 최대 300 Vpp 구형파를 쓴다.

### 4.4 수신부

수신부는 보호, 초단 증폭, 필터, 가변이득의 순서다. 상용 장비의 이득 범위 0–80 dB가 설계 목표다.

- 보호: 송신과 수신 탐촉자가 분리되어도 표면을 타고 오는 큰 직접파가 들어온다. [MD0100](https://cdn.components.ru/media/PDF/1095896.pdf)은 전원 없이 ±100 V를 막는 2단자 T/R 스위치이며 저항은 15 Ω이다. 8채널은 [TX810](https://www.ti.com/lit/gpn/tx810)이 있다.
- 필터: W-Box는 150 kHz 저역통과를 쓴다. 저역 쪽은 구조 진동과 전원 잡음을 막도록 10 kHz 근처에서 자른다.
- 시간이득보정: 깊은 에코일수록 약하므로 수신 중에 이득을 올린다. MIRA 3D는 아날로그 TGC를 dB/µs 단위로 설정한다.

| 후보 | 입력 잡음 | 이득 | 비고 |
| --- | --- | --- | --- |
| [AD8331 / AD8332 / AD8334](https://www.farnell.com/datasheets/9598.pdf) | 0.74 nV/√Hz | −4.5–+43.5 dB 또는 +7.5–+55.5 dB | LNA와 VGA 일체, 가변 범위 48 dB |
| [AD8335](https://www.farnell.com/datasheets/65946.pdf) | 1.3 nV/√Hz | −10–+38 dB 또는 −2–+46 dB | 4채널 |
| [VCA2615](https://www.ti.com/lit/gpn/vca2615) | 0.7 nV/√Hz | 가변 범위 52 dB | 2채널 |
| [VCA810](https://www.ti.com/lit/gpn/vca810) | 2.4 nV/√Hz | ±40 dB | 단일 VGA |
| [INA849](https://www.ti.com/lit/gpn/ina849) | 1 nV/√Hz | 이득 100에서 대역 8 MHz | 초단 계측 증폭기 |
| [AFE5803](https://www.ti.com/lit/gpn/afe5803) | 0.63–0.9 nV/√Hz | LNA, VCAT, PGA 일체 | 8채널, 14 bit 65 MS/s ADC 내장. 50 kHz 적합성은 확인 필요 |

공개 설계의 수신부는 단순하다. Zhao 외는 OPA657(46 dB), LT1568 저역통과, 12 bit ADC를 1 MS/s로 썼다. W-Box는 이득 1–150배와 14 bit ADC를 1 MS/s로 썼다.

### 4.5 ADC와 시간 측정

저주파 콘크리트 장비는 1–2 MS/s로 파형 전체를 기록한다.

| 사례 | 샘플링 | 분해능 |
| --- | --- | --- |
| MIRA 초기형 ([ORNL 보고서](https://info.ornl.gov/sites/publications/Files/Pub51409.pdf)) | 1 MS/s | — |
| BAM 펄스-에코 데이터셋 ([Maack 외 2023](https://pmc.ncbi.nlm.nih.gov/articles/PMC10294002/)) | 2 MS/s, 4,000 샘플(2 ms) | 16 bit |
| BAM W-Box | 1 MS/s | 14 bit |
| Zhao 외 2021 | 1 MS/s | 12 bit |

후보 ADC는 [ADS9224R](https://www.ti.com/lit/gpn/ads9224r)(16 bit, 3 MS/s, 2채널 동시)과 [ADC3541](https://www.ti.com/lit/gpn/adc3541)(14 bit, 10 MS/s, 35 mW)이다.

속도법은 0.1 µs 분해능이 필요하다. 상용 장비와 EN 12504-4의 요구 수준이다. 방법은 두 가지다.

- 파형 기록 후 보간: 1–2 MS/s 파형에서 검출 시각을 샘플 사이로 보간한다. 파형이 남아 재처리가 가능하다.
- 전용 시간 측정 IC: [TDC7200](https://www.ti.com/lit/gpn/tdc7200)은 분해능 55 ps, 측정 범위 250 ns–8 ms다. 짝을 이루는 [TDC1000](https://www.ti.com/lit/gpn/TDC1000)은 31.25 kHz–4 MHz 여진을 지원해 50 kHz가 범위 안이다. 출력 전압이 전원 전압 수준이라 외부 고전압 구동단이 필요하다.

### 4.6 제어부와 다채널 확장

- 탐촉자 한 쌍은 MCU로 충분하다. 타이머 하나가 펄스 출력과 ADC 트리거를 함께 만든다.
- 어레이는 채널 구성 방식이 속도를 정한다. W-Box는 75채널을 멀티플렉서로 묶어 ADC 하나로 받으며 한 번 측정에 약 4초가 걸린다. [MIRA 3D](https://acs-international.com/instruments/ultrasonic-pulse-echo-tomography-systems-mira/a1040-mira-3d-thickness-measurement-rebar-and-flaw-detection/)는 32채널을 병렬로 수집한다.
- 공개 하드웨어 [un0rick](https://github.com/kelu124/un0rick)은 FPGA, MD1210 + TC6320 펄서, AD8331과 DAC 기반 TGC로 구성된다. MHz 의료용이어서 그대로 쓸 수는 없으나 구조는 참고할 만하다.
- 고전압부에는 방전 저항과 절연 거리를 두고, 탐촉자 커넥터에 고전압이 남지 않게 한다.

## 5. 소프트웨어 설계

소프트웨어는 펌웨어, 신호처리, 앱의 세 계층으로 나눈다. 두께는 음속 교정, 저면 에코 시간 검출, 환산의 순서로 계산한다.

### 5.1 계층 구성

| 계층 | 실행 위치 | 역할 |
| --- | --- | --- |
| 펌웨어 | MCU 또는 FPGA | 송신 펄스 타이밍, ADC 동기 수집, 이득 제어, 동기 평균, 패킷 전송 |
| 신호처리 | 앱 또는 MCU의 DSP | 필터, 포락선, 전파시간 검출, FFT, 영상화 |
| 앱 | 태블릿 또는 PC | 측정 모드 선택, 파형(A-스캔)·단면(B-스캔) 표시, 교정값과 측정 기록 관리, 보고서 내보내기 |

### 5.2 펌웨어 측정 시퀀스

1. 앱에서 측정 조건을 받는다. 펄스 전압과 주기 수, 이득, 샘플링 속도, 기록 길이, 평균 횟수다.
2. 하나의 타이머가 송신 펄스와 ADC 변환 시작을 동시에 트리거한다. 소프트웨어 지연이 끼면 전파시간에 지터가 생긴다.
3. ADC 샘플을 DMA로 버퍼에 기록한다. CPU가 샘플마다 개입하지 않는다.
4. 잔향이 사라질 때까지 기다린 뒤 반복하고, 파형을 샘플 단위로 더해 평균한다.
5. 포화(클리핑)와 신호 대 잡음비를 검사한다. 포화되면 이득을 낮춰 다시 측정한다.
6. 파형과 측정 조건을 CRC와 함께 앱으로 보낸다.

수집 조건의 설계 예시는 다음과 같다. 중심 주파수 50 kHz, 횡파 속도 2,500 m/s를 가정한 계산값이다.

| 항목 | 예시 값 | 근거 |
| --- | --- | --- |
| 샘플링 속도 | 1–2 MS/s | 중심 주파수의 20배 이상. 2 MS/s에서 한 샘플은 두께 약 0.6 mm에 해당한다 |
| 기록 길이 | 2–4 ms | 두께 1 m 벽의 왕복 시간 0.8 ms에 다중 반사 여유를 더한다 |
| 평균 횟수 | 8–64회 | 무작위 잡음은 평균 횟수 N의 제곱근만큼 줄어든다 |

### 5.3 신호처리 파이프라인

1. 직류 성분을 빼고 대역통과 필터를 건다. 영위상 필터(순방향·역방향 필터링)를 써야 전파시간이 밀리지 않는다.
2. 깊이에 따른 감쇠를 시간이득보정(TGC)으로 보상한다.
3. 힐베르트 변환으로 포락선을 구한다.
4. 전파시간을 검출한다. 속도 측정은 첫 도달 시각을, 두께 측정은 저면 에코의 포락선 피크를 쓴다.
5. 영점 시간 t0을 뺀다. 탐촉자, 케이블, 회로의 고정 지연이다.
6. 음속 또는 두께로 환산하고 반복 측정의 평균과 표준편차를 낸다.

### 5.4 전파시간 검출 알고리즘

| 방법 | 원리 | 장점 | 약점 |
| --- | --- | --- | --- |
| 고정 임계값 | 잡음 수준의 몇 배를 처음 넘는 시각 | 단순하고 MCU에서 바로 구현된다 | 진폭과 이득에 따라 검출 시각이 달라진다 |
| AIC 검출기 | 파형을 두 구간으로 나눠 AIC가 최소인 분할점을 찾는다 | 신호 대 잡음비가 낮아도 첫 도달 시각이 안정적이다 | 탐색 창을 미리 좁혀야 한다 |
| 상호상관 | 기준 파형과의 상관이 최대인 지연 | 샘플 간격보다 정밀하고 잡음에 강하다 | 파형이 왜곡되면 한 주기를 건너뛴다 |
| 포락선 피크 | 힐베르트 포락선의 최댓값 | 저면 에코 검출에 맞는다 | 겹친 에코를 분리하지 못한다 |

AIC 검출기는 초음파 시험에서 가장 널리 쓰이는 첫 도달 검출법이다([Bühling & Maack 2024](https://opus4.kobv.de/opus4-bam/files/59428/Buehling_2024_-_Improving_onset_picking.pdf)). 의료 초음파 단층촬영 파형 1,160개를 수동 판독과 비교한 연구에서 평균 오차는 AIC 0.4 µs, 임계값법 1.02 µs였다([비교 연구](https://pmc.ncbi.nlm.nih.gov/articles/PMC3915524)). 길이 N인 창에서 아래 값이 최소가 되는 k가 첫 도달 시각이다.

```math
\mathrm{AIC}(k) = k\,\log\!\big(\mathrm{var}(x_{1..k})\big) + (N-k-1)\,\log\!\big(\mathrm{var}(x_{k+1..N})\big)
```

### 5.5 두께 산출 알고리즘 (펄스-에코)

1. 음속을 교정한다. 두께를 아는 위치에서 왕복 시간을 재어 횡파 속도 Cs를 역산한다.
2. 저면 에코 탐색 창을 정한다. 송신 직후의 불감대와 표면파 구간은 제외한다.
3. 창 안의 포락선 피크 시각 t를 찾고 포물선 보간으로 샘플 사이 값을 구한다.
4. 두께를 계산한다. 두 번째 반사가 약 2배 시각에 보이면 결과를 신뢰할 수 있다.

```python
import numpy as np
from scipy.signal import butter, sosfiltfilt, hilbert

def thickness_pulse_echo(x, fs, cs, a, t0, f0=50e3, dead_time=150e-6):
    """x: 수신 파형, fs: 샘플링 속도[Hz], cs: 횡파 속도[m/s],
    a: 탐촉자 간격의 절반[m], t0: 영점 시간[s]"""
    sos = butter(4, [0.5 * f0, 1.5 * f0], btype="band", fs=fs, output="sos")
    y = sosfiltfilt(sos, x - np.mean(x))        # 영위상 대역통과
    env = np.abs(hilbert(y))                    # 포락선
    i0 = int((t0 + dead_time) * fs)             # 불감대 이후부터 탐색
    k = i0 + int(np.argmax(env[i0:]))           # 저면 에코 피크
    if 0 < k < len(env) - 1:                    # 포물선 보간
        y0, y1, y2 = env[k - 1], env[k], env[k + 1]
        k = k + 0.5 * (y0 - y2) / (y0 - 2 * y1 + y2)
    t = k / fs - t0                             # 왕복 시간
    return np.sqrt(max((cs * t / 2) ** 2 - a ** 2, 0.0))
```

### 5.6 앱과 데이터 관리

- 원시 파형을 항상 저장한다. 음속이나 필터 조건을 바꿔 나중에 다시 계산할 수 있다.
- 파형마다 측정 위치, 이득, 펄스 조건, 적용 음속, 영점 시간, 펌웨어 버전을 함께 기록한다.
- 화면에는 파형과 검출 시각 표시선, 두께, 반복 편차를 함께 보여 준다. 사용자가 잘못된 피크를 바로 알아챌 수 있다.
- 격자 측정 결과는 두께 등고선 지도로 묶어 내보낸다.

### 5.7 어레이 영상화 (SAFT)

합성 개구 집속 기법(SAFT)은 여러 탐촉자 쌍의 파형을 지연시켜 더해 단면 영상을 만든다. 영상의 점 (x, z)마다 송신 위치 xₑ와 수신 위치 xᵣ을 거치는 왕복 시간의 파형 값을 모두 합한다([ORNL 보고서](https://info.ornl.gov/sites/publications/Files/Pub51409.pdf)).

```math
o(x,z) = \sum_{e}\sum_{r} A_{e,r}(x,z)\; s_{e,r}\!\left(\frac{\sqrt{z^2+(x-x_e)^2}+\sqrt{z^2+(x-x_r)^2}}{C_s}\right)
```

1. 쌍마다 표면 직접파의 도달 시각을 포락선 최댓값에서 읽는다.
2. 간격과 도달 시각의 관계에서 횡파 속도 Cs를 구한다. 시스템 지연은 (도달 시각 − 간격/Cs)의 평균이다.
3. 위 식으로 영상을 합성하고 힐베르트 포락선을 취한다.
4. 영상에서 저면 반사의 깊이를 읽어 두께로 삼는다.

- MIRA는 40 mm 간격의 10개 위치에서 45쌍의 파형을 얻는다.
- 표면 균열이 있으면 표면파가 끊겨 자동 속도 교정이 틀어진다. 균열 없는 면에서 교정하거나 저면 에코로 구한다([MIRA 3D 설명서](https://acs-international.com/downloads/A1040_Mira_Neo_3D/Manual/a1040_mira_3d-manual-1.0.9-1.pdf)).
- 전체 행렬 수집(FMC)과 전체 집속법(TFM)은 모든 송수신 조합을 쓴다. 계산량이 SAFT보다 훨씬 커서 MIRA 3D는 GPU로 처리한다.
- 반사파의 부호는 공기 경계에서 뒤집히고 강재 경계에서는 유지된다. 위상을 보면 공극과 철근을 구분할 수 있다.
- 처프 신호와 펄스 압축은 선택 기능이다. 150–450 kHz 처프로 피복 55 mm의 20 mm 철근을 영상화한 사례가 있다([Laureti 외 2018](https://doi.org/10.1016/j.ultras.2017.12.010)).

### 5.8 충격-반향 신호처리

표면 변위 파형을 FFT해 진폭 스펙트럼의 최대 피크를 두께 주파수로 읽는다. 주파수 간격이 두께 분해능을 정한다.

| 항목 | ASTM C1383-04의 값 |
| --- | --- |
| 절차 A 샘플링 | 채널당 500 kHz 이상(간격 2 µs 이하) |
| 절차 B 샘플 간격 | 통상 2–4 µs |
| 기록 점 수 | 1,024 또는 2,048점 |
| 기록 길이 | 4,096 또는 8,192 µs |
| 주파수 간격 | 244 Hz 또는 122 Hz |

두께 300 mm 벽의 두께 주파수 6.4 kHz에서 122 Hz 간격은 1.9 %, 약 6 mm에 해당한다(계산값). 기록 길이를 늘리거나 피크를 보간하면 이 양자화 오차가 줄어든다.

### 5.9 공개 라이브러리

| 라이브러리 | 쓰임 |
| --- | --- |
| [SciPy signal](https://docs.scipy.org/doc/scipy/reference/signal.html) | hilbert, butter, sosfiltfilt, correlate, chirp, ShortTimeFFT, find\_peaks |
| [ObsPy aic\_simple](https://docs.obspy.org/packages/autogen/obspy.signal.trigger.aic_simple.html) | AIC 첫 도달 검출기 구현 |
| [arim](https://github.com/ndtatbristol/arim) | TFM 영상화, Python, MIT 라이선스 |

## 6. 교정·검증, 관련 표준, 상용 장비

두께 오차의 가장 큰 원인은 음속 오차다. 두께는 음속에 비례하므로 음속이 2 % 틀리면 300 mm 벽에서 6 mm가 틀린다.

### 6.1 교정과 검증 절차

1. 영점 시간을 구한다. 전파시간을 아는 기준 시편으로 탐촉자, 케이블, 회로의 고정 지연을 잰다. Proceq의 54 kHz 지수형 탐촉자는 교정봉과 함께 공급된다.
2. 측정할 벽체에서 음속을 구한다. 다른 구조물이나 문헌의 값을 가져오지 않는다.
3. 두께를 아는 지점과 대조한다. 코어, 개구부, 벽 단부가 기준이 된다.
4. 같은 점을 여러 번 재어 표준편차를 기록한다.

### 6.2 오차 요인

| 요인 | 크기 | 줄이는 방법 |
| --- | --- | --- |
| 음속 오차 | 두께 오차로 그대로 옮겨진다. 2 %면 300 mm에서 6 mm | 현장 교정, 여러 위치의 평균 |
| 파장 한계 | MIRA 사양 기준 ±0.1 파장. 50 kHz에서 약 ±5 mm | 대역이 넓은 탐촉자, 짧은 펄스 |
| 시간 양자화 | 2 MS/s에서 한 샘플이 약 0.6 mm | 피크 보간 |
| 잘못된 피크 선택 | 철근이나 공극의 에코를 저면으로 오인한다 | 다중 반사 확인, 단면 영상 |
| 탐촉자 간격 | 간격을 무시하면 두께가 크게 나온다 | 3절의 기하 보정식 |
| 반대면 조건 | 흙이나 물에 닿으면 에코가 약해진다 | 평균 횟수와 이득을 높인다 |

### 6.3 관련 표준

| 표준 | 내용 |
| --- | --- |
| [ASTM C597-22](https://store.astm.org/c0597-22.html) | 콘크리트의 초음파 펄스 속도 시험법 |
| [EN 12504-4:2021](https://knowledge.bsigroup.com/products/testing-concrete-in-structures-determination-of-ultrasonic-pulse-velocity?version=tracked) | 구조체 콘크리트의 초음파 펄스 속도 측정 |
| [KS F 2418](https://www.standard.go.kr/KSCI/standardIntro/getStandardSearchView.do?ksNo=KSF2418) | 콘크리트 중의 초음파 전달 속도 시험방법 |
| [KS F 2731](https://www.standard.go.kr/KSCI/standardIntro/getStandardSearchView.do?ksNo=KSF2731) | 콘크리트 압축강도 추정을 위한 초음파 펄스 속도 시험방법 |
| [ASTM C1383-23](https://store.astm.org/c1383-23.html) | 충격-반향법에 의한 P파 속도와 판 두께 측정 |
| [ACI 228.2R-13](https://www.concrete.org/Portals/0/Files/PDF/Previews/228213.pdf) | 구조체 콘크리트 비파괴 시험법 보고서. 응력파 방법을 다룬다 |
| [DGZfP B 04, B 11](https://www.dgzfp.de/wp-content/uploads/2025/01/RL-ACUT-202501-geschuetzt.pdf) | 독일 비파괴검사학회 지침. 건설 분야 초음파법과 충격-반향법 |

콘크리트 초음파 펄스-에코법은 검증과 표준화가 아직 부족하다는 것이 BAM의 2019년 평가다.

### 6.4 상용 펄스-에코 장비

| 장비 | 탐촉자 구성 | 주파수 | 측정 범위 |
| --- | --- | --- | --- |
| [ACS A1040 MIRA](https://acs-international.com/product/a1040-mira/) | 횡파 DPC 48개(4개 묶음 12블록) | 25–85 kHz, 공칭 50 kHz | 10–2,500 mm |
| [ACS A1040 MIRA 3D](https://acs-international.com/instruments/ultrasonic-pulse-echo-tomography-systems-mira/a1040-mira-3d-thickness-measurement-rebar-and-flaw-detection/) | 4 × 8 배열, 32채널(64, 96 확장) | 10–100 kHz | 철근콘크리트 3,000 mm까지 |
| [ACS A1220 MONOLITH](https://acs-international.com/product/a1220-monolith-classic/) | 24소자 배열(송신 12, 수신 12) | 50 kHz 횡파 | 3,000 mm까지, 철근콘크리트 600 mm |
| [Pundit 250 Array](https://files.constantcontact.com/ee6e157b001/6d65feb9-c888-44b5-9744-547e95473d4b.pdf) | 8채널(16채널 선택) | 50 kHz 횡파, 대역 15–100 kHz | — |
| [Pundit PD8050](https://www.humboldtmfg.com/pundit-ultrasonic-pulse-echo-pd8050.html) | — | 대역 20–80 kHz | 2 m까지 |
| [Pundit PL-200PE](https://www.humboldtmfg.com/pundit-ultrasonic-pulse-velocity-echo.html) | 송신 9, 수신 9 | — | — |

빈칸은 열람한 제조사 자료에 값이 없는 항목이다. 측정 범위는 제조사 표기이며, 상용 어레이의 실제 투과 깊이는 통상 1 m 정도다(3.1절).

## 7. 오픈소스 현황

콘크리트 전용으로 완성된 오픈소스 측정 장비(하드웨어와 펌웨어)는 확인되지 않았다. 영상화 코드, 공개 측정 데이터, 시뮬레이터, 범용 초음파 보드는 공개되어 있어 소프트웨어는 상당 부분 재사용할 수 있다.

### 7.1 콘크리트를 직접 다루는 코드와 데이터

| 이름 | 종류 | 내용 | 라이선스 | 상태 |
| --- | --- | --- | --- | --- |
| [openSAFT](https://github.com/Jabittner/openSAFT) | 영상화 코드, MATLAB | 콘크리트 초음파 검사용 SAFT 구현. 예제 데이터 포함 | GPL-3.0 | 별 37개, 마지막 갱신 2020-04 |
| [BAM 펄스-에코 데이터셋](https://doi.org/10.7910/DVN/NUU0WZ) | 공개 데이터 | 계단형 콘크리트 시편 Pk266의 원시 파형. 두께 569.9, 448.2, 329.8, 210.3 mm. DPC 횡파·종파 어레이, 2 MS/s, 4,000 샘플, 10 mm 격자, CSV와 npy | CC0 1.0 | 2023-03 공개 |
| [Impact-Echo 데이터셋](https://data.mendeley.com/datasets/997pwzvhgj) | 공개 데이터 | 인공 결함이 있는 콘크리트의 충격-반향 신호 1,824개. npy, Python 로딩 스크립트 | CC BY 4.0 | 2023-06 공개 |
| [IE\_Signal\_Processing\_Code](https://github.com/mdelnahla-cloud/IE_Signal_Processing_Code) | 충격-반향 처리, MATLAB | 교량 바닥판의 박리 비율 산출 | MIT | 별 0개, 2025-09 |
| [Impact-Echo-Analyzer](https://github.com/marcus0596/Impact-Echo-Analyzer) | 충격-반향 처리, Python | 박리 여부 판정 | GPL-3.0 | 별 0개, 2020-09 |

BAM 데이터셋은 두께를 아는 시편의 원시 파형이다. 5.5절의 두께 산출 알고리즘을 하드웨어 없이 먼저 검증할 수 있다.

### 7.2 범용 라이브러리와 시뮬레이터

| 이름 | 내용 | 라이선스 | 상태 |
| --- | --- | --- | --- |
| [arim](https://github.com/ndtatbristol/arim) | 초음파 어레이 모델링과 TFM 영상화, Python | MIT | 별 55개, 2025-06 |
| [SimNDT](https://github.com/mmolero/SimNDT) | 2D 탄성파(EFIT) 시뮬레이터. 펄스-에코와 투과 배치를 모사한다 | 라이선스 파일 없음 | 별 64개, 2023-10 |
| [NASA swSim](https://github.com/nasa/swSim) | GPU 탄성파 시뮬레이터. 복합재 대상 | Apache 2.0 | 별 17개, 2021-04 |
| [ttcrpy](https://ttcrpy.readthedocs.io/) | 주시 계산과 레이트레이싱. 지구물리용이며 속도 토모그래피에 응용할 수 있다 | GPL-3.0 | — |

### 7.3 하드웨어

| 이름 | 구성 | 라이선스 | 콘크리트 적용 |
| --- | --- | --- | --- |
| [un0rick](https://github.com/kelu124/un0rick) | iCE40 FPGA, MD1210 펄서 25/50/75 V, AD8331, 65 MS/s ADC | 하드웨어 TAPR OHL, 소프트웨어 GPL v3 | MHz 대역용. 펄서 전압과 필터를 다시 설계해야 한다 |
| [echomods](https://github.com/kelu124/echomods) | 모듈식 초음파 영상 키트 | TAPR OHL | 2–15 MHz 의료 영상 배경. 구조만 참고할 수 있다 |
| [BAM W-Box](https://opus4.kobv.de/opus4-bam/files/54675/inventions-06-00036-v2.pdf) | Raspberry Pi 3 B+, 75채널 멀티플렉서, 20–100 kHz | 논문만 공개 | 콘크리트 전용이나 설계 파일 저장소는 확인되지 않았다 |

Arduino나 STM32 기반의 초음파 속도 측정기는 완성된 공개 저장소가 없었다. un0rick은 별 178개, echomods는 별 470개로 2026년 말까지 갱신되고 있다.

조사 범위는 GitHub 저장소 검색 7개 질의와 웹 검색이며, 별 개수와 갱신일은 2026-12-05 조회값이다. 콘크리트 관련 GitHub 저장소는 15건 안팎이고, 표에 없는 나머지는 대부분 별 0–1개에 라이선스가 없다. 라이선스가 없는 코드는 재사용 권한이 없다.

## 8. 참고 자료

본문의 수치는 각 자리에 링크한 자료에서 가져왔다. 아래는 링크 없이 인용한 표준 본문과, 더 읽을 만한 문헌이다.

- 표준 본문: ASTM C597-02, ASTM C1383-04, EN 12504-4:2004, BS 1881-203:1986(폐지, EN 12504-4로 대체). 현행판과 조문이 다를 수 있어 설계에 쓰기 전에 현행판을 확인해야 한다.
- Schickert, Krause, Müller (2003), [Ultrasonic Imaging of Concrete Elements Using Reconstruction by Synthetic Aperture Focusing Technique](<https://doi.org/10.1061/(ASCE)0899-1561(2003)15:3(235)>), J. Mater. Civ. Eng. 15(3).
- Hoegh, Khazanovich (2015), [Extended synthetic aperture focusing technique for ultrasonic imaging of concrete](https://www.osti.gov/pages/biblio/1372406), NDT&E Int. 74.
- Holmes, Drinkwater, Wilcox (2005), [Post-processing of the full matrix of ultrasonic transmit–receive array data](https://research-information.bris.ac.uk/en/publications/post-processing-of-the-full-matrix-of-ultrasonic-transmit-receive), NDT&E Int. 38(8).
- Kurz, Grosse, Reinhardt (2005), [콘크리트 초음파·음향방출 신호의 자동 첫 도달 검출](https://doi.org/10.1016/j.ultras.2004.12.005), Ultrasonics 43(7).
- Carino (2001), [The Impact-Echo Method: An Overview](https://tsapps.nist.gov/publication/get_pdf.cfm?pub_id=860355), NIST.
- [A1040M MIRA 소개 논문](https://www.ndt.net/article/wcndt2008/papers/77.pdf), WCNDT 2008.
- [BAM LAUS 대형 어레이 시스템](https://pmc.ncbi.nlm.nih.gov/articles/PMC10781345/): 25–150 kHz, 수 m 두께의 콘크리트를 대상으로 한 연구용 장비.
