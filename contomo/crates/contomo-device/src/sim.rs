//! 시뮬레이터(DEV-01).
//!
//! 가상 시편에서 원시 파형을 합성한다. 실제 장치 없이 재구성, 교정, 화면을 개발하고
//! 시험하는 데 쓴다. 파동 방정식을 푸는 것이 아니라 도달 시각에 톤버스트를 놓는
//! 기하 모델이다.
//!
//! - 저면: 거울상 소자에서 온 것으로 본다.
//! - 점 반사체: 송신 소자에서 반사체를 거쳐 수신 소자로 간다.
//! - 원통(축이 Y 방향): 표면 위에서 경로가 가장 짧은 점에서 반사한다.
//! - 표면 직접파: 소자 사이를 측정면을 따라 간다. 자동 교정(CAL-03)이 이것을 쓴다.
//! - 표면 균열: 균열을 가로지르는 직접파는 균열 끝을 돌아가느라 늦고 약해진다.

use std::f64::consts::{PI, TAU};
use std::time::{Duration, Instant};

use contomo_core::{
    Hertz, Meters, MetersPerSecond, Position, ProbeGeometry, RawFrame, ScanPlacement, Seconds,
    WaveMode,
};

use crate::{
    AcqMode, AcquisitionLimits, AcquisitionParams, Device, DeviceError, DeviceInfo, Health,
};

/// 표본화 주파수와 쌍마다의 표본 수(설계 문서 4.3절의 가정)
const SAMPLE_RATE: Hertz = Hertz::new(1.0e6);
const N_SAMPLES: u32 = 2048;
/// 소자 간격
const PITCH: Meters = Meters::new(0.030);
/// 이득 40 dB에서 깊이 300 mm의 저면 에코가 내는 진폭[표본값]
const BACKWALL_AMPLITUDE: f64 = 3000.0;
/// 이득 40 dB에서 간격 30 mm의 직접파가 내는 진폭[표본값]
const DIRECT_AMPLITUDE: f64 = 9000.0;

/// 흉내 내는 장치의 종류
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimProbe {
    /// 탐촉자 한 쌍
    SinglePair,
    /// 선형 12소자, 66쌍
    Linear12,
    /// 4 × 8 행렬, 496쌍
    Matrix4x8,
}

impl SimProbe {
    fn geometry(self) -> ProbeGeometry {
        let freq = Hertz::new(50.0e3);
        // 소자 수와 간격이 상수여서 실패하지 않는다. 실패하면 탐촉자 한 쌍으로 대신한다.
        let single = ProbeGeometry::single_pair(PITCH, WaveMode::Shear, freq);
        match self {
            Self::SinglePair => single,
            Self::Linear12 => {
                ProbeGeometry::linear(12, PITCH, WaveMode::Shear, freq).unwrap_or(single)
            }
            Self::Matrix4x8 => {
                ProbeGeometry::matrix(8, 4, PITCH, PITCH, WaveMode::Shear, freq).unwrap_or(single)
            }
        }
    }

    fn model(self) -> &'static str {
        match self {
            Self::SinglePair => "시뮬레이터(탐촉자 한 쌍)",
            Self::Linear12 => "시뮬레이터(선형 12소자)",
            Self::Matrix4x8 => "시뮬레이터(행렬 32소자)",
        }
    }
}

/// 반사체
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reflector {
    /// 평평한 저면
    BackWall { depth: Meters },
    /// 점 반사체. `strength`는 저면에 대한 상대 세기다.
    Point { position: Position, strength: f64 },
    /// 축이 Y 방향인 원통(철근, 덕트). `x`와 `z`는 축의 위치다.
    Cylinder {
        x: Meters,
        z: Meters,
        radius: Meters,
        strength: f64,
    },
}

/// 측정면의 균열. `x`에서 Y 방향으로 나 있다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceCrack {
    pub x: Meters,
    pub depth: Meters,
}

