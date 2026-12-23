//! The title bar's main menu (`MenuBuilder`): the headers, the open menu under its header, and each menu's items made
//! from the command tree with their state when they are drawn (`RefreshItems`: enabled, checked, the dynamic items).

use sharex_core::files::file_name;
use crate::commands::{self, Dynamic, MenuNode};
use crate::window::{access_text, PhotoEditorWindow};
use gpui::{AnyWindowHandle, App, AppContext, Context, Entity, WeakEntity, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu, MenuLook, Toggle};
use std::rc::Rc;

/// The editor's menu look (`PhotoEditorTheme.axaml`'s `Menu`, `MenuItem` and presenter styles), measured on the C#
/// app's File and View menus: a 1px #1E1E1E border, 4px padding and 4px scroller margins above and below, 24px rows
/// with the text 10px in, 1px #474747 separators with 3px above and below, the check column 16px wide and 12px from the
/// text (Fluent's `MenuIconPresenterMargin`), the input gestures 24px after the header (Fluent's
/// `MenuInputGestureTextMargin`: the template sets it, which beats the theme's 28px style setter, as it does the brushes)
/// in 11px and Fluent's 60% white, the chevron column 20px (Fluent's 12px margin and 8px path, the path scaled to 0.55
/// about its centre), disabled text in Fluent's 40% white (the template's brushes win over the theme's `:disabled`
/// setter), the accent gradient under the pointer. Measured again at 300% (#1323): the labels after a check column and
/// the menus' widths are C#'s only with 12 and 24.
pub fn menu_look(cx: &App) -> Rc<MenuLook> {
    use sharex_theme::photo_editor::colors as c;
    let theme = sharex_ui::Theme::get(cx);
    let palette = sharex_theme::photo_editor::palette(&theme.palette);
    let over = |alpha: f32| {
        let v = (c::MENU.r as f32 + alpha * (255.0 - c::MENU.r as f32)).round() as u32;
        sharex_theme::Rgba8::rgb((v << 16) | (v << 8) | v)
    };
    Rc::new(MenuLook {
        background: c::MENU,
        border: c::GUTTER,
        radius: 5.0,
        padding_y: 4.0,
        font_family: theme.font_family,
        label_font_family: None,
        text_size: 12.0,
        line_height: theme.line_height,
        item_height: 24.0,
        item_padding_x: 10.0,
        item_radius: 0.0,
        text: c::TEXT,
        disabled: over(0.4),
        hover_accent: true,
        check: palette.accent_icon,
        check_column: 16.0,
        check_column_when_checked: false,
        icon_column: 0.0,
        icon_size: 16.0,
        icon_gap: 0.0,
        item_margin: (0.0, 0.0),
        radio_dot: 8.0,
        min_width: 0.0,
        trailing_space: 0.0,
        check_gap: 12.0,
        gesture: over(0.6),
        gesture_size: 11.0,
        gesture_margin: 24.0,
        chevron_column: 20.0,
        chevron_center: 4.0,
        chevron_size: 12.0,
        separator: c::DIVIDER,
        separator_margin_x: 0.0,
        separator_margin_y: 3.0,
        palette,
    })
}

/// The look of a `ContextMenu` the editor opens on its canvas and its layers: [`menu_look`] with 13px headers, as C#
/// draws them (the theme's `ContextMenu MenuItem` size doesn't reach them). Measured on the C# layers panel's menu at
/// 100%: 185 wide with Rust's 175 at 12px (#1323).
pub(crate) fn context_menu_look(cx: &App) -> Rc<MenuLook> {
    let mut look = (*menu_look(cx)).clone();
    look.text_size = 13.0;
    Rc::new(look)
}

/// The look of a text box's Cut, Copy and Paste flyout in the editors (Avalonia's `DefaultTextBoxContextFlyout`, a
/// `MenuFlyout`, under `PhotoEditorTheme`): [`menu_look`] with a `MenuFlyout`'s 6,2 item margins and no presenter
/// padding of its own, so the rows start after the 4px scroller margin. Measured on the C# Photo editor's canvas text
/// box and hex box: 122 by 94, the items 108 by 24 at 7px from the border and 4px apart (#1241). The headers are in
/// the text box's own font (the headers inherit it; the theme leaves a `TextBox`'s `FontFamily` alone, so it is the
/// app's Inter), the gestures in the editor's (`TextBlock`).
pub fn text_box_flyout_look(cx: &App) -> Rc<MenuLook> {
    let mut look = (*menu_look(cx)).clone();
    look.item_margin = (6.0, 2.0);
    look.padding_y = 0.0;
    look.label_font_family = Some(sharex_ui::Theme::get(cx).content_font_family);
    Rc::new(look)
}

