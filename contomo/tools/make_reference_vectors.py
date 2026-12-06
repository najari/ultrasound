"""전처리(PRC-01)의 기준 벡터를 SciPy로 만든다.

    python -I tools/make_reference_vectors.py testdata/prc01_reference.json

Rust 구현(crates/contomo-dsp/src/preprocess.rs)은 대역통과 이득을 닫힌 식으로 계산한다.
여기서는 같은 이득을 SciPy가 설계한 버터워스 필터의 주파수 응답(sosfreqz)에서 얻는다.
두 계산이 상대 오차 1e-5 안에서 맞아야 한다.

처리 순서
  1. 평균을 뺀다.
  2. 길이의 두 배 이상인 2의 거듭제곱으로 0을 채워 FFT한다.
  3. 양의 주파수에 2·|H(f)|²를 곱하고 나머지는 0으로 한다. |H|²는 필터를 앞뒤로 한 번씩
     통과시킨 것(sosfiltfilt)과 같은 크기 응답이다.
  4. 역변환해 앞의 n개를 남긴다.
  5. 표면파 억제 창을 곱한다.

참고로 sosfiltfilt + hilbert로 만든 포락선과의 차이도 출력한다. 가장자리 처리가 달라
같지는 않으며, 이것은 통과 기준이 아니다.
"""
import json
import sys

import numpy as np
from scipy.signal import butter, hilbert, sosfiltfilt, sosfreqz


def preprocess(raw, fs, band, order, mute):
    n = len(raw)
    m = 1 << int(np.ceil(np.log2(2 * n)))
    x = raw.astype(np.float64) - raw.mean()
    spectrum = np.fft.fft(x, m)
    sos = butter(order, band, btype="band", fs=fs, output="sos")
    positive = np.arange(1, m // 2) * fs / m
    _, h = sosfreqz(sos, worN=positive, fs=fs)
    gain = np.zeros(m)
    gain[1:m // 2] = 2.0 * np.abs(h) ** 2
    y = np.fft.ifft(spectrum * gain)[:n]
    if mute is not None:
        end, taper = mute
        t = np.arange(n) / fs - end
        ramp = 0.5 * (1.0 - np.cos(np.pi * np.clip(t / taper, 0.0, 1.0))) if taper > 0 else 1.0
        y = y * np.where(t <= 0, 0.0, ramp)
    return y


def make_signal(rng, n, fs, f0, echoes, dc, noise):
    t = np.arange(n) / fs
    x = np.full(n, dc, dtype=np.float64)
    for at, amplitude in echoes:
        x += amplitude * np.exp(-0.5 * ((t - at) * f0) ** 2) * np.cos(2 * np.pi * f0 * (t - at))
    x += noise * rng.standard_normal(n)
    return np.clip(np.round(x), -32768, 32767).astype(np.int16)


CASES = [
    # 2의 거듭제곱 길이, 기본 대역(중심의 0.5–1.5배), 억제 없음
    dict(name="n512_fs1M_25-75k_order4", n=512, fs=1.0e6, band=[25e3, 75e3], order=4, mute=None,
         f0=50e3, echoes=[(40e-6, 6000.0), (230e-6, 900.0), (410e-6, 300.0)], dc=120.0, noise=20.0),
    # 2의 거듭제곱이 아닌 길이, 좁은 대역, 낮은 차수, 표면파 억제
    dict(name="n600_fs2M_30-60k_order2_mute", n=600, fs=2.0e6, band=[30e3, 60e3], order=2,
         mute=[50e-6, 30e-6], f0=45e3, echoes=[(20e-6, 9000.0), (170e-6, 1500.0)], dc=-75.0,
         noise=35.0),
    # Pk266과 같은 조건
    dict(name="n4000_fs2M_25-75k_order4", n=4000, fs=2.0e6, band=[25e3, 75e3], order=4, mute=None,
         f0=42e3, echoes=[(30e-6, 20000.0), (442e-6, 1200.0), (855e-6, 250.0)], dc=15.0,
         noise=12.0),
]


def main(out_path):
    rng = np.random.default_rng(20261206)
    cases = []
    for c in CASES:
        raw = make_signal(rng, c["n"], c["fs"], c["f0"], c["echoes"], c["dc"], c["noise"])
        y = preprocess(raw, c["fs"], c["band"], c["order"], c["mute"])

        sos = butter(c["order"], c["band"], btype="band", fs=c["fs"], output="sos")
        classic = np.abs(hilbert(sosfiltfilt(sos, raw - raw.mean())))
        mid = slice(c["n"] // 4, 3 * c["n"] // 4)
        if c["mute"] is None:
            diff = np.max(np.abs(np.abs(y)[mid] - classic[mid])) / np.max(classic[mid])
            print(f"{c['name']}: sosfiltfilt+hilbert 포락선과의 차이(가운데 절반) {diff:.2e}")

        cases.append({
            "name": c["name"],
            "sample_rate_hz": c["fs"],
            "band_hz": c["band"],
            "order": c["order"],
            "mute_s": c["mute"],
            "raw": raw.tolist(),
            "analytic_re": y.real.tolist(),
            "analytic_im": y.imag.tolist(),
        })
    doc = {
        "about": "PRC-01 전처리 기준 벡터. tools/make_reference_vectors.py가 만든다.",
        "numpy": np.__version__,
        "cases": cases,
    }
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(doc, f, ensure_ascii=False)
        f.write("\n")
    print(f"{out_path}: {len(cases)}건")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "testdata/prc01_reference.json")
