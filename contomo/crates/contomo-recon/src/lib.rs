//! GPU 재구성(컴퓨트 셰이더)과 맵 볼륨 합성.
//!
//! [`gpu`]가 제품 코드다(PRC-03). [`spike`]는 0단계 기술 확인용 코드이며, 0단계의 측정
//! 프로그램(`spike_bench`, `spike_window`)이 아직 쓴다. 0단계 관문을 닫을 때 지운다.

#![forbid(unsafe_code)]

pub mod gpu;
pub mod map;
pub mod spike;

pub use gpu::{DEFAULT_SLABS, GpuError, GpuReconstructor};
pub use map::{Compound, MAX_MAP_VOXELS, MapVolume, MapVolumeError};