/// Runs a command in the editor window after the menu's own update.
fn run(view: &WeakEntity<PhotoEditorWindow>, window: AnyWindowHandle, id: String) -> impl Fn(&mut App) + 'static {
    let view = view.clone();
    move |cx| {
        let (view, id) = (view.clone(), id.clone());
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = view.update(cx, |v, cx| v.execute(&id, window, cx));
            });
        })
    }
}

/// The items of a menu level, with the window's state now.
pub fn entries(nodes: &[MenuNode], dynamic: Option<Dynamic>, view: &WeakEntity<PhotoEditorWindow>, window: AnyWindowHandle, cx: &App) -> Vec<FlyoutEntry> {
    let Some(editor) = view.upgrade() else { return Vec::new() };
    entries_of(editor.read(cx), nodes, dynamic, view, window)
}

/// [`entries`] from the editor itself, for when it is being updated (its entity can't be read then).
fn entries_of(editor: &PhotoEditorWindow, nodes: &[MenuNode], dynamic: Option<Dynamic>, view: &WeakEntity<PhotoEditorWindow>, window: AnyWindowHandle) -> Vec<FlyoutEntry> {
    let mut out: Vec<FlyoutEntry> = Vec::new();
    for node in nodes {
        match node {
            MenuNode::Separator => out.push(FlyoutEntry::Separator),
            MenuNode::Command(id) => {
                let Some(command) = commands::get(id) else { continue };
                let mut entry = FlyoutEntry::item(command.text.clone(), "", run(view, window, id.clone())).enabled(editor.can_execute(id));
                if let Some(gesture) = commands::gesture_of(command, &editor.settings.shortcuts).and_then(commands::first) {
                    entry = entry.gesture(commands::display(&gesture));
                }
                if let Some(checked) = editor.is_checked(id) {
                    entry = entry.toggle(Toggle::CheckBox(checked));
                }
                out.push(entry);
            }
            MenuNode::Submenu { header, children, dynamic } => {
                let (children, dynamic) = (children.clone(), *dynamic);
                let (view, header) = (view.clone(), header.clone());
                out.push(FlyoutEntry::parent(header, "", move |cx| entries(&children, dynamic, &view, window, cx)));
            }
        }
    }
    if let Some(dynamic) = dynamic {
        let items = dynamic_items(dynamic, editor, view, window);
        // `MenuBuilder_Empty`: a disabled item stands in when the dynamic part has nothing.
        if items.is_empty() {
            out.push(FlyoutEntry::disabled(tr(s::MenuBuilder_Empty), ""));
        }
        out.extend(items);
    }
    out
}

/// The items made when a menu opens (`MenuNode.Dynamic`).
fn dynamic_items(dynamic: Dynamic, editor: &PhotoEditorWindow, view: &WeakEntity<PhotoEditorWindow>, window: AnyWindowHandle) -> Vec<FlyoutEntry> {
    let on = |f: Rc<dyn Fn(&mut PhotoEditorWindow, &mut Window, &mut Context<PhotoEditorWindow>)>| {
        let view = view.clone();
        move |cx: &mut App| {
            let (view, f) = (view.clone(), f.clone());
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |v, cx| f(v, window, cx));
                });
            })
        }
    };
    match dynamic {
        // `RecentFiles`: the first 15 that exist, then Clear Recent File List.
        Dynamic::RecentFiles => {
            let mut items: Vec<FlyoutEntry> = editor
                .menu_recent
                .iter()
                .map(|path| {
                    let name = file_name(path);
                    let open = path.clone();
                    // Not while slow work runs: the document it works on stays the active one.
                    FlyoutEntry::item(name, "", on(Rc::new(move |v, window, cx| {
                        if !v.tools.busy {
                            v.open_file(&open, window, cx);
                        }
                    })))
                })
                .collect();
            if !items.is_empty() {
                items.push(FlyoutEntry::Separator);
                items.push(FlyoutEntry::item(access_text(tr(s::EditorCommands_ClearRecentFileList)).0, "", on(Rc::new(|v, window, cx| {
                    if !v.tools.busy {
                        v.clear_recent_files(window, cx);
                    }
                }))));
            }
            items
        }
        // The open documents, by their names.
        Dynamic::Documents => editor
            .docs
            .iter()
            .enumerate()
            .map(|(i, e)| FlyoutEntry::item(e.doc.display_name(), "", on(Rc::new(move |v, _, cx| {
                if !v.tools.busy {
                    v.activate(i, cx);
                }
            }))))
            .collect(),
        // `LibraryNodes`: the Image Editor's effects by category, each under its `BrowserLabel`.
        Dynamic::EffectsLibrary => {
            let mut groups: Vec<(&'static str, Vec<FlyoutEntry>)> = Vec::new();
            for (ty, definition) in crate::filter_commands::library_effects() {
                let item = FlyoutEntry::item(crate::filter_commands::browser_label(definition), "", on(Rc::new(move |v, window, cx| {
                    // Not while slow work runs: a commit under way keeps the one preview session.
                    if !v.tools.busy {
                        v.run_library_effect(ty, None, window, cx);
                    }
                })));
                match groups.last_mut() {
                    Some((category, items)) if *category == definition.category.name() => items.push(item),
                    _ => groups.push((definition.category.name(), vec![item])),
                }
            }
            let groups: Vec<FlyoutEntry> = groups.into_iter().map(|(category, items)| FlyoutEntry::parent(category, "", move |_| items.clone())).collect();
            vec![FlyoutEntry::parent(access_text(tr(s::EditorCommands_EffectsLibrary)).0, "", move |_| groups.clone())]
        }
    }
}

