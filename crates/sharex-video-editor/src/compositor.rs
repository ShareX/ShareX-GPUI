//! Draws a project's picture at any time. The preview and the export both come from here, so they always look the same.

use crate::gpu::Gpu;
use crate::model::{Backdrop, Clip, Id, Media, MediaKind, Placement, Project, TrackKind};
use crate::source::{read_image, Picture, VideoSource};
use crate::time::Time;
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use sharex_ffmpeg::{sys, DecodeOptions, Frame};
use std::collections::HashMap;
use std::path::PathBuf;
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
    /// The picture as `plane0` of the YUV shaders, and the planes they draw, once an export needs them.
    yuv: Option<(wgpu::BindGroup, wgpu::Texture, wgpu::Texture)>,
}

pub struct Compositor {
    gpu: Gpu,
    pipelines: Pipelines,
    uniforms: wgpu::Buffer,
    /// Bytes from one layer's uniforms to the next, and how many fit.
    stride: u32,
    capacity: u32,
    targets: Option<Targets>,
    videos: Vec<OpenVideo>,
    images: HashMap<PathBuf, Option<Textures>>,
    /// Files that could not be opened, so each is tried and reported once.
    broken: HashMap<PathBuf, String>,
    decode: DecodeOptions,
    tick: u64,
}

const PICTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

impl Compositor {
    pub fn new(decode: DecodeOptions) -> Result<Self> {
        let gpu = Gpu::new()?;
        let pipelines = Pipelines::new(&gpu);
        let stride = (size_of::<LayerUniform>() as u32).next_multiple_of(gpu.device.limits().min_uniform_buffer_offset_alignment);
        let capacity = 16;
        let uniforms = uniform_buffer(&gpu, stride * capacity);
        Ok(Self { gpu, pipelines, uniforms, stride, capacity, targets: None, videos: Vec::new(), images: HashMap::new(), broken: HashMap::new(), decode, tick: 0 })
    }

    /// The graphics device went away: this compositor can't draw any more.
    pub fn is_lost(&self) -> bool {
        self.gpu.is_lost()
    }

    /// The media files that could not be drawn, with the reasons.
    pub fn broken(&self) -> &HashMap<PathBuf, String> {
        &self.broken
    }

    /// Tries files again that could not be opened.
    pub fn forget_broken(&mut self) {
        self.broken.clear();
        self.images.retain(|_, t| t.is_some());
    }

    /// The picture at `time`, `size` pixels large.
    pub fn render(&mut self, project: &Project, time: Time, size: (u32, u32)) -> Result<Image> {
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
        Ok(Image { width, height, bgra })
    }

    /// The picture at `time` for an encoder, into an NV12 `frame` whose size is the picture's.
    pub fn render_nv12(&mut self, project: &Project, time: Time, frame: &mut Frame) -> Result<()> {
        let size = (frame.width(), frame.height());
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
            let mut pass = begin_pass(&mut encoder, target, wgpu::Color::BLACK);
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
        anyhow::ensure!(!failed, "the encoder's picture can't be written");
        Ok(())
    }

