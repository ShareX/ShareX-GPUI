//! FFmpeg's libraries (libavformat, libavcodec, libavfilter, libswscale, libswresample), called in-process: the media
//! layer of the Video and Audio editors and the Video thumbnailer. [`sys`] has the raw bindings; the other modules are
//! small safe wrappers with only what those use.
//!
//! Call [`init`] before anything else: it loads the libraries and checks that they are the version the bindings were made
//! for. On Windows the executable links to the DLLs but loads them only then (`crates/sharex/build.rs`), so ShareX
//! starts as fast as without them and runs when they are missing.

mod decode;
mod encode;
mod error;
mod filter;
mod frame;
mod input;
#[macro_use]
mod load;
mod resample;
mod scale;
mod upload;

/// The bindings, generated from FFmpeg's headers (`README.md`).
#[allow(non_camel_case_types, non_snake_case, non_upper_case_globals, missing_docs, dead_code)]
#[allow(clippy::all)]
pub mod sys {
    include!("bindings.rs");
}

pub use decode::{DecodeOptions, Decoder};
pub use encode::{AudioSettings, EncodedVideoParams, Encoder, Output, VideoSettings};
pub use error::{Error, Result};
pub use filter::FilterGraph;
pub use frame::{Frame, Packet};
pub use input::{Input, Kind, Stream};
pub use load::{init, OLDEST_MACOS};
pub use resample::Resampler;
pub use scale::{SWSCALE_INPUT_PADDING, Scaler};
pub use upload::Upload;

/// `AV_NOPTS_VALUE`: no timestamp.
pub const NO_PTS: i64 = i64::MIN;

/// A fraction, as FFmpeg gives time bases and frame rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rational {
    pub num: i32,
    pub den: i32,
}

impl Rational {
    pub const fn new(num: i32, den: i32) -> Self {
        Self { num, den }
    }

    /// Whether both parts are above zero, so it can be divided by.
    pub fn is_positive(self) -> bool {
        self.num > 0 && self.den > 0
    }

    pub fn as_f64(self) -> f64 {
        if self.den == 0 { 0.0 } else { f64::from(self.num) / f64::from(self.den) }
    }

    pub fn inverse(self) -> Self {
        Self { num: self.den, den: self.num }
    }
}

impl From<sys::AVRational> for Rational {
    fn from(r: sys::AVRational) -> Self {
        Self { num: r.num, den: r.den }
    }
}

impl From<Rational> for sys::AVRational {
    fn from(r: Rational) -> Self {
        Self { num: r.num, den: r.den }
    }
}

/// `value` counted in `from` as a count of `to`, rounded to the nearest. The time bases must be positive.
pub fn rescale(value: i64, from: Rational, to: Rational) -> i64 {
    let num = i128::from(value) * i128::from(from.num) * i128::from(to.den);
    let den = i128::from(from.den) * i128::from(to.num);
    if den <= 0 {
        return 0;
    }
    let rounded = if num >= 0 { (num + den / 2) / den } else { -((-num + den / 2) / den) };
    rounded.clamp(i128::from(i64::MIN + 1), i128::from(i64::MAX)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescaling_rounds_to_the_nearest() {
        let ms = Rational::new(1, 1000);
        let frame = Rational::new(1, 30);
        assert_eq!(rescale(1, frame, ms), 33);
        assert_eq!(rescale(2, frame, ms), 67);
        assert_eq!(rescale(-2, frame, ms), -67);
        assert_eq!(rescale(1000, ms, frame), 30);
        assert_eq!(rescale(5, ms, Rational::new(0, 1)), 0);
    }
}
