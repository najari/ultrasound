//! 어레이 프레임의 전처리와 CPU 재구성(PRC-01, PRC-02, 설계 문서 6.1–6.2절).
//!
//! CPU 재구성은 기준 구현이다. GPU 구현(`contomo-recon`)이 같은 식을 쓰며, 두 결과의
//! 차이가 최댓값의 0.1 % 안이어야 한다(AT-03). GPU를 쓸 수 없을 때의 대체 경로이기도
//! 하다(PRC-06).

use contomo_core::{
    AnalyticFrame, Calibration, Explain, FrameError, MetersPerSecond, ProbeGeometry, RawFrame,
    Seconds, Volume, VolumeError, VolumeGrid,
};
use rayon::prelude::*;

use crate::preprocess::{PreprocessError, PreprocessParams, Preprocessor};

/// 표면 직접파 억제(설계 문서 6.1절의 3번). 쌍마다 직접파가 지나갈 때까지를 줄인다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectMute {
    /// 직접파의 속도. 교정한 음속을 준다.
    pub velocity: MetersPerSecond,
    pub zero_time: Seconds,
    /// 직접파가 도달한 뒤 더 줄이는 시간. 펄스의 길이다.
    pub tail: Seconds,
    /// 0에서 1까지 올리는 데 걸리는 시간
    pub taper: Seconds,
}

/// 어레이 프레임의 전처리 조건
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameParams {
    /// 대역통과 조건. `surface_mute`는 쓰지 않는다. 쌍마다 간격이 달라서다.
    pub band: PreprocessParams,
    pub direct_mute: Option<DirectMute>,
}

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum ArrayError {
    #[error(transparent)]
    Preprocess(#[from] PreprocessError),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Volume(#[from] VolumeError),
    #[error("프레임은 {frame}쌍인데 배열 기하는 {geometry}쌍이다")]
    PairCountMismatch { frame: u32, geometry: usize },
}

impl Explain for ArrayError {
    fn english(&self) -> String {
        match self {
            Self::Preprocess(error) => error.english(),
            Self::Frame(error) => error.english(),
            Self::Volume(error) => error.english(),
            Self::PairCountMismatch { frame, geometry } => {
                format!("The frame has {frame} pairs, but the array geometry has {geometry}.")
            }
        }
    }
}

fn check_pairs(n_pairs: u32, geometry: &ProbeGeometry) -> Result<(), ArrayError> {
    if n_pairs as usize == geometry.pair_count() {
        Ok(())
    } else {
        Err(ArrayError::PairCountMismatch {
            frame: n_pairs,
            geometry: geometry.pair_count(),
        })
    }
}

/// 모든 쌍의 파형을 전처리해 해석 신호 프레임을 만든다. 쌍을 여러 코어에 나눠 처리한다.
pub fn preprocess_frame(
    frame: &RawFrame,
    geometry: &ProbeGeometry,
    params: &FrameParams,
) -> Result<AnalyticFrame, ArrayError> {
    check_pairs(frame.n_pairs(), geometry)?;
    let n = frame.n_samples() as usize;
    let fs = frame.sample_rate();
    let band = PreprocessParams {
        surface_mute: None,
        ..params.band
    };
    // 조건이 틀렸으면 여기서 걸린다. 스레드마다 만드는 전처리기는 같은 조건이다.
    Preprocessor::new(n, fs, &band)?;

    let pairs = geometry.pair_list();
    let processed: Vec<(Vec<[f32; 2]>, usize)> = frame
        .samples()
        .par_chunks(n)
        .zip(pairs.par_iter())
        .map_init(
            || Preprocessor::new(n, fs, &band).ok(),
            |pre, (raw, pair)| {
                let Some(trace) = pre.as_mut().and_then(|p| p.process(raw).ok()) else {
                    return (vec![[0.0; 2]; n], 0);
                };
                // 이 쌍의 직접파가 지나가는 시각까지 0, 그 뒤 코사인 곡선으로 올린다
                let mute = params.direct_mute.map(|m| {
                    let spacing = geometry
                        .half_spacing(*pair)
                        .map_or(0.0, |half| 2.0 * half.value());
                    let end = m.zero_time.value() + spacing / m.velocity.value() + m.tail.value();
                    (end, m.taper.value())
                });
                let iq = trace
                    .analytic()
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let weight = match mute {
                            None => 1.0,
                            Some((end, taper)) => {
                                let t = i as f64 / fs.value() - end;
                                if t <= 0.0 {
                                    0.0
                                } else if t < taper {
                                    0.5 * (1.0 - (std::f64::consts::PI * t / taper).cos())
                                } else {
                                    1.0
                                }
                            }
                        };
                        [(c.re * weight) as f32, (c.im * weight) as f32]
                    })
                    .collect();
                (iq, trace.saturated_samples())
            },
        )
        .collect();

    let saturated = processed.iter().map(|(_, s)| s).sum();
    let mut iq = Vec::with_capacity(pairs.len() * n);
    for (trace, _) in processed {
        iq.extend(trace);
    }
    Ok(AnalyticFrame::new(frame.n_pairs(), frame.n_samples(), fs, iq)?.with_saturated(saturated))
}

