//! Draws a project's picture at any time. The preview and the export both come from here, so they always look the same.

use crate::gpu::{Gpu, Work};
use crate::model::{Backdrop, Clip, Content, Grade, Id, Media, MediaKind, Project, Region, RegionKind};
use crate::scene::{self, Item, Reveal};
use crate::source::{read_image, Picture, VideoSource};
use crate::time::Time;
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use sharex_ffmpeg::{sys, DecodeOptions, Frame};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How many places in videos are kept open at once.
const OPEN_VIDEOS: usize = 10;

/// `Layer` in `shader.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct LayerUniform {
    to_clip: [[f32; 4]; 2],
    to_uv: [[f32; 4]; 2],
    to_rgb: [[f32; 4]; 3],
    half_size: [f32; 2],
    opacity: f32,
    kind: f32,
    density: [f32; 4],
    bounds: [f32; 4],
    look: [f32; 4],
    border: [f32; 4],
    grade: [f32; 4],
    reveal: [f32; 4],
    canvas: [f32; 4],
}

// The KIND constants of `shader.wgsl`.
const COLOR: f32 = 0.0;
const PLANES: f32 = 1.0;
const NV12: f32 = 2.0;
const BEHIND: f32 = 3.0;
const PIXELS: f32 = 4.0;
const SPOTLIGHT: f32 = 5.0;
const GRADIENT: f32 = 6.0;

/// What a layer reads.
enum Shown {
    /// Nothing: it draws its own colours.
    Nothing,
    Video(usize),
    Image(PathBuf),
    Drawing(u64),
    /// What was drawn so far, blurred this many pixels far (0: as it is).
    Behind(f32),
}

/// Text or a shape on the graphics card, at the size it was drawn for.
struct Drawing {
    textures: Textures,
    size: (u32, u32),
    used: u64,
}

/// A finished picture in memory.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Opaque BGRA, `width * 4` bytes a row.
    pub bgra: Vec<u8>,
}

/// A picture on the graphics card.
struct Textures {
    planes: Vec<wgpu::Texture>,
    bind_group: wgpu::BindGroup,
    kind: f32,
    /// YUV to RGB, as the picture's matrix and range want it.
    to_rgb: [[f32; 4]; 3],
    /// The stored size, before a turn.
    size: (u32, u32),
    /// Clockwise quarter turns to stand upright.
    turns: u32,
}

/// A video open at one place in it, with that picture's textures.
struct OpenVideo {
    source: VideoSource,
    shown: Option<(Arc<Picture>, Textures)>,
    used: u64,
}

struct Pipelines {
    layer: wgpu::RenderPipeline,
    smaller: wgpu::RenderPipeline,
    larger: wgpu::RenderPipeline,
    luma: wgpu::RenderPipeline,
    chroma: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Stands in for the planes a picture doesn't have.
    blank: wgpu::TextureView,
}

struct Targets {
    size: (u32, u32),
    picture: wgpu::Texture,
    /// A copy of what was drawn so far, and smaller and smaller ones to blur it by, each with its group to be read by.
    behind: Option<Vec<(wgpu::Texture, wgpu::BindGroup)>>,
    /// The picture as `plane0` of the YUV shaders, and the planes they draw, once an export needs them.
    yuv: Option<(wgpu::BindGroup, wgpu::Texture, wgpu::Texture)>,
}

pub struct Compositor {
    gpu: Gpu,
    pipelines: Pipelines,
    uniforms: wgpu::Buffer,
    /// For layers that read no picture.
    nothing: wgpu::BindGroup,
    /// Bytes from one layer's uniforms to the next, and how many fit.
    stride: u32,
    capacity: u32,
    targets: Option<Targets>,
    videos: Vec<OpenVideo>,
    images: HashMap<PathBuf, Textures>,
    drawings: HashMap<u64, Drawing>,
    renderer: sharex_render::Renderer,
    /// A zoom that is left out, while it is being set.
    bypass: Option<Id>,
    /// Files that could not be opened, so each is tried and reported once.
    broken: HashMap<PathBuf, String>,
    decode: DecodeOptions,
    tick: u64,
    /// Held while the rest is let go of, so it stays the last field.
    ending: Option<Work>,
}

impl Drop for Compositor {
    fn drop(&mut self) {
        self.ending = Some(Work::begin());
    }
}

const PICTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

impl Compositor {
    pub fn new(decode: DecodeOptions) -> Result<Self> {
        let work = Work::begin();
        let gpu = Gpu::new(&work)?;
        let pipelines = Pipelines::new(&gpu);
        let stride = (size_of::<LayerUniform>() as u32).next_multiple_of(gpu.device.limits().min_uniform_buffer_offset_alignment);
        let capacity = 16;
        let uniforms = uniform_buffer(&gpu, stride * capacity);
        let nothing = pipelines.bind(&gpu, &uniforms, &[]);
        work.watch_exit();
        Ok(Self { gpu, pipelines, uniforms, nothing, stride, capacity, targets: None, videos: Vec::new(), images: HashMap::new(), drawings: HashMap::new(), renderer: sharex_render::Renderer::new(), bypass: None, broken: HashMap::new(), decode, tick: 0, ending: None })
    }

    /// The graphics device went away: this compositor can't draw any more.
    pub fn is_lost(&self) -> bool {
        self.gpu.is_lost()
    }

    /// The media files that could not be drawn, with the reasons.
    pub fn broken(&self) -> &HashMap<PathBuf, String> {
        &self.broken
    }

    /// Draws without the zoom `clip`, so the window can show where it moves in.
    pub fn set_bypass(&mut self, clip: Option<Id>) {
        self.bypass = clip;
    }

