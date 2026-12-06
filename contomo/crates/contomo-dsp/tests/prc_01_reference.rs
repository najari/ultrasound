//! PRC-01의 수용 기준: SciPy로 만든 기준 벡터와 상대 오차 10⁻⁵ 이하.
//!
//! 기준 벡터는 `tools/make_reference_vectors.py`가 만든 `testdata/prc01_reference.json`이다.

use contomo_core::{Hertz, Seconds};
use contomo_dsp::{PreprocessParams, Preprocessor, SurfaceMute};
use serde::Deserialize;

#[derive(Deserialize)]
struct Reference {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    sample_rate_hz: f64,
    band_hz: [f64; 2],
    order: u32,
    mute_s: Option<[f64; 2]>,
    raw: Vec<i16>,
    analytic_re: Vec<f64>,
    analytic_im: Vec<f64>,
}

#[test]
fn prc_01_matches_the_scipy_reference_within_1e_5() {
    let text = include_str!("../../../testdata/prc01_reference.json");
    let reference: Reference = serde_json::from_str(text).unwrap();
    assert_eq!(reference.cases.len(), 3);

    for case in &reference.cases {
        let params = PreprocessParams {
            band_low: Hertz::new(case.band_hz[0]),
            band_high: Hertz::new(case.band_hz[1]),
            order: case.order,
            surface_mute: case.mute_s.map(|[end, taper]| SurfaceMute {
                end: Seconds::new(end),
                taper: Seconds::new(taper),
            }),
        };
        let mut pre =
            Preprocessor::new(case.raw.len(), Hertz::new(case.sample_rate_hz), &params).unwrap();
        let trace = pre.process(&case.raw).unwrap();

        let scale = case
            .analytic_re
            .iter()
            .zip(&case.analytic_im)
            .map(|(re, im)| re.hypot(*im))
            .fold(0.0, f64::max);
        assert!(scale > 100.0, "{}: 기준 벡터가 비어 있다", case.name);
        let worst = trace
            .analytic()
            .iter()
            .zip(case.analytic_re.iter().zip(&case.analytic_im))
            .map(|(got, (re, im))| (got.re - re).hypot(got.im - im))
            .fold(0.0, f64::max);
        let relative = worst / scale;
        eprintln!("{}: 상대 오차 {relative:.2e}", case.name);
        assert!(relative <= 1.0e-5, "{}: {relative:.3e}", case.name);
    }
}
