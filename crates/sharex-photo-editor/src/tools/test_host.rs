//! A host for the tools' tests: a document and a view, with every message kept and busy work run at once.

use tiny_skia::Pixmap;

use super::*;
use crate::layer::LayerId;

pub(crate) struct TestHost {
    pub doc: PhotoDocument,
    pub view: DocumentView,
    pub messages: Vec<String>,
    /// The result of the last busy job, for [`ToolManager::busy_finished`].
    pub busy: Option<(ToolId, BusyResult)>,
}

impl TestHost {
    /// A document with one unlocked layer holding `image`, which has the canvas's size.
    pub fn new(image: Pixmap) -> Self {
        let (w, h) = (image.width() as i32, image.height() as i32);
        let mut doc = PhotoDocument::with_options(w, h, 72.0, false, None);
        let layer = crate::layer::Layer::raster("Layer", crate::surface::Surface::from_pixmap(image), PointI::new(0, 0));
        doc.add_layer(layer, None);
        doc.init_history("Open");
        Self { doc, view: DocumentView::new(w, h), messages: Vec::new(), busy: None }
    }
}

/// The left button held at a document point.
pub(crate) fn at(x: f32, y: f32) -> ToolInput {
    ToolInput { doc: Point::new(x, y), screen: ScreenPoint::new(x as f64, y as f64), left_button: true, is_pressed: true, ..ToolInput::default() }
}

impl EditorHost for TestHost {
    fn document(&self) -> Option<&PhotoDocument> {
        Some(&self.doc)
    }
    fn document_mut(&mut self) -> Option<&mut PhotoDocument> {
        Some(&mut self.doc)
    }
    fn view(&self) -> Option<&DocumentView> {
        Some(&self.view)
    }
    fn view_mut(&mut self) -> Option<&mut DocumentView> {
        Some(&mut self.view)
    }
    fn composite(&self) -> Option<&Pixmap> {
        None
    }
    fn foreground(&self) -> Color {
        Color::BLACK
    }
    fn set_foreground(&mut self, _: Color) {}
    fn background(&self) -> Color {
        Color::WHITE
    }
    fn set_background(&mut self, _: Color) {}
    fn invalidate_canvas(&mut self, _: Option<RectI>) {}
    fn invalidate_overlay(&mut self) {}
    fn refresh_panels(&mut self) {}
    fn refresh_options(&mut self) {}
    fn set_status(&mut self, _: Option<String>) {}
    fn sample_image(&self, _: bool) -> Pixmap {
        crate::compositor::flatten(&self.doc)
    }
    fn show_message(&mut self, text: String) {
        self.messages.push(text);
    }
    fn prompt_text(&mut self, _: TextPrompt) {}
    fn user_name(&self) -> String {
        String::new()
    }
    fn run_command(&mut self, _: EditorCommand) {}
    fn gradient(&self) -> GradientDefinition {
        GradientDefinition::two_color(Color::BLACK, Color::WHITE, crate::resources::FOREGROUND_TO_BACKGROUND)
    }
    fn set_gradient(&mut self, _: GradientDefinition) {}
    fn pattern(&self) -> Option<PatternDefinition> {
        None
    }
    fn set_pattern(&mut self, _: Option<PatternDefinition>) {}
    fn patterns(&self) -> &[PatternDefinition] {
        &[]
    }
    fn brush_presets(&self) -> Vec<BrushPreset> {
        Vec::new()
    }
    fn start_timer(&mut self, _: ToolId, _: u32) {}
    fn stop_timer(&mut self, _: ToolId) {}
    fn run_busy(&mut self, job: BusyJob) {
        self.busy = Some((job.tool, (job.work)(&mut |_| {})));
    }
    fn settings(&self) -> ToolSettings {
        ToolSettings::default()
    }
    fn set_settings(&mut self, _: ToolSettings) {}
    fn is_text_editing(&self) -> bool {
        false
    }
    fn begin_text_editing(&mut self, _: LayerId, _: bool) {}
    fn end_text_editing(&mut self, _: bool) {}
}