/// The first item of the menu under header `index` that can be selected (`MoveSelection(First)` skips disabled
/// items), which a menu opened from the keyboard selects.
pub fn first_enabled(index: usize, editor: &PhotoEditorWindow, view: &WeakEntity<PhotoEditorWindow>, window: AnyWindowHandle) -> Option<usize> {
    match commands::main_menu().get(index) {
        Some(MenuNode::Submenu { children, dynamic, .. }) => entries_of(editor, children, *dynamic, view, window).iter().position(|e| matches!(e, FlyoutEntry::Item(i) if i.enabled)),
        _ => None,
    }
}

/// The menu open under the header `index`, for `view`, with item `first` selected when it opens from the keyboard.
pub fn open(index: usize, first: Option<usize>, view: &Entity<PhotoEditorWindow>, window: &mut Window, cx: &mut App) -> Entity<FlyoutMenu> {
    let menus = Rc::new(commands::main_menu());
    let weak = view.downgrade();
    let handle = window.window_handle();
    let look = menu_look(cx);
    let close_view = weak.clone();
    let hook_view = weak.clone();
    cx.new(move |_| {
        let menu = FlyoutMenu::new(
            format!("pe-menu-{index}"),
            move |cx| match menus.get(index) {
                Some(MenuNode::Submenu { children, dynamic, .. }) => entries(children, *dynamic, &weak, handle, cx),
                _ => Vec::new(),
            },
            move |window, cx| {
                let _ = close_view.update(cx, |v, cx| v.menu_closed(window, cx));
            },
        )
        .look(look)
        .menu_bar(crate::menu_keys::menu_hook(hook_view, handle))
        .priority(4);
        match first {
            Some(i) => menu.focused(i),
            None => menu,
        }
    })
}

/// A US layout key's character with Shift.
fn us_shifted(c: char) -> Option<char> {
    let shifted = match c {
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        '=' => '+',
        '-' => '_',
        '`' => '~',
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        _ => return None,
    };
    Some(shifted)
}

/// The header's label without its access key marker.
pub fn header_text(index: usize) -> String {
    access_text(tr(commands::MENU_HEADERS[index])).0
}

/// For the window's key dispatch: whether a keystroke opens a command, and which. A gesture on a digit or punctuation
/// key also matches as the platform reports it, as the reference matches the virtual key: Windows gives the key's
/// character on the current layout, and with Shift the shifted character without Shift (Ctrl+Shift+; comes as Ctrl
/// and `:` on a US layout), which GPUI's keyboard mapper gives for the gesture too.
pub fn command_for(keystroke: &gpui::Keystroke, editor: &PhotoEditorWindow, cx: &App) -> Option<&'static str> {
    first_match(keystroke, cx, |test| commands::find_by(&editor.settings.shortcuts, test)).map(|c| c.id.as_str())
}

/// The command a keystroke runs, `find` looking one up with a gesture test: first the gestures that are the keystroke
/// as pressed, then on macOS those it is with Cmd read as Ctrl (D161). So a gesture set to Cmd+Z itself wins over
/// Undo's Ctrl+Z, wherever either is in the list.
pub fn first_match<T>(keystroke: &gpui::Keystroke, cx: &App, find: impl Fn(&dyn Fn(&commands::Gesture) -> bool) -> Option<T>) -> Option<T> {
    exact_then_cmd(keystroke, crate::sys::CMD_IS_CTRL, |g, k| keystroke_is(g, k, cx), find)
}

