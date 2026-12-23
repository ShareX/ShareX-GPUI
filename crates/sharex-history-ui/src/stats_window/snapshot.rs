//! The picture the Share button takes (`StatsWindow.RenderSnapshot`): the whole page, including what is scrolled out
//! of view, without the buttons in the title.
//!
//! GPUI can read a window's pixels back only in its test builds, and not at all on Linux, so the page is laid out
//! again here, with the window's sizes, colors, formatting and chart layout, and drawn on the CPU with tiny-skia and
//! cosmic-text. That works the same on every platform, Wayland included, and needs no window on screen.

// The layout helpers take a position, a size and what to draw, like the window's own chart painters.
#![allow(clippy::too_many_arguments)]

use super::*;
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Weight};
use sharex_icons::IconPack;
use std::sync::{Mutex, OnceLock};
use tiny_skia::{FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, PixmapPaint, SpreadMode, Transform};

/// How the window draws: its theme, at the window's width and scaling.
#[derive(Clone)]
pub(super) struct Snapshot {
    pub stats: HistoryStats,
    pub span: i32,
    pub filter: StatsFilter,
    /// The page width in logical pixels (the window's viewport).
    pub width: f32,
    /// Device pixels per logical pixel.
    pub scale: f32,
    pub palette: Palette,
    pub font_family: &'static str,
    pub line_height: f32,
    pub icon_pack: IconPack,
    /// The labels of the buttons in the title, whose room is kept free as in the window.
    pub actions: Vec<String>,
}

// --- Text ---

struct Fonts {
    system: FontSystem,
    cache: SwashCache,
}

/// The system fonts and the bundled Inter, loaded once on first use.
fn fonts() -> &'static Mutex<Fonts> {
    static FONTS: OnceLock<Mutex<Fonts>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut system = FontSystem::new();
        for file in sharex_ui::fonts::FILES {
            system.db_mut().load_font_data(file.to_vec());
        }
        Mutex::new(Fonts { system, cache: SwashCache::new() })
    })
}

const NORMAL: u16 = 400;
const SEMIBOLD: u16 = 600;

impl Fonts {
    fn buffer(&mut self, family: &str, text: &str, size: f32, line_height: f32, weight: u16) -> Buffer {
        let mut buffer = Buffer::new(&mut self.system, Metrics::new(size.max(1.0), line_height.max(1.0)));
        let attrs = Attrs::new().family(Family::Name(family)).weight(Weight(weight));
        buffer.set_size(None, None);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.system, false);
        buffer
    }

    fn width(&mut self, family: &str, text: &str, size: f32, weight: u16) -> f32 {
        self.buffer(family, text, size, size, weight).layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
    }

    /// Draws one line with its line box's top-left at (`x`, `y`) device pixels.
    fn draw(&mut self, pixmap: &mut Pixmap, family: &str, text: &str, size: f32, line_height: f32, weight: u16, color: Rgba8, x: f32, y: f32) {
        let buffer = self.buffer(family, text, size, line_height, weight);
        // The baseline where GPUI puts it: the font's ascent and descent centered in the line box, then the ascent.
        let baseline = buffer
            .layout_runs()
            .next()
            .and_then(|run| run.glyphs.first().map(|g| (g.font_id, g.font_weight, run.line_y)))
            .map(|(font_id, font_weight, line_y)| match self.system.get_font(font_id, font_weight) {
                Some(font) => {
                    // In font units: the font's hhea (or typographic) ascender and descender, as ttf-parser read them.
                    let metrics = font.metrics();
                    let em = metrics.units_per_em.max(1) as f32;
                    let (ascent, descent) = (metrics.ascent / em * size, -metrics.descent / em * size);
                    (line_height - ascent - descent) / 2.0 + ascent
                }
                None => line_y,
            })
            .unwrap_or(0.0);
        let glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|g| g.physical((x, y + baseline), 1.0)).collect::<Vec<_>>()).collect();
        let (pw, ph) = (pixmap.width() as i32, pixmap.height() as i32);
        for glyph in glyphs {
            let Some(image) = self.cache.get_image(&mut self.system, glyph.cache_key).as_ref() else { continue };
            let gx = glyph.x + image.placement.left;
            let gy = glyph.y - image.placement.top;
            let (gw, gh) = (image.placement.width as i32, image.placement.height as i32);
            let pixels = pixmap.pixels_mut();
            for row in 0..gh {
                let py = gy + row;
                if py < 0 || py >= ph {
                    continue;
                }
                for col in 0..gw {
                    let px = gx + col;
                    if px < 0 || px >= pw {
                        continue;
                    }
                    let i = (row * gw + col) as usize;
                    let (r, g, b, a) = match image.content {
                        SwashContent::Mask => (color.r, color.g, color.b, mul(image.data[i], color.a)),
                        SwashContent::Color => {
                            let d = &image.data[i * 4..i * 4 + 4];
                            (d[0], d[1], d[2], d[3])
                        }
                        SwashContent::SubpixelMask => {
                            let d = &image.data[i * 4..i * 4 + 4];
                            (color.r, color.g, color.b, mul(d[0].max(d[1]).max(d[2]), color.a))
                        }
                    };
                    if a > 0 {
                        let dst = &mut pixels[(py * pw + px) as usize];
                        *dst = blend(*dst, r, g, b, a);
                    }
                }
            }
        }
    }
}

fn mul(a: u8, b: u8) -> u8 {
    ((a as u32 * b as u32 + 127) / 255) as u8
}

