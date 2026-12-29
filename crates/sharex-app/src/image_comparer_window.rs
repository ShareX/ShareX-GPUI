//! The Image comparer window (`ShareX.Tools/Tools/ImageComparer/ImageComparerWindow.axaml`, `ImageComparerViewModel`,
//! `Controls/ImageComparisonSlider`): two images chosen from files, shown with a slider between them or as the
//! difference preview, and their similarity. The comparison is `sharex_tools::image_comparer`, run off the UI thread.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context, Corners, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, Window,
};
use image::RgbaImage;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use crate::comparison_slider::ComparisonSlider;
use sharex_tools::image_comparer::{self as ic, Comparison};
use sharex_ui::{form, hsla, Theme};
use std::path::PathBuf;
use std::sync::Arc;

/// The similarity in green when the images are the same (`Color.FromRgb(16, 185, 129)`).
const SAME_COLOR: Rgba8 = Rgba8::rgb(0x10B981);

/// `TaskHelpers.OpenImageComparer`: a new Image comparer window.
pub fn show(cx: &mut App) {
    // Width 1180, Height 760, MinWidth 900, MinHeight 600, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1180.0), px(760.0)), cx);
    let title = SharedString::from(tr(t::ImageComparerWindow_ShareX_Image_Comparer));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(900.0), px(600.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| ImageComparerWindow { images: [None, None], comparison: None, comparison_version: 0, load_versions: [0; 2], stale: Vec::new(), mode: Mode::Slider, slider: cx.new(|_| ComparisonSlider::new()), focus: sharex_ui::focus::initial_focus(window, cx) })
    });
    sharex_ui::open_detached(opened, "image comparer", cx);
}

/// `ImageComparerMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Slider,
    DiffView,
}

/// A chosen image: its file, the full image for the comparison, and its preview.
struct Chosen {
    path: PathBuf,
    image: Arc<RgbaImage>,
    preview: Arc<RenderImage>,
    preview_size: (u32, u32),
}

struct ComparisonView {
    comparison: Comparison,
    diff: Arc<RenderImage>,
}

pub struct ImageComparerWindow {
    images: [Option<Chosen>; 2],
    comparison: Option<ComparisonView>,
    /// Counts the comparisons started, so one that finishes after a newer one started is dropped.
    comparison_version: u64,
    /// Counts the picks of each side: an image that takes longer to load than one picked after it is dropped.
    load_versions: [u64; 2],
    /// Difference images replaced since the last render, freed from the sprite atlas at the next one.
    stale: Vec<Arc<RenderImage>>,
    mode: Mode,
    slider: Entity<ComparisonSlider>,
    focus: gpui::FocusHandle,
}

impl ImageComparerWindow {
    /// `SelectImageAsync`: the file picker, then the image, then the comparison.
    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).title(tr(t::ImageComparerViewModel_Select_image_dialog).replace("{0}", &(index + 1).to_string())), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = receiver.await else { return };
            let Ok(version) = this.update(cx, |this, _| {
                this.load_versions[index] += 1;
                this.load_versions[index]
            }) else {
                return;
            };
            let load = sharex_ui::large_stack::spawn_fallible("image-comparer-load", {
                let path = path.clone();
                move || {
                    let image = sharex_imaging::load_image(&path)?;
                    let preview = ic::preview(&image);
                    anyhow::Ok((image, preview))
                }
            });
            match load.await {
                Ok((image, preview)) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.load_versions[index] != version {
                            return;
                        }
                        let preview_size = preview.dimensions();
                        this.images[index] = Some(Chosen { path, image: Arc::new(image), preview: sharex_ui::to_render_image(preview), preview_size });
                        let shown = |c: &Option<Chosen>| c.as_ref().map(|c| (c.preview.clone(), c.preview_size));
                        let (left, right) = (shown(&this.images[0]), shown(&this.images[1]));
                        this.slider.update(cx, |s, cx| s.set_images(left, right, cx));
                        this.update_comparison(cx);
                    });
                }
                Err(e) => {
                    log::warn!("loading an image to compare failed: {e:#}");
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.load_versions[index] == version {
                            let error = format!("{}\n{}", tr(t::ImageComparerViewModel_Image_load_failed), path.display());
                            crate::message_box::show(crate::message_box::MessageBox::error(error), Some(window), |_, _, _| {}, cx);
                        }
                    });
                }
            }
        })
        .detach();
    }

    /// `UpdateComparison`, the comparison off the UI thread.
    fn update_comparison(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.comparison.take() {
            self.stale.push(old.diff);
        }
        self.comparison_version += 1;
        let version = self.comparison_version;
        cx.notify();
        let (Some(a), Some(b)) = (&self.images[0], &self.images[1]) else { return };
        let (a, b) = (a.image.clone(), b.image.clone());
        let work = sharex_ui::large_stack::spawn("image-comparer", move || ic::compare(&a, &b, ic::MAX_PREVIEW_DIMENSION));
        cx.spawn(async move |this, cx| {
            let comparison = match work.await {
                Ok(comparison) => comparison,
                Err(e) => {
                    log::error!("{e}");
                    return;
                }
            };
            let diff = sharex_ui::to_render_image(comparison.diff.clone());
            let _ = this.update(cx, |this, cx| {
                // C# compares on the UI thread, so the last images picked always win.
                if this.comparison_version != version {
                    return;
                }
                this.comparison = Some(ComparisonView { comparison, diff });
                cx.notify();
            });
        })
        .detach();
    }

    fn panel(index: usize, chosen: Option<&Chosen>, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let title = tr(if index == 0 { t::ImageComparerWindow_Image_1 } else { t::ImageComparerWindow_Image_2 });
        // `TargetNullValue='No image selected'`.
        let path = chosen.map_or_else(|| tr(t::ImageComparerWindow_No_image_selected).to_string(), |c| c.path.display().to_string());
        let choose = tr(t::ImageComparerWindow_Choose);
        div()
            .flex_1()
            .min_w_0()
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .p(px(12.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(div().flex_none().text_size(px(16.0)).text_color(hsla(p.text)).child(title))
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(path))
            .child(
                sharex_ui::a11y::name(sharex_ui::dialog::button(SharedString::from(format!("comparer-choose-{index}")), p), choose)
                    .child(choose)
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(index, window, cx))),
            )
    }

    /// The difference preview, `Stretch="Uniform"` in its 12px margin.
    fn diff_view(diff: Arc<RenderImage>, diff_size: (u32, u32)) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let (x, y, w, h) = crate::image_combiner_window::uniform_bounds(
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                    diff_size.0 as f32,
                    diff_size.1 as f32,
                );
                let r = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
                let _ = window.paint_image(r, r, Corners::default(), diff, 0, false);
            },
        )
        .size_full()
    }
}

