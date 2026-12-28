//! The File exists window (`ShareX/Presentation/FileExist/FileExistWindow.axaml` and `FileExistWindowIntegration`),
//! which `TaskHelpers.HandleExistsFile` opens when a task is about to save over a file and the task's "If file exists"
//! setting (`FileExistAction`) is "Ask what to do".
//!
//! A heading band with the warning tile, the existing file's path in a card, the "New file name" box (the name without
//! its extension, focused and selected) and four action buttons: Use new name (the typed name with the original
//! extension; disabled while the box is empty or holds the original name, compared without case), Overwrite, Use unique
//! name (`name (2).png`, shown on the button) and Cancel. Enter uses the typed name, or overwrites when it is the
//! original name, and does nothing while the box is empty; Escape cancels. A focused button takes Enter itself.
//!
//! As in the reference, each call opens its own window (`window.Show()`, not a dialog): 580 wide, sized to its content,
//! not resizable, `Topmost`, centred on the screen and activated. The task that asked waits for the answer without
//! holding up the app or the other tasks: the reference blocks the task's worker thread, here the task awaits [`ask`].
//!
//! On purpose: closing the window with its close button, or the window failing to open, does not
//! save (Cancel), where the reference overwrites the file; and Use unique name takes the next free name when the one
//! the button shows was taken meanwhile (another task's window); and a new name that exists as well is asked about in
//! turn, where the reference overwrites that other file without a word.

use sharex_core::files::file_name;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use gpui::component::input::InputState;
use gpui::{
    div, prelude::FluentBuilder, px, App, AppContext, AsyncApp, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window,
};
use sharex_core::task_helpers::{self, ExistingFile};
use sharex_core::FileExistAction;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::size_to_content::{fit_to_content, Fit, Placement};
use sharex_ui::text_undo::SetText as _;
use sharex_ui::{content_text, hsla, icon, Theme};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The button that closed the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Use new name, with the text of the New file name box.
    NewName(String),
    Overwrite,
    UniqueName,
    Cancel,
}

/// What closing the window with its close button (or Alt+F4), or a window that can't open, answers: Cancel. The
/// reference overwrites the file then (`FilePath` keeps the path it was given).
pub const CLOSED: Answer = Answer::Cancel;

/// What the window shows for an existing file, and what its buttons give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileExist {
    /// The path the task wanted, which exists.
    pub path: PathBuf,
    /// `Path.GetFileNameWithoutExtension`: the New file name box starts with it.
    pub stem: String,
    /// `Path.GetExtension`, kept by a new name.
    pub extension: String,
    /// `FileHelpers.GetUniqueFilePath`, shown on Use unique name.
    pub unique: PathBuf,
}

impl FileExist {
    pub fn new(path: PathBuf) -> Self {
        let unique = task_helpers::unique_file_path(&path);
        let (stem, extension) = split_extension(&path);
        Self { path, stem, extension, unique }
    }

    /// `GetNewFileName`: the typed name with the original extension, or nothing while the box is empty.
    pub fn new_file_name(&self, text: &str) -> String {
        if text.is_empty() { String::new() } else { format!("{text}{}", self.extension) }
    }

    /// Whether Use new name is enabled: the box holds a name other than the original one (`OrdinalIgnoreCase`).
    pub fn can_use_new_name(&self, text: &str) -> bool {
        !text.is_empty() && !eq_ignore_case(text, &self.stem)
    }

    /// Enter (`OnWindowKeyDown`): the original name overwrites, another name is used, an empty box does nothing.
    pub fn enter(&self, text: &str) -> Option<Answer> {
        if text.is_empty() {
            None
        } else if eq_ignore_case(text, &self.stem) {
            Some(Answer::Overwrite)
        } else {
            Some(Answer::NewName(text.to_string()))
        }
    }

