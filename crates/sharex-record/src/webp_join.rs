//! Joins animated WebP files. FFmpeg writes them but cannot read them back, so its own joining fails.

use anyhow::{Context, Result, bail};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const ANIMATION: u8 = 0x02;
const ALPHA: u8 = 0x10;
/// The size of an `ANMF` chunk's frame header.
const FRAME_HEADER: u32 = 16;
/// Up to the end of the `VP8X` and `ANIM` chunks, which are written last.
const FILE_HEADER: usize = 12 + 18 + 14;

/// Writes the frames of `inputs` after each other into `output`. An input with a single picture shows it for
/// `still_ms` milliseconds.
pub(crate) fn join_animated_webp(inputs: &[PathBuf], output: &Path, still_ms: u32) -> Result<()> {
    crate::create_parent_dir(output)?;
    let mut out = BufWriter::new(File::create(output).with_context(|| format!("Failed to create {}", output.display()))?);
    out.write_all(&[0; FILE_HEADER])?;
    let mut joined = Joined { still_ms, ..Joined::default() };
    for input in inputs {
        joined.append(input, &mut out).with_context(|| format!("Failed to join {}", input.display()))?;
    }
    if joined.frames == 0 {
        bail!("The recorded WebP segments have no frames.");
    }

    let size = u32::try_from(out.stream_position()? - 8).context("The joined WebP file is too large.")?;
    let mut header = Vec::with_capacity(FILE_HEADER);
    header.extend(b"RIFF");
    header.extend(size.to_le_bytes());
    header.extend(b"WEBPVP8X");
    header.extend(10u32.to_le_bytes());
    header.extend([joined.flags | ANIMATION, 0, 0, 0]);
    header.extend(u24(joined.width.max(1) - 1));
    header.extend(u24(joined.height.max(1) - 1));
    header.extend(b"ANIM");
    header.extend(6u32.to_le_bytes());
    header.extend(joined.animation.unwrap_or([0xff, 0xff, 0xff, 0xff, 0, 0]));
    out.seek(SeekFrom::Start(0))?;
    out.write_all(&header)?;
    out.flush()?;
    Ok(())
}

#[derive(Default)]
struct Joined {
    still_ms: u32,
    frames: usize,
    flags: u8,
    width: u32,
    height: u32,
    /// The background color and loop count of the first input that has them.
    animation: Option<[u8; 6]>,
}

impl Joined {
    fn append(&mut self, input: &Path, out: &mut impl Write) -> Result<()> {
        let file = File::open(input)?;
        let len = file.metadata()?.len();
        let mut file = BufReader::new(file);
        let mut riff = [0; 12];
        file.read_exact(&mut riff)?;
        if &riff[..4] != b"RIFF" || &riff[8..] != b"WEBP" {
            bail!("Not a WebP file.");
        }

        let mut pos = 12;
        // The chunks of a file with a single picture.
        let mut still = Vec::new();
        while pos + 8 <= len {
            let mut head = [0; 8];
            file.read_exact(&mut head)?;
            let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
            let padded = u64::from(size) + u64::from(size & 1);
            pos += 8 + padded;
            // A segment that was cut short keeps its whole frames.
            if pos > len {
                break;
            }
            match &head[..4] {
                b"ANMF" => {
                    out.write_all(&head)?;
                    std::io::copy(&mut (&mut file).take(padded), out)?;
                    self.frames += 1;
                }
                b"VP8X" | b"ANIM" | b"ALPH" | b"VP8 " | b"VP8L" => {
                    let mut data = vec![0; padded as usize];
                    file.read_exact(&mut data)?;
                    match &head[..4] {
                        b"VP8X" if data.len() >= 10 => {
                            self.flags |= data[0] & ALPHA;
                            self.grow(read_u24(&data[4..]) + 1, read_u24(&data[7..]) + 1);
                        }
                        b"ANIM" if data.len() >= 6 => {
                            self.animation.get_or_insert([data[0], data[1], data[2], data[3], data[4], data[5]]);
                        }
                        b"VP8X" | b"ANIM" => bail!("The WebP file is damaged."),
                        kind => {
                            if kind != b"VP8 " {
                                self.flags |= ALPHA;
                            }
                            let frame_size = picture_size(kind, &data);
                            still.extend(head);
                            still.extend(data);
                            if let Some((width, height)) = frame_size {
                                self.write_still(&still, width, height, out)?;
                                still.clear();
                            }
                        }
                    }
                }
                _ => {
                    file.seek_relative(padded as i64)?;
                }
            }
        }
        Ok(())
    }

