//! NumPy `.npy` 배열 읽기와 쓰기.
//!
//! 원시 파형은 `<i2`(리틀 엔디언 16 bit 정수) 2차원 배열로 쓴다. 읽을 때는 가져오기를
//! 위해 `<i2`, `<f4`, `<f8`의 1차원과 2차원 배열을 받는다.

use std::io::{Read, Write};

use contomo_core::{Explain, Message};

const MAGIC: &[u8; 6] = b"\x93NUMPY";

#[derive(Debug, thiserror::Error)]
pub enum NpyError {
    #[error("npy 파일이 아니다")]
    NotNpy,
    #[error("npy 형식 버전 {0}.{1}은 읽지 못한다")]
    UnsupportedVersion(u8, u8),
    #[error("npy 머리말을 해석하지 못했다: {0}")]
    BadHeader(Message),
    #[error("자료형 {0}은 읽지 못한다. <i2, <f4, <f8만 받는다")]
    UnsupportedType(String),
    #[error("포트란 순서 배열은 읽지 못한다")]
    FortranOrder,
    #[error("{0}차원 배열은 읽지 못한다. 1차원과 2차원만 받는다")]
    UnsupportedRank(usize),
    #[error("배열 크기 {rows} × {cols}와 데이터 길이가 맞지 않는다")]
    Truncated { rows: usize, cols: usize },
    #[error("값 {0}은 16 bit 정수로 옮길 수 없다")]
    NotAnInt16(f64),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Explain for NpyError {
    fn english(&self) -> String {
        match self {
            Self::NotNpy => "This is not an npy file.".to_string(),
            Self::UnsupportedVersion(major, minor) => {
                format!("npy format version {major}.{minor} cannot be read.")
            }
            Self::BadHeader(reason) => {
                format!("Could not interpret the npy header: {}", reason.en)
            }
            Self::UnsupportedType(descr) => {
                format!("Data type {descr} cannot be read. Only <i2, <f4 and <f8 are accepted.")
            }
            Self::FortranOrder => "Fortran-order arrays cannot be read.".to_string(),
            Self::UnsupportedRank(rank) => format!(
                "{rank}-dimensional arrays cannot be read. Only 1- and 2-dimensional arrays are accepted."
            ),
            Self::Truncated { rows, cols } => {
                format!("The array size {rows} × {cols} does not match the data length.")
            }
            Self::NotAnInt16(value) => {
                format!("The value {value} cannot be converted to a 16-bit integer.")
            }
            Self::Io(error) => error.english(),
        }
    }
}

/// 머리말이 잘못됐다는 오류
fn bad_header(ko: impl Into<String>, en: impl Into<String>) -> NpyError {
    NpyError::BadHeader(Message::new(ko, en))
}

/// 읽은 배열의 값
#[derive(Clone, Debug, PartialEq)]
pub enum NpyData {
    I16(Vec<i16>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

/// 읽은 배열. 1차원 배열은 한 줄짜리 2차원 배열로 본다.
#[derive(Clone, Debug, PartialEq)]
pub struct NpyArray {
    pub rows: usize,
    pub cols: usize,
    pub data: NpyData,
}

impl NpyArray {
    /// 16 bit 정수로 바꾼다. 실수 배열은 값이 모두 정수이고 범위 안일 때만 바꾼다.
    pub fn into_i16(self) -> Result<Vec<i16>, NpyError> {
        fn convert(value: f64) -> Result<i16, NpyError> {
            let in_range = value >= f64::from(i16::MIN) && value <= f64::from(i16::MAX);
            if value.fract() == 0.0 && in_range {
                Ok(value as i16)
            } else {
                Err(NpyError::NotAnInt16(value))
            }
        }
        match self.data {
            NpyData::I16(v) => Ok(v),
            NpyData::F32(v) => v.into_iter().map(|x| convert(f64::from(x))).collect(),
            NpyData::F64(v) => v.into_iter().map(convert).collect(),
        }
    }
}

/// `[rows, cols]` 모양의 16 bit 정수 배열을 npy 1.0 형식으로 쓴다.
pub fn write_i16_2d(
    mut out: impl Write,
    rows: usize,
    cols: usize,
    data: &[i16],
) -> Result<(), NpyError> {
    if data.len() != rows * cols {
        return Err(NpyError::Truncated { rows, cols });
    }
    let mut header =
        format!("{{'descr': '<i2', 'fortran_order': False, 'shape': ({rows}, {cols}), }}");
    // 머리말까지의 길이가 64의 배수가 되도록 빈칸을 채우고 줄바꿈으로 끝낸다
    let unpadded = MAGIC.len() + 2 + 2 + header.len() + 1;
    header.push_str(&" ".repeat((64 - unpadded % 64) % 64));
    header.push('\n');
    let header_len = u16::try_from(header.len())
        .map_err(|_| bad_header("머리말이 너무 길다", "the header is too long"))?;

    out.write_all(MAGIC)?;
    out.write_all(&[1, 0])?;
    out.write_all(&header_len.to_le_bytes())?;
    out.write_all(header.as_bytes())?;
    let mut bytes = Vec::with_capacity(data.len() * 2);
    for value in data {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    out.write_all(&bytes)?;
    Ok(())
}

/// `[nz, ny, nx]` 모양의 32 bit 실수 배열을 npy 1.0 형식으로 쓴다. 볼륨을 밖에서 분석할 때
/// 쓴다(DAT-06). `numpy.load`로 읽으면 `volume[z, y, x]`다.
pub fn write_f32_3d(mut out: impl Write, shape: [usize; 3], data: &[f32]) -> Result<(), NpyError> {
    let [nz, ny, nx] = shape;
    if data.len() != nz * ny * nx {
        return Err(NpyError::Truncated {
            rows: nz * ny,
            cols: nx,
        });
    }
    let mut header =
        format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({nz}, {ny}, {nx}), }}");
    let unpadded = MAGIC.len() + 2 + 2 + header.len() + 1;
    header.push_str(&" ".repeat((64 - unpadded % 64) % 64));
    header.push('\n');
    let header_len = u16::try_from(header.len())
        .map_err(|_| bad_header("머리말이 너무 길다", "the header is too long"))?;
    out.write_all(MAGIC)?;
    out.write_all(&[1, 0])?;
    out.write_all(&header_len.to_le_bytes())?;
    out.write_all(header.as_bytes())?;
    // 큰 볼륨을 한꺼번에 바이트로 바꾸지 않고 조각으로 나눠 쓴다
    let mut bytes = Vec::with_capacity(4 * 65_536);
    for chunk in data.chunks(65_536) {
        bytes.clear();
        for value in chunk {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        out.write_all(&bytes)?;
    }
    Ok(())
}

/// 머리말 사전에서 `'key': ` 뒤의 값을 잘라 낸다.
fn field<'a>(header: &'a str, key: &str) -> Result<&'a str, NpyError> {
    let pattern = format!("'{key}':");
    let start = header.find(&pattern).ok_or_else(|| {
        bad_header(
            format!("{key} 항목이 없다"),
            format!("the {key} entry is missing"),
        )
    })? + pattern.len();
    Ok(header[start..].trim_start())
}

/// npy 배열을 읽는다.
pub fn read(mut input: impl Read) -> Result<NpyArray, NpyError> {
    let mut preamble = [0u8; 8];
    input
        .read_exact(&mut preamble)
        .map_err(|_| NpyError::NotNpy)?;
    if &preamble[..6] != MAGIC {
        return Err(NpyError::NotNpy);
    }
    let header_len = match (preamble[6], preamble[7]) {
        (1, 0) => {
            let mut len = [0u8; 2];
            input.read_exact(&mut len)?;
            usize::from(u16::from_le_bytes(len))
        }
        (2 | 3, 0) => {
            let mut len = [0u8; 4];
            input.read_exact(&mut len)?;
            u32::from_le_bytes(len) as usize
        }
        (major, minor) => return Err(NpyError::UnsupportedVersion(major, minor)),
    };
    let mut header = vec![0u8; header_len];
    input.read_exact(&mut header)?;
    let header = String::from_utf8(header)
        .map_err(|_| bad_header("머리말이 UTF-8이 아니다", "the header is not UTF-8"))?;

    let descr = field(&header, "descr")?;
    let quote = descr
        .chars()
        .next()
        .filter(|c| *c == '\'' || *c == '"')
        .ok_or_else(|| {
            bad_header(
                "descr 값이 문자열이 아니다",
                "the descr value is not a string",
            )
        })?;
    let descr = descr[1..]
        .split(quote)
        .next()
        .ok_or_else(|| bad_header("descr 값이 닫히지 않았다", "the descr value is not closed"))?;
    if field(&header, "fortran_order")?.starts_with("True") {
        return Err(NpyError::FortranOrder);
    }
    let shape = field(&header, "shape")?;
    let shape = shape
        .strip_prefix('(')
        .and_then(|s| s.split(')').next())
        .ok_or_else(|| bad_header("shape 값이 튜플이 아니다", "the shape value is not a tuple"))?;
    let dims = shape
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<usize>().map_err(|_| {
                bad_header(
                    format!("shape의 {s}는 수가 아니다"),
                    format!("{s} in shape is not a number"),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (rows, cols) = match dims.as_slice() {
        [n] => (1, *n),
        [r, c] => (*r, *c),
        other => return Err(NpyError::UnsupportedRank(other.len())),
    };

    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes)?;
    let count = rows * cols;
    let take = |width: usize| -> Result<&[u8], NpyError> {
        bytes
            .get(..count * width)
            .ok_or(NpyError::Truncated { rows, cols })
    };
    let data = match descr {
        "<i2" => NpyData::I16(
            take(2)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b))
                .collect(),
        ),
        "<f4" => NpyData::F32(
            take(4)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
        ),
        "<f8" => NpyData::F64(
            take(8)?
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| f64::from_le_bytes(*b))
                .collect(),
        ),
        other => return Err(NpyError::UnsupportedType(other.to_owned())),
    };
    Ok(NpyArray { rows, cols, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dat_01_npy_round_trip_is_bit_exact() {
        let data: Vec<i16> = vec![0, 1, -1, i16::MAX, i16::MIN, 12345, -22605, 18767];
        let mut bytes = Vec::new();
        write_i16_2d(&mut bytes, 2, 4, &data).unwrap();

        // 머리말은 64바이트 경계에서 끝나고 그 뒤가 데이터다
        assert_eq!(&bytes[..6], MAGIC);
        let header_len = usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        assert_eq!((10 + header_len) % 64, 0);
        assert_eq!(bytes[10 + header_len - 1], b'\n');
        assert_eq!(bytes.len(), 10 + header_len + data.len() * 2);

        let array = read(bytes.as_slice()).unwrap();
        assert_eq!((array.rows, array.cols), (2, 4));
        assert_eq!(array.data, NpyData::I16(data));
    }

    /// NumPy가 쓰는 것과 같은 모양의 머리말을 손으로 만든다.
    fn npy(descr: &str, shape: &str, payload: &[u8]) -> Vec<u8> {
        let mut header =
            format!("{{'descr': '{descr}', 'fortran_order': False, 'shape': {shape}, }}");
        header.push_str(&" ".repeat((64 - (10 + header.len() + 1) % 64) % 64));
        header.push('\n');
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&[1, 0]);
        out.extend_from_slice(&(header.len() as u16).to_le_bytes());
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn dat_02_npy_reads_float_arrays_and_converts_whole_numbers() {
        let values = [1.0f64, -2.0, 300.0];
        let payload: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let array = read(npy("<f8", "(3,)", &payload).as_slice()).unwrap();
        assert_eq!((array.rows, array.cols), (1, 3));
        assert_eq!(array.into_i16().unwrap(), vec![1, -2, 300]);

        let fractional: Vec<u8> = [0.5f32].iter().flat_map(|v| v.to_le_bytes()).collect();
        let array = read(npy("<f4", "(1, 1)", &fractional).as_slice()).unwrap();
        assert!(matches!(array.into_i16(), Err(NpyError::NotAnInt16(_))));

        let too_big: Vec<u8> = [40000.0f64].iter().flat_map(|v| v.to_le_bytes()).collect();
        let array = read(npy("<f8", "(1,)", &too_big).as_slice()).unwrap();
        assert!(matches!(array.into_i16(), Err(NpyError::NotAnInt16(_))));
    }

    #[test]
    fn dat_02_npy_rejects_what_it_cannot_read() {
        assert!(matches!(
            read(&b"PK\x03\x04...."[..]),
            Err(NpyError::NotNpy)
        ));
        assert!(matches!(
            read(npy("<i4", "(1,)", &[0; 4]).as_slice()),
            Err(NpyError::UnsupportedType(_))
        ));
        assert!(matches!(
            read(npy("<i2", "(2, 2, 2)", &[0; 16]).as_slice()),
            Err(NpyError::UnsupportedRank(3))
        ));
        assert!(matches!(
            read(npy("<i2", "(2, 2)", &[0; 6]).as_slice()),
            Err(NpyError::Truncated { rows: 2, cols: 2 })
        ));
        let mut fortran = npy("<i2", "(1,)", &[0; 2]);
        let at = fortran.windows(5).position(|w| w == b"False").unwrap();
        fortran[at..at + 5].copy_from_slice(b"True ");
        assert!(matches!(read(&fortran[..]), Err(NpyError::FortranOrder)));
    }
}
