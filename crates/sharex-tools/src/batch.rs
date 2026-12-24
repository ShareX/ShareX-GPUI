//! Work on several pictures at once: the frames of the GIF maker and the GIF trimmer, which each have a palette of
//! their own, and the files of the image converter, resizer, watermark, thumbnailer and combiner.

use anyhow::Result;
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::thread;

/// Most pictures worked on at once.
pub(crate) const MAX_AT_ONCE: usize = 8;
/// The memory the pictures worked on at once may take.
const MAX_BYTES: usize = 256 * 1024 * 1024;
/// As the threads the tools run on have (`sharex_ui::large_stack::STACK_SIZE`): image decoders need it.
const STACK_SIZE: usize = 8 * 1024 * 1024;

/// How many frames of `width` x `height` pixels are worked on at once.
pub(crate) fn frames_at_once((width, height): (u32, u32)) -> usize {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    // The picture, and a copy of it at another size.
    let bytes = (width as usize * height as usize).saturating_mul(8).max(1);
    (MAX_BYTES / bytes).clamp(1, MAX_AT_ONCE.min(cores))
}

/// `work` on every item, each on a thread of its own when there are several. The results are in the items' order.
pub(crate) fn map_at_once<T: Send, R: Send>(items: Vec<T>, work: impl Fn(T) -> R + Sync) -> Vec<R> {
    if items.len() <= 1 {
        return items.into_iter().map(work).collect();
    }
    let work = &work;
    thread::scope(|scope| {
        let started: Vec<_> = items
            .into_iter()
            .map(|item| thread::Builder::new().name("image-batch".into()).stack_size(STACK_SIZE).spawn_scoped(scope, move || work(item)).expect("a thread for a picture"))
            .collect();
        started.into_iter().map(|t| t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))).collect()
    })
}

/// How many of the first `files` are worked on at once, when each makes a picture of `output_bytes` besides.
fn files_at_once(files: &[PathBuf], output_bytes: usize) -> usize {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    let mut left = MAX_BYTES;
    let fitting = files.iter().take(MAX_AT_ONCE.min(cores)).take_while(|file| {
        // The size is in the file's first bytes. One that isn't read here may be of any size.
        let size = image::ImageReader::open(file).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.into_dimensions().ok());
        let bytes = size.map_or(MAX_BYTES / 2, |(w, h)| (w as usize * h as usize).saturating_mul(8)).saturating_add(output_bytes);
        let fits = bytes <= left;
        left = left.saturating_sub(bytes);
        fits
    });
    fitting.count().max(1)
}

/// Loads every image of `image_files`, has `make` give the path and the bytes of what to save for it, several at once,
/// and gives them to `write` in the images' order. Returns the paths written. A file that is missing or cannot be
/// decoded is left out, like the `File.Exists` and `LoadImage` checks of every tool's legacy loop; the first failure
/// stops the batch, as the exception that left the legacy loop did, and what was written before it stays.
/// `output_bytes` is about what each picture that is made takes in memory, when that is more than its source.
pub(crate) fn save_images<I, P>(
    image_files: I,
    output_bytes: usize,
    make: impl Fn(&Path, RgbaImage) -> Result<(PathBuf, Vec<u8>)> + Sync,
    write: impl Fn(&Path, &[u8]) -> Result<()>,
) -> Result<Vec<PathBuf>>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let files: Vec<PathBuf> = image_files.into_iter().map(|file| file.as_ref().to_path_buf()).collect();
    let mut output_files = Vec::new();
    let mut left = &files[..];
    while !left.is_empty() {
        let (now, later) = left.split_at(files_at_once(left, output_bytes));
        left = later;
        let made = map_at_once(now.iter().collect(), |file| {
            let source = file.is_file().then(|| crate::image_resizer::load_image(file)).flatten()?;
            Some(make(file, source))
        });
        for made in made.into_iter().flatten() {
            let (path, bytes) = made?;
            write(&path, &bytes)?;
            output_files.push(path);
        }
    }
    Ok(output_files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_frames_are_worked_on_a_few_at_once() {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        assert_eq!(frames_at_once((1, 1)), MAX_AT_ONCE.min(cores));
        assert_eq!(frames_at_once((7680, 4320)), 1);
        assert_eq!(frames_at_once((u32::MAX, u32::MAX)), 1);
        assert_eq!(frames_at_once((0, 0)), MAX_AT_ONCE.min(cores));
    }

    #[test]
    fn results_keep_the_order_of_the_items() {
        let slow_first = |i: u64| {
            thread::sleep(std::time::Duration::from_millis(20 - i * 4));
            i * 10
        };
        assert_eq!(map_at_once(vec![0, 1, 2, 3, 4], slow_first), [0, 10, 20, 30, 40]);
        assert_eq!(map_at_once(vec![5], |i: u64| i), [5]);
        assert!(map_at_once(Vec::<u64>::new(), |i| i).is_empty());
    }

    #[test]
    fn files_are_saved_in_order_until_one_fails() {
        let folder = crate::test_support::temp_folder("image-batch", "order");
        let mut files: Vec<PathBuf> = (1..=20u32)
            .map(|i| {
                let file = folder.join(format!("{i}.png"));
                RgbaImage::new(i, 1).save(&file).unwrap();
                file
            })
            .collect();
        // Neither a missing file nor one that is no image stops the batch.
        std::fs::write(folder.join("text.png"), "text").unwrap();
        files.insert(4, folder.join("text.png"));
        files.insert(9, folder.join("missing.png"));

        let written = std::cell::RefCell::new(Vec::new());
        let make = |_: &Path, image: RgbaImage| Ok((PathBuf::from(image.width().to_string()), vec![image.width() as u8]));
        let write = |_: &Path, bytes: &[u8]| {
            written.borrow_mut().push(bytes[0]);
            Ok(())
        };
        let paths = save_images(&files, 0, make, write).unwrap();
        assert_eq!(paths, (1..=20).map(|i| PathBuf::from(i.to_string())).collect::<Vec<_>>());
        assert_eq!(written.take(), (1..=20).collect::<Vec<u8>>());

        // The images before the failing one are written, those after it are not.
        let failing = |file: &Path, image: RgbaImage| if image.width() == 11 { anyhow::bail!("eleven") } else { make(file, image) };
        assert_eq!(save_images(&files, 0, failing, write).unwrap_err().to_string(), "eleven");
        assert_eq!(written.take(), (1..=10).collect::<Vec<u8>>());
    }

    #[test]
    fn large_files_are_loaded_a_few_at_once() {
        let folder = crate::test_support::temp_folder("image-batch", "size");
        let small = folder.join("small.png");
        RgbaImage::new(4, 4).save(&small).unwrap();
        let text = folder.join("text.png");
        std::fs::write(&text, "text").unwrap();
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        assert_eq!(files_at_once(&vec![small.clone(); 20], 0), MAX_AT_ONCE.min(cores));
        assert_eq!(files_at_once(&vec![small.clone(); 3], 0), 3.min(cores));
        // Pictures that take the memory of all of them are made alone, and unknown ones two at a time.
        assert_eq!(files_at_once(&vec![small; 20], MAX_BYTES), 1);
        assert_eq!(files_at_once(&vec![text; 20], 0), 2.min(cores));
    }
}