fn exact_then_cmd<T>(
    keystroke: &gpui::Keystroke,
    macos: bool,
    is: impl Fn(&commands::Gesture, &gpui::Keystroke) -> bool,
    find: impl Fn(&dyn Fn(&commands::Gesture) -> bool) -> Option<T>,
) -> Option<T> {
    find(&|g| is(g, keystroke)).or_else(|| command_as_ctrl(keystroke, macos).and_then(|k| find(&|g| is(g, &k))))
}

/// Whether a keystroke is a gesture, as [`command_for`] matches them. On macOS Cmd also works where the gesture says
/// Ctrl (D161), as in the main window: Cmd is the macOS shortcut key, and the C# editors take only Control there.
pub fn keystroke_matches(g: &commands::Gesture, keystroke: &gpui::Keystroke, cx: &App) -> bool {
    keystroke_is(g, keystroke, cx) || command_as_ctrl(keystroke, crate::sys::CMD_IS_CTRL).is_some_and(|k| keystroke_is(g, &k, cx))
}

/// Whether Ctrl is held for a click, a wheel turn or a key the editors read Ctrl from themselves: Ctrl, or on macOS
/// Cmd as well (D161), since Control with a click is the macOS right click.
pub fn ctrl_held(m: &gpui::Modifiers) -> bool {
    ctrl_or_cmd(m, crate::sys::CMD_IS_CTRL)
}

fn ctrl_or_cmd(m: &gpui::Modifiers, macos: bool) -> bool {
    m.control || (macos && m.platform)
}

/// The keystroke with Cmd read as Ctrl, on macOS (`macos`) when Cmd is held without Ctrl; `None` otherwise.
fn command_as_ctrl(keystroke: &gpui::Keystroke, macos: bool) -> Option<gpui::Keystroke> {
    let m = &keystroke.modifiers;
    (macos && m.platform && !m.control).then(|| {
        let mut k = keystroke.clone();
        k.modifiers.platform = false;
        k.modifiers.control = true;
        k
    })
}

