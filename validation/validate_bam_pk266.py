"""문서 5.5절의 펄스-에코 두께 산출 알고리즘을 BAM Pk266 공개 데이터로 검증한다.

데이터: Harvard Dataverse doi:10.7910/DVN/NUU0WZ (CC0 1.0), 계단형 콘크리트 시편 Pk266
        횡파 DPC 어레이 M2502, 2 MS/s, 4,000 샘플, 10 mm 격자
준비:   python -I validation/fetch_bam_pk266.py data/bam-pk266
실행:   python -I -X utf8 validation/validate_bam_pk266.py data/bam-pk266 validation/results

시편(Maack 외 2023, Table 4): 길이 2,000 mm(X), 폭 800 mm(Y). 계단은 X 방향으로
500 mm씩이고 두께는 569.9 / 448.2 / 329.8 / 210.3 mm다. 각 계단 가운데
(X = 250, 750, 1250, 1750 mm)에 외경 67 mm 텐던 덕트가 Y 방향으로 지나간다.

방법: 한 줄(Rot00 Y041)의 깨끗한 구간에서 음속과 영점 시간을 교정하고,
나머지 줄의 모든 A-스캔에 5.5절 함수를 그대로 적용해 기준 두께와 비교한다.
"""
import csv
import sys
from pathlib import Path

import numpy as np
from scipy.signal import butter, sosfiltfilt, hilbert

FS = 2e6                                   # 샘플링 속도 [Hz]
LENGTH_X, WIDTH_Y = 2000.0, 800.0          # 시편 평면 치수 [mm]
STEP_EDGES = (500.0, 1000.0, 1500.0)       # 계단 경계 X [mm]
STEP_THICKNESS = (569.9, 448.2, 329.8, 210.3)   # 기준 두께 [mm]
DUCTS_X = (250.0, 750.0, 1250.0, 1750.0)   # 덕트 중심 X [mm]
DUCT_COVER = (244.5, 184.6, 121.4, 64.4)   # 측정면에서 덕트 표면까지 [mm]
ZONE_HALF_WIDTH = 70.0                     # 경계(덕트, 계단 경계, 시편 끝·측면) 영향 구간의 반폭 [mm]
GROSS_TOL = 20.0                           # 이보다 크게 틀리면 다른 피크를 고른 것으로 본다 [mm]
CAL_LINE = 41                              # 교정에 쓰는 줄(Y = 400 mm, Rot00)
Y_LINES = range(6, 77, 5)
ZONES = ("clear", "duct", "edge", "side")
ZONE_NAMES = {"clear": "일반", "duct": "덕트 위", "edge": "계단 경계·끝", "side": "측면 가장자리"}


# --- 검증 대상: 문서 5.5절의 함수를 그대로 옮겼다 -----------------------------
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
# ------------------------------------------------------------------------------


def echo_time(x, dead_time):
    """같은 함수로 저면 에코 시각[s]만 얻는다. cs = 2, a = 0, t0 = 0이면 반환값이 곧 t다."""
    return thickness_pulse_echo(x, FS, 2.0, 0.0, 0.0, dead_time=dead_time)


def step_of(x_mm):
    return int(np.searchsorted(STEP_EDGES, x_mm, side="right"))


def zone_of(x_mm, y_mm):
    """모든 경계에 같은 기준(70 mm 이내)을 적용한다."""
    if min(y_mm, WIDTH_Y - y_mm) <= ZONE_HALF_WIDTH:
        return "side"
    if min(abs(x_mm - d) for d in DUCTS_X) <= ZONE_HALF_WIDTH:
        return "duct"
    if min(abs(x_mm - e) for e in STEP_EDGES + (0.0, LENGTH_X)) <= ZONE_HALF_WIDTH:
        return "edge"
    return "clear"


def load_line(data_dir, y_idx, rot):
    path = data_dir / f"Pk266_Shear_X001-X201_Y{y_idx:03d}_{rot}.csv"
    a = np.loadtxt(path, delimiter=",")          # 행 = X 위치(10 mm 간격), 열 = 시간 샘플
    valid = np.flatnonzero(a.any(axis=1))        # 측정하지 않은 가장자리는 0 벡터다
    y_mm = 10.0 * (y_idx - 1)
    return [(10.0 * i, y_mm, a[i]) for i in valid]