    /// Tries files again that could not be opened.
    pub fn forget_broken(&mut self) {
        self.broken.clear();
    }

    /// The picture at `time`, `size` pixels large.
    pub fn render(&mut self, project: &Project, time: Time, size: (u32, u32)) -> Result<Image> {
        let work = Work::begin();
        let first = self.tick == 0;
        let encoder = self.draw(project, time, size)?;
        let (width, height) = size;
        let row = width as usize * 4;
        let mut bgra = Vec::with_capacity(row * height as usize);
        let targets = self.targets.as_ref().context("nothing was drawn")?;
        self.gpu.read(encoder, &[&targets.picture], |_, data, stride| {
            for line in data.chunks_exact(stride) {
                bgra.extend_from_slice(&line[..row]);
            }
        })?;
        if first {
            work.watch_exit();
        }
        Ok(Image { width, height, bgra })
    }

    /// The picture at `time` for an encoder, into an NV12 `frame` whose size is the picture's.
    pub fn render_nv12(&mut self, project: &Project, time: Time, frame: &mut Frame) -> Result<()> {
        let size = (frame.width(), frame.height());
        let work = Work::begin();
        let first = self.tick == 0;
        let mut encoder = self.draw(project, time, size)?;
        let targets = self.targets.as_mut().context("nothing was drawn")?;
        let (gpu, pipelines) = (&mut self.gpu, &self.pipelines);
        let (group, luma, chroma) = targets.yuv.get_or_insert_with(|| {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
            let luma = gpu.texture(wgpu::TextureFormat::R8Unorm, size.0, size.1, usage);
            let chroma = gpu.texture(wgpu::TextureFormat::Rg8Unorm, size.0.div_ceil(2), size.1.div_ceil(2), usage);
            (pipelines.bind(gpu, &self.uniforms, &[&targets.picture]), luma, chroma)
        });
        for (pipeline, target) in [(&pipelines.luma, &*luma), (&pipelines.chroma, &*chroma)] {
            let mut pass = begin_pass(&mut encoder, target, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &*group, &[0]);
            pass.draw(0..3, 0..1);
        }
        let mut failed = false;
        gpu.read(encoder, &[luma, chroma], |plane, data, stride| {
            let rows = if plane == 0 { size.1 } else { size.1.div_ceil(2) } as usize;
            let bytes = if plane == 0 { size.0 } else { size.0.div_ceil(2) * 2 } as usize;
            let to = frame.stride(plane) as usize;
            let Some(out) = frame.plane_mut(plane, rows) else {
                failed = true;
                return;
            };
            for (from, to) in data.chunks_exact(stride).zip(out.chunks_exact_mut(to)) {
                to[..bytes].copy_from_slice(&from[..bytes]);
            }
        })?;
        if first {
            work.watch_exit();
        }
        anyhow::ensure!(!failed, "the encoder's picture can't be written");
        Ok(())
    }