impl Render for ImageComparerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        for image in self.stale.drain(..) {
            let _ = window.drop_image(image);
        }
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let similarity = match &self.comparison {
            Some(r) => SharedString::from(sharex_imaging::effects::format_dotnet(tr(t::ImageComparerViewModel_Similarity_value), r.comparison.similarity())),
            None => tr(t::ImageComparerViewModel_Similarity_empty).into(),
        };
        // `Brushes.White` in C#, which can't be read on the light theme's toolbar.
        let similarity_color = match &self.comparison {
            Some(r) if r.comparison.identical() => SAME_COLOR,
            _ if p.is_dark() => Rgba8::WHITE,
            _ => p.text,
        };
        let radio = |id: &'static str, key, mode: Mode, cx: &mut Context<Self>| {
            let label = tr(key);
            let view = cx.entity().downgrade();
            form::radio_button(id, label, form::RadioContent::Text, div().text_font(sharex_ui::fonts::INTER).text_size(px(14.0)).font_weight(FontWeight::NORMAL).child(label), self.mode == mode, &p, move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.mode = mode;
                    cx.notify();
                });
            })
        };
        let header = div()
            .bg(hsla(p.background_toolbar))
            .scaled_border_b(1.0)
            .border_color(hsla(p.border))
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(radio("comparer-slider", t::ImageComparerWindow_Slider, Mode::Slider, cx))
            .child(radio("comparer-diff", t::ImageComparerWindow_Diff_View, Mode::DiffView, cx))
            .child(div().flex_1().flex().justify_end().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(similarity_color)).child(similarity));
        let body = div().flex_1().min_h_0().relative().bg(hsla(p.background_panel));
        let body = match (&self.comparison, self.mode) {
            (None, _) => body.flex().items_center().justify_center().child(
                div().text_size(px(16.0)).font_weight(FontWeight::NORMAL).child(tr(t::ImageComparerWindow_Select_Image_1_and_Image_2_to_show_the_comparison_preview)),
            ),
            (Some(_), Mode::Slider) => body.child(div().absolute().inset(px(12.0)).child(self.slider.clone())),
            (Some(r), Mode::DiffView) => body.child(div().absolute().inset(px(12.0)).child(Self::diff_view(r.diff.clone(), r.comparison.diff.dimensions()))),
        };
        let main = div().flex_1().min_h_0().flex().flex_col().bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0)).overflow_hidden().child(header).child(body);
        div()
            .id("image-comparer")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().flex().gap(px(12.0)).child(Self::panel(0, self.images[0].as_ref(), &p, cx)).child(Self::panel(1, self.images[1].as_ref(), &p, cx)))
            .child(main)
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
    }
}