def calibrate(cal, a_m, dead_time):
    """교정 줄의 일반 구간에서 계단별 에코 시각의 중앙값을 구해 음속과 영점 시간을 정한다."""
    t_med = [float(np.median([echo_time(x, dead_time) for x_mm, y_mm, x in cal
                              if zone_of(x_mm, y_mm) == "clear" and step_of(x_mm) == s])) for s in range(4)]
    path = [2.0 * np.hypot(d * 1e-3, a_m) for d in STEP_THICKNESS]     # 왕복 경로 [m]
    # A: 문서 5.5절 그대로. 두께를 아는 한 곳(계단 1)에서 음속만 역산하고 영점 시간은 0으로 둔다.
    cs_a = path[0] / t_med[0]
    # B: 두께를 아는 두 곳(계단 1, 4)에서 음속과 영점 시간을 함께 구한다.
    cs_b = (path[0] - path[3]) / (t_med[0] - t_med[3])
    t0_b = t_med[0] - path[0] / cs_b
    return {"A": (cs_a, 0.0), "B": (cs_b, t0_b)}, t_med


def evaluate(lines, cs, t0, a_m, dead_time):
    """교정 줄을 뺀 모든 A-스캔의 (방향, Y줄, X, Y, 구간, 계단, 추정 두께) 목록."""
    rows = []
    for (rot, y_idx), scans in lines.items():
        if rot == "Rot00" and y_idx == CAL_LINE:
            continue
        for x_mm, y_mm, x in scans:
            d = thickness_pulse_echo(x, FS, cs, a_m, t0, dead_time=dead_time) * 1e3
            rows.append((rot, y_idx, x_mm, y_mm, zone_of(x_mm, y_mm), step_of(x_mm), d))
    return rows


def stats(errs):
    errs = np.asarray(errs, dtype=float)
    hit = np.abs(errs) <= GROSS_TOL
    s = {"n": len(errs), "hit": hit.mean(), "med_all": np.median(errs),
         "early": (errs < -GROSS_TOL).mean(), "late": (errs > GROSS_TOL).mean()}
    e = errs[hit] if hit.any() else np.array([np.nan])
    s.update(bias=np.median(e), mae=np.mean(np.abs(e)), p95=np.percentile(np.abs(e), 95))
    return s


def fmt(s):
    return (f"{s['n']:>5}{s['hit']:>8.1%}{s['med_all']:>9.1f}{s['bias']:>8.1f}{s['mae']:>7.1f}"
            f"{s['p95']:>7.1f}{s['early']:>8.1%}{s['late']:>8.1%}")


HEADER = f"{'':28}{'n':>5}{'적중률':>8}{'중앙오차':>9}{'편향':>8}{'MAE':>7}{'95%':>7}{'얕게':>8}{'깊게':>8}"


def print_table(rows, by_step=True):
    print(HEADER)
    for rot in ("Rot00", "Rot90"):
        for zone in ZONES:
            sel = [r for r in rows if r[0] == rot and r[4] == zone]
            if not sel:
                continue
            if by_step:
                for s in range(4):
                    e = [r[6] - STEP_THICKNESS[s] for r in sel if r[5] == s]
                    if e:
                        print(f"{rot} {ZONE_NAMES[zone]:<9} 계단{s + 1} {STEP_THICKNESS[s]:>5.1f}".ljust(28) + fmt(stats(e)))
            e = [r[6] - STEP_THICKNESS[r[5]] for r in sel]
            print(f"{rot} {ZONE_NAMES[zone]:<9} 전체".ljust(28) + fmt(stats(e)))