    /// Draws the layers at `time`, the lowest first.
    fn draw(&mut self, project: &Project, time: Time, size: (u32, u32)) -> Result<wgpu::CommandEncoder> {
        self.tick += 1;
        if self.targets.as_ref().is_none_or(|t| t.size != size) {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING;
            self.targets = Some(Targets { size, picture: self.gpu.texture(PICTURE_FORMAT, size.0, size.1, usage), behind: None, yuv: None });
        }
        let canvas = (f64::from(size.0), f64::from(size.1));
        let items = scene::items(project, time, canvas, self.bypass);
        let mut layers: Vec<(LayerUniform, Shown)> = Vec::new();
        let mut taken = Vec::new();
        let base = self.backdrop(project, &items, size, &mut layers);
        for item in &items {
            match self.layer(project, item, size, &mut taken) {
                Ok(layer) => {
                    layers.extend(layer);
                    self.pointer_layers(project, item, canvas, &mut layers);
                }
                Err(e) => {
                    if let Some(media) = project.media_of(item.clip) {
                        self.note_broken(&media.path, &e);
                    }
                }
            }
        }

        // One block of uniforms for each layer, and for each step of the blurs.
        let blurs = layers.iter().filter_map(|(_, shown)| if let Shown::Behind(radius) = shown { Some(blur_steps(*radius, size).0 * 2) } else { None });
        let blocks = layers.len() + blurs.sum::<usize>();
        if blocks as u32 > self.capacity {
            // Every bind group holds the old buffer, so the textures go with it.
            self.capacity = (blocks as u32).next_power_of_two();
            self.uniforms = uniform_buffer(&self.gpu, self.stride * self.capacity);
            self.nothing = self.pipelines.bind(&self.gpu, &self.uniforms, &[]);
            self.videos.iter_mut().for_each(|v| v.shown = None);
            self.images.clear();
            self.drawings.clear();
            self.targets = None;
            return self.draw(project, time, size);
        }
        let targets = self.targets.as_mut().context("nothing to draw on")?;
        let (gpu, pipelines, stride) = (&self.gpu, &self.pipelines, self.stride);
        let mut next = 0;
        let mut write = |uniform: &LayerUniform| {
            let offset = next * stride;
            gpu.queue.write_buffer(&self.uniforms, u64::from(offset), bytemuck::bytes_of(uniform));
            next += 1;
            offset
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let [r, g, b, _] = base.map(f64::from);
        let mut load = wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 });
        let mut rest = &layers[..];
        loop {
            // Layers up to the next one that reads what is there: that one needs a copy first.
            let until = rest.iter().position(|(_, s)| matches!(s, Shown::Behind(_))).unwrap_or(rest.len());
            let (now, later) = rest.split_at(until);
            {
                let mut pass = begin_pass(&mut encoder, &targets.picture, load);
                pass.set_pipeline(&pipelines.layer);
                for (uniform, shown) in now {
                    let group = match shown {
                        Shown::Video(v) => self.videos[*v].shown.as_ref().map(|(_, t)| &t.bind_group),
                        Shown::Image(path) => self.images.get(path).map(|t| &t.bind_group),
                        Shown::Drawing(key) => self.drawings.get(key).map(|d| &d.textures.bind_group),
                        Shown::Nothing | Shown::Behind(_) => Some(&self.nothing),
                    };
                    let Some(group) = group else { continue };
                    pass.set_bind_group(0, group, &[write(uniform)]);
                    pass.draw(0..4, 0..1);
                }
            }
            load = wgpu::LoadOp::Load;
            let Some(((uniform, Shown::Behind(radius)), later)) = later.split_first() else { break };
            let behind = targets.behind.get_or_insert_with(|| {
                let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING;
                let sizes = (0..MOST_BLUR_STEPS as u32 + 1).map(|n| ((size.0 >> n).max(1), (size.1 >> n).max(1)));
                sizes.map(|(w, h)| gpu.texture(PICTURE_FORMAT, w, h, usage)).map(|t| (pipelines.bind(gpu, &self.uniforms, &[&t]), t)).map(|(g, t)| (t, g)).collect()
            });
            encoder.copy_texture_to_texture(targets.picture.as_image_copy(), behind[0].0.as_image_copy(), targets.picture.size());
            let (steps, reach) = blur_steps(*radius, size);
            let mut step = |from: usize, to: usize, pipeline: &wgpu::RenderPipeline| {
                let read = &behind[from].0;
                let half_pixel = [0.5 * reach / read.width() as f32, 0.5 * reach / read.height() as f32];
                let offset = write(&LayerUniform { half_size: half_pixel, ..Default::default() });
                let mut pass = begin_pass(&mut encoder, &behind[to].0, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &behind[from].1, &[offset]);
                pass.draw(0..3, 0..1);
            };
            (0..steps).for_each(|n| step(n, n + 1, &pipelines.smaller));
            (0..steps).rev().for_each(|n| step(n + 1, n, &pipelines.larger));
            let offset = write(uniform);
            let mut pass = begin_pass(&mut encoder, &targets.picture, load);
            pass.set_pipeline(&pipelines.layer);
            pass.set_bind_group(0, &behind[0].1, &[offset]);
            pass.draw(0..4, 0..1);
            drop(pass);
            rest = later;
        }
        self.forget_drawings();
        Ok(encoder)
    }

    /// Lets go of the drawings that were not used for long, and of the oldest when there are many: a shape being sized is
    /// drawn anew for every step.
    fn forget_drawings(&mut self) {
        const MOST_BYTES: u64 = 64 << 20;
        let tick = self.tick;
        let mut kept: Vec<(u64, u64, u64)> = self.drawings.iter().map(|(&key, d)| (d.used, key, u64::from(d.size.0) * u64::from(d.size.1) * 4)).collect();
        kept.sort_unstable_by_key(|k| std::cmp::Reverse(k.0));
        let mut bytes = 0;
        for (used, key, size) in kept {
            bytes += size;
            if used < tick && (bytes > MOST_BYTES || tick - used >= 240) {
                self.drawings.remove(&key);
            }
        }
    }

    fn note_broken(&mut self, path: &Path, e: &anyhow::Error) {
        log::warn!("{} can't be drawn: {e:#}", path.display());
        self.broken.insert(path.to_path_buf(), format!("{e:#}"));
    }

    /// Adds the layers that lie behind every clip and gives the colour under them.
    fn backdrop(&mut self, project: &Project, items: &[Item], size: (u32, u32), layers: &mut Vec<(LayerUniform, Shown)>) -> [f32; 4] {
        let canvas = (f64::from(size.0), f64::from(size.1));
        let whole = Place { center: (canvas.0 / 2.0, canvas.1 / 2.0), size: canvas, rotation: 0.0 };
        match &project.canvas.backdrop {
            Backdrop::Color(color) => return color.to_f32(),
            Backdrop::Gradient { from, to, angle } => {
                let mut u = LayerUniform::placed(&whole, canvas);
                (u.kind, u.to_rgb[0], u.to_rgb[1]) = (GRADIENT, from.to_f32(), to.to_f32());
                // Along the angle, from one corner's reach to the other's.
                let (sin, cos) = angle.to_radians().sin_cos();
                let (x, y) = (-sin, cos);
                let reach = (x * canvas.0).abs() + (y * canvas.1).abs();
                u.to_uv[0] = [(x / reach) as f32, (y / reach) as f32, 0.5, 0.0];
                layers.push((u, Shown::Nothing));
                return from.to_f32();
            }
            Backdrop::Image { path } => {
                if !self.broken.contains_key(path) {
                    match self.load_image(path) {
                        Ok(()) => {
                            if let Some(t) = self.images.get(path) {
                                let place = whole.covering((f64::from(t.size.0), f64::from(t.size.1)));
                                let mut u = LayerUniform::placed(&place, canvas);
                                u.show(t, &place, Default::default(), (false, false));
                                layers.push((u, Shown::Image(path.clone())));
                            }
                        }
                        Err(e) => self.note_broken(path, &e),
                    }
                }
            }
            Backdrop::Blur { strength } => {
                // The main track's clip, or the lowest there is, over the whole canvas.
                let lowest = items.iter().find(|i| matches!(i.clip.content, Content::Media(_)));
                if let Some(item) = lowest {
                    let mut plain = item.clone();
                    let place = whole.covering(scene::natural_size(project, item.clip).unwrap_or((16.0, 9.0)));
                    (plain.center, plain.size, plain.rotation, plain.opacity, plain.reveal) = (place.center, place.size, 0.0, 1.0, None);
                    // The clip itself is the next to be drawn, with the same picture: nothing is taken.
                    if let Ok(Some((mut u, shown))) = self.layer(project, &plain, size, &mut Vec::new()) {
                        (u.look, u.canvas[2]) = ([0.0; 4], 0.0);
                        layers.push((u, shown));
                        let mut u = LayerUniform::placed(&whole, canvas);
                        u.kind = BEHIND;
                        layers.push((u, Shown::Behind((strength.clamp(0.05, 1.0) * canvas.1 * 0.09) as f32)));
                        // Darker, so the picture in front stands out.
                        let mut u = LayerUniform::placed(&whole, canvas);
                        (u.kind, u.opacity) = (GRADIENT, 0.3);
                        (u.to_rgb[0], u.to_rgb[1]) = ([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]);
                        layers.push((u, Shown::Nothing));
                    }
                }
            }
        }
        [0.0, 0.0, 0.0, 1.0]
    }

    /// What `item` looks like, or `None` when it shows nothing.
    fn layer(&mut self, project: &Project, item: &Item, size: (u32, u32), taken: &mut Vec<usize>) -> Result<Option<(LayerUniform, Shown)>> {
        let canvas = (f64::from(size.0), f64::from(size.1));
        let clip = item.clip;
        let place = Place { center: item.center, size: item.size, rotation: item.rotation };
        let mut u = LayerUniform::placed(&place, canvas);
        u.opacity = item.opacity as f32;
        if let Some(reveal) = item.reveal {
            u.reveal(reveal);
        }
        let shown = match &clip.content {
            Content::Media(_) => {
                let Some(media) = project.media_of(clip).filter(|m| !self.broken.contains_key(&m.path)) else { return Ok(None) };
                let shown = if media.kind == MediaKind::Image {
                    self.load_image(&media.path)?;
                    Shown::Image(media.path.clone())
                } else {
                    let v = self.load_picture(media, clip.source_time(item.time), taken)?;
                    taken.push(v);
                    Shown::Video(v)
                };
                let textures = match &shown {
                    Shown::Video(v) => self.videos[*v].shown.as_ref().map(|(_, t)| t),
                    _ => self.images.get(&media.path),
                };
                let Some(textures) = textures else { return Ok(None) };
                let p = &clip.placement;
                u.show(textures, &place, p.crop.valid(), (p.flip_x, p.flip_y));
                u.dress(clip, &place, item.view * canvas.1);
                shown
            }
            Content::Text(_) | Content::Shape(_) => {
                let key = self.load_drawing(&clip.content, item.size)?;
                let Some(drawing) = self.drawings.get(&key) else { return Ok(None) };
                u.show(&drawing.textures, &place, Default::default(), (false, false));
                Shown::Drawing(key)
            }
            Content::Region(region) => {
                let shown = u.region(region, &place, canvas, item);
                if region.kind == RegionKind::Spotlight { Shown::Nothing } else { Shown::Behind(shown) }
            }
            Content::Zoom(_) => return Ok(None),
        };
        Ok(Some((u, shown)))
    }

    /// Adds what is drawn for the mouse pointer of a recording: rings where it clicked, and the pointer itself.
    fn pointer_layers(&mut self, project: &Project, item: &Item, canvas: (f64, f64), layers: &mut Vec<(LayerUniform, Shown)>) {
        /// How long a ring spreads, and how long the pointer is pressed.
        const RING: f64 = 0.55;
        const PRESS: f64 = 0.16;
        let (clip, look) = (item.clip, &item.clip.pointer);
        if !look.clicks && !look.show {
            return;
        }
        let Some(track) = project.media_of(clip).and_then(|m| m.pointer.clone()) else { return };
        let speed = clip.source().map_or(1.0, |s| s.speed);
        let now = clip.source_time(item.time);
        // From a place in the media to pixels, by way of where the clip was put.
        let Some(home) = scene::media_point(project, clip, middle(clip)) else { return };
        let grow = item.size.1 / scene::natural_size(project, clip).map_or(1.0, |n| n.1 * clip.placement.scale * canvas.1).max(1e-9);
        let place = |point: (f64, f64)| {
            let (x, y) = scene::media_point(project, clip, point)?;
            Some((item.center.0 + (x - home.0) * canvas.0 * grow, item.center.1 + (y - home.1) * canvas.1 * grow))
        };
        let recent: Vec<(f64, (f64, f64))> = track
            .clicks_between(now - Time::from_seconds(RING * speed), now + Time(1))
            .map(|(at, point)| ((now - at).seconds() / speed, point))
            .collect();
        if look.clicks {
            for &(age, point) in &recent {
                let Some(center) = place(point) else { continue };
                let part = age / RING;
                let size = canvas.1 * grow * (0.03 + 0.07 * scene::ease(part.powf(0.6)));
                let mut u = LayerUniform::placed(&Place { center, size: (size, size), rotation: 0.0 }, canvas);
                let color = look.click_color.to_f32();
                u.kind = GRADIENT;
                // Its inside is lighter than its edge.
                let inside = [color[0], color[1], color[2], color[3] * 0.35];
                (u.to_rgb[0], u.to_rgb[1]) = (inside, inside);
                u.look = [(size / 2.0) as f32, (canvas.1 * grow * 0.004) as f32, 0.0, 0.0];
                u.border = color;
                u.opacity = (item.opacity * (1.0 - part * part)) as f32;
                item.reveal.into_iter().for_each(|r| u.reveal(r));
                layers.push((u, Shown::Nothing));
            }
        }
        if look.show
            && let Some(tip) = track.smoothed(now, look.smooth.clamp(0.0, 1.0) * 0.6 * speed).and_then(place)
        {
            let pressed = recent.iter().map(|c| c.0).fold(f64::MAX, f64::min);
            let size = canvas.1 * grow * look.size.clamp(0.005, 0.3) * if pressed < PRESS { 0.86 } else { 1.0 };
            let Some(drawing) = self.pointer_picture() else { return };
            // The picture's upper left corner is the pointer's tip.
            let inset = crate::drawing::POINTER_TIP * size;
            let place = Place { center: (tip.0 + size / 2.0 - inset, tip.1 + size / 2.0 - inset), size: (size, size), rotation: 0.0 };
            let mut u = LayerUniform::placed(&place, canvas);
            if let Some(d) = self.drawings.get(&drawing) {
                u.show(&d.textures, &place, Default::default(), (false, false));
            }
            u.opacity = item.opacity as f32;
            item.reveal.into_iter().for_each(|r| u.reveal(r));
            layers.push((u, Shown::Drawing(drawing)));
        }
    }

    /// The drawn pointer's key, once it is on the graphics card.
    fn pointer_picture(&mut self) -> Option<u64> {
        const KEY: u64 = 1;
        if !self.drawings.contains_key(&KEY) {
            let image = crate::drawing::pointer(256)?;
            let textures = self.image_textures(&image);
            self.drawings.insert(KEY, Drawing { textures, size: image.dimensions(), used: 0 });
        }
        self.drawings.get_mut(&KEY)?.used = self.tick;
        Some(KEY)
    }

    /// Draws text or a shape for a place `size` pixels large, unless it is there already. Gives its key.
    fn load_drawing(&mut self, content: &Content, size: (f64, f64)) -> Result<u64> {
        let key = crate::drawing::key(content);
        let most = f64::from(self.gpu.device.limits().max_texture_dimension_2d.min(8192));
        // In steps of half an octave, so a zoom doesn't draw it again for each picture.
        let step = |v: f64| 2f64.powf((v.max(1.0).log2() * 2.0).ceil() / 2.0);
        let grow = (step(size.1) / size.1.max(1.0)).min(most / size.0.max(size.1).max(1.0));
        let wanted = ((size.0 * grow).ceil().max(1.0) as u32, (size.1 * grow).ceil().max(1.0) as u32);
        // One that was drawn larger does as well, up to four times.
        let good = |d: &Drawing| f64::from(d.size.1) >= size.1.min(f64::from(wanted.1)) && d.size.1 <= wanted.1 * 4;
        if !self.drawings.get(&key).is_some_and(good) {
            let image = crate::drawing::draw(content, &mut self.renderer, wanted).context("nothing to draw")?;
            let textures = self.image_textures(&image);
            self.drawings.insert(key, Drawing { textures, size: wanted, used: 0 });
        }
        if let Some(d) = self.drawings.get_mut(&key) {
            d.used = self.tick;
        }
        Ok(key)
    }

    fn image_textures(&self, image: &image::RgbaImage) -> Textures {
        let (width, height) = image.dimensions();
        let texture = self.gpu.texture(wgpu::TextureFormat::Rgba8Unorm, width, height, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        self.gpu.upload(&texture, image, width * 4);
        let bind_group = self.pipelines.bind(&self.gpu, &self.uniforms, &[&texture]);
        Textures { planes: vec![texture], bind_group, kind: COLOR, to_rgb: Default::default(), size: (width, height), turns: 0 }
    }

    /// Puts the picture of `media` at `time` on the graphics card and gives the number of the open video that has it.
    /// `taken` are the ones other layers of this picture use.
    fn load_picture(&mut self, media: &Media, time: Time, taken: &[usize]) -> Result<usize> {
        // The one that has the least to decode to get there, or else one that would have to seek anyway.
        let mut best: Option<(usize, Option<Time>)> = None;
        for (i, video) in self.videos.iter().enumerate() {
            if taken.contains(&i) || video.source.path() != media.path {
                continue;
            }
            let distance = video.source.distance(time);
            let closer = match (best, distance) {
                (None, _) => true,
                (Some((_, None)), Some(_)) => true,
                (Some((_, Some(b))), Some(d)) => d < b,
                (Some((j, None)), None) => video.used < self.videos[j].used,
                (Some((_, Some(_))), None) => false,
            };
            if closer {
                best = Some((i, distance));
            }
        }
        // Two places in one file (a cut that jumps back and forth) each keep an open video for a while.
        let recent = |v: &OpenVideo| self.tick.saturating_sub(v.used) < 120;
        let open = self.videos.iter().filter(|v| v.source.path() == media.path).count();
        let index = match best {
            Some((i, Some(_))) => i,
            Some((i, None)) if !recent(&self.videos[i]) || open >= 2 => i,
            _ => {
                let source = VideoSource::open(&media.path, self.decode)?;
                let video = OpenVideo { source, shown: None, used: self.tick };
                if self.videos.len() < OPEN_VIDEOS {
                    self.videos.push(video);
                    self.videos.len() - 1
                } else {
                    let oldest = (0..self.videos.len()).filter(|i| !taken.contains(i)).min_by_key(|&i| self.videos[i].used);
                    let i = oldest.context("too many videos at once")?;
                    self.videos[i] = video;
                    i
                }
            }
        };
        let video = &mut self.videos[index];
        video.used = self.tick;
        let picture = video.source.picture_at(time)?;
        if video.shown.as_ref().is_none_or(|(shown, _)| !Arc::ptr_eq(shown, &picture)) {
            let old = video.shown.take().map(|(_, t)| t);
            let turns = video.source.stream().rotation / 90;
            let textures = upload_frame(&self.gpu, &self.pipelines, &self.uniforms, &picture.frame, turns, old)?;
            video.shown = Some((picture, textures));
        }
        Ok(index)
    }

    fn load_image(&mut self, path: &Path) -> Result<()> {
        if self.images.contains_key(path) {
            return Ok(());
        }
        let mut image = read_image(path)?;
        let most = self.gpu.device.limits().max_texture_dimension_2d;
        if image.width().max(image.height()) > most {
            let by = f64::from(most) / f64::from(image.width().max(image.height()));
            let side = |v: u32| ((f64::from(v) * by) as u32).max(1);
            image = sharex_imaging::resize_filtered(&image, side(image.width()), side(image.height()), image::imageops::FilterType::Triangle);
        }
        let textures = self.image_textures(&image);
        self.images.insert(path.to_path_buf(), textures);
        Ok(())
    }

    /// Closes the files that `project` doesn't use any more.
    pub fn release_unused(&mut self, project: &Project) {
        let _work = Work::begin();
        let backdrop = if let Backdrop::Image { path } = &project.canvas.backdrop { Some(path.as_path()) } else { None };
        let used = |path: &Path| project.media.iter().any(|m| m.path == path) || backdrop == Some(path);
        self.videos.retain(|v| used(v.source.path()));
        self.images.retain(|path, _| used(path));
        self.broken.retain(|path, _| used(path));
    }
}