/// 가상 시편
#[derive(Clone, Debug, PartialEq)]
pub struct SimScene {
    pub velocity: MetersPerSecond,
    /// 송신 트리거부터 파가 나가기까지의 지연. 교정의 영점 시간이 이 값이다.
    pub zero_time: Seconds,
    pub reflectors: Vec<Reflector>,
    /// 평균하지 않은 한 번 수집의 잡음[표본값, 이득 40 dB 기준]
    pub noise_rms: f64,
    pub crack: Option<SurfaceCrack>,
    /// 접촉이 떨어졌거나 고장 난 소자의 번호. 이 소자가 낀 쌍에는 잡음만 나온다(DEV-07).
    pub dead_elements: Vec<u16>,
}

impl Default for SimScene {
    /// 두께 300 mm의 벽에 점 반사체 하나와 철근 하나가 든 시편
    fn default() -> Self {
        Self {
            velocity: MetersPerSecond::new(2700.0),
            zero_time: Seconds::new(16.0e-6),
            reflectors: vec![
                Reflector::BackWall {
                    depth: Meters::new(0.300),
                },
                Reflector::Point {
                    position: Position {
                        x: Meters::new(0.060),
                        y: Meters::new(0.010),
                        z: Meters::new(0.150),
                    },
                    strength: 0.5,
                },
                Reflector::Cylinder {
                    x: Meters::new(-0.080),
                    z: Meters::new(0.100),
                    radius: Meters::new(0.008),
                    strength: 0.6,
                },
            ],
            noise_rms: 30.0,
            crack: None,
            dead_elements: Vec::new(),
        }
    }
}

/// 실행할 때마다 같은 값이 나오는 난수(xorshift64*)
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// 평균 0, 표준편차 1에 가까운 값. 균등 난수 넷의 합이다.
    fn normal(&mut self) -> f64 {
        let mut sum = 0.0;
        for _ in 0..4 {
            sum += (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
        }
        // 균등 난수 하나의 분산은 1/12이므로 넷의 합의 표준편차는 sqrt(1/3)이다
        sum * 3.0_f64.sqrt()
    }
}

/// 시뮬레이터 장치
pub struct SimDevice {
    info: DeviceInfo,
    scene: SimScene,
    params: AcquisitionParams,
    period: Duration,
    mode: Option<AcqMode>,
    seq: u64,
    last_sent: Option<Instant>,
    rng: Rng,
    /// 시편 위에서 탐촉자를 댄 자리. 반사체의 좌표는 시편 기준이다.
    placement: Option<ScanPlacement>,
}