    fn write_still(&mut self, chunks: &[u8], width: u32, height: u32, out: &mut impl Write) -> Result<()> {
        self.grow(width, height);
        out.write_all(b"ANMF")?;
        out.write_all(&(FRAME_HEADER + chunks.len() as u32).to_le_bytes())?;
        out.write_all(&[0; 6])?;
        out.write_all(&u24(width - 1))?;
        out.write_all(&u24(height - 1))?;
        out.write_all(&u24(self.still_ms))?;
        // Drawn over the frame before it without blending.
        out.write_all(&[0x02])?;
        out.write_all(chunks)?;
        self.frames += 1;
        Ok(())
    }

    fn grow(&mut self, width: u32, height: u32) {
        self.width = self.width.max(width);
        self.height = self.height.max(height);
    }
}

/// The size of the picture in a `VP8 ` or `VP8L` chunk.
fn picture_size(kind: &[u8], data: &[u8]) -> Option<(u32, u32)> {
    let size = match kind {
        b"VP8 " => {
            let size = data.get(6..10)?;
            let side = |at: usize| u32::from(u16::from_le_bytes([size[at], size[at + 1]]) & 0x3fff);
            (side(0), side(2))
        }
        b"VP8L" => {
            let bits = data.get(1..5)?;
            let bits = u32::from_le_bytes([bits[0], bits[1], bits[2], bits[3]]);
            ((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1)
        }
        _ => return None,
    };
    (size.0 > 0 && size.1 > 0).then_some(size)
}

fn u24(value: u32) -> [u8; 3] {
    let [a, b, c, _] = value.to_le_bytes();
    [a, b, c]
}

fn read_u24(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], 0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut chunk = kind.to_vec();
        chunk.extend((data.len() as u32).to_le_bytes());
        chunk.extend(data);
        chunk.resize(chunk.len() + (data.len() & 1), 0);
        chunk
    }

    fn webp(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = chunks.concat();
        let mut file = b"RIFF".to_vec();
        file.extend((body.len() as u32 + 4).to_le_bytes());
        file.extend(b"WEBP");
        file.extend(body);
        file
    }

    /// A one-color lossless picture.
    fn vp8l(color: [u8; 3]) -> Vec<u8> {
        let mut file = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(5, 3, image::Rgb(color)).write_to(&mut file, image::ImageFormat::WebP).unwrap();
        let file = file.into_inner();
        let at = file.windows(4).position(|w| w == b"VP8L").unwrap();
        file[at..].to_vec()
    }

    fn frame(color: [u8; 3], ms: u8) -> Vec<u8> {
        let mut data = vec![0, 0, 0, 0, 0, 0, 4, 0, 0, 2, 0, 0, ms, 0, 0, 0];
        data.extend(vp8l(color));
        chunk(b"ANMF", &data)
    }

    fn colors(path: &Path) -> Vec<([u8; 3], u32)> {
        use image::AnimationDecoder;
        let decoder = image::codecs::webp::WebPDecoder::new(BufReader::new(File::open(path).unwrap())).unwrap();
        decoder
            .into_frames()
            .map(|frame| {
                let frame = frame.unwrap();
                let [r, g, b, _] = frame.buffer().get_pixel(4, 2).0;
                ([r, g, b], frame.delay().numer_denom_ms().0)
            })
            .collect()
    }

    #[test]
    fn frames_follow_each_other_and_a_cut_frame_is_left_out() {
        let dir = std::env::temp_dir().join(format!("sharex-webp-join-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let header = [chunk(b"VP8X", &[ANIMATION, 0, 0, 0, 4, 0, 0, 2, 0, 0]), chunk(b"ANIM", &[1, 2, 3, 4, 0, 0])].concat();
        let (red, green, blue, gray) = ([255, 0, 0], [0, 255, 0], [0, 0, 255], [128, 128, 128]);
        let mut cut = webp(&[header.clone(), frame(blue, 60), frame(gray, 70)]);
        cut.truncate(cut.len() - 4);
        let files = [
            webp(&[header, frame(red, 40), frame(green, 50)]),
            webp(&[vp8l(gray)]),
            cut,
        ];
        let inputs: Vec<PathBuf> = files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let path = dir.join(format!("{index}.webp"));
                std::fs::write(&path, file).unwrap();
                path
            })
            .collect();
        let output = dir.join("out.webp");
        join_animated_webp(&inputs, &output, 33).unwrap();
        assert_eq!(colors(&output), [(red, 40), (green, 50), (gray, 33), (blue, 60)]);
        let joined = std::fs::read(&output).unwrap();
        assert_eq!(u32::from_le_bytes(joined[4..8].try_into().unwrap()) as usize, joined.len() - 8);

        std::fs::write(&inputs[0], b"not a picture").unwrap();
        assert!(join_animated_webp(&inputs[..1], &output, 33).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
