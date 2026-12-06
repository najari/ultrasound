//! SI 단위 자료형. 물리량은 맨 숫자가 아니라 이 자료형으로 주고받는다(PRD 7.3절).
//!
//! mm와 µs는 화면과 파일의 경계에서만 쓴다.

use std::ops::{Add, Div, Mul, Neg, Sub};

macro_rules! unit {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
        pub struct $name(f64);

        impl $name {
            pub const ZERO: Self = Self(0.0);

            pub const fn new(value: f64) -> Self {
                Self(value)
            }

            /// SI 기본 단위로 나타낸 값
            pub const fn value(self) -> f64 {
                self.0
            }

            pub fn is_finite(self) -> bool {
                self.0.is_finite()
            }

            pub fn abs(self) -> Self {
                Self(self.0.abs())
            }
        }

        impl Add for $name {
            type Output = Self;
            fn add(self, rhs: Self) -> Self {
                Self(self.0 + rhs.0)
            }
        }

        impl Sub for $name {
            type Output = Self;
            fn sub(self, rhs: Self) -> Self {
                Self(self.0 - rhs.0)
            }
        }

        impl Neg for $name {
            type Output = Self;
            fn neg(self) -> Self {
                Self(-self.0)
            }
        }

        impl Mul<f64> for $name {
            type Output = Self;
            fn mul(self, rhs: f64) -> Self {
                Self(self.0 * rhs)
            }
        }

        impl Mul<$name> for f64 {
            type Output = $name;
            fn mul(self, rhs: $name) -> $name {
                $name(self * rhs.0)
            }
        }

        impl Div<f64> for $name {
            type Output = Self;
            fn div(self, rhs: f64) -> Self {
                Self(self.0 / rhs)
            }
        }

        /// 같은 단위끼리 나누면 비가 된다.
        impl Div for $name {
            type Output = f64;
            fn div(self, rhs: Self) -> f64 {
                self.0 / rhs.0
            }
        }
    };
}

unit!(
    /// 길이[m]
    Meters
);
unit!(
    /// 시간[s]
    Seconds
);
unit!(
    /// 속도[m/s]
    MetersPerSecond
);
unit!(
    /// 주파수[Hz]
    Hertz
);

impl Meters {
    pub fn from_mm(mm: f64) -> Self {
        Self(mm * 1e-3)
    }

    pub fn as_mm(self) -> f64 {
        self.0 * 1e3
    }
}

impl Seconds {
    pub fn from_micros(us: f64) -> Self {
        Self(us * 1e-6)
    }

    pub fn as_micros(self) -> f64 {
        self.0 * 1e6
    }
}

impl Hertz {
    pub fn from_khz(khz: f64) -> Self {
        Self(khz * 1e3)
    }

    pub fn as_khz(self) -> f64 {
        self.0 * 1e-3
    }

    /// 한 주기의 길이
    pub fn period(self) -> Seconds {
        Seconds(1.0 / self.0)
    }
}

impl Div<Seconds> for Meters {
    type Output = MetersPerSecond;
    fn div(self, rhs: Seconds) -> MetersPerSecond {
        MetersPerSecond(self.0 / rhs.0)
    }
}

impl Div<MetersPerSecond> for Meters {
    type Output = Seconds;
    fn div(self, rhs: MetersPerSecond) -> Seconds {
        Seconds(self.0 / rhs.0)
    }
}

impl Mul<Seconds> for MetersPerSecond {
    type Output = Meters;
    fn mul(self, rhs: Seconds) -> Meters {
        Meters(self.0 * rhs.0)
    }
}

impl Mul<MetersPerSecond> for Seconds {
    type Output = Meters;
    fn mul(self, rhs: MetersPerSecond) -> Meters {
        Meters(self.0 * rhs.0)
    }
}

/// 시간에 표본화 주파수를 곱하면 표본 수(실수)가 된다.
impl Mul<Hertz> for Seconds {
    type Output = f64;
    fn mul(self, rhs: Hertz) -> f64 {
        self.0 * rhs.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_convert_at_the_display_boundary() {
        assert!((Meters::from_mm(210.3).value() - 0.2103).abs() < 1e-15);
        assert!((Meters::new(0.5699).as_mm() - 569.9).abs() < 1e-9);
        assert!((Seconds::from_micros(29.2).value() - 29.2e-6).abs() < 1e-18);
        assert!((Seconds::new(150e-6).as_micros() - 150.0).abs() < 1e-9);
        assert!((Hertz::from_khz(50.0).period().as_micros() - 20.0).abs() < 1e-9);
    }

    #[test]
    fn units_combine_into_the_right_unit() {
        let path = Meters::new(1.2);
        let time = Seconds::new(400e-6);
        let velocity: MetersPerSecond = path / time;
        assert!((velocity.value() - 3000.0).abs() < 1e-9);

        let back: Meters = velocity * time;
        assert!((back - path).abs().value() < 1e-12);
        let took: Seconds = path / velocity;
        assert!((took - time).abs().value() < 1e-15);

        let samples: f64 = time * Hertz::new(2e6);
        assert!((samples - 800.0).abs() < 1e-9);
        assert!((Meters::new(3.0) / Meters::new(1.5) - 2.0).abs() < 1e-15);
    }
}
