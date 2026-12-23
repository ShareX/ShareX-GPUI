//! 3D colour lookup tables (`Imaging/ColorLut.cs`): loading `.cube` and `.3dl` files and sampling with trilinear
//! interpolation. The table's data is [`crate::ColorLut`], which adjustment settings store.

use std::fmt;
use std::path::Path;

use sharex_l10n::{photo_editor as s, tr};

use crate::adjustment::ColorLut;
use crate::imaging::color_math::{clamp, max_nan};

/// The largest grid a table may have along each axis (`MaxSize`).
const MAX_SIZE: i32 = 129;

/// Why a table could not be loaded, as shown in "Could not load the table: {0}".
#[derive(Clone, Debug, PartialEq)]
pub enum LutError {
    /// The file could not be read (`IOException`, `UnauthorizedAccessException`).
    Io(String),
    /// `LUT_1D_SIZE`: only 3D tables are supported.
    OneDimensional,
    /// The grid size is below 2 or above 129.
    SizeNotSupported(i32),
    /// Data before a `LUT_3D_SIZE` line, or a `.cube` file without one.
    NoSizeEntry,
    /// More or fewer values than the size asks for.
    DataSizeMismatch,
    /// A `DOMAIN_MIN` or `DOMAIN_MAX` that is not three values, or a maximum not above its minimum.
    InvalidDomain,
    /// A number .NET's parser rejects (`FormatException`).
    Format(String),
    /// An integer out of range (`OverflowException`).
    Overflow,
    /// A `LUT_3D_SIZE` line without a value (`IndexOutOfRangeException`).
    MissingValue,
}

impl fmt::Display for LutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LutError::Io(message) => f.write_str(message),
            LutError::OneDimensional => f.write_str(tr(s::ColorLut_1DNotSupported)),
            LutError::SizeNotSupported(size) => f.write_str(&tr(s::ColorLut_SizeNotSupported).replace("{0}", &size.to_string())),
            LutError::NoSizeEntry => f.write_str(tr(s::ColorLut_NoSizeEntry)),
            LutError::DataSizeMismatch => f.write_str(tr(s::ColorLut_DataSizeMismatch)),
            LutError::InvalidDomain => f.write_str(tr(s::ColorLut_InvalidDomain)),
            LutError::Format(text) => f.write_str(&crate::string_format(tr(s::ColorLut_InvalidNumber), &[text])),
            LutError::Overflow | LutError::MissingValue => f.write_str(tr(s::ColorLut_InvalidSizeEntry)),
        }
    }
}

impl std::error::Error for LutError {}

/// A table to sample from. It reads the stored values in place: decoding a 129³ one took 25 MB on every drawing.
#[derive(Clone, Debug)]
pub struct LutSampler {
    data: std::sync::Arc<[u8]>,
    size: i32,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
}