/// Source-over of a straight color onto a premultiplied pixel.
fn blend(dst: tiny_skia::PremultipliedColorU8, r: u8, g: u8, b: u8, a: u8) -> tiny_skia::PremultipliedColorU8 {
    let inv = 255 - a as u32;
    let c = |s: u8, d: u8| ((s as u32 * a as u32 + 127) / 255 + (d as u32 * inv + 127) / 255).min(255) as u8;
    let out_a = (a as u32 + (dst.alpha() as u32 * inv + 127) / 255).min(255) as u8;
    tiny_skia::PremultipliedColorU8::from_rgba(c(r, dst.red()).min(out_a), c(g, dst.green()).min(out_a), c(b, dst.blue()).min(out_a), out_a).unwrap_or(dst)
}

// --- Drawing ---

enum Fill {
    Solid(Rgba8),
    /// `accent_gradient`: from the top-left to the bottom-right corner.
    Gradient(Rgba8, Rgba8),
}

/// What the page draws, in logical pixels, recorded while laying out so the picture's height is known before it is
/// drawn.
enum Op {
    /// A rectangle with corner radii (top-left, top-right, bottom-right, bottom-left).
    Rect { x: f32, y: f32, w: f32, h: f32, radii: [f32; 4], fill: Fill },
    /// A 1px border inside the rectangle.
    Border { x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgba8 },
    Text { x: f32, y: f32, text: String, size: f32, line_height: f32, weight: u16, color: Rgba8 },
    Icon { key: &'static str, x: f32, y: f32, size: f32, color: Rgba8 },
}

struct Page<'a> {
    fonts: &'a mut Fonts,
    family: &'static str,
    line_height: f32,
    ops: Vec<Op>,
}

impl Page<'_> {
    /// The height of a text line at `size`, rounded to whole pixels as GPUI does (`line_height_in_pixels`).
    fn lh(&self, size: f32) -> f32 {
        (size * self.line_height).round()
    }

    fn measure(&mut self, text: &str, size: f32, weight: u16) -> f32 {
        self.fonts.width(self.family, text, size, weight)
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgba8) {
        self.ops.push(Op::Rect { x, y, w, h, radii: [radius; 4], fill: Fill::Solid(color) });
    }

    /// Text in a `TextBlock` line box at (`x`, `y`); returns its width.
    fn text(&mut self, x: f32, y: f32, text: &str, size: f32, weight: u16, color: Rgba8) -> f32 {
        let line_height = self.lh(size);
        self.text_in(x, y, text, size, line_height, weight, color)
    }

    fn text_in(&mut self, x: f32, y: f32, text: &str, size: f32, line_height: f32, weight: u16, color: Rgba8) -> f32 {
        let width = self.measure(text, size, weight);
        if !text.is_empty() {
            self.ops.push(Op::Text { x, y, text: text.to_string(), size, line_height, weight, color });
        }
        width
    }

    /// Text cut with an ellipsis to `max_width` (`TextTrimming="CharacterEllipsis"`); returns the drawn width.
    fn text_fit(&mut self, x: f32, y: f32, text: &str, size: f32, weight: u16, color: Rgba8, max_width: f32) -> f32 {
        let fitted = self.fit(text, size, weight, max_width);
        self.text(x, y, &fitted, size, weight, color)
    }

    fn fit(&mut self, text: &str, size: f32, weight: u16, max_width: f32) -> String {
        if self.measure(text, size, weight) <= max_width {
            return text.to_string();
        }
        let chars: Vec<char> = text.chars().collect();
        let mut n = chars.len();
        while n > 0 {
            n -= 1;
            let candidate: String = chars[..n].iter().collect::<String>().trim_end().to_string() + "…";
            if self.measure(&candidate, size, weight) <= max_width {
                return candidate;
            }
        }
        String::new()
    }

    /// Chart text, painted like `paint_text` with a line box of 1.33 × the size.
    fn chart_text(&mut self, x: f32, y: f32, text: &str, size: f32, weight: u16, color: Rgba8) -> f32 {
        self.text_in(x, y, text, size, size * 1.33, weight, color)
    }

    fn icon(&mut self, key: &'static str, x: f32, y: f32, size: f32, color: Rgba8) {
        self.ops.push(Op::Icon { key, x, y, size, color });
    }

    /// `card`: the panel background with a 1px border and corner radius 6.
    fn card(&mut self, x: f32, y: f32, w: f32, h: f32, p: &Palette) {
        self.rect(x, y, w, h, 6.0, p.background_panel);
        self.ops.push(Op::Border { x, y, w, h, radius: 6.0, color: p.border });
    }
}

/// Card border and padding.
const CARD_INSET: f32 = 13.0;