    /// Draws the layers at `time`, the lowest first.
    fn draw(&mut self, project: &Project, time: Time, size: (u32, u32)) -> Result<wgpu::CommandEncoder> {
        self.tick += 1;
        if self.targets.as_ref().is_none_or(|t| t.size != size) {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING;
            self.targets = Some(Targets { size, picture: self.gpu.texture(PICTURE_FORMAT, size.0, size.1, usage), yuv: None });
        }
        // What each layer shows: the video it is in, or the image.
        enum Shown {
            Video(usize),
            Image(PathBuf),
        }
        let mut layers: Vec<(&Clip, &Media, Shown)> = Vec::new();
        let mut taken = Vec::new();
        for track in project.tracks.iter().rev().filter(|t| t.kind == TrackKind::Visual && !t.hidden) {
            let Some(clip) = track.clip_at(time) else { continue };
            let Some(media) = project.media_of(clip).filter(|m| m.is_visual()) else { continue };
            if self.broken.contains_key(&media.path) {
                continue;
            }
            let shown = if media.kind == MediaKind::Image {
                self.load_image(media).map(|()| Shown::Image(media.path.clone()))
            } else {
                self.load_picture(media, clip.source_time(time), &taken).map(|v| {
                    taken.push(v);
                    Shown::Video(v)
                })
            };
            match shown {
                Ok(shown) => layers.push((clip, media, shown)),
                Err(e) => {
                    log::warn!("{} can't be drawn: {e:#}", media.path.display());
                    self.broken.insert(media.path.clone(), format!("{e:#}"));
                }
            }
        }
        if layers.len() as u32 > self.capacity {
            // Every bind group holds the old buffer, so the textures go with it.
            self.capacity = (layers.len() as u32).next_power_of_two();
            self.uniforms = uniform_buffer(&self.gpu, self.stride * self.capacity);
            self.videos.iter_mut().for_each(|v| v.shown = None);
            self.images.clear();
            self.targets = None;
            return self.draw(project, time, size);
        }
        let targets = self.targets.as_ref().context("nothing to draw on")?;
        let Backdrop::Color(backdrop) = &project.canvas.backdrop;
        let [r, g, b, _] = backdrop.to_f32().map(f64::from);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(&mut encoder, &targets.picture, wgpu::Color { r, g, b, a: 1.0 });
            pass.set_pipeline(&self.pipelines.layer);
            for (i, (clip, media, shown)) in layers.iter().enumerate() {
                let textures = match shown {
                    Shown::Video(v) => self.videos[*v].shown.as_ref().map(|(_, t)| t),
                    Shown::Image(path) => self.images.get(path).and_then(Option::as_ref),
                };
                let Some(textures) = textures else { continue };
                let offset = i as u32 * self.stride;
                self.gpu.queue.write_buffer(&self.uniforms, u64::from(offset), bytemuck::bytes_of(&uniform(&clip.placement, media, textures, size)));
                pass.set_bind_group(0, &textures.bind_group, &[offset]);
                pass.draw(0..4, 0..1);
            }
        }
        Ok(encoder)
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

    fn load_image(&mut self, media: &Media) -> Result<()> {
        if self.images.contains_key(&media.path) {
            return Ok(());
        }
        let mut image = read_image(&media.path)?;
        let most = self.gpu.device.limits().max_texture_dimension_2d;
        if image.width().max(image.height()) > most {
            let by = f64::from(most) / f64::from(image.width().max(image.height()));
            let side = |v: u32| ((f64::from(v) * by) as u32).max(1);
            image = image::imageops::resize(&image, side(image.width()), side(image.height()), image::imageops::FilterType::Triangle);
        }
        let (width, height) = image.dimensions();
        let texture = self.gpu.texture(wgpu::TextureFormat::Rgba8Unorm, width, height, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        self.gpu.upload(&texture, &image, width * 4);
        let bind_group = self.pipelines.bind(&self.gpu, &self.uniforms, &[&texture]);
        self.images.insert(media.path.clone(), Some(Textures { planes: vec![texture], bind_group, kind: 0.0, to_rgb: Default::default(), size: (width, height), turns: 0 }));
        Ok(())
    }

    /// Closes the files that `project` doesn't use any more.
    pub fn release_unused(&mut self, project: &Project) {
        let used = |path: &std::path::Path| project.media.iter().any(|m| m.path == path);
        self.videos.retain(|v| used(v.source.path()));
        self.images.retain(|path, _| used(path));
        self.broken.retain(|path, _| used(path));
    }
}

fn uniform_buffer(gpu: &Gpu, size: u32) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("layers"),
        size: u64::from(size),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn begin_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, target: &wgpu::Texture, clear: wgpu::Color) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &target.create_view(&Default::default()),
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store },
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
        sys::AV_PIX_FMT_BGRA => (0.0, vec![(Bgra8Unorm, w, h)]),
        sys::AV_PIX_FMT_NV12 => (2.0, vec![(R8Unorm, w, h), (Rg8Unorm, half_w, half_h)]),
        sys::AV_PIX_FMT_YUV422P | sys::AV_PIX_FMT_YUVJ422P => (1.0, vec![(R8Unorm, w, h), (R8Unorm, half_w, h), (R8Unorm, half_w, h)]),
        sys::AV_PIX_FMT_YUV444P | sys::AV_PIX_FMT_YUVJ444P => (1.0, vec![(R8Unorm, w, h); 3]),
        _ => (1.0, vec![(R8Unorm, w, h), (R8Unorm, half_w, half_h), (R8Unorm, half_w, half_h)]),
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