def main(data_dir, out_dir):
    data_dir, out_dir = Path(data_dir), Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    lines = {(rot, y): load_line(data_dir, y, rot) for rot in ("Rot00", "Rot90") for y in Y_LINES}
    cal = lines[("Rot00", CAL_LINE)]
    print(f"A-스캔 {sum(len(v) for v in lines.values())}개 (줄 {len(lines)}개 × 유효 위치 {len(cal)}개), 교정 줄: Rot00 Y{CAL_LINE:03d}")
    print(f"열 설명: 적중률 = 오차 ±{GROSS_TOL:.0f} mm 이내 비율, 중앙오차 = 전체 중앙값, "
          "편향·MAE·95% = 적중한 것만, 얕게·깊게 = 빗나간 방향. 단위 mm")

    onset = [np.argmax(np.abs(x - x.mean()) > 0.02 * np.abs(x - x.mean()).max()) / FS for _, _, x in cal]
    print(f"\n송신 누설 신호 시작(최대 진폭의 2 % 초과): 중앙값 {np.median(onset) * 1e6:.1f} µs")

    # --- 기본 조건: 문서의 기본값(불감대 150 µs), 탐촉자 간격은 모르므로 0 ---
    params, t_med = calibrate(cal, 0.0, 150e-6)
    print("교정 줄 계단별 에코 시각[µs]: " + ", ".join(f"{t * 1e6:.1f}" for t in t_med))
    app = [2e-3 * (STEP_THICKNESS[i] - STEP_THICKNESS[i + 1]) / (t_med[i] - t_med[i + 1]) for i in range(3)]
    print("인접 계단 사이의 겉보기 횡파 속도[m/s]: " + ", ".join(f"{v:.0f}" for v in app))
    spec = []
    for x_mm, y_mm, x in cal:
        if zone_of(x_mm, y_mm) == "clear":
            k = int(t_med[step_of(x_mm)] * FS)
            w = x[k - 120:k + 120] - np.mean(x[k - 120:k + 120])
            spec.append(np.fft.rfftfreq(8192, 1 / FS)[np.argmax(np.abs(np.fft.rfft(w * np.hanning(len(w)), 8192)))])
    print(f"저면 에코 중심 주파수(원시 파형 ±60 µs 창): {np.median(spec) / 1e3:.1f} kHz")

    main_rows = None
    for proto, label in (("A", "A. 한 점 교정(계단 1), t0 = 0 — 5.5절 코드 그대로"), ("B", "B. 두 점 교정(계단 1·4)으로 Cs와 t0를 함께 결정")):
        cs, t0 = params[proto]
        rows = evaluate(lines, cs, t0, 0.0, 150e-6)
        print(f"\n[{label}]  Cs = {cs:.0f} m/s, t0 = {t0 * 1e6:.1f} µs")
        print_table(rows)
        if proto == "B":
            main_rows = rows

    # --- 덕트까지의 거리에 따른 적중률 (B, 측면 가장자리 줄 제외) ---
    print("\n[B] 덕트 중심까지의 수평 거리별 적중률 / 빗나간 추정값의 중앙값[mm]  (측면 가장자리 줄 제외)")
    bins = ((0, 30), (40, 70), (80, 110), (120, 150), (160, 180))
    print(f"{'':30}" + "".join(f"{f'{lo}–{hi} mm':>18}" for lo, hi in bins))
    for rot in ("Rot00", "Rot90"):
        for s in range(4):
            cells = []
            for lo, hi in bins:
                sel = [r for r in main_rows if r[0] == rot and r[5] == s and r[4] != "side"
                       and lo <= abs(r[2] - DUCTS_X[s]) <= hi]
                e = np.array([r[6] - STEP_THICKNESS[s] for r in sel])
                miss = np.abs(e) > GROSS_TOL
                est = np.array([r[6] for r in sel])
                cells.append(f"{1 - miss.mean():>8.0%} /" + (f"{np.median(est[miss]):>6.0f}" if miss.any() else f"{'–':>6}"))
            print(f"{rot} 계단{s + 1} (덕트 깊이 {DUCT_COVER[s]:>5.1f})".ljust(30) + "".join(f"{c:>18}" for c in cells))

    # --- 민감도: 탐촉자 간격 가정과 불감대 (B) ---
    print("\n[B] 민감도 — 구간별 전체")
    for a_mm, dead_us in ((25.0, 150), (0.0, 100), (25.0, 100)):
        p, _ = calibrate(cal, a_mm * 1e-3, dead_us * 1e-6)
        cs, t0 = p["B"]
        print(f"\n탐촉자 간격 2a = {2 * a_mm:.0f} mm, 불감대 {dead_us} µs → Cs = {cs:.0f} m/s, t0 = {t0 * 1e6:.1f} µs")
        print_table(evaluate(lines, cs, t0, a_mm * 1e-3, dead_us * 1e-6), by_step=False)

    with (out_dir / "pk266_profile.csv").open("w", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        w.writerow(["rotation", "y_index", "x_mm", "y_mm", "zone", "step", "d_ref_mm", "d_est_mm"])
        w.writerows((r[0], r[1], f"{r[2]:.0f}", f"{r[3]:.0f}", r[4], r[5] + 1, STEP_THICKNESS[r[5]], f"{r[6]:.2f}") for r in main_rows)
    print(f"\n위치별 추정값(B, 기본 조건): {out_dir / 'pk266_profile.csv'}")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "data/bam-pk266",
         sys.argv[2] if len(sys.argv) > 2 else "validation/results")