    /// The path to save to for `answer` (`FileExistWindow.FilePath`), or `None` to not save. A new name goes in the
    /// same folder (`Path.Combine`). `exists` checks a path on disk: when the unique name the button showed was taken
    /// after the window opened, the next free one is used.
    pub fn resolve(&self, answer: &Answer, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        match answer {
            Answer::NewName(text) => {
                let name = self.new_file_name(text);
                (!name.is_empty()).then(|| self.path.parent().unwrap_or(Path::new("")).join(name))
            }
            Answer::Overwrite => Some(self.path.clone()),
            Answer::UniqueName if exists(&self.unique) => Some(task_helpers::unique_file_path(&self.unique)),
            Answer::UniqueName => Some(self.unique.clone()),
            Answer::Cancel => None,
        }
    }

    /// The other file a new name would overwrite, which the window then asks about.
    pub fn taken(&self, answer: &Answer, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        if !matches!(answer, Answer::NewName(_)) {
            return None;
        }
        self.resolve(answer, &exists).filter(|path| exists(path))
    }
}

/// `Path.GetFileNameWithoutExtension` and `Path.GetExtension`: the extension is from the last dot of the file name,
/// so `.png` is all extension and `a.` has none.
fn split_extension(path: &Path) -> (String, String) {
    let name = file_name(path);
    match name.rfind('.') {
        Some(dot) if dot + 1 < name.len() => (name[..dot].to_string(), name[dot..].to_string()),
        Some(dot) => (name[..dot].to_string(), String::new()),
        None => (name, String::new()),
    }
}

/// `StringComparison.OrdinalIgnoreCase`.
fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_uppercase).eq(b.chars().flat_map(char::to_uppercase))
}

/// `TaskHelpers.HandleExistsFile`: the path a task saves to, or `None` when it does not save. Only a path that exists
/// is looked at: "Ask what to do" opens the window and waits for it without blocking the app, the other actions answer
/// at once.
pub async fn handle_exists_file(path: PathBuf, action: FileExistAction, cx: &AsyncApp) -> Option<PathBuf> {
    match task_helpers::handle_exists_file(path, action) {
        ExistingFile::Use(path) => Some(path),
        ExistingFile::Cancel => None,
        ExistingFile::Ask(path) => {
            let answer = cx.update(|cx| ask(path, cx));
            answer.recv().await.ok().flatten()
        }
    }
}

/// `FileExistWindowIntegration.Show`: opens a File exists window for `path`. The receiver gets the path to save to, or
/// `None` for Cancel, once the window closes, however it closes.
pub fn ask(path: PathBuf, cx: &mut App) -> async_channel::Receiver<Option<PathBuf>> {
    let (reply, answer) = async_channel::bounded(1);
    // `Width="580"`, `SizeToContent="Height"`, `CanResize="False"`, `CenterScreen`; the height follows the content.
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(580.0), px(420.0)), cx);
    let title = SharedString::from(tr(m::FileExistWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let for_window = reply.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // `Topmost="True"`, and `Activate()` when it opens.
        crate::platform::set_topmost(window, true);
        window.activate_window();
        let view = cx.new(|cx| FileExistWindow::new(FileExist::new(path), for_window, window, cx));
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |v, _| v.reply(v.info.resolve(&CLOSED, Path::exists)));
            true
        });
        view
    });
    sharex_ui::when_open(opened, cx, move |opened, _| {
        if let Err(e) = opened {
            log::error!("opening the file exists window failed: {e:#}");
            let _ = reply.try_send(None);
        }
    });
    answer
}

pub struct FileExistWindow {
    info: FileExist,
    name: Entity<InputState>,
    /// Until the window is answered.
    reply: Option<async_channel::Sender<Option<PathBuf>>>,
    focus: FocusHandle,
    fit: Rc<RefCell<Fit>>,
    _change: Subscription,
}

