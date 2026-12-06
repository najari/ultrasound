//! 파일 재생 장치(DEV-02).
//!
//! 저장한 프로젝트나 가져온 데이터의 프레임을 순서대로, 정한 속도에 맞춰 내보낸다.

use std::time::{Duration, Instant};

use contomo_core::{ProbeGeometry, RawFrame};

use crate::{AcqMode, AcquisitionParams, Device, DeviceError, DeviceInfo, Health};

/// 파일 재생 장치
pub struct ReplayDevice {
    info: DeviceInfo,
    frames: Vec<RawFrame>,
    /// 다음에 내보낼 프레임의 번호
    position: usize,
    period: Duration,
    mode: Option<AcqMode>,
    paused: bool,
    /// 끝까지 가면 처음으로 돌아가는가
    looping: bool,
    last_sent: Option<Instant>,
}

impl ReplayDevice {
    /// `rate_hz`는 초당 내보내는 프레임 수다.
    pub fn new(
        frames: Vec<RawFrame>,
        geometry: ProbeGeometry,
        rate_hz: f64,
    ) -> Result<Self, DeviceError> {
        let first = frames.first().ok_or(DeviceError::Empty)?;
        let shape = (first.n_pairs(), first.n_samples(), first.sample_rate());
        if let Some(index) = frames
            .iter()
            .position(|f| (f.n_pairs(), f.n_samples(), f.sample_rate()) != shape)
        {
            return Err(DeviceError::MixedShapes { index });
        }
        if first.n_pairs() as usize != geometry.pair_count() {
            return Err(DeviceError::PairCountMismatch {
                frame: first.n_pairs(),
                geometry: geometry.pair_count(),
            });
        }
        let info = DeviceInfo {
            model: "파일 재생".to_owned(),
            firmware: String::new(),
            geometry,
            sample_rate: first.sample_rate(),
            n_samples: first.n_samples(),
            limits: crate::AcquisitionLimits::default(),
        };
        let mut device = Self {
            info,
            frames,
            position: 0,
            period: Duration::ZERO,
            mode: None,
            paused: false,
            looping: false,
            last_sent: None,
        };
        device.set_rate(rate_hz)?;
        Ok(device)
    }

    /// 재생 속도를 바꾼다.
    pub fn set_rate(&mut self, rate_hz: f64) -> Result<(), DeviceError> {
        if !(rate_hz.is_finite() && rate_hz > 0.0) {
            return Err(DeviceError::BadRate(rate_hz.to_string()));
        }
        self.period = Duration::from_secs_f64(1.0 / rate_hz);
        Ok(())
    }

    /// 끝까지 간 뒤 처음부터 되풀이할지 정한다.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    /// 일시 정지. 다음 프레임의 차례는 그대로 둔다.
    pub fn pause(&mut self) {
        self.paused = true;
    }

    /// 일시 정지를 푼다.
    pub fn resume(&mut self) {
        self.paused = false;
        // 쉰 시간만큼 한꺼번에 내보내지 않도록 다음 프레임부터 다시 간격을 잰다
        self.last_sent = None;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// 처음부터 다시
    pub fn rewind(&mut self) {
        self.seek(0);
    }

    /// 다음에 내보낼 프레임을 정한다. 범위를 넘으면 끝으로 간다.
    pub fn seek(&mut self, position: usize) {
        self.position = position.min(self.frames.len());
        self.last_sent = None;
    }

    /// 다음에 내보낼 프레임의 번호
    pub fn position(&self) -> usize {
        self.position
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

impl Device for ReplayDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    /// 저장한 데이터의 수집 조건은 바꿀 수 없다.
    fn configure(&mut self, _params: &AcquisitionParams) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported("저장한 데이터의 수집 조건"))
    }

    fn start(&mut self, mode: AcqMode) -> Result<(), DeviceError> {
        self.mode = Some(mode);
        self.paused = false;
        self.last_sent = None;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.mode = None;
        Ok(())
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<RawFrame, DeviceError> {
        let mode = self.mode.ok_or(DeviceError::NotStarted)?;
        if self.paused {
            std::thread::sleep(timeout);
            return Err(DeviceError::Timeout);
        }
        if self.position >= self.frames.len() {
            if !self.looping {
                return Err(DeviceError::EndOfData);
            }
            self.position = 0;
        }
        // 앞 프레임을 보낸 때부터 한 주기가 지나야 다음 프레임의 차례다
        if let Some(last) = self.last_sent {
            let wait = self.period.saturating_sub(last.elapsed());
            if wait > timeout {
                std::thread::sleep(timeout);
                return Err(DeviceError::Timeout);
            }
            std::thread::sleep(wait);
        }
        let frame = self.frames[self.position]
            .clone()
            .with_seq(self.position as u64);
        self.position += 1;
        self.last_sent = Some(Instant::now());
        if mode == AcqMode::Single {
            self.mode = None;
        }
        Ok(frame)
    }

    fn health(&mut self) -> Result<Health, DeviceError> {
        Ok(Health::default())
    }
}

#[cfg(test)]
mod tests {
    use contomo_core::{Hertz, Meters, WaveMode};