/// The middle of what a crop leaves of a clip's media.
fn middle(clip: &Clip) -> (f64, f64) {
    let c = clip.placement.crop.valid();
    ((c.left + 1.0 - c.right) / 2.0, (c.top + 1.0 - c.bottom) / 2.0)
}

fn uniform_buffer(gpu: &Gpu, size: u32) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("layers"),
        size: u64::from(size),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn begin_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, target: &wgpu::Texture, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &target.create_view(&Default::default()),
            resolve_target: None,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            depth_slice: None,
        })],
        ..Default::default()
    })
}

/// Puts a decoded picture on the graphics card, in the textures of the one before it when they fit.
fn upload_frame(gpu: &Gpu, pipelines: &Pipelines, uniforms: &wgpu::Buffer, frame: &Frame, turns: u32, old: Option<Textures>) -> Result<Textures> {
    use wgpu::TextureFormat::{Bgra8Unorm, R8Unorm, Rg8Unorm};
    let (w, h) = (frame.width(), frame.height());
    let (half_w, half_h) = (w.div_ceil(2), h.div_ceil(2));
    let (kind, planes): (f32, Vec<_>) = match frame.format() {
        sys::AV_PIX_FMT_BGRA => (COLOR, vec![(Bgra8Unorm, w, h)]),
        sys::AV_PIX_FMT_NV12 => (NV12, vec![(R8Unorm, w, h), (Rg8Unorm, half_w, half_h)]),
        sys::AV_PIX_FMT_YUV422P | sys::AV_PIX_FMT_YUVJ422P => (PLANES, vec![(R8Unorm, w, h), (R8Unorm, half_w, h), (R8Unorm, half_w, h)]),
        sys::AV_PIX_FMT_YUV444P | sys::AV_PIX_FMT_YUVJ444P => (PLANES, vec![(R8Unorm, w, h); 3]),
        _ => (PLANES, vec![(R8Unorm, w, h), (R8Unorm, half_w, half_h), (R8Unorm, half_w, half_h)]),
    };
    let fits = |t: &Textures| t.planes.len() == planes.len() && t.planes.iter().zip(&planes).all(|(t, &(f, w, h))| (t.format(), t.width(), t.height()) == (f, w, h));
    let mut textures = match old.filter(fits) {
        Some(old) => old,
        None => {
            let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
            let made: Vec<_> = planes.iter().map(|&(format, w, h)| gpu.texture(format, w, h, usage)).collect();
            let bind_group = pipelines.bind(gpu, uniforms, &made.iter().collect::<Vec<_>>());
            Textures { planes: made, bind_group, kind, to_rgb: Default::default(), size: (w, h), turns }
        }
    };
    for (i, texture) in textures.planes.iter().enumerate() {
        let data = frame.plane(i, texture.height() as usize).context("the picture has no such plane")?;
        gpu.upload(texture, data, frame.stride(i) as u32);
    }
    textures.kind = kind;
    let full = frame.color_range() == sys::AVCOL_RANGE_JPEG || matches!(frame.format(), sys::AV_PIX_FMT_YUVJ420P | sys::AV_PIX_FMT_YUVJ422P | sys::AV_PIX_FMT_YUVJ444P);
    textures.to_rgb = yuv_to_rgb(frame.color_space(), full, h);
    Ok(textures)
}