/// 이미 전처리한 프레임에 표면 직접파 억제를 적용한다.
///
/// 자동 교정은 직접파가 남아 있는 프레임이 필요하고 재구성은 직접파를 줄인 프레임이
/// 필요하다. 전처리를 한 번만 하고 교정한 뒤에 이 함수로 줄인다.
pub fn mute_direct(
    frame: &mut AnalyticFrame,
    geometry: &ProbeGeometry,
    mute: &DirectMute,
) -> Result<(), ArrayError> {
    check_pairs(frame.n_pairs(), geometry)?;
    let fs = frame.sample_rate().value();
    for (index, pair) in geometry.pair_list().iter().enumerate() {
        let spacing = geometry
            .half_spacing(*pair)
            .map_or(0.0, |half| 2.0 * half.value());
        let end = mute.zero_time.value() + spacing / mute.velocity.value() + mute.tail.value();
        let taper = mute.taper.value();
        let Some(trace) = frame.pair_mut(index as u32) else {
            continue;
        };
        // 억제 창은 `end + taper`에서 1이 된다. 그 뒤는 손대지 않는다.
        let stop = (((end + taper) * fs).ceil().max(0.0) as usize).min(trace.len());
        for (i, value) in trace[..stop].iter_mut().enumerate() {
            let t = i as f64 / fs - end;
            let weight = if t <= 0.0 {
                0.0
            } else if t < taper {
                0.5 * (1.0 - (std::f64::consts::PI * t / taper).cos())
            } else {
                1.0
            } as f32;
            value[0] *= weight;
            value[1] *= weight;
        }
    }
    Ok(())
}

/// 지연 합산 재구성의 CPU 구현(PRC-02).
///
/// 복셀마다 모든 송수신 쌍의 해석 신호를 지연 시각에서 읽어 더하고 크기를 구한다.
/// 표본 사이는 선형 보간하고, 소자 지향성은 측정면 법선과 이루는 각의 코사인으로 준다.
/// 계산은 GPU 셰이더와 같은 32 bit 실수로 한다.
pub fn reconstruct_cpu(
    frame: &AnalyticFrame,
    geometry: &ProbeGeometry,
    calibration: &Calibration,
    grid: &VolumeGrid,
) -> Result<Volume, ArrayError> {
    check_pairs(frame.n_pairs(), geometry)?;
    let elements: Vec<[f32; 3]> = geometry
        .elements()
        .iter()
        .map(|e| {
            [
                e.position.x.value() as f32,
                e.position.y.value() as f32,
                e.position.z.value() as f32,
            ]
        })
        .collect();
    let pairs: Vec<[usize; 2]> = geometry
        .pair_list()
        .iter()
        .map(|p| [usize::from(p.tx), usize::from(p.rx)])
        .collect();

    let n = frame.n_samples() as usize;
    let last = n as f32 - 1.0;
    let inv_cs = (1.0 / calibration.velocity().value()) as f32;
    let zero = calibration.zero_time().value() as f32;
    let fs = frame.sample_rate().value() as f32;
    let voxel = grid.voxel().value() as f32;
    let origin = grid.origin();
    let origin = [
        origin.x.value() as f32,
        origin.y.value() as f32,
        origin.z.value() as f32,
    ];
    let (nx, ny) = (grid.nx() as usize, grid.ny() as usize);
    let iq = frame.iq();

    let mut data = vec![0.0f32; grid.voxel_count()];
    data.par_chunks_mut(nx * ny)
        .enumerate()
        .for_each(|(iz, slice)| {
            let z = origin[2] + iz as f32 * voxel;
            for iy in 0..ny {
                let y = origin[1] + iy as f32 * voxel;
                for ix in 0..nx {
                    let x = origin[0] + ix as f32 * voxel;
                    let mut acc = [0.0f32; 2];
                    for (p, pair) in pairs.iter().enumerate() {
                        let (e, q) = (elements[pair[0]], elements[pair[1]]);
                        let de = [x - e[0], y - e[1], z - e[2]];
                        let dq = [x - q[0], y - q[1], z - q[2]];
                        let le = (de[0] * de[0] + de[1] * de[1] + de[2] * de[2]).sqrt();
                        let lq = (dq[0] * dq[0] + dq[1] * dq[1] + dq[2] * dq[2]).sqrt();
                        let s = (zero + (le + lq) * inv_cs) * fs;
                        if s >= 0.0 && s < last {
                            let i = s as usize;
                            let f = s - i as f32;
                            let (a, b) = (iq[p * n + i], iq[p * n + i + 1]);
                            let w = (de[2] / le.max(1.0e-6)) * (dq[2] / lq.max(1.0e-6));
                            acc[0] += w * (a[0] + (b[0] - a[0]) * f);
                            acc[1] += w * (a[1] + (b[1] - a[1]) * f);
                        }
                    }
                    slice[iy * nx + ix] = (acc[0] * acc[0] + acc[1] * acc[1]).sqrt();
                }
            }
        });
    Ok(Volume::new(*grid, data)?)
}