impl FileExistWindow {
    fn new(info: FileExist, reply: async_channel::Sender<Option<PathBuf>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Gone without an answer (ShareX quits): the task does not save.
        cx.on_release(|v: &mut Self, _| v.reply(v.info.resolve(&CLOSED, Path::exists))).detach();
        let stem = info.stem.clone();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(stem));
        // `UpdateNewNameAction` on `TextChanged`.
        let change = cx.subscribe(&name, |_, _, e: &gpui::component::input::InputEvent, cx| {
            if matches!(e, gpui::component::input::InputEvent::Change) {
                cx.notify();
            }
        });
        let focus = sharex_ui::focus::initial_focus(window, cx);
        // `OnOpened`: `NewNameTextBox.Focus()` and `SelectAll()`.
        let state = name.clone();
        window.on_next_frame(move |window, cx| {
            state.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
        });
        Self { info, name, reply: Some(reply), focus, fit: Rc::default(), _change: change }
    }

    fn text(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// Hands the answer to the task that waits, once.
    fn reply(&mut self, path: Option<PathBuf>) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(path);
        }
    }

    fn answer(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(taken) = self.info.taken(&answer, Path::exists) {
            self.info = FileExist::new(taken);
            let stem = self.info.stem.clone();
            self.name.set_text(stem, window, cx);
            self.name.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
            return cx.notify();
        }
        let path = self.info.resolve(&answer, Path::exists);
        self.reply(path);
        window.remove_window();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "enter" => {
                if let Some(answer) = self.info.enter(&self.text(cx)) {
                    self.answer(answer, window, cx);
                }
                cx.stop_propagation();
            }
            "escape" => {
                self.answer(Answer::Cancel, window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// The toolbar band (padding 18,12): the 40px warning tile, the heading and the instruction.
    fn header(&self, p: &Palette, lh: f32) -> gpui::Div {
        div()
            .bg(hsla(p.background_toolbar))
            .px(px(18.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                crate::tool_style::header_icon_tile(i::WARNING, p),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(line(19.0, lh).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.accent_text)).child(tr(m::FileExistWindow_FileAlreadyExists)))
                    .child(line(13.0, lh).text_color(hsla(p.text_secondary)).child(tr(m::FileExistWindow_Instruction))),
            )
    }

    /// The `New file name` box (`MinHeight="32"`, padding 8,5). Focused, its border is 2px without moving the text.
    fn name_box(&self, p: &Palette, cx: &App) -> gpui::Div {
        let hover = hsla(p.control_background_hover);
        // The input is taller than the 32px box would be with Fluent's own text box; the box keeps 32.
        content_text(div())
            .relative()
            .h(px(32.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.control_background))
            .hover(move |s| s.bg(hover))
            .font_weight(FontWeight::NORMAL)
            .child(sharex_ui::text_menu::frame(true))
            .child(sharex_ui::form::focused_text_box(&self.name.focus_handle(cx), true, p))
            .child(div().flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(sharex_ui::fields::input(&self.name), tr(m::FileExistWindow_NewFileName)), &self.name)))
    }

    /// A `Button.action-button` (height 52, padding 11,6): a 17px icon 10px before the title and, below it, the file
    /// name it saves to (12px, secondary, trimmed, with the full path as its tooltip).
    #[allow(clippy::too_many_arguments)]
    fn action(&self, id: &'static str, icon_key: &'static str, icon_color: Option<sharex_theme::Rgba8>, title: &'static str, file: Option<(String, String)>, enabled: bool, answer: Answer, p: &Palette, lh: f32, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let name = match &file {
            Some((file, _)) if !file.is_empty() => format!("{title}, {file}"),
            _ => title.to_string(),
        };
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(line(13.0, lh).font_weight(FontWeight::SEMIBOLD).child(title))
            .children(file.map(|(file, tip)| {
                line(12.0, lh)
                    .id(SharedString::from(format!("{id}-file")))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hsla(p.text_secondary))
                    // None while its `Button` is disabled.
                    .when(!tip.is_empty(), |d| d.button_tip_if_enabled(enabled, tip.clone()))
                    .child(file)
            }));
        sharex_ui::a11y::name(sharex_ui::controls::button_frame(id, p, false, !enabled), name)
            .w_full()
            .h(px(52.0))
            .px(px(11.0))
            .py(px(6.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(px(13.0))
            .text_color(hsla(p.text))
            // An icon without its own `Foreground` follows the button's state.
            .child(match icon_color {
                Some(color) => icon(icon_key, 17.0, color),
                None => sharex_ui::controls::button_icon(icon_key, 17.0, false, enabled, p),
            })
            .child(text)
            .when(enabled, |d| d.on_click(cx.listener(move |this, _, window, cx| this.answer(answer.clone(), window, cx))))
    }
}