/// The rows that turn (y, u, v, 1), each from 0 to 1, into red, green and blue. An unknown matrix is BT.709 for HD
/// pictures and BT.601 for smaller ones, as players take it.
fn yuv_to_rgb(space: sys::AVColorSpace, full: bool, height: u32) -> [[f32; 4]; 3] {
    let (kr, kb) = match space {
        sys::AVCOL_SPC_BT709 => (0.2126, 0.0722),
        sys::AVCOL_SPC_BT2020_NCL | sys::AVCOL_SPC_BT2020_CL => (0.2627, 0.0593),
        sys::AVCOL_SPC_SMPTE170M | sys::AVCOL_SPC_BT470BG => (0.299, 0.114),
        _ if height >= 720 => (0.2126, 0.0722),
        _ => (0.299, 0.114),
    };
    let kg = 1.0 - kr - kb;
    let (y_scale, y_zero, c_scale) = if full { (1.0, 0.0, 1.0) } else { (255.0 / 219.0, 16.0 / 255.0, 255.0 / 224.0) };
    let middle = 128.0 / 255.0;
    let row = |u: f64, v: f64| {
        let (u, v) = (u * c_scale, v * c_scale);
        [y_scale, u, v, -y_scale * y_zero - (u + v) * middle].map(|x| x as f32)
    };
    [row(0.0, 2.0 * (1.0 - kr)), row(-2.0 * kb * (1.0 - kb) / kg, -2.0 * kr * (1.0 - kr) / kg), row(2.0 * (1.0 - kb), 0.0)]
}