fn xyz(p: Position) -> [f64; 3] {
    [p.x.value(), p.y.value(), p.z.value()]
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

impl SimDevice {
    pub fn new(probe: SimProbe, scene: SimScene) -> Self {
        Self {
            info: DeviceInfo {
                model: probe.model().to_owned(),
                firmware: env!("CARGO_PKG_VERSION").to_owned(),
                geometry: probe.geometry(),
                sample_rate: SAMPLE_RATE,
                n_samples: N_SAMPLES,
                limits: AcquisitionLimits::default(),
            },
            scene,
            params: AcquisitionParams::default(),
            period: Duration::from_millis(100),
            mode: None,
            seq: 0,
            last_sent: None,
            rng: Rng(0x9E37_79B9_7F4A_7C15),
            placement: None,
        }
    }

    /// 탐촉자를 시편 위의 다른 자리로 옮긴다. 격자 스캔을 흉내 낼 때 쓴다. `None`이면 시편의
    /// 원점에 돌리지 않고 댄 것이다.
    pub fn set_placement(&mut self, placement: Option<ScanPlacement>) {
        self.placement = placement;
    }

    pub fn placement(&self) -> Option<ScanPlacement> {
        self.placement
    }

    /// 소자의 탐촉자 기준 좌표를 시편 기준 좌표로 바꾼다.
    fn in_specimen(&self, local: [f64; 3]) -> [f64; 3] {
        let Some(at) = self.placement else {
            return local;
        };
        let (sin, cos) = f64::from(at.rotation_deg).to_radians().sin_cos();
        [
            at.x.value() + local[0] * cos - local[1] * sin,
            at.y.value() + local[0] * sin + local[1] * cos,
            local[2],
        ]
    }

    /// 장치가 받는 수집 조건의 범위를 좁힌다. 화면이 범위를 따르는지 시험할 때 쓴다.
    pub fn with_limits(mut self, limits: AcquisitionLimits) -> Self {
        self.info.limits = limits;
        self
    }

    pub fn scene(&self) -> &SimScene {
        &self.scene
    }

    pub fn scene_mut(&mut self) -> &mut SimScene {
        &mut self.scene
    }

    pub fn params(&self) -> &AcquisitionParams {
        &self.params
    }

    /// 초당 내보내는 프레임 수를 정한다.
    pub fn set_rate(&mut self, rate_hz: f64) -> Result<(), DeviceError> {
        if !(rate_hz.is_finite() && rate_hz > 0.0) {
            return Err(DeviceError::BadRate(rate_hz.to_string()));
        }
        self.period = Duration::from_secs_f64(1.0 / rate_hz);
        Ok(())
    }

    /// 송신 소자에서 수신 소자까지의 에코 목록. `(도달 시각[s], 진폭[표본값])`이다.
    fn echoes(&self, tx: [f64; 3], rx: [f64; 3]) -> Vec<(f64, f64)> {
        let velocity = self.scene.velocity.value();
        let zero = self.scene.zero_time.value();
        let mut echoes = Vec::with_capacity(self.scene.reflectors.len() + 1);

        // 표면 직접파. 같은 소자로 쏘고 받는 쌍에는 없다.
        let spacing = dist(tx, rx);
        if spacing > 0.0 {
            let (mut path, mut amplitude) = (spacing, DIRECT_AMPLITUDE * PITCH.value() / spacing);
            if let Some(crack) = self.scene.crack {
                let x = crack.x.value();
                let crosses = (tx[0] - x) * (rx[0] - x) < 0.0;
                if crosses {
                    // 균열과 만나는 점에서 균열 끝까지 내려갔다 올라온다
                    let t = (x - tx[0]) / (rx[0] - tx[0]);
                    let meet = [x, tx[1] + t * (rx[1] - tx[1]), crack.depth.value()];
                    path = dist(tx, meet) + dist(meet, rx);
                    amplitude *= 0.3;
                }
            }
            echoes.push((zero + path / velocity, amplitude));
        }

        for reflector in &self.scene.reflectors {
            match *reflector {
                Reflector::BackWall { depth } => {
                    let mirror = [rx[0], rx[1], 2.0 * depth.value() - rx[2]];
                    let path = dist(tx, mirror);
                    echoes.push((zero + path / velocity, BACKWALL_AMPLITUDE * 0.6 / path));
                }
                Reflector::Point { position, strength } => {
                    let p = xyz(position);
                    let (a, b) = (dist(tx, p), dist(p, rx));
                    let spread = 0.09 / (a * b).max(1.0e-9);
                    echoes.push((
                        zero + (a + b) / velocity,
                        BACKWALL_AMPLITUDE * strength * spread,
                    ));
                }
                Reflector::Cylinder {
                    x,
                    z,
                    radius,
                    strength,
                } => {
                    // 두 소자의 가운데 Y에서, 원통 둘레 위 경로가 가장 짧은 점을 찾는다
                    let y = 0.5 * (tx[1] + rx[1]);
                    let best = (0..64)
                        .map(|k| {
                            let angle = PI + PI * f64::from(k) / 63.0;
                            let p = [
                                x.value() + radius.value() * angle.cos(),
                                y,
                                z.value() + radius.value() * angle.sin(),
                            ];
                            (dist(tx, p), dist(p, rx))
                        })
                        .min_by(|a, b| (a.0 + a.1).total_cmp(&(b.0 + b.1)));
                    if let Some((a, b)) = best {
                        let spread = 0.3 / (a + b).max(1.0e-9);
                        echoes.push((
                            zero + (a + b) / velocity,
                            BACKWALL_AMPLITUDE * strength * spread,
                        ));
                    }
                }
            }
        }
        echoes
    }

    /// 한 프레임을 합성한다. 시간을 맞추지 않고 바로 돌려준다.
    pub fn synthesize(&mut self) -> Result<RawFrame, DeviceError> {
        let geometry = &self.info.geometry;
        let pairs = geometry.pair_list();
        let n = N_SAMPLES as usize;
        let fs = SAMPLE_RATE.value();
        let f0 = self.params.frequency.value();
        // 송신 반주기 수가 늘면 펄스가 길어진다
        let sigma = (0.4 + 0.3 * f64::from(self.params.half_cycles)) / f0;
        let window = (4.0 * sigma * fs).ceil() as i64;
        let gain = 10f64.powf((f64::from(self.params.gain_db) - 40.0) / 20.0);
        let noise = self.scene.noise_rms / f64::from(self.params.averages.max(1)).sqrt();
        let (slope, delay) = (
            f64::from(self.params.tgc_slope_db_per_us),
            self.params.tgc_delay.value(),
        );

        let mut samples = Vec::with_capacity(pairs.len() * n);
        let mut trace = vec![0.0f64; n];
        for pair in &pairs {
            let tx = self.in_specimen(xyz(geometry.elements()[usize::from(pair.tx)].position));
            let rx = self.in_specimen(xyz(geometry.elements()[usize::from(pair.rx)].position));
            trace.fill(0.0);
            let dead = self.scene.dead_elements.contains(&pair.tx)
                || self.scene.dead_elements.contains(&pair.rx);
            let echoes = if dead {
                Vec::new()
            } else {
                self.echoes(tx, rx)
            };
            for (arrival, amplitude) in echoes {
                let center = (arrival * fs).round() as i64;
                let lo = (center - window).max(0);
                let hi = (center + window).min(n as i64 - 1);
                for k in lo..=hi {
                    let dt = k as f64 / fs - arrival;
                    let envelope = (-0.5 * (dt / sigma).powi(2)).exp();
                    trace[k as usize] += amplitude * envelope * (TAU * f0 * dt).cos();
                }
            }
            for (k, value) in trace.iter().enumerate() {
                let t = k as f64 / fs;
                // 아날로그 시간이득보정: 지연 뒤부터 dB/µs로 올린다
                let tgc = 10f64.powf(slope * ((t - delay) * 1.0e6).max(0.0) / 20.0);
                let v = (value + noise * self.rng.normal()) * gain * tgc;
                samples.push(v.round().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16);
            }
        }

        let seq = self.seq;
        self.seq += 1;
        RawFrame::new(seq, pairs.len() as u32, N_SAMPLES, SAMPLE_RATE, samples)
            .map(|frame| frame.with_gain_db(self.params.gain_db))
            .map_err(|e| DeviceError::Internal(contomo_core::Message::of(&e)))
    }
}
impl Device for SimDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn configure(&mut self, params: &AcquisitionParams) -> Result<(), DeviceError> {
        self.info.limits.check(params)?;
        self.params = *params;
        Ok(())
    }

    fn start(&mut self, mode: AcqMode) -> Result<(), DeviceError> {
        self.mode = Some(mode);
        self.last_sent = None;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.mode = None;
        Ok(())
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<RawFrame, DeviceError> {
        let mode = self.mode.ok_or(DeviceError::NotStarted)?;
        if let Some(last) = self.last_sent {
            let wait = self.period.saturating_sub(last.elapsed());
            if wait > timeout {
                std::thread::sleep(timeout);
                return Err(DeviceError::Timeout);
            }
            std::thread::sleep(wait);
        }
        let frame = self.synthesize()?;
        self.last_sent = Some(Instant::now());
        if mode == AcqMode::Single {
            self.mode = None;
        }
        Ok(frame)
    }

    fn health(&mut self) -> Result<Health, DeviceError> {
        Ok(Health {
            battery_percent: Some(100.0),
            temperature_c: Some(25.0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 쌍 하나의 파형에서 절댓값이 가장 큰 표본의 시각[µs]. `from_us`부터 찾는다.
    fn peak_us(frame: &RawFrame, pair: u32, from_us: f64) -> f64 {
        let trace = frame.pair(pair).unwrap();
        let start = from_us as usize;
        let (index, _) = trace[start..]
            .iter()
            .enumerate()
            .max_by_key(|(_, v)| v.unsigned_abs())
            .unwrap();
        (start + index) as f64
    }

    fn quiet_scene(reflectors: Vec<Reflector>) -> SimScene {
        SimScene {
            reflectors,
            noise_rms: 0.0,
            ..SimScene::default()
        }
    }

    #[test]
    fn dev_01_three_probe_kinds_give_frames_of_the_right_shape() {
        for (probe, pairs, elements) in [
            (SimProbe::SinglePair, 1, 2),
            (SimProbe::Linear12, 66, 12),
            (SimProbe::Matrix4x8, 496, 32),
        ] {
            let mut device = SimDevice::new(probe, SimScene::default());
            assert_eq!(device.info().geometry.elements().len(), elements);
            let frame = device.synthesize().unwrap();
            assert_eq!(frame.n_pairs(), pairs, "{probe:?}");
            assert_eq!(frame.n_samples(), 2048);
            assert_eq!(frame.sample_rate(), Hertz::new(1.0e6));
            assert!(frame.samples().iter().any(|&s| s != 0));
            assert_eq!(device.synthesize().unwrap().seq(), 1);
        }
    }

    #[test]
    fn dev_01_backwall_echo_arrives_at_the_mirror_path_time() {
        let scene = quiet_scene(vec![Reflector::BackWall {
            depth: Meters::new(0.300),
        }]);
        let mut device = SimDevice::new(SimProbe::SinglePair, scene);
        let frame = device.synthesize().unwrap();
        // 간격 30 mm, 깊이 300 mm: 경로 sqrt(0.03² + 0.6²) = 600.75 mm → 222.5 µs + 영점 16 µs
        let expected = 16.0 + 600.75 / 2.7;
        let found = peak_us(&frame, 0, 100.0);
        assert!((found - expected).abs() <= 1.0, "{found} vs {expected}");
    }

    #[test]
    fn dev_01_point_and_cylinder_echoes_follow_their_geometry() {
        let point = Position {
            x: Meters::new(0.0),
            y: Meters::new(0.0),
            z: Meters::new(0.200),
        };
        let mut device = SimDevice::new(
            SimProbe::SinglePair,
            quiet_scene(vec![Reflector::Point {
                position: point,
                strength: 1.0,
            }]),
        );
        // 소자는 x = ±15 mm: 경로 2·sqrt(15² + 200²) = 401.12 mm → 148.6 µs + 16 µs
        let found = peak_us(&device.synthesize().unwrap(), 0, 100.0);
        assert!((found - (16.0 + 401.12 / 2.7)).abs() <= 1.0, "{found}");

        // 원통은 소자 쪽으로 반지름만큼 가까운 면에서 반사한다
        let mut device = SimDevice::new(
            SimProbe::SinglePair,
            quiet_scene(vec![Reflector::Cylinder {
                x: Meters::new(0.0),
                z: Meters::new(0.200),
                radius: Meters::new(0.020),
                strength: 1.0,
            }]),
        );
        let near = 2.0 * (15.0f64.powi(2) + 180.0f64.powi(2)).sqrt();
        let found = peak_us(&device.synthesize().unwrap(), 0, 100.0);
        assert!((found - (16.0 + near / 2.7)).abs() <= 1.5, "{found}");
    }

    #[test]
    fn dev_01_moving_the_probe_over_the_specimen_changes_what_it_sees() {
        // 시편 좌표 (500, 200) mm 아래 200 mm에 점 반사체가 있다
        let scene = quiet_scene(vec![Reflector::Point {
            position: Position {
                x: Meters::new(0.500),
                y: Meters::new(0.200),
                z: Meters::new(0.200),
            },
            strength: 1.0,
        }]);
        let mut device = SimDevice::new(SimProbe::SinglePair, scene);
        let at = |x_mm: f64, y_mm: f64, rotation_deg: f32| ScanPlacement {
            x: Meters::from_mm(x_mm),
            y: Meters::from_mm(y_mm),
            rotation_deg,
        };
        // 경로[mm]에서 도달 시각[µs]
        let expected = |a: f64, b: f64| 16.0 + (a + b) / 2.7;
        let hyp = |dx: f64, dy: f64| (dx * dx + dy * dy + 200.0f64 * 200.0).sqrt();

        // 바로 위에 대면 원점에 둔 반사체를 원점에서 보는 것과 같다
        device.set_placement(Some(at(500.0, 200.0, 0.0)));
        assert_eq!(device.placement(), Some(at(500.0, 200.0, 0.0)));
        let found = peak_us(&device.synthesize().unwrap(), 0, 100.0);
        assert!(
            (found - expected(hyp(15.0, 0.0), hyp(15.0, 0.0))).abs() <= 1.0,
            "{found}"
        );

        // X로 100 mm 옮기면 소자가 115 mm, 85 mm 떨어진다
        device.set_placement(Some(at(600.0, 200.0, 0.0)));
        let found = peak_us(&device.synthesize().unwrap(), 0, 100.0);
        assert!(
            (found - expected(hyp(115.0, 0.0), hyp(85.0, 0.0))).abs() <= 1.0,
            "{found}"
        );

        // 그 자리에서 90도 돌리면 두 소자가 Y로 ±15 mm에 놓인다
        device.set_placement(Some(at(600.0, 200.0, 90.0)));
        let found = peak_us(&device.synthesize().unwrap(), 0, 100.0);
        assert!(
            (found - expected(hyp(100.0, 15.0), hyp(100.0, 15.0))).abs() <= 1.0,
            "{found}"
        );
    }

    #[test]
    fn dev_01_velocity_and_noise_can_be_set() {
        let wall = Reflector::BackWall {
            depth: Meters::new(0.300),
        };
        let mut slow = quiet_scene(vec![wall]);
        slow.velocity = MetersPerSecond::new(2000.0);
        let mut device = SimDevice::new(SimProbe::SinglePair, slow);
        let found = peak_us(&device.synthesize().unwrap(), 0, 150.0);
        assert!((found - (16.0 + 600.75 / 2.0)).abs() <= 1.0, "{found}");

        // 잡음을 넣으면 에코가 없는 구간의 값이 0이 아니게 되고, 평균하면 줄어든다
        let rms = |device: &mut SimDevice| {
            let frame = device.synthesize().unwrap();
            let tail = &frame.pair(0).unwrap()[1500..];
            (tail.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / tail.len() as f64).sqrt()
        };
        device.scene_mut().noise_rms = 200.0;
        device
            .configure(&AcquisitionParams {
                averages: 1,
                ..AcquisitionParams::default()
            })
            .unwrap();
        let single = rms(&mut device);
        assert!((single - 200.0).abs() < 40.0, "{single}");
        device
            .configure(&AcquisitionParams {
                averages: 64,
                ..AcquisitionParams::default()
            })
            .unwrap();
        let averaged = rms(&mut device);
        assert!((averaged - 25.0).abs() < 8.0, "{averaged}");
    }

    #[test]
    fn dev_01_direct_wave_is_delayed_across_a_crack() {
        let mut device = SimDevice::new(SimProbe::Linear12, quiet_scene(vec![]));
        // 0번과 1번 소자(x = -165, -135 mm) 사이의 직접파: 30 mm → 11.1 µs + 16 µs
        let clean = peak_us(&device.synthesize().unwrap(), 0, 0.0);
        assert!((clean - (16.0 + 30.0 / 2.7)).abs() <= 1.0, "{clean}");

        device.scene_mut().crack = Some(SurfaceCrack {
            x: Meters::new(-0.150),
            depth: Meters::new(0.030),
        });
        // 균열 끝을 돌아가는 경로: 2·sqrt(15² + 30²) = 67.08 mm
        let cracked = peak_us(&device.synthesize().unwrap(), 0, 0.0);
        assert!((cracked - (16.0 + 67.08 / 2.7)).abs() <= 1.0, "{cracked}");
        // 균열을 가로지르지 않는 쌍(1번과 2번 소자)은 그대로다. 66쌍 가운데 11번째다.
        let untouched = peak_us(&device.synthesize().unwrap(), 11, 0.0);
        assert!((untouched - clean).abs() <= 1.0, "{untouched}");
    }

    #[test]
    fn dev_01_gain_and_limits_are_applied() {
        let scene = quiet_scene(vec![Reflector::BackWall {
            depth: Meters::new(0.300),
        }]);
        let mut device = SimDevice::new(SimProbe::SinglePair, scene);
        let peak = |device: &mut SimDevice| {
            let frame = device.synthesize().unwrap();
            frame.pair(0).unwrap()[150..]
                .iter()
                .map(|v| v.unsigned_abs())
                .max()
                .unwrap()
        };
        let base = f64::from(peak(&mut device));
        device
            .configure(&AcquisitionParams {
                gain_db: 46.0,
                ..AcquisitionParams::default()
            })
            .unwrap();
        let louder = f64::from(peak(&mut device));
        assert!((louder / base - 1.995).abs() < 0.05, "{louder} / {base}");

        // 이득이 너무 크면 16 bit에서 잘린다
        device
            .configure(&AcquisitionParams {
                gain_db: 80.0,
                ..AcquisitionParams::default()
            })
            .unwrap();
        assert_eq!(peak(&mut device), 32768);

        // 장치의 범위를 벗어난 조건은 받지 않고 앞의 조건을 유지한다
        let mut narrow = SimDevice::new(SimProbe::SinglePair, SimScene::default()).with_limits(
            AcquisitionLimits {
                gain_db: (20.0, 60.0),
                ..AcquisitionLimits::default()
            },
        );
        let rejected = narrow.configure(&AcquisitionParams {
            gain_db: 70.0,
            ..AcquisitionParams::default()
        });
        assert!(matches!(rejected, Err(DeviceError::OutOfRange(_))));
        assert_eq!(narrow.params().gain_db, 40.0);
    }

    #[test]
    fn dev_01_frames_come_at_the_set_rate() {
        let mut device = SimDevice::new(SimProbe::SinglePair, SimScene::default());
        device.set_rate(100.0).unwrap();
        let wait = Duration::from_secs(5);
        assert_eq!(device.next_frame(wait), Err(DeviceError::NotStarted));
        device.start(AcqMode::Continuous).unwrap();
        let started = Instant::now();
        for expected in 0..4 {
            assert_eq!(device.next_frame(wait).unwrap().seq(), expected);
        }
        assert!(started.elapsed() >= Duration::from_millis(30));
        device.stop().unwrap();
        assert_eq!(device.next_frame(wait), Err(DeviceError::NotStarted));
        assert!(device.health().unwrap().battery_percent.is_some());
    }
}