/// A `TextBlock` line of `size` px: Avalonia rounds its height up to whole pixels.
fn line(size: f32, lh: f32) -> gpui::Div {
    sharex_ui::size_to_content::text_block(size, lh)
}

impl Render for FileExistWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let lh = theme.line_height;
        let text = self.text(cx);
        let new_name = self.info.new_file_name(&text);
        let path = self.info.path.to_string_lossy().into_owned();
        let unique = self.info.unique.to_string_lossy().into_owned();

        // `Border.panel-card` (padding 10,8): the file icon and the existing path in Cascadia Mono, trimmed.
        let path_tip = path.clone();
        let existing = div()
            .px(px(10.0))
            .py(px(8.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(icon(i::FILE, 16.0, p.accent_icon))
            .child(
                // Cascadia Mono 13 lines are 16 apart in ShareX.
                div()
                    .line_height(px(16.0))
                    .id("file-exist-path")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_font(sharex_ui::fonts::monospace())
                    .font_weight(FontWeight::NORMAL)
                    .tip(path_tip)
                    .child(path.clone()),
            );

        let can_rename = self.info.can_use_new_name(&text);
        let body = div()
            .px(px(18.0))
            .pt(px(14.0))
            .pb(px(18.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(existing)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(line(13.0, lh).child(tr(m::FileExistWindow_NewFileName)))
                    .child(self.name_box(&p, cx)),
            )
            .child(self.action("file-exist-new-name", i::EDIT, Some(p.accent_icon), tr(m::FileExistWindow_UseNewName), Some((new_name.clone(), new_name)), can_rename, Answer::NewName(text), &p, lh, cx))
            .child(self.action("file-exist-overwrite", i::FILE, Some(p.accent_icon), tr(m::FileExistWindow_Overwrite), Some((file_name(&self.info.path), path)), true, Answer::Overwrite, &p, lh, cx))
            .child(self.action("file-exist-unique-name", i::DUPLICATE, Some(p.accent_icon), tr(m::FileExistWindow_UseUniqueName), Some((file_name(&self.info.unique), unique)), true, Answer::UniqueName, &p, lh, cx))
            .child(self.action("file-exist-cancel", i::CLOSE, None, tr(m::FileExistWindow_Cancel), None, true, Answer::Cancel, &p, lh, cx));

        div()
            .id("file-exist-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(lh))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(fit_to_content(self.fit.clone(), Placement::CenterScreen))
                    .child(self.header(&p, lh))
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(path: &str, unique: &str) -> FileExist {
        let path = PathBuf::from(path);
        let (stem, extension) = split_extension(&path);
        FileExist { path, stem, extension, unique: PathBuf::from(unique) }
    }

    #[test]
    fn the_name_box_holds_the_name_without_its_extension() {
        assert_eq!(split_extension(Path::new("dir/shot.png")), ("shot".into(), ".png".into()));
        assert_eq!(split_extension(Path::new("dir/archive.tar.gz")), ("archive.tar".into(), ".gz".into()));
        assert_eq!(split_extension(Path::new("dir/README")), ("README".into(), String::new()));
        assert_eq!(split_extension(Path::new("dir/.png")), (String::new(), ".png".into()));
        assert_eq!(split_extension(Path::new("dir/a.")), ("a".into(), String::new()));
    }

    #[test]
    fn a_new_name_keeps_the_extension() {
        let f = info("dir/shot.png", "dir/shot (2).png");
        assert_eq!(f.new_file_name("other"), "other.png");
        assert_eq!(f.new_file_name("other.jpg"), "other.jpg.png", "the extension can't be changed");
        assert_eq!(f.new_file_name(""), "");
    }

    #[test]
    fn use_new_name_needs_a_name_other_than_the_original() {
        let f = info("dir/Shot.png", "dir/Shot (2).png");
        assert!(!f.can_use_new_name(""));
        assert!(!f.can_use_new_name("Shot"));
        assert!(!f.can_use_new_name("sHOT"), "compared without case");
        assert!(f.can_use_new_name("Shot2"));
        assert!(f.can_use_new_name(" Shot"), "spaces count");
    }

    #[test]
    fn enter_overwrites_with_the_original_name_and_does_nothing_when_empty() {
        let f = info("dir/shot.png", "dir/shot (2).png");
        assert_eq!(f.enter(""), None);
        assert_eq!(f.enter("shot"), Some(Answer::Overwrite));
        assert_eq!(f.enter("SHOT"), Some(Answer::Overwrite));
        assert_eq!(f.enter("new"), Some(Answer::NewName("new".into())));
    }

    #[test]
    fn each_button_gives_its_path() {
        let f = info("dir/shot.png", "dir/shot (2).png");
        let none = |_: &Path| false;
        assert_eq!(f.resolve(&Answer::NewName("new".into()), none), Some(PathBuf::from("dir").join("new.png")));
        assert_eq!(f.resolve(&Answer::NewName(String::new()), none), None);
        assert_eq!(f.resolve(&Answer::Overwrite, none), Some(PathBuf::from("dir/shot.png")));
        assert_eq!(f.resolve(&Answer::UniqueName, none), Some(PathBuf::from("dir/shot (2).png")));
        assert_eq!(f.resolve(&Answer::Cancel, none), None);
    }

    #[test]
    fn a_new_name_that_exists_too_is_asked_about() {
        let f = info("dir/shot.png", "dir/shot (2).png");
        let other = PathBuf::from("dir").join("other.png");
        let exists = |path: &Path| path == other || path == f.path;
        assert_eq!(f.taken(&Answer::NewName("other".into()), exists), Some(other.clone()));
        assert_eq!(f.taken(&Answer::NewName("free".into()), exists), None);
        assert_eq!(f.taken(&Answer::NewName(String::new()), exists), None);
        assert_eq!(f.taken(&Answer::Overwrite, exists), None, "that file was asked about");
        assert_eq!(f.taken(&Answer::Cancel, exists), None);
    }

    #[test]
    fn closing_the_window_does_not_save() {
        let f = info("dir/shot.png", "dir/shot (2).png");
        assert_eq!(CLOSED, Answer::Cancel);
        assert_eq!(f.resolve(&CLOSED, |_| true), None);
    }

    #[test]
    fn a_unique_name_taken_meanwhile_moves_on_to_the_next_free_one() {
        let dir = sharex_test_support::temp_dir("file-exist");
        let shot = dir.join("shot.png");
        std::fs::write(&shot, b"x").unwrap();
        let f = FileExist::new(shot.clone());
        assert_eq!((f.stem.as_str(), f.extension.as_str()), ("shot", ".png"));
        assert_eq!(f.unique, dir.join("shot (2).png"));
        // Another window saved as `shot (2).png` while this one was open.
        std::fs::write(dir.join("shot (2).png"), b"x").unwrap();
        assert_eq!(f.resolve(&Answer::UniqueName, Path::exists), Some(dir.join("shot (3).png")));
    }

    #[test]
    fn a_path_that_does_not_exist_is_used_as_it_is_whatever_the_action() {
        let missing = std::env::temp_dir().join("sharex-file-exist-missing").join("nothing.png");
        for action in [FileExistAction::Ask, FileExistAction::Overwrite, FileExistAction::UniqueName, FileExistAction::Cancel] {
            assert_eq!(task_helpers::handle_exists_file(missing.clone(), action), ExistingFile::Use(missing.clone()));
            task_helpers::path_settled(&missing);
        }
    }

    #[test]
    fn an_existing_path_follows_the_action() {
        let dir = sharex_test_support::temp_dir("file-exist-action");
        let shot = dir.join("shot.png");
        std::fs::write(&shot, b"x").unwrap();
        assert_eq!(task_helpers::handle_exists_file(shot.clone(), FileExistAction::Ask), ExistingFile::Ask(shot.clone()));
        assert_eq!(task_helpers::handle_exists_file(shot.clone(), FileExistAction::Overwrite), ExistingFile::Use(shot.clone()));
        assert_eq!(task_helpers::handle_exists_file(shot.clone(), FileExistAction::UniqueName), ExistingFile::Use(dir.join("shot (2).png")));
        assert_eq!(task_helpers::handle_exists_file(shot.clone(), FileExistAction::Cancel), ExistingFile::Cancel);
    }
}