/// Where a layer goes, in pixels of the picture.
#[derive(Clone, Copy)]
struct Place {
    center: (f64, f64),
    size: (f64, f64),
    /// Clockwise, in degrees.
    rotation: f64,
}

impl Place {
    /// The place that covers all of this one with a picture of `shape`.
    fn covering(&self, shape: (f64, f64)) -> Place {
        let (w, h) = (shape.0.max(1e-6), shape.1.max(1e-6));
        let by = (self.size.0 / w).max(self.size.1 / h);
        Place { size: (w * by, h * by), ..*self }
    }
}

impl LayerUniform {
    /// A quad at `place`, with nothing changed about its picture.
    fn placed(place: &Place, canvas: (f64, f64)) -> Self {
        let ((cw, ch), (x, y), (w, h)) = (canvas, place.center, place.size);
        let (sin, cos) = place.rotation.to_radians().sin_cos();
        // Pixels from the quad's middle, turned and moved, to clip space (whose y points up).
        let to_clip = [
            [2.0 * cos / cw, -2.0 * sin / cw, 2.0 * x / cw - 1.0, 0.0],
            [-2.0 * sin / ch, -2.0 * cos / ch, 1.0 - 2.0 * y / ch, 0.0],
        ];
        Self {
            to_clip: to_clip.map(|r| r.map(|x| x as f32)),
            half_size: [(w / 2.0) as f32, (h / 2.0) as f32],
            opacity: 1.0,
            bounds: [0.0, 0.0, 1.0, 1.0],
            grade: [0.0, 1.0, 1.0, 0.0],
            canvas: [cw as f32, ch as f32, 0.0, 0.0],
            ..Default::default()
        }
    }