impl ColorLut {
    /// `ColorLut.Load`: a `.3dl` file by its extension, anything else as `.cube`, named after the file.
    pub fn load(path: &Path) -> Result<ColorLut, LutError> {
        let bytes = std::fs::read(path).map_err(|e| LutError::Io(e.to_string()))?;
        let text = decode_text(&bytes);
        let is_3dl = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("3dl"));
        let mut lut = if is_3dl { ColorLut::parse_3dl(&text)? } else { ColorLut::parse_cube(&text)? };
        lut.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(lut)
    }

    /// `ParseCube`: a `.cube` file's text.
    pub fn parse_cube(text: &str) -> Result<ColorLut, LutError> {
        let mut size = 0;
        let mut count = 0usize;
        let mut values: Vec<f32> = Vec::new();
        let mut domain_min: Vec<f32> = vec![0.0; 3];
        let mut domain_max: Vec<f32> = vec![1.0; 3];
        for raw in lines(text) {
            let line = raw.trim();
            let Some(first) = line.chars().next() else { continue };
            if first == '#' {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if first.is_alphabetic() {
                match parts[0].to_uppercase().as_str() {
                    "LUT_1D_SIZE" => return Err(LutError::OneDimensional),
                    "LUT_3D_SIZE" => {
                        size = parse_int(parts.get(1).ok_or(LutError::MissingValue)?)?;
                        validate_size(size)?;
                        // The C# code starts a new table but keeps counting, so a second size line only fits when
                        // nothing came before it.
                        values = vec![0.0; (size * size * size * 3) as usize];
                    }
                    "DOMAIN_MIN" => domain_min = parts.iter().skip(1).take(3).map(|p| parse_number(p)).collect::<Result<_, _>>()?,
                    "DOMAIN_MAX" => domain_max = parts.iter().skip(1).take(3).map(|p| parse_number(p)).collect::<Result<_, _>>()?,
                    _ => {}
                }
                continue;
            }
            if size == 0 {
                return Err(LutError::NoSizeEntry);
            }
            if parts.len() < 3 || count + 3 > values.len() {
                return Err(LutError::DataSizeMismatch);
            }
            for part in &parts[..3] {
                values[count] = parse_number(part)?;
                count += 1;
            }
        }
        if size == 0 {
            return Err(LutError::NoSizeEntry);
        }
        if count != values.len() {
            return Err(LutError::DataSizeMismatch);
        }
        if domain_min.len() != 3 || domain_max.len() != 3 || (0..3).any(|i| domain_max[i] <= domain_min[i]) {
            return Err(LutError::InvalidDomain);
        }
        Ok(create(size, &values, [domain_min[0], domain_min[1], domain_min[2]], [domain_max[0], domain_max[1], domain_max[2]]))
    }

    /// `Parse3dl`: a `.3dl` file's text. The size comes from the number of entries, and the scale from the largest
    /// value (1, 10-bit, 12-bit or 16-bit).
    pub fn parse_3dl(text: &str) -> Result<ColorLut, LutError> {
        let mut entries: Vec<f32> = Vec::new();
        let mut peak = 0f32;
        for raw in lines(text) {
            let line = raw.trim();
            let Some(first) = line.chars().next() else { continue };
            if first == '#' || first.is_alphabetic() {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            // Any other number of values is the input shaper line.
            if parts.len() != 3 {
                continue;
            }
            for part in parts {
                let value = parse_number(part)?;
                entries.push(value);
                peak = max_nan(peak, value);
            }
        }
        let size = (entries.len() as f32 / 3.0).powf(1.0 / 3.0).round_ties_even() as i32;
        validate_size(size)?;
        if (size * size * size * 3) as usize != entries.len() {
            return Err(LutError::DataSizeMismatch);
        }
        let scale = if peak <= 1.0 {
            1.0
        } else if peak <= 1023.0 {
            1023.0
        } else if peak <= 4095.0 {
            4095.0
        } else {
            65535.0
        };
        let mut values = vec![0f32; entries.len()];
        let mut index = 0;
        let n = size as usize;
        // The file lists blue fastest; the table stores red fastest.
        for r in 0..n {
            for g in 0..n {
                for b in 0..n {
                    let target = (r + g * n + b * n * n) * 3;
                    for c in 0..3 {
                        values[target + c] = entries[index] / scale;
                        index += 1;
                    }
                }
            }
        }
        Ok(create(size, &values, [0.0; 3], [1.0; 3]))
    }

    /// The table for [`LutSampler::sample`]. `None` when the data does not hold `size³` triples (C# would
    /// read past its array).
    pub fn sampler(&self) -> Option<LutSampler> {
        let n = usize::try_from(self.size).ok()?;
        let needed = n.checked_mul(n).and_then(|v| v.checked_mul(n)).and_then(|v| v.checked_mul(6))?;
        if self.size < 2 || self.data.len() < needed {
            return None;
        }
        Some(LutSampler { data: self.data.clone(), size: self.size, domain_min: self.domain_min, domain_max: self.domain_max })
    }
}

impl LutSampler {
    /// `ColorLut.Sample`: maps a colour through the table with trilinear interpolation.
    pub fn sample(&self, r: f32, g: f32, b: f32) -> (f32, f32, f32) {
        let table = |i: usize| u16::from_le_bytes([self.data[i * 2], self.data[i * 2 + 1]]) as f32 / 65535.0;
        let size = self.size as usize;
        let last = self.size - 1;
        let (x, y, z) = (self.grid_position(r, 0), self.grid_position(g, 1), self.grid_position(b, 2));
        let (x0, y0, z0) = ((x as i32).min(last - 1), (y as i32).min(last - 1), (z as i32).min(last - 1));
        let (fx, fy, fz) = (x - x0 as f32, y - y0 as f32, z - z0 as f32);
        let origin = (x0 as usize + y0 as usize * size + z0 as usize * size * size) * 3;
        let (dy, dz) = (size * 3, size * size * 3);
        let channel = |c: usize| {
            let i = origin + c;
            let v00 = table(i) + (table(i + 3) - table(i)) * fx;
            let v10 = table(i + dy) + (table(i + dy + 3) - table(i + dy)) * fx;
            let v01 = table(i + dz) + (table(i + dz + 3) - table(i + dz)) * fx;
            let v11 = table(i + dz + dy) + (table(i + dz + dy + 3) - table(i + dz + dy)) * fx;
            let v0 = v00 + (v10 - v00) * fy;
            let v1 = v01 + (v11 - v01) * fy;
            v0 + (v1 - v0) * fz
        };
        (channel(0), channel(1), channel(2))
    }

    fn grid_position(&self, value: f32, channel: usize) -> f32 {
        let range = self.domain_max[channel] - self.domain_min[channel];
        clamp((value - self.domain_min[channel]) / range, 0.0, 1.0) * (self.size - 1) as f32
    }
}

/// `Create`: each value clamped to 0..1 and stored as a rounded 16-bit integer.
fn create(size: i32, values: &[f32], domain_min: [f32; 3], domain_max: [f32; 3]) -> ColorLut {
    let mut data = Vec::with_capacity(values.len() * 2);
    for &v in values {
        data.extend_from_slice(&((clamp(v, 0.0, 1.0) * 65535.0).round_ties_even() as u16).to_le_bytes());
    }
    ColorLut { name: String::new(), size, data: data.into(), domain_min, domain_max }
}

fn validate_size(size: i32) -> Result<(), LutError> {
    if !(2..=MAX_SIZE).contains(&size) { Err(LutError::SizeNotSupported(size)) } else { Ok(()) }
}

/// `float.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture)`. Rust's parser also takes `inf`, which
/// .NET does not (it spells it `Infinity`).
fn parse_number(text: &str) -> Result<f32, LutError> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned.eq_ignore_ascii_case("inf") {
        return Err(LutError::Format(text.to_string()));
    }
    text.parse::<f32>().map_err(|_| LutError::Format(text.to_string()))
}

