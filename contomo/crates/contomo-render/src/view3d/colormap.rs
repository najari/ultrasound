//! 값을 색으로 바꾸는 색상표. 단면 뷰와 같은 색이 나오도록 같은 마디를 쓴다.

/// 색상표
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Colormap {
    /// 검정–빨강–노랑–흰색
    #[default]
    Heat,
    /// 검정–흰색
    Gray,
    Viridis,
    Jet,
}

impl Colormap {
    pub const ALL: [Self; 4] = [Self::Heat, Self::Gray, Self::Viridis, Self::Jet];

    /// 색상표의 단계 수. 셰이더가 읽는 텍스처의 너비다.
    pub const STEPS: usize = 256;

    fn stops(self) -> &'static [(f32, [f32; 3])] {
        match self {
            Self::Heat => &[
                (0.00, [0.00, 0.00, 0.00]),
                (0.35, [0.70, 0.05, 0.05]),
                (0.70, [1.00, 0.70, 0.10]),
                (1.00, [1.00, 1.00, 1.00]),
            ],
            Self::Gray => &[(0.0, [0.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 1.0])],
            Self::Viridis => &[
                (0.00, [0.27, 0.00, 0.33]),
                (0.25, [0.23, 0.32, 0.55]),
                (0.50, [0.13, 0.57, 0.55]),
                (0.75, [0.37, 0.79, 0.38]),
                (1.00, [0.99, 0.91, 0.14]),
            ],
            Self::Jet => &[
                (0.00, [0.00, 0.00, 0.50]),
                (0.35, [0.00, 0.80, 1.00]),
                (0.50, [0.20, 1.00, 0.20]),
                (0.65, [1.00, 0.90, 0.00]),
                (1.00, [0.60, 0.00, 0.00]),
            ],
        }
    }

    /// 표시 수준(0–1)의 색
    pub fn color(self, level: f32) -> [u8; 3] {
        let level = if level.is_nan() {
            0.0
        } else {
            level.clamp(0.0, 1.0)
        };
        let stops = self.stops();
        let upper = stops
            .iter()
            .position(|s| s.0 >= level)
            .unwrap_or(stops.len() - 1)
            .max(1);
        let (a, b) = (stops[upper - 1], stops[upper]);
        let f = (level - a.0) / (b.0 - a.0);
        let mix = |i: usize| ((a.1[i] + (b.1[i] - a.1[i]) * f).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        [mix(0), mix(1), mix(2)]
    }

    /// 256단계 색상표. 단계마다 RGBA 4바이트이고 `i`번째 단계가 수준 `i / 255`의 색이다.
    pub fn table_rgba(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::STEPS * 4);
        for i in 0..Self::STEPS {
            out.extend_from_slice(&self.color(i as f32 / (Self::STEPS - 1) as f32));
            out.push(255);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_07_colormap_tables_have_256_opaque_steps() {
        for map in Colormap::ALL {
            let table = map.table_rgba();
            assert_eq!(table.len(), 256 * 4, "{map:?}");
            assert!(table.as_chunks::<4>().0.iter().all(|c| c[3] == 255));
        }
    }

    #[test]
    fn ui_07_gray_colormap_rises_evenly_from_black_to_white() {
        let table = Colormap::Gray.table_rgba();
        let steps = table.as_chunks::<4>().0;
        assert_eq!(steps[0], [0, 0, 0, 255]);
        assert_eq!(steps[255], [255, 255, 255, 255]);
        for (i, c) in steps.iter().enumerate() {
            assert_eq!(c[0], i as u8, "회색은 단계 번호와 같은 밝기다");
            assert!(c[0] == c[1] && c[1] == c[2]);
        }
    }

    #[test]
    fn ui_07_colormap_endpoints_match_their_definitions() {
        let ends = |map: Colormap| {
            let t = map.table_rgba();
            ([t[0], t[1], t[2]], [t[1020], t[1021], t[1022]])
        };
        assert_eq!(ends(Colormap::Heat), ([0, 0, 0], [255, 255, 255]));
        assert_eq!(ends(Colormap::Viridis), ([69, 0, 84], [252, 232, 36]));
        assert_eq!(ends(Colormap::Jet), ([0, 0, 128], [153, 0, 0]));
    }

    #[test]
    fn ui_07_heat_colormap_gets_brighter_and_clamps_out_of_range_levels() {
        let luma = |c: [u8; 3]| u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2]);
        let mut last = 0;
        for i in 0..=255 {
            let now = luma(Colormap::Heat.color(i as f32 / 255.0));
            assert!(now >= last, "단계 {i}에서 어두워졌다");
            last = now;
        }
        assert_eq!(Colormap::Heat.color(-3.0), Colormap::Heat.color(0.0));
        assert_eq!(Colormap::Heat.color(7.0), Colormap::Heat.color(1.0));
        assert_eq!(Colormap::Heat.color(f32::NAN), Colormap::Heat.color(0.0));
    }
}