    /// Shows a picture that fills the quad, cut off by `crop` and mirrored by `flip`.
    fn show(&mut self, textures: &Textures, place: &Place, crop: crate::model::Insets, flip: (bool, bool)) {
        let (w, h) = place.size;
        // Pixels from the quad's middle to the upright picture, 0 to 1.
        let axis = |size: f64, from: f64, to: f64, flip: bool| {
            let span = (1.0 - from - to) / size.max(1e-6) * if flip { -1.0 } else { 1.0 };
            (span, (from + 1.0 - to) / 2.0)
        };
        let ((ux, u0), (vy, v0)) = (axis(w, crop.left, crop.right, flip.0), axis(h, crop.top, crop.bottom, flip.1));
        // The upright picture to the stored one, which stands `turns` quarters counterclockwise of it.
        let (u, v) = ([ux, 0.0, u0, 0.0], [0.0, vy, v0, 0.0]);
        let from_end = |r: [f64; 4]| [-r[0], -r[1], 1.0 - r[2], 0.0];
        let to_uv = match textures.turns % 4 {
            1 => [v, from_end(u)],
            2 => [from_end(u), from_end(v)],
            3 => [from_end(v), u],
            _ => [u, v],
        };
        let (tw, th) = (f64::from(textures.size.0), f64::from(textures.size.1));
        let density = |axis: usize| (to_uv[0][axis].abs() * tw).max(to_uv[1][axis].abs() * th) as f32;
        // From half a pixel inside the crop to half a pixel inside its other end.
        let bounds = |r: [f64; 4], pixels: f64| {
            let reach = (r[0].abs() * w + r[1].abs() * h) / 2.0 - 0.5 / pixels;
            if reach > 0.0 { (r[2] - reach, r[2] + reach) } else { (r[2], r[2]) }
        };
        let ((left, right), (top, bottom)) = (bounds(to_uv[0], tw), bounds(to_uv[1], th));
        self.to_uv = to_uv.map(|r| r.map(|x| x as f32));
        self.to_rgb = textures.to_rgb;
        self.kind = textures.kind;
        self.density = [density(0), density(1), 0.0, 0.0];
        self.bounds = [left, top, right, bottom].map(|x| x as f32);
    }