#[cfg(test)]
mod tests {
    use contomo_core::{Hertz, Meters, Position, WaveMode};

    use super::*;

    const FS: Hertz = Hertz::new(1.0e6);
    const N: usize = 1024;

    fn linear() -> ProbeGeometry {
        ProbeGeometry::linear(
            8,
            Meters::from_mm(30.0),
            WaveMode::Shear,
            Hertz::from_khz(50.0),
        )
        .unwrap()
    }

    fn calibration() -> Calibration {
        Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(16.0)).unwrap()
    }

    /// 점 반사체 하나의 에코만 든 원시 프레임
    fn point_frame(geometry: &ProbeGeometry, target: Position) -> RawFrame {
        let cal = calibration();
        let mut samples = Vec::new();
        for pair in geometry.pair_list() {
            let e = geometry.elements()[usize::from(pair.tx)].position;
            let q = geometry.elements()[usize::from(pair.rx)].position;
            let path = e.distance_to(target) + target.distance_to(q);
            let arrival = (cal.zero_time() + path / cal.velocity()).value();
            samples.extend((0..N).map(|i| {
                let dt = i as f64 / FS.value() - arrival;
                let burst = 4000.0
                    * (-0.5 * (dt * 50.0e3).powi(2)).exp()
                    * (std::f64::consts::TAU * 50.0e3 * dt).cos();
                burst.round() as i16
            }));
        }
        RawFrame::new(0, geometry.pair_count() as u32, N as u32, FS, samples).unwrap()
    }

    fn params() -> FrameParams {
        FrameParams {
            band: PreprocessParams::around(Hertz::from_khz(50.0)),
            direct_mute: None,
        }
    }

    #[test]
    fn prc_01_frame_preprocessing_matches_the_single_trace_path() {
        let geometry = linear();
        let target = Position {
            x: Meters::from_mm(20.0),
            y: Meters::ZERO,
            z: Meters::from_mm(250.0),
        };
        let raw = point_frame(&geometry, target);
        let frame = preprocess_frame(&raw, &geometry, &params()).unwrap();
        assert_eq!((frame.n_pairs(), frame.n_samples()), (28, N as u32));

        let mut single = Preprocessor::new(N, FS, &params().band).unwrap();
        for pair in [0u32, 13, 27] {
            let expected = single.process(raw.pair(pair).unwrap()).unwrap();
            for (got, want) in frame.pair(pair).unwrap().iter().zip(expected.analytic()) {
                assert!((f64::from(got[0]) - want.re).abs() < 1e-2);
                assert!((f64::from(got[1]) - want.im).abs() < 1e-2);
            }
        }
    }

    #[test]
    fn prc_01_direct_mute_ends_later_for_wider_pairs() {
        let geometry = linear();
        // 전 구간에 같은 크기의 톤을 넣어 억제 창만 보이게 한다
        let tone: Vec<i16> = (0..N)
            .map(|i| (3000.0 * (std::f64::consts::TAU * 0.05 * i as f64).sin()).round() as i16)
            .collect();
        let samples: Vec<i16> = (0..28).flat_map(|_| tone.clone()).collect();
        let raw = RawFrame::new(0, 28, N as u32, FS, samples).unwrap();
        let muted = FrameParams {
            direct_mute: Some(DirectMute {
                velocity: MetersPerSecond::new(3000.0),
                zero_time: Seconds::from_micros(10.0),
                tail: Seconds::from_micros(40.0),
                taper: Seconds::from_micros(20.0),
            }),
            ..params()
        };
        let frame = preprocess_frame(&raw, &geometry, &muted).unwrap();
        // 0번 쌍은 간격 30 mm: 10 + 10 + 40 = 60 µs까지 0, 80 µs부터 그대로
        let near = frame.envelope(0).unwrap();
        assert!(near[..=60].iter().all(|v| *v == 0.0));
        assert!(near[200] > 2500.0);
        // 6번 쌍(0번과 7번 소자)은 간격 210 mm: 10 + 70 + 40 = 120 µs까지 0
        let far = frame.envelope(6).unwrap();
        assert!(far[..=120].iter().all(|v| *v == 0.0));
        assert!(far[100] == 0.0 && near[100] > 2500.0);
    }

    #[test]
    fn prc_01_muting_afterwards_gives_the_same_frame_as_muting_while_preprocessing() {
        let geometry = linear();
        let target = Position {
            x: Meters::from_mm(20.0),
            y: Meters::ZERO,
            z: Meters::from_mm(40.0),
        };
        let raw = point_frame(&geometry, target);
        let mute = DirectMute {
            velocity: MetersPerSecond::new(2700.0),
            zero_time: Seconds::from_micros(16.0),
            tail: Seconds::from_micros(30.0),
            taper: Seconds::from_micros(20.0),
        };
        let at_once = preprocess_frame(
            &raw,
            &geometry,
            &FrameParams {
                direct_mute: Some(mute),
                ..params()
            },
        )
        .unwrap();
        let mut later = preprocess_frame(&raw, &geometry, &params()).unwrap();
        assert_ne!(later, at_once);
        mute_direct(&mut later, &geometry, &mute).unwrap();
        for (a, b) in later.iq().iter().zip(at_once.iq()) {
            assert!((a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3);
        }
    }

    #[test]
    fn prc_02_point_reflector_is_found_within_one_voxel() {
        let geometry = linear();
        let grid = VolumeGrid::covering(
            Meters::from_mm(300.0),
            Meters::from_mm(10.0),
            Meters::from_mm(400.0),
            Meters::from_mm(5.0),
        )
        .unwrap();
        for wanted in [[40u32, 0, 50], [22, 1, 30], [30, 0, 70]] {
            let target = grid.position(wanted[0], wanted[1], wanted[2]);
            // 선형 어레이는 Y 방향을 가르지 못하므로 반사체를 어레이의 평면에 둔다
            let target = Position {
                y: Meters::ZERO,
                ..target
            };
            let raw = point_frame(&geometry, target);
            let frame = preprocess_frame(&raw, &geometry, &params()).unwrap();
            let volume = reconstruct_cpu(&frame, &geometry, &calibration(), &grid).unwrap();
            let found = volume.peak();
            assert!(found[0].abs_diff(wanted[0]) <= 1, "{wanted:?} → {found:?}");
            assert!(found[2].abs_diff(wanted[2]) <= 1, "{wanted:?} → {found:?}");
        }
    }

    #[test]
    fn prc_02_pair_count_must_match_the_geometry() {
        let geometry = linear();
        let raw = RawFrame::new(0, 3, 16, FS, vec![0; 48]).unwrap();
        assert_eq!(
            preprocess_frame(&raw, &geometry, &params()),
            Err(ArrayError::PairCountMismatch {
                frame: 3,
                geometry: 28
            })
        );
    }
}