/// Where a picture of `media` goes on a canvas of `canvas` pixels: its middle and its size, before it is turned.
pub fn placed(placement: &Placement, media: (u32, u32), canvas: (f64, f64)) -> ((f64, f64), (f64, f64)) {
    let crop = placement.crop.valid();
    let (w, h) = (f64::from(media.0.max(1)) * (1.0 - crop.left - crop.right), f64::from(media.1.max(1)) * (1.0 - crop.top - crop.bottom));
    let fit = (canvas.0 / w).min(canvas.1 / h) * placement.scale;
    ((canvas.0 * (0.5 + placement.x), canvas.1 * (0.5 + placement.y)), (w * fit, h * fit))
}

fn uniform(p: &Placement, media: &Media, textures: &Textures, canvas: (u32, u32)) -> LayerUniform {
    let (cw, ch) = (f64::from(canvas.0), f64::from(canvas.1));
    let ((x, y), (w, h)) = placed(p, (media.width, media.height), (cw, ch));
    let (sin, cos) = p.rotation.to_radians().sin_cos();
    // Pixels from the quad's middle, turned and moved, to clip space (whose y points up).
    let to_clip = [
        [2.0 * cos / cw, -2.0 * sin / cw, 2.0 * x / cw - 1.0, 0.0],
        [-2.0 * sin / ch, -2.0 * cos / ch, 1.0 - 2.0 * y / ch, 0.0],
    ];
    // Pixels from the quad's middle to the upright picture, 0 to 1.
    let crop = p.crop.valid();
    let axis = |size: f64, from: f64, to: f64, flip: bool| {
        let span = (1.0 - from - to) / size.max(1e-6) * if flip { -1.0 } else { 1.0 };
        (span, (from + 1.0 - to) / 2.0)
    };
    let ((ux, u0), (vy, v0)) = (axis(w, crop.left, crop.right, p.flip_x), axis(h, crop.top, crop.bottom, p.flip_y));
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
    let density = |r: [f64; 4], axis: usize| r[axis].abs();
    // From half a pixel inside the crop to half a pixel inside its other end.
    let bounds = |r: [f64; 4], pixels: f64| {
        let reach = (r[0].abs() * w + r[1].abs() * h) / 2.0 - 0.5 / pixels;
        if reach > 0.0 { (r[2] - reach, r[2] + reach) } else { (r[2], r[2]) }
    };
    let ((left, right), (top, bottom)) = (bounds(to_uv[0], tw), bounds(to_uv[1], th));
    LayerUniform {
        to_clip: to_clip.map(|r| r.map(|x| x as f32)),
        to_uv: to_uv.map(|r| r.map(|x| x as f32)),
        to_rgb: textures.to_rgb,
        half_size: [(w / 2.0) as f32, (h / 2.0) as f32],
        opacity: p.opacity.clamp(0.0, 1.0) as f32,
        kind: textures.kind,
        density: [
            (density(to_uv[0], 0) * tw).max(density(to_uv[1], 0) * th) as f32,
            (density(to_uv[0], 1) * tw).max(density(to_uv[1], 1) * th) as f32,
            0.0,
            0.0,
        ],
        bounds: [left, top, right, bottom].map(|x| x as f32),
    }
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

/// The clip drawn for a click at `point` of the canvas (0 to 1), the topmost first.
pub fn hit_test(project: &Project, time: Time, point: (f64, f64)) -> Option<Id> {
    let canvas = (f64::from(project.canvas.width), f64::from(project.canvas.height));
    project.tracks.iter().filter(|t| t.kind == TrackKind::Visual && !t.hidden && !t.locked).find_map(|t| {
        let clip = t.clip_at(time)?;
        let media = project.media_of(clip)?;
        let ((x, y), (w, h)) = placed(&clip.placement, (media.width, media.height), canvas);
        let (dx, dy) = (point.0 * canvas.0 - x, point.1 * canvas.1 - y);
        let (sin, cos) = clip.placement.rotation.to_radians().sin_cos();
        let (along, across) = (dx * cos + dy * sin, dy * cos - dx * sin);
        (along.abs() <= w / 2.0 && across.abs() <= h / 2.0).then_some(clip.id)
    })
}
