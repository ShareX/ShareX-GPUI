//! The small pictures and sound levels of the media files, as the window keeps them.

use crate::host::VideoWindow;
use gpui::{App, Context, RenderImage};
use sharex_video_editor::model::{Media, Project};
use sharex_video_editor::previews::{Preview, Previews};
use sharex_video_editor::time::Time;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// The pictures of a media file, `step` apart.
pub(crate) struct Strip {
    pub step: Time,
    pub pictures: Vec<Option<(Arc<RenderImage>, f32)>>,
}

impl Strip {
    /// The picture nearest to `time` that is there, with its width for a height of 1.
    pub fn at(&self, time: Time) -> Option<&(Arc<RenderImage>, f32)> {
        let index = usize::try_from((time.0 + self.step.0 / 2) / self.step.0.max(1)).unwrap_or(0).min(self.pictures.len().saturating_sub(1));
        let before = self.pictures.get(..=index)?.iter().rev().find_map(Option::as_ref);
        before.or_else(|| self.pictures[index..].iter().find_map(Option::as_ref))
    }
}

pub(crate) struct MediaPreviews {
    maker: Previews,
    pub strips: HashMap<PathBuf, Strip>,
    pub levels: HashMap<PathBuf, Arc<Vec<u8>>>,
    /// Files whose previews were asked for.
    asked: HashSet<PathBuf>,
}

impl MediaPreviews {
    pub fn new<V: VideoWindow>(cx: &mut Context<V>) -> Self {
        // They are made on threads of their own.
        let (send, made) = async_channel::unbounded::<Preview>();
        let maker = Previews::new(move |p| {
            let _ = send.try_send(p);
        });
        cx.spawn(async move |this, cx| {
            while let Ok(first) = made.recv().await {
                let mut batch = vec![first];
                batch.extend(std::iter::from_fn(|| made.try_recv().ok()));
                let taken = this.update(cx, |this, cx| {
                    this.previews_mut().take(batch, cx);
                    cx.notify();
                });
                if taken.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { maker, strips: HashMap::new(), levels: HashMap::new(), asked: HashSet::new() }
    }

    pub fn take(&mut self, batch: Vec<Preview>, cx: &mut App) {
        for preview in batch {
            match preview {
                Preview::Picture { path, step, index, image } => {
                    // The file may have been taken out of the project meanwhile.
                    if !self.asked.contains(&path) {
                        continue;
                    }
                    let aspect = image.width as f32 / image.height.max(1) as f32;
                    let Some(pixels) = image::RgbaImage::from_raw(image.width, image.height, image.bgra) else { continue };
                    let strip = self.strips.entry(path).or_insert(Strip { step, pictures: Vec::new() });
                    if strip.pictures.len() <= index {
                        strip.pictures.resize(index + 1, None);
                    }
                    // The pixels are BGRA already, which is what `RenderImage` takes.
                    let made = (Arc::new(RenderImage::new([image::Frame::new(pixels)])), aspect);
                    if let Some((old, _)) = strip.pictures[index].replace(made) {
                        cx.drop_image(old, None);
                    }
                }
                Preview::Levels { path, levels } => {
                    if self.asked.contains(&path) {
                        self.levels.insert(path, levels);
                    }
                }
            }
        }
    }

    /// Asks for the previews of files new to the project, and lets go of those of files that left it. An undo that brings
    /// one back asks again.
    pub fn sync(&mut self, project: &Project, cx: &mut App) {
        let used: HashSet<&PathBuf> = project.media.iter().map(|m| &m.path).collect();
        for path in self.asked.extract_if(|path| !used.contains(path)) {
            self.maker.forget(&path);
        }
        self.levels.retain(|path, _| used.contains(path));
        for (_, strip) in self.strips.extract_if(|path, _| !used.contains(path)) {
            for (image, _) in strip.pictures.into_iter().flatten() {
                cx.drop_image(image, None);
            }
        }
        for media in &project.media {
            if self.asked.insert(media.path.clone()) {
                self.maker.request(media);
            }
        }
    }

    /// Asks again for the previews of a file that could not be read, when there are none.
    pub fn retry(&self, media: &Media) {
        if !self.strips.contains_key(&media.path) && !self.levels.contains_key(&media.path) {
            self.maker.request(media);
        }
    }
}