/// Whether a keystroke is a gesture exactly as pressed, with no Cmd-as-Ctrl reading: the layout's own keys only.
pub(crate) fn keystroke_is(g: &commands::Gesture, keystroke: &gpui::Keystroke, cx: &App) -> bool {
    let m = &keystroke.modifiers;
    let mapper = cx.keyboard_mapper().clone();
    {
        if commands::matches(g, &keystroke.key, m.control, m.shift, m.alt, m.platform) {
            return true;
        }
        let key = commands::gpui_key(&g.key);
        let mut chars = key.chars();
        let Some(symbol) = (match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_alphabetic() => Some(c),
            _ => None,
        }) else {
            return false;
        };
        let gesture = gpui::Keystroke {
            modifiers: gpui::Modifiers { control: g.ctrl, alt: g.alt, shift: g.shift, platform: g.meta, function: false },
            key,
            key_char: None,
        };
        let mapped = mapper.map_key_equivalent(gesture.clone(), true);
        let inner = mapped.inner();
        if inner.key == keystroke.key && inner.modifiers.control == m.control && inner.modifiers.shift == m.shift && inner.modifiers.alt == m.alt && inner.modifiers.platform == m.platform {
            return true;
        }
        // Without a mapper of its own (X11 and Wayland, where the gesture comes back as it went in) the platform still
        // reports the shifted character without Shift: the US layout's, as the gestures are written. (Other layouts
        // there need the key code, which GPUI doesn't give.)
        let unmapped = inner.key == gesture.key && inner.modifiers == gesture.modifiers;
        unmapped && g.shift && us_shifted(symbol).is_some_and(|c| keystroke.key.chars().eq([c])) && !m.shift && m.control == g.ctrl && m.alt == g.alt && m.platform == g.meta
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_holds_ctrl_for_clicks_on_macos_only() {
        let m = |control, platform| gpui::Modifiers { control, platform, ..Default::default() };
        assert!(ctrl_or_cmd(&m(false, true), true));
        assert!(!ctrl_or_cmd(&m(false, true), false));
        assert!(ctrl_or_cmd(&m(true, false), false));
        assert!(!ctrl_or_cmd(&m(false, false), true));
    }

    /// D161: on macOS Cmd+Z reads as Ctrl+Z; Cmd with Ctrl, Cmd elsewhere and Ctrl alone stay as pressed.
    #[test]
    fn cmd_reads_as_ctrl_on_macos_only() {
        let k = |s: &'static str| gpui::Keystroke::parse(s).unwrap();
        let as_ctrl = command_as_ctrl(&k("cmd-shift-z"), true).unwrap();
        assert_eq!(as_ctrl.key, "z");
        assert!(as_ctrl.modifiers.control && as_ctrl.modifiers.shift && !as_ctrl.modifiers.platform);
        assert!(command_as_ctrl(&k("cmd-z"), false).is_none());
        assert!(command_as_ctrl(&k("ctrl-cmd-z"), true).is_none());
        assert!(command_as_ctrl(&k("ctrl-z"), true).is_none());
        let g = commands::parse("Ctrl+Shift+Z").unwrap();
        assert!(commands::matches(&g, &as_ctrl.key, as_ctrl.modifiers.control, as_ctrl.modifiers.shift, as_ctrl.modifiers.alt, as_ctrl.modifiers.platform));
    }

    /// Review of #1528: on macOS a gesture set to Cmd+Z itself wins over Undo's Ctrl+Z even when it comes later in
    /// the list; Cmd+Z still runs Undo when nothing is set to Cmd+Z.
    #[test]
    fn an_exact_gesture_wins_over_cmd_read_as_ctrl() {
        let k = gpui::Keystroke::parse("cmd-z").unwrap();
        let is = |g: &commands::Gesture, k: &gpui::Keystroke| {
            let m = &k.modifiers;
            commands::matches(g, &k.key, m.control, m.shift, m.alt, m.platform)
        };
        let list = |gestures: &[(&'static str, &str)]| -> Vec<(&'static str, commands::Gesture)> {
            gestures.iter().map(|(id, g)| (*id, commands::parse(g).unwrap())).collect()
        };
        let find_in = |l: Vec<(&'static str, commands::Gesture)>| move |test: &dyn Fn(&commands::Gesture) -> bool| l.iter().find(|(_, g)| test(g)).map(|(id, _)| *id);
        let both = list(&[("undo", "Ctrl+Z"), ("mine", "Meta+Z")]);
        assert_eq!(exact_then_cmd(&k, true, is, find_in(both)), Some("mine"));
        assert_eq!(exact_then_cmd(&k, true, is, find_in(list(&[("undo", "Ctrl+Z")]))), Some("undo"));
        assert_eq!(exact_then_cmd(&k, false, is, find_in(list(&[("undo", "Ctrl+Z")]))), None);
    }

    #[gpui::test]
    fn the_text_box_flyout_is_122_by_94_for_cut_copy_and_paste(cx: &mut gpui::TestAppContext) {
        // Measured on the C# Photo editor's canvas text box and hex box (#1241): items 108 by 24, 7px from the
        // border and 4px apart, so 2 + 8 + 3 * (24 + 4) = 94 high, in the editor's menu colours.
        cx.update(|cx| {
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            let (flyout, menu) = (text_box_flyout_look(cx), menu_look(cx));
            assert_eq!((flyout.item_height, flyout.item_margin, flyout.padding_y), (24.0, (6.0, 2.0), 0.0));
            assert_eq!((flyout.background, flyout.gesture_margin, flyout.gesture_size), (menu.background, 24.0, 11.0));
            // The headers are Inter (the box's font); the gestures stay in the editor's font.
            assert_eq!((flyout.label_font_family, flyout.font_family), (Some(sharex_ui::Theme::get(cx).content_font_family), menu.font_family));
            // The menu bar's own menus keep their 4px padding and no item margins.
            assert_eq!((menu.padding_y, menu.item_margin), (4.0, (0.0, 0.0)));
            // Fluent's gaps, measured at 300% (#1323): 12 after the check column, 24 before the gestures.
            assert_eq!((menu.check_gap, menu.gesture_margin, menu.text_size), (12.0, 24.0, 12.0));
            // The canvas and layers context menus are 13px, otherwise the menu bar's look.
            let context = context_menu_look(cx);
            assert_eq!((context.text_size, context.gesture_margin, context.item_height), (13.0, 24.0, 24.0));
        });
    }

    #[test]
    fn access_keys_open_their_menus() {
        let headers: Vec<&str> = commands::MENU_HEADERS.iter().map(|h| tr(*h)).collect();
        assert_eq!(crate::menu_keys::access_matches("f", &headers), vec![0]);
        assert_eq!(crate::menu_keys::access_matches("v", &headers), vec![7]);
        assert_eq!(crate::menu_keys::access_matches("w", &headers), vec![8]);
        // Type and Filter share T.
        assert_eq!(crate::menu_keys::access_matches("t", &headers), vec![4, 6]);
    }

    #[test]
    fn shifted_symbols_are_the_us_layout_ones() {
        assert_eq!(us_shifted(';'), Some(':'));
        assert_eq!(us_shifted('\\'), Some('|'));
        assert_eq!(us_shifted('0'), Some(')'));
        assert_eq!(us_shifted('a'), None);
    }
}