/// Draws the Stats page, or `None` when there is nothing to show (the Share button is disabled then).
pub(super) fn render(snap: &Snapshot) -> Option<image::RgbaImage> {
    let stats = &snap.stats;
    if stats.total.total() == 0 || stats.first_day.is_none() || snap.width <= 0.0 {
        return None;
    }
    let mut fonts = fonts().lock().unwrap_or_else(|e| e.into_inner());
    let mut page = Page { fonts: &mut fonts, family: snap.font_family, line_height: snap.line_height, ops: Vec::new() };
    let height = layout(&mut page, snap);
    let ops = std::mem::take(&mut page.ops);
    let scale = snap.scale.max(0.1);
    let (w, h) = ((snap.width * scale).round() as u32, (height * scale).round() as u32);
    let mut pixmap = Pixmap::new(w.max(1), h.max(1))?;
    let bg = snap.palette.background_main;
    pixmap.fill(tiny_skia::Color::from_rgba8(bg.r, bg.g, bg.b, 255));
    for op in ops {
        draw(&mut pixmap, &mut fonts, op, snap, scale);
    }
    let mut out = image::RgbaImage::new(pixmap.width(), pixmap.height());
    for (dst, src) in out.pixels_mut().zip(pixmap.pixels()) {
        let c = src.demultiply();
        *dst = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Some(out)
}

/// Lays out the page (`Render for StatsView`) and returns its height.
fn layout(page: &mut Page, snap: &Snapshot) -> f32 {
    let p = &snap.palette;
    let stats = &snap.stats;
    let colors = StatsColors::new(p.is_dark(), p.accent_border);
    let x = 24.0;
    let width = snap.width - 48.0;
    let mut y = 24.0;
    y += title_row(page, snap, x, y, width) + 14.0;
    y += total_card(page, stats, &colors, p, x, y, width) + 8.0;
    y += highlights(page, stats, p, x, y, width) + 8.0;
    y += calendar_card(page, snap, &colors, x, y, width) + 8.0;
    y += hour_card(page, snap, &colors, x, y, width) + 8.0;
    let half = (width - 8.0) / 2.0;
    let weekdays_height = weekdays_card(page, stats, &colors, p, x, y, half, None);
    let apps_height = entries_card(page, tr(s::StatsWindow_TopApps), &stats.apps, &colors, p, x + half + 8.0, y, half, None);
    let row = weekdays_height.max(apps_height);
    weekdays_card(page, stats, &colors, p, x, y, half, Some(row));
    entries_card(page, tr(s::StatsWindow_TopApps), &stats.apps, &colors, p, x + half + 8.0, y, half, Some(row));
    y += row + 8.0;
    let destinations_height = entries_card(page, tr(s::StatsWindow_Destinations), &stats.destinations, &colors, p, x, y, half, None);
    let types_height = entries_card(page, tr(s::StatsWindow_FileTypes), &stats.file_types, &colors, p, x + half + 8.0, y, half, None);
    let row = destinations_height.max(types_height);
    entries_card(page, tr(s::StatsWindow_Destinations), &stats.destinations, &colors, p, x, y, half, Some(row));
    entries_card(page, tr(s::StatsWindow_FileTypes), &stats.file_types, &colors, p, x + half + 8.0, y, half, Some(row));
    y + row + 24.0
}

/// The icon, the title and the subtitle; the buttons keep their room but are not drawn (`ActionsPanel.Opacity = 0`).
fn title_row(page: &mut Page, snap: &Snapshot, x: f32, y: f32, width: f32) -> f32 {
    let p = &snap.palette;
    let height = 40.0_f32.max(page.lh(24.0));
    page.icon(i::BAR_CHART, x, y + (height - 22.0) / 2.0, 22.0, p.accent_icon);
    let title_x = x + 22.0 + 9.0;
    let title_lh = page.lh(24.0);
    let title_w = page.text(title_x, y + (height - title_lh) / 2.0, tr(s::StatsWindow_Stats), 24.0, SEMIBOLD, p.accent_text);
    let actions: f32 = snap.actions.iter().map(|label| 2.0 + 10.0 + 14.0 + 8.0 + page.measure(label, 13.0, NORMAL) + 10.0).sum::<f32>()
        + 6.0 * snap.actions.len().saturating_sub(1) as f32;
    let sub_x = title_x + title_w + 9.0 + 6.0;
    let sub_right = x + width - if actions > 0.0 { actions + 9.0 } else { 0.0 };
    let subtitle = counting_since(&snap.stats);
    let box_h = 4.0 + page.lh(12.0);
    page.text_fit(sub_x, y + (height - box_h) / 2.0 + 4.0, &subtitle, 12.0, NORMAL, p.text_secondary, (sub_right - sub_x).max(0.0));
    height
}

fn section_title(page: &mut Page, x: f32, y: f32, text: &str, p: &Palette) -> f32 {
    page.text(x, y, text, 15.0, SEMIBOLD, p.text)
}

fn total_card(page: &mut Page, stats: &HistoryStats, colors: &StatsColors, p: &Palette, x: f32, y: f32, width: f32) -> f32 {
    let total = stats.total;
    let (ix, iy, iw) = (x + CARD_INSET, y + CARD_INSET, width - 2.0 * CARD_INSET);
    // The left column: title, total and rate.
    let rate_text = rate(total.total(), stats.days_counted());
    let total_text = number(total.total());
    let left_w = page.measure(tr(s::StatsWindow_Total), 15.0, SEMIBOLD).max(page.measure(&total_text, 32.0, SEMIBOLD)).max(page.measure(&rate_text, 12.0, NORMAL));
    let left_h = page.lh(15.0) + 3.0 + page.lh(32.0) + page.lh(12.0);
    // The right column: the split bar and the wrapping legend.
    let rx = ix + left_w + 32.0;
    let rw = (iw - left_w - 32.0).max(0.0);
    let item_h = page.lh(13.0).max(page.lh(12.0)).max(10.0);
    let items: Vec<(StatsKind, String, String, f32)> = KINDS
        .iter()
        .map(|&kind| {
            let (count, pct) = (number(total.count(kind)), share(total.count(kind), total.total()));
            let w = 10.0 + 7.0 + page.measure(series_name(kind), 13.0, NORMAL) + 7.0 + page.measure(&count, 13.0, SEMIBOLD) + 7.0 + page.measure(&pct, 12.0, NORMAL);
            (kind, count, pct, w)
        })
        .collect();
    let mut lines = vec![Vec::new()];
    let mut line_w = 0.0;
    for item in &items {
        let current = lines.last_mut().expect("one line");
        if !current.is_empty() && line_w + 22.0 + item.3 > rw {
            lines.push(Vec::new());
            line_w = 0.0;
        }
        let current = lines.last_mut().expect("one line");
        line_w += if current.is_empty() { item.3 } else { 22.0 + item.3 };
        current.push(item);
    }
    let legend_h = lines.len() as f32 * item_h + (lines.len() - 1) as f32 * 4.0;
    let right_h = 10.0 + 12.0 + legend_h;
    let row_h = left_h.max(right_h);
    let height = 2.0 * CARD_INSET + row_h;
    page.card(x, y, width, height, p);

    let mut ly = iy;
    section_title(page, ix, ly, tr(s::StatsWindow_Total), p);
    ly += page.lh(15.0) + 3.0;
    page.text(ix, ly, &total_text, 32.0, SEMIBOLD, p.text);
    ly += page.lh(32.0);
    page.text(ix, ly, &rate_text, 12.0, NORMAL, p.text_secondary);

    let top = iy + (row_h - right_h) / 2.0;
    let parts: Vec<StatsKind> = KINDS.iter().copied().filter(|k| total.count(*k) > 0).collect();
    let room = rw - 2.0 * parts.len().saturating_sub(1) as f32;
    let mut bx = rx;
    for kind in parts {
        let w = (total.count(kind) as f32 / total.total() as f32 * room).max(4.0);
        page.rect(bx, top, w, 10.0, 3.0, colors.series(kind));
        bx += w + 2.0;
    }
    let mut ly = top + 10.0 + 12.0;
    for line in lines {
        let mut lx = rx;
        for (kind, count, pct, w) in line {
            page.rect(lx, ly + (item_h - 10.0) / 2.0, 10.0, 10.0, 2.0, colors.series(*kind));
            let mut tx = lx + 17.0;
            tx += page.text(tx, ly + (item_h - page.lh(13.0)) / 2.0, series_name(*kind), 13.0, NORMAL, p.text) + 7.0;
            tx += page.text(tx, ly + (item_h - page.lh(13.0)) / 2.0, count, 13.0, SEMIBOLD, p.text) + 7.0;
            page.text(tx, ly + (item_h - page.lh(12.0)) / 2.0, pct, 12.0, NORMAL, p.text_secondary);
            lx += w + 22.0;
        }
        ly += item_h + 4.0;
    }
    height
}

fn highlights(page: &mut Page, stats: &HistoryStats, p: &Palette, x: f32, y: f32, width: f32) -> f32 {

    let card_w = (width - 3.0 * 8.0) / 4.0;
    let height = 2.0 * CARD_INSET + page.lh(15.0) + 3.0 + page.lh(26.0) + page.lh(12.0);
    for (n, (title, value, note)) in highlight_texts(stats).into_iter().enumerate() {
        let cx = x + n as f32 * (card_w + 8.0);
        page.card(cx, y, card_w, height, p);
        let (ix, iw) = (cx + CARD_INSET, card_w - 2.0 * CARD_INSET);
        let mut ty = y + CARD_INSET;
        section_title(page, ix, ty, title, p);
        ty += page.lh(15.0) + 3.0;
        page.text(ix, ty, &value, 26.0, SEMIBOLD, p.text);
        ty += page.lh(26.0);
        match note {
            AnyNote::Text(t) => {
                page.text_fit(ix, ty, &t, 12.0, NORMAL, p.text_secondary, iw);
            }
            AnyNote::Change(change, up, note) => {
                let w = page.text_fit(ix, ty, &change, 12.0, SEMIBOLD, if up { p.status_success } else { p.status_error }, iw);
                page.text_fit(ix + w + 5.0, ty, &note, 12.0, NORMAL, p.text_secondary, (iw - w - 5.0).max(0.0));
            }
        }
    }
    height
}

fn calendar_card(page: &mut Page, snap: &Snapshot, colors: &StatsColors, x: f32, y: f32, width: f32) -> f32 {
    let p = &snap.palette;
    let stats = &snap.stats;
    let spans = StatsView::spans(stats);
    let span = shown_span(&spans, snap.span);
    let (ix, iy, iw) = (x + CARD_INSET, y + CARD_INSET, width - 2.0 * CARD_INSET);
    let note = active_days(stats, span);
    let layout = calendar_layout(stats, span, iw);
    // Rounded as GPUI's layout rounds the canvas.
    let chart_h = layout.as_ref().map(calendar_height).unwrap_or(0.0).round();
    let combo = (spans.len() > 1).then(|| spans.iter().find(|(v, _)| *v == span).map(|(_, n)| n.clone()).unwrap_or_default());
    let header_h = page.lh(15.0).max(page.lh(11.0)).max(if combo.is_some() { 32.0 } else { 0.0 });
    let height = 2.0 * CARD_INSET + header_h + 10.0 + chart_h;
    page.card(x, y, width, height, p);

    // The header, right to left: the span combo box, the legend, then the title and note.
    let mut right = ix + iw;
    if let Some(name) = combo {
        let w = (page.measure(&name, 13.0, SEMIBOLD) + 52.0).max(140.0);
        let cx = right - w;
        let cy = iy + (header_h - 32.0) / 2.0;
        page.rect(cx, cy, w, 32.0, 4.0, p.control_background);
        page.ops.push(Op::Border { x: cx, y: cy, w, h: 32.0, radius: 4.0, color: p.border });
        page.text_fit(cx + 9.0, cy + (32.0 - page.lh(13.0)) / 2.0, &name, 13.0, SEMIBOLD, p.text, w - 52.0);
        page.icon(i::CHEVRON_DOWN, cx + w - 1.0 - 8.0 - 4.0 - 14.0, cy + 9.0, 14.0, p.text);
        right = cx - 10.0;
    }
    let less = tr(s::StatsWindow_Less);
    let more = tr(s::StatsWindow_More);
    let legend_w = page.measure(less, 11.0, NORMAL) + 6.0 + 5.0 * 10.0 + 4.0 * 3.0 + 6.0 + page.measure(more, 11.0, NORMAL);
    let mut lx = right - legend_w;
    let small_y = iy + (header_h - page.lh(11.0)) / 2.0;
    lx += page.text(lx, small_y, less, 11.0, NORMAL, p.text_secondary) + 6.0;
    for color in colors.ramp {
        page.rect(lx, iy + (header_h - 10.0) / 2.0, 10.0, 10.0, 2.0, color);
        lx += 13.0;
    }
    page.text(lx - 3.0 + 6.0, small_y, more, 11.0, NORMAL, p.text_secondary);
    let title_w = section_title(page, ix, iy + (header_h - page.lh(15.0)) / 2.0, tr(s::StatsWindow_EveryDay), p);
    let note_x = ix + title_w + 10.0;
    page.text_fit(note_x, iy + (header_h - page.lh(12.0)) / 2.0, &note, 12.0, NORMAL, p.text_secondary, (right - legend_w - 10.0 - note_x).max(0.0));

    // The heat map, as the window's canvas paints it.
    let Some(layout) = layout else { return height };
    let (ox, oy) = (ix, iy + header_h + 10.0);
    let muted = muted(p);
    let cell_size = layout.step - CAL_GAP;
    let mut top = 0.0;
    for run in &layout.runs {
        let grid_top = top + MONTH_ROW;
        if let Some(label) = &run.label {
            page.chart_text(ox, oy + top, label, 11.0, SEMIBOLD, p.text);
        }
        for row in (0..7).step_by(2) {
            let name = locale::day_name(weekday_from_sunday(stats.first_day_of_week.num_days_from_sunday() as usize + row), true);
            page.chart_text(ox, oy + grid_top + row as f32 * layout.step + (cell_size - 13.3) / 2.0, &name, 10.0, NORMAL, muted);
        }
        let mut last_month_x = f32::NEG_INFINITY;
        let mut month = NaiveDate::from_ymd_opt(run.from.year(), run.from.month(), 1).unwrap_or(run.from);
        while month <= run.to {
            if month >= run.from {
                let mx = layout.left + ((month - run.week_start).num_days() / 7) as f32 * layout.step;
                if mx - last_month_x >= 3.0 * layout.step {
                    page.chart_text(ox + mx, oy + top, &locale::month_name(month.month(), true), 10.0, NORMAL, muted);
                    last_month_x = mx;
                }
            }
            month = next_month(month);
        }
        let mut day = run.from;
        while day <= run.to {
            let index = (day - run.week_start).num_days();
            let (cx, cy) = (ox + layout.left + (index / 7) as f32 * layout.step, oy + grid_top + (index % 7) as f32 * layout.step);
            if stats.first_day.is_some_and(|f| day < f) {
                page.ops.push(Op::Border { x: cx, y: cy, w: cell_size, h: cell_size, radius: 3.0, color: colors.ramp[0] });
            } else {
                page.rect(cx, cy, cell_size, cell_size, 3.0, colors.ramp[level(stats.day(day).total(), &layout.steps)]);
            }
            day += Duration::days(1);
        }
        top = grid_top + 7.0 * layout.step - CAL_GAP + RUN_GAP;
    }
    height
}

fn hour_card(page: &mut Page, snap: &Snapshot, colors: &StatsColors, x: f32, y: f32, width: f32) -> f32 {
    let p = &snap.palette;
    let stats = &snap.stats;
    let filter = snap.filter;
    let (ix, iy, iw) = (x + CARD_INSET, y + CARD_INSET, width - 2.0 * CARD_INSET);
    let header_h = (2.0 + page.lh(15.0)).max(32.0);
    let height = 2.0 * CARD_INSET + header_h + 10.0 + HOUR_CHART_HEIGHT;
    page.card(x, y, width, height, p);

    // The filter buttons, right aligned.
    let buttons = [(tr(s::StatsWindow_All), StatsFilter::All), (tr(s::StatsWindow_Images), StatsFilter::Images), (tr(s::StatsWindow_Recordings), StatsFilter::Recordings)];
    let widths: Vec<f32> = buttons.iter().map(|(label, _)| 2.0 + 24.0 + page.measure(label, 13.0, NORMAL)).collect();
    let mut bx = ix + iw - widths.iter().sum::<f32>() - 6.0 * (buttons.len() - 1) as f32;
    let buttons_x = bx;
    for ((label, f), w) in buttons.iter().zip(widths) {
        let active = filter == *f;
        let fill = if active { Fill::Gradient(p.accent_start, p.accent_end) } else { Fill::Solid(p.control_background) };
        page.ops.push(Op::Rect { x: bx, y: iy, w, h: 32.0, radii: [4.0; 4], fill });
        page.ops.push(Op::Border { x: bx, y: iy, w, h: 32.0, radius: 4.0, color: p.border });
        page.text(bx + 13.0, iy + (32.0 - page.lh(13.0)) / 2.0, label, 13.0, NORMAL, if active { p.accent_foreground } else { p.text });
        bx += w + 6.0;
    }
    let peak = stats.peak_hour(filter);
    let note = peak.map(busiest_time).unwrap_or_default();
    let title_w = section_title(page, ix, iy + 2.0, tr(s::StatsWindow_TimeOfDay), p);
    let note_x = ix + title_w + 10.0;
    page.text_fit(note_x, iy + 2.0 + (page.lh(15.0) - page.lh(12.0)) / 2.0, &note, 12.0, NORMAL, p.text_secondary, (buttons_x - 10.0 - note_x).max(0.0));

    // The chart, as the window's canvas paints it.
    let (ox, oy) = (ix, iy + header_h + 10.0);
    let kind = if filter == StatsFilter::Recordings { StatsKind::Recording } else { StatsKind::Image };
    let muted = muted(p);
    let values: Vec<usize> = stats.hours.iter().map(|t| t.get(filter)).collect();
    let (step, top) = scale(values.iter().copied().max().unwrap_or(0));
    let label_width = page.measure(&compact(top), 10.0, NORMAL);
    let (left, right) = (label_width + 12.0, iw);
    let bottom = HOUR_CHART_HEIGHT - AXIS_LABEL - DAY_PARTS;
    let slot = (right - left) / 24.0;
    let mut v = 0.0;
    while v <= top + step / 2.0 {
        let ly = bottom - (bottom - PLOT_TOP) * (v / top) as f32;
        page.rect(ox + left, oy + ly.round(), right - left, 1.0, 0.0, p.separator);
        let label = compact(v);
        let w = page.measure(&label, 10.0, NORMAL);
        page.chart_text(ox + left - 8.0 - w, oy + ly - 6.65, &label, 10.0, NORMAL, muted);
        v += step;
    }
    for (h, &value) in values.iter().enumerate() {
        let col_x = left + h as f32 * slot;
        if value > 0 {
            let gap = (slot * 0.22).max(2.0);
            let bar_h = ((bottom - PLOT_TOP) * (value as f64 / top) as f32).max(2.0);
            let color = if Some(h) == peak { colors.peak(kind) } else { colors.series(kind) };
            let r = 4.0_f32.min((slot - gap) / 2.0).min(bar_h);
            page.ops.push(Op::Rect { x: ox + col_x + gap / 2.0, y: oy + bottom - bar_h, w: slot - gap, h: bar_h, radii: [r, r, 0.0, 0.0], fill: Fill::Solid(color) });
        }
        if h % 3 == 0 {
            let label = hour(h);
            let w = page.measure(&label, 10.0, NORMAL);
            page.chart_text(ox + col_x + slot / 2.0 - w / 2.0, oy + bottom + 4.0, &label, 10.0, NORMAL, muted);
        }
    }
    let parts = [tr(s::StatsWindow_Night), tr(s::StatsWindow_Morning), tr(s::StatsWindow_Afternoon), tr(s::StatsWindow_Evening)];
    let total: usize = values.iter().sum();
    let quarter = (right - left) / 4.0;
    let parts_top = bottom + AXIS_LABEL + 6.0;
    for (n, part) in parts.iter().enumerate() {
        let x0 = left + n as f32 * quarter + 2.0;
        let x1 = left + (n + 1) as f32 * quarter - 2.0;
        page.rect(ox + x0, oy + parts_top - 1.0, x1 - x0, 2.0, 0.0, p.separator);
        let share_text = share(values[n * 6..n * 6 + 6].iter().sum(), total);
        let nw = page.measure(part, 11.0, NORMAL);
        let sw = page.measure(&share_text, 11.0, NORMAL);
        let tx = (x0 + x1 - nw - 4.0 - sw) / 2.0;
        page.chart_text(ox + tx, oy + parts_top + 6.0, part, 11.0, NORMAL, muted);
        page.chart_text(ox + tx + nw + 4.0, oy + parts_top + 6.0, &share_text, 11.0, SEMIBOLD, p.text);
    }
    height
}

/// A `StatsRow`: label, meter and share, 26 high.
fn stats_row(page: &mut Page, x: f32, y: f32, width: f32, label: &str, label_width: f32, fraction: f32, value: &str, peak: bool, colors: &StatsColors, p: &Palette) {
    let fill = if peak { colors.peak(StatsKind::Image) } else { colors.series(StatsKind::Image) };
    let lx = x + 4.0;
    page.text_fit(lx, y + (26.0 - page.lh(13.0)) / 2.0, label, 13.0, if peak { SEMIBOLD } else { NORMAL }, p.text, label_width);
    let value_w = page.measure(value, 12.0, NORMAL).max(44.0);
    let meter_x = lx + label_width + 10.0;
    let meter_w = (x + width - 4.0 - value_w - 10.0 - meter_x).max(0.0);
    page.rect(meter_x, y + 8.0, meter_w, 10.0, 3.0, colors.ramp[0]);
    if fraction > 0.0 {
        page.rect(meter_x, y + 8.0, (fraction.clamp(0.0, 1.0) * meter_w).max(5.0), 10.0, 3.0, fill);
    }
    let w = page.measure(value, 12.0, NORMAL);
    page.text(x + width - 4.0 - w, y + (26.0 - page.lh(12.0)) / 2.0, value, 12.0, NORMAL, p.text_secondary);
}

/// Lays out (and with `height`, draws at that height) the Day of week card; returns its natural height.
fn weekdays_card(page: &mut Page, stats: &HistoryStats, colors: &StatsColors, p: &Palette, x: f32, y: f32, width: f32, height: Option<f32>) -> f32 {
    let natural = 2.0 * CARD_INSET + page.lh(15.0).max(page.lh(12.0)) + 10.0 + 7.0 * 26.0;
    let Some(height) = height else { return natural };
    page.card(x, y, width, height, p);
    let (ix, iy, iw) = (x + CARD_INSET, y + CARD_INSET, width - 2.0 * CARD_INSET);
    let total: usize = stats.weekdays.iter().map(|t| t.total()).sum();
    let (max, peak) = weekday_peak(stats);
    let note = peak.map(busiest_on).unwrap_or_default();
    let header_h = page.lh(15.0).max(page.lh(12.0));
    let title_w = section_title(page, ix, iy + (header_h - page.lh(15.0)) / 2.0, tr(s::StatsWindow_DayOfWeek), p);
    page.text_fit(ix + title_w + 10.0, iy + (header_h - page.lh(12.0)) / 2.0, &note, 12.0, NORMAL, p.text_secondary, (iw - title_w - 10.0).max(0.0));
    let first = stats.first_day_of_week.num_days_from_sunday() as usize;
    let mut ry = iy + header_h + 10.0;
    for n in 0..7 {
        let index = (first + n) % 7;
        let tally = stats.weekdays[index];
        let fraction = if max > 0 { tally.total() as f32 / max as f32 } else { 0.0 };
        stats_row(page, ix, ry, iw, &locale::day_name(weekday_from_sunday(index), true), 44.0, fraction, &share(tally.total(), total), Some(index) == peak, colors, p);
        ry += 26.0;
    }
    natural
}

/// Lays out (and with `height`, draws at that height) a top list card; returns its natural height.
fn entries_card(page: &mut Page, title: &str, entries: &[StatsEntry], colors: &StatsColors, p: &Palette, x: f32, y: f32, width: f32, height: Option<f32>) -> f32 {
    let body = if entries.is_empty() { page.lh(12.0) } else { entries.len() as f32 * 26.0 };
    let natural = 2.0 * CARD_INSET + page.lh(15.0) + 10.0 + body;
    let Some(height) = height else { return natural };
    page.card(x, y, width, height, p);
    let (ix, iy, iw) = (x + CARD_INSET, y + CARD_INSET, width - 2.0 * CARD_INSET);
    section_title(page, ix, iy, title, p);
    let mut ry = iy + page.lh(15.0) + 10.0;
    if entries.is_empty() {
        page.text_fit(ix, ry, tr(s::StatsWindow_NoData), 12.0, NORMAL, p.text_secondary, iw);
        return natural;
    }
    let total: usize = entries.iter().map(|e| e.count).sum();
    let max = entries.iter().map(|e| e.count).max().unwrap_or(0);
    for e in entries {

        let fraction = if max > 0 { e.count as f32 / max as f32 } else { 0.0 };
        stats_row(page, ix, ry, iw, entry_name(e), 150.0, fraction, &share(e.count, total), false, colors, p);
        ry += 26.0;
    }
    natural
}

// --- Rasterizing ---

fn push_rounded(pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, radii: [f32; 4]) {
    let max = (w.min(h) / 2.0).max(0.0);
    let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, max));
    // 1 - the cubic Bézier circle constant: where a quarter circle's control points sit from its corner.
    const K: f32 = 1.0 - 0.552_284_8;
    pb.move_to(x + tl, y);
    pb.line_to(x + w - tr, y);
    if tr > 0.0 {
        pb.cubic_to(x + w - tr * K, y, x + w, y + tr * K, x + w, y + tr);
    }
    pb.line_to(x + w, y + h - br);
    if br > 0.0 {
        pb.cubic_to(x + w, y + h - br * K, x + w - br * K, y + h, x + w - br, y + h);
    }
    pb.line_to(x + bl, y + h);
    if bl > 0.0 {
        pb.cubic_to(x + bl * K, y + h, x, y + h - bl * K, x, y + h - bl);
    }
    pb.line_to(x, y + tl);
    if tl > 0.0 {
        pb.cubic_to(x, y + tl * K, x + tl * K, y, x + tl, y);
    }
    pb.close();
}