    /// Adds the clip's frame and colours. `height` is the canvas's in pixels, as large as a zoom shows it.
    fn dress(&mut self, clip: &Clip, place: &Place, height: f64) {
        let look = &clip.look;
        let shorter = place.size.0.min(place.size.1) / 2.0;
        let radius = (look.radius * height * clip.placement.scale.min(1.0)).clamp(0.0, shorter);
        let shadow = look.shadow.clamp(0.0, 1.0);
        let blur = if shadow > 0.0 { height * 0.035 } else { 0.0 };
        self.look = [radius as f32, (look.border * height).clamp(0.0, shorter) as f32, blur as f32, shadow as f32];
        self.border = look.border_color.to_f32();
        let Grade { exposure, contrast, saturation, temperature, vignette } = clip.color;
        // Contrast and saturation up to double, and down to nothing.
        self.grade = [exposure * 2.0, 1.0 + contrast * if contrast > 0.0 { 1.0 } else { 0.8 }, 1.0 + saturation, temperature].map(|x| x as f32);
        self.canvas[2] = vignette.clamp(0.0, 1.0) as f32;
    }

    fn reveal(&mut self, reveal: Reveal) {
        const SOFT: f64 = 0.04;
        // The soft edge starts and ends off the canvas.
        let (x, y) = reveal.direction;
        let start = x.min(0.0) + y.min(0.0);
        let edge = start + (reveal.edge - start) * (1.0 + SOFT);
        self.reveal = [x, y, edge, SOFT].map(|x| x as f32);
    }

    /// Changes what lies behind the quad. Gives how far that is to be blurred, in pixels.
    fn region(&mut self, region: &Region, place: &Place, canvas: (f64, f64), item: &Item) -> f32 {
        let shorter = place.size.0.min(place.size.1) / 2.0;
        let strength = region.strength.clamp(0.0, 1.0);
        let height = canvas.1 * item.view;
        self.look[0] = (region.round.clamp(0.0, 1.0) * shorter) as f32;
        self.canvas[3] = (region.feather.clamp(0.0, 1.0) * shorter) as f32;
        match region.kind {
            RegionKind::Blur => {
                self.kind = BEHIND;
                (height * (0.004 + 0.076 * strength)) as f32
            }
            RegionKind::Pixelate => {
                self.kind = PIXELS;
                self.density[0] = (height * (0.008 + 0.05 * strength)).round().max(2.0) as f32;
                self.bounds = [place.center.0 as f32, place.center.1 as f32, 0.0, 0.0];
                0.0
            }
            RegionKind::Spotlight => {
                // The quad is the whole canvas; the region is where it stays light.
                let whole = Place { center: (canvas.0 / 2.0, canvas.1 / 2.0), size: canvas, rotation: 0.0 };
                let (sin, cos) = place.rotation.to_radians().sin_cos();
                let (dx, dy) = (whole.center.0 - place.center.0, whole.center.1 - place.center.1);
                *self = Self {
                    kind: SPOTLIGHT,
                    opacity: self.opacity * (0.25 + 0.7 * strength) as f32,
                    look: self.look,
                    canvas: self.canvas,
                    reveal: self.reveal,
                    density: [(place.size.0 / 2.0) as f32, (place.size.1 / 2.0) as f32, 0.0, 0.0],
                    to_uv: [[cos, sin, dx * cos + dy * sin, 0.0], [-sin, cos, dy * cos - dx * sin, 0.0]].map(|r| r.map(|x| x as f32)),
                    ..Self::placed(&whole, canvas)
                };
                0.0
            }
        }
    }
}

/// The most times a picture is halved to blur it.
const MOST_BLUR_STEPS: usize = 7;

/// How often to halve a picture of `size` for a blur `radius` pixels far, and how far each step reaches.
fn blur_steps(radius: f32, size: (u32, u32)) -> (usize, f32) {
    if radius < 0.5 {
        return (0, 0.0);
    }
    // Each halving doubles the reach.
    let most = (size.0.min(size.1).max(2).ilog2() as usize).min(MOST_BLUR_STEPS);
    let steps = ((radius / 1.5).log2().ceil().max(1.0) as usize).clamp(1, most.max(1));
    (steps, (radius / (1.5 * 2f32.powi(steps as i32))).clamp(0.5, 1.5) * 2.0)
}

impl Pipelines {
    fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("compositor"), source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()) });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("layer"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                texture(2),
                texture(3),
                texture(4),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = |vertex: &str, fragment: &str, format, blend, topology| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(vertex), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let strip = wgpu::PrimitiveTopology::TriangleStrip;
        let list = wgpu::PrimitiveTopology::TriangleList;
        Self {
            layer: pipeline("vs_layer", "fs_layer", PICTURE_FORMAT, over, strip),
            smaller: pipeline("vs_blur", "fs_smaller", PICTURE_FORMAT, None, list),
            larger: pipeline("vs_blur", "fs_larger", PICTURE_FORMAT, None, list),
            luma: pipeline("vs_whole", "fs_luma", wgpu::TextureFormat::R8Unorm, None, list),
            chroma: pipeline("vs_whole", "fs_chroma", wgpu::TextureFormat::Rg8Unorm, None, list),
            layout,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() }),
            blank: gpu.texture(wgpu::TextureFormat::R8Unorm, 1, 1, wgpu::TextureUsages::TEXTURE_BINDING).create_view(&Default::default()),
        }
    }

    fn bind(&self, gpu: &Gpu, uniforms: &wgpu::Buffer, planes: &[&wgpu::Texture]) -> wgpu::BindGroup {
        let views: Vec<_> = planes.iter().map(|t| t.create_view(&Default::default())).collect();
        let plane = |i: usize| wgpu::BindGroupEntry { binding: 2 + i as u32, resource: wgpu::BindingResource::TextureView(views.get(i).unwrap_or(&self.blank)) };
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: uniforms, offset: 0, size: std::num::NonZeroU64::new(size_of::<LayerUniform>() as u64) }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                plane(0),
                plane(1),
                plane(2),
            ],
        })
    }
}