/// `int.Parse(text, CultureInfo.InvariantCulture)`.
fn parse_int(text: &str) -> Result<i32, LutError> {
    use std::num::IntErrorKind;
    text.parse::<i32>().map_err(|e| match e.kind() {
        IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => LutError::Overflow,
        _ => LutError::Format(text.to_string()),
    })
}

/// `File.ReadAllLines`' decoding: UTF-8 unless a byte order mark says UTF-16 or UTF-32 (either byte order), as
/// `StreamReader` detects them. Invalid sequences become U+FFFD.
fn decode_text(bytes: &[u8]) -> String {
    fn utf16(rest: &[u8], read: fn([u8; 2]) -> u16) -> String {
        let chunks = rest.chunks_exact(2);
        let partial = !chunks.remainder().is_empty();
        let mut text: String = char::decode_utf16(chunks.map(|c| read([c[0], c[1]]))).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        if partial {
            text.push(char::REPLACEMENT_CHARACTER);
        }
        text
    }
    fn utf32(rest: &[u8], read: fn([u8; 4]) -> u32) -> String {
        let chunks = rest.chunks_exact(4);
        let partial = !chunks.remainder().is_empty();
        let mut text: String = chunks.map(|c| char::from_u32(read([c[0], c[1], c[2], c[3]])).unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        if partial {
            text.push(char::REPLACEMENT_CHARACTER);
        }
        text
    }
    match bytes {
        [0x00, 0x00, 0xFE, 0xFF, rest @ ..] => utf32(rest, u32::from_be_bytes),
        [0xFF, 0xFE, 0x00, 0x00, rest @ ..] => utf32(rest, u32::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Lines split at `\r\n`, `\n` or `\r`, as `StreamReader.ReadLine` splits them.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n').flat_map(|l| l.split('\r'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_cube(size: i32) -> String {
        let mut text = format!("TITLE \"x\"\nLUT_3D_SIZE {size}\n");
        let last = (size - 1) as f32;
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    text += &format!("{} {} {}\n", r as f32 / last, g as f32 / last, b as f32 / last);
                }
            }
        }
        text
    }

    #[test]
    fn identity_cube_samples_back() {
        let lut = ColorLut::parse_cube(&identity_cube(5)).unwrap();
        let sampler = lut.sampler().unwrap();
        let (r, g, b) = sampler.sample(0.3, 0.6, 0.9);
        assert!((r - 0.3).abs() < 1e-4 && (g - 0.6).abs() < 1e-4 && (b - 0.9).abs() < 1e-4);
    }

    #[test]
    fn cube_errors() {
        assert_eq!(ColorLut::parse_cube("0 0 0"), Err(LutError::NoSizeEntry));
        assert_eq!(ColorLut::parse_cube("LUT_1D_SIZE 4"), Err(LutError::OneDimensional));
        assert_eq!(ColorLut::parse_cube("LUT_3D_SIZE 1"), Err(LutError::SizeNotSupported(1)));
        assert_eq!(ColorLut::parse_cube("LUT_3D_SIZE"), Err(LutError::MissingValue));
        assert_eq!(ColorLut::parse_cube("LUT_3D_SIZE x"), Err(LutError::Format("x".into())));
        assert_eq!(ColorLut::parse_cube("LUT_3D_SIZE 2\n0 0 0"), Err(LutError::DataSizeMismatch));
        let mut text = identity_cube(2);
        text += "DOMAIN_MIN 0 0\n";
        assert_eq!(ColorLut::parse_cube(&text), Err(LutError::InvalidDomain));
        assert_eq!(LutError::SizeNotSupported(1).to_string(), "The table size 1 is not supported.");
    }
}