fn color(c: Rgba8) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn solid(c: Rgba8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color(c));
    paint.anti_alias = true;
    paint
}

fn draw(pixmap: &mut Pixmap, fonts: &mut Fonts, op: Op, snap: &Snapshot, scale: f32) {
    match op {
        Op::Rect { x, y, w, h, radii, fill } => {
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let (x, y, w, h) = (x * scale, y * scale, w * scale, h * scale);
            let mut pb = PathBuilder::new();
            push_rounded(&mut pb, x, y, w, h, radii.map(|r| r * scale));
            let Some(path) = pb.finish() else { return };
            let paint = match fill {
                Fill::Solid(c) => solid(c),
                Fill::Gradient(a, b) => {
                    let stops = vec![GradientStop::new(0.0, color(a)), GradientStop::new(1.0, color(b))];
                    match LinearGradient::new(tiny_skia::Point::from_xy(x, y), tiny_skia::Point::from_xy(x + w, y + h), stops, SpreadMode::Pad, Transform::identity()) {
                        Some(shader) => Paint { shader, anti_alias: true, ..Default::default() },
                        None => solid(a),
                    }
                }
            };
            pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
        Op::Border { x, y, w, h, radius, color: c } => {
            let (x, y, w, h, r, t) = (x * scale, y * scale, w * scale, h * scale, radius * scale, scale);
            if w <= 2.0 * t || h <= 2.0 * t {
                return;
            }
            let mut pb = PathBuilder::new();
            push_rounded(&mut pb, x, y, w, h, [r; 4]);
            push_rounded(&mut pb, x + t, y + t, w - 2.0 * t, h - 2.0 * t, [(r - t).max(0.0); 4]);
            if let Some(path) = pb.finish() {
                pixmap.fill_path(&path, &solid(c), FillRule::EvenOdd, Transform::identity(), None);
            }
        }
        Op::Text { x, y, text, size, line_height, weight, color: c } => {
            fonts.draw(pixmap, snap.font_family, &text, size * scale, line_height * scale, weight, c, x * scale, y * scale);
        }
        Op::Icon { key, x, y, size, color: c } => {
            let (x, y) = (x * scale, y * scale);
            let (fx, fy) = (x.floor(), y.floor());
            let Some(bmp) = sharex_icons::rasterize_at(key, snap.icon_pack, snap.palette.is_dark(), [c.r, c.g, c.b, c.a], size * scale, x - fx, y - fy) else { return };
            let mut data = bmp.rgba;
            for px in data.chunks_exact_mut(4) {
                let a = px[3] as u32;
                for v in &mut px[..3] {
                    *v = ((*v as u32 * a + 127) / 255) as u8;
                }
            }
            let Some(size) = tiny_skia::IntSize::from_wh(bmp.width, bmp.height) else { return };
            if let Some(icon) = Pixmap::from_vec(data, size) {
                pixmap.draw_pixmap(fx as i32, fy as i32, icon.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};
    use sharex_history::HistoryItem;
    use sharex_theme::ThemeKind;

    fn item(name: &str, host: &str, y: i32, m: u32, d: u32, h: u32) -> HistoryItem {
        let dt = Local.with_ymd_and_hms(y, m, d, h, 0, 0).single().unwrap();
        HistoryItem { file_name: name.into(), host: host.into(), date_time: Some(dt.fixed_offset()), ..Default::default() }
    }

    fn stats(items: &[HistoryItem]) -> HistoryStats {
        let now = NaiveDate::from_ymd_opt(2026, 11, 19).unwrap().and_hms_opt(12, 0, 0).unwrap();
        HistoryStats::calculate(items, now, Weekday::Mon)
    }

    fn sample() -> HistoryStats {
        let mut items = Vec::new();
        for day in 1..=19 {
            for n in 0..(day % 5) {
                let name = ["a.png", "b.mp4", "c.zip", "d.jpg"][(day + n) as usize % 4];
                items.push(item(name, ["Imgur", "Google Drive", ""][n as usize % 3], 2026, 11, day, 8 + (day + n * 3) % 14));
            }
        }
        items.push(item("old.png", "Imgur", 2025, 3, 4, 22));
        stats(&items)
    }

    fn snapshot(stats: HistoryStats, kind: ThemeKind, scale: f32) -> Snapshot {
        let font_family = if cfg!(target_os = "windows") { "Segoe UI" } else { sharex_ui::fonts::INTER };
        Snapshot {
            stats,
            span: PAST_YEAR,
            filter: StatsFilter::All,
            width: 1060.0,
            scale,
            palette: Palette::get(kind),
            font_family,
            line_height: if font_family == "Segoe UI" { 2724.0 / 2048.0 } else { 1.21 },
            icon_pack: IconPack::Modern,
            actions: vec!["Refresh".into(), "Share".into()],
        }
    }

    fn rgb(c: Rgba8) -> [u8; 3] {
        [c.r, c.g, c.b]
    }

    fn at(image: &image::RgbaImage, x: u32, y: u32) -> [u8; 3] {
        let p = image.get_pixel(x, y).0;
        [p[0], p[1], p[2]]
    }

    #[test]
    fn nothing_to_share_without_history() {
        assert!(render(&snapshot(stats(&[]), ThemeKind::Light, 1.0)).is_none());
    }

    #[test]
    fn draws_the_whole_page_without_the_title_buttons() {
        let snap = snapshot(sample(), ThemeKind::Dark, 1.0);
        let image = render(&snap).expect("a picture");
        let p = &snap.palette;
        assert_eq!(image.width(), 1060);
        // Taller than the window's default 900: the page scrolled out of view is in the picture.
        assert!(image.height() > 900, "height {}", image.height());
        assert_eq!(at(&image, 2, 2), rgb(p.background_main));
        // The bottom padding is page background, the last cards end above it.
        assert_eq!(at(&image, 530, image.height() - 10), rgb(p.background_main));
        // Where the Refresh and Share buttons are in the window there is only page background.
        for x in (1060 - 24 - 150)..(1060 - 24) {
            assert_eq!(at(&image, x, 24 + 20), rgb(p.background_main), "button pixel at x {x}");
        }
        // The Total card starts below the title row (24 + 40 + 14) with its border, then its panel.
        assert_eq!(at(&image, 30, 78 + 6), rgb(p.background_panel));
        // Text was drawn: the title row holds pixels other than the page background.
        assert!((24..400).any(|x| at(&image, x, 44) != rgb(p.background_main)));
    }

    #[test]
    fn follows_the_window_scaling() {
        let one = render(&snapshot(sample(), ThemeKind::Light, 1.0)).unwrap();
        let two = render(&snapshot(sample(), ThemeKind::Light, 2.0)).unwrap();
        assert_eq!(two.width(), one.width() * 2);
        assert!(two.height().abs_diff(one.height() * 2) <= 1);
    }
}