    use super::*;

    const LONG: Duration = Duration::from_secs(5);

    fn geometry() -> ProbeGeometry {
        ProbeGeometry::single_pair(Meters::ZERO, WaveMode::Shear, Hertz::from_khz(50.0))
    }

    /// 첫 표본에 자기 번호를 적은 프레임 `n`개. 원래 순번은 일부러 뒤섞어 둔다.
    fn frames(n: usize) -> Vec<RawFrame> {
        (0..n)
            .map(|i| {
                RawFrame::new(
                    900 - i as u64,
                    1,
                    4,
                    Hertz::new(2e6),
                    vec![i as i16, 0, 0, 0],
                )
                .unwrap()
            })
            .collect()
    }

    fn device(n: usize, rate_hz: f64) -> ReplayDevice {
        ReplayDevice::new(frames(n), geometry(), rate_hz).unwrap()
    }

    #[test]
    fn dev_02_replays_a_line_of_187_positions_in_order() {
        let mut dev = device(187, 20_000.0);
        assert_eq!(dev.next_frame(LONG), Err(DeviceError::NotStarted));
        dev.start(AcqMode::Continuous).unwrap();
        for i in 0..187u64 {
            let frame = dev.next_frame(LONG).unwrap();
            assert_eq!(frame.seq(), i);
            assert_eq!(frame.samples()[0], i as i16);
        }
        assert_eq!(dev.next_frame(LONG), Err(DeviceError::EndOfData));
        assert_eq!(dev.position(), 187);
    }

    #[test]
    fn dev_02_pause_holds_the_position_and_rewind_starts_over() {
        let mut dev = device(10, 20_000.0);
        dev.start(AcqMode::Continuous).unwrap();
        for _ in 0..3 {
            dev.next_frame(LONG).unwrap();
        }

        dev.pause();
        assert!(dev.is_paused());
        let short = Duration::from_millis(5);
        assert_eq!(dev.next_frame(short), Err(DeviceError::Timeout));
        assert_eq!(dev.position(), 3);

        dev.resume();
        assert_eq!(dev.next_frame(LONG).unwrap().seq(), 3);

        dev.rewind();
        assert_eq!(dev.next_frame(LONG).unwrap().seq(), 0);
        dev.seek(8);
        assert_eq!(dev.next_frame(LONG).unwrap().seq(), 8);
    }

    #[test]
    fn dev_02_keeps_the_frame_rate() {
        // 초당 100프레임이면 여섯 프레임 사이의 다섯 간격에 50 ms가 걸린다
        let mut dev = device(6, 100.0);
        dev.start(AcqMode::Continuous).unwrap();
        let started = Instant::now();
        for _ in 0..6 {
            dev.next_frame(LONG).unwrap();
        }
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(50), "{took:?}");
        assert!(took < Duration::from_millis(500), "{took:?}");
    }

    #[test]
    fn dev_02_times_out_instead_of_blocking_past_the_timeout() {
        let mut dev = device(3, 1.0);
        dev.start(AcqMode::Continuous).unwrap();
        dev.next_frame(LONG).unwrap();
        let started = Instant::now();
        assert_eq!(
            dev.next_frame(Duration::from_millis(20)),
            Err(DeviceError::Timeout)
        );
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(dev.position(), 1);
    }

    #[test]
    fn dev_02_single_mode_gives_one_frame_and_looping_wraps() {
        let mut dev = device(2, 20_000.0);
        dev.start(AcqMode::Single).unwrap();
        assert_eq!(dev.next_frame(LONG).unwrap().seq(), 0);
        assert_eq!(dev.next_frame(LONG), Err(DeviceError::NotStarted));

        dev.set_looping(true);
        dev.start(AcqMode::Continuous).unwrap();
        let order: Vec<u64> = (0..4)
            .map(|_| dev.next_frame(LONG).unwrap().seq())
            .collect();
        assert_eq!(order, [1, 0, 1, 0]);
    }

    #[test]
    fn dev_02_rejects_unusable_input() {
        assert!(matches!(
            ReplayDevice::new(vec![], geometry(), 10.0),
            Err(DeviceError::Empty)
        ));
        let mut mixed = frames(2);
        mixed.push(RawFrame::new(0, 1, 8, Hertz::new(2e6), vec![0; 8]).unwrap());
        assert!(matches!(
            ReplayDevice::new(mixed, geometry(), 10.0),
            Err(DeviceError::MixedShapes { index: 2 })
        ));
        assert!(matches!(
            ReplayDevice::new(frames(1), geometry(), 0.0),
            Err(DeviceError::BadRate(_))
        ));
        let mut dev = device(1, 10.0);
        assert!(matches!(
            dev.configure(&AcquisitionParams::default()),
            Err(DeviceError::Unsupported(_))
        ));
        assert_eq!(dev.health(), Ok(Health::default()));
        assert_eq!(dev.info().n_samples, 4);
    }
}
