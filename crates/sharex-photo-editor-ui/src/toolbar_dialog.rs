//! Edit > Toolbar... and the toolbar's Edit Toolbar button (`ToolbarCustomizeDialog`): the tools by group, a tool
//! selected and moved (its group up or down, earlier in its group, into its own group, into the group above) or
//! hidden; hidden tools listed to restore; the defaults back; Done saves the layout and rebuilds the toolbar.

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Context, SharedString, Window, div, px};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::tools::ToolId;
use sharex_theme::photo_editor::colors as c;
use sharex_ui::hsla;

use crate::settings::ToolbarGroupLayout;
use crate::window::PhotoEditorWindow;

/// The layout being edited (`groups`, `hidden`, `selected`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolbarEdit {
    pub groups: Vec<Vec<ToolId>>,
    pub hidden: Vec<ToolId>,
    pub selected: Option<(usize, usize)>,
}

impl ToolbarEdit {
    /// `Act`: an action on the selected tool, then the emptied groups gone.
    fn act(&mut self, action: impl FnOnce(&mut Self, usize, usize)) {
        let Some((g, i)) = self.selected else { return };
        action(self, g, i);
        self.groups.retain(|x| !x.is_empty());
    }

    /// Move Group Up.
    pub fn group_up(&mut self) {
        self.act(|e, g, i| {
            if g > 0 {
                e.groups.swap(g - 1, g);
                e.selected = Some((g - 1, i));
            }
        });
    }

    /// Move Group Down.
    pub fn group_down(&mut self) {
        self.act(|e, g, i| {
            if g + 1 < e.groups.len() {
                e.groups.swap(g + 1, g);
                e.selected = Some((g + 1, i));
            }
        });
    }

    /// Move Earlier in Group.
    pub fn earlier(&mut self) {
        self.act(|e, g, i| {
            if i > 0 {
                e.groups[g].swap(i - 1, i);
                e.selected = Some((g, i - 1));
            }
        });
    }

    /// Own Group: the tool out of its group, into a group of its own after it. A tool alone in its group has one already
    /// and stays selected; C# selects the next group's first tool then, which the next action would move or hide.
    pub fn own_group(&mut self) {
        self.act(|e, g, i| {
            if e.groups[g].len() == 1 {
                return;
            }
            let id = e.groups[g].remove(i);
            e.groups.insert(g + 1, vec![id]);
            e.selected = Some((g + 1, 0));
        });
    }

    /// Merge with Group Above.
    pub fn merge_up(&mut self) {
        self.act(|e, g, i| {
            if g > 0 {
                let id = e.groups[g].remove(i);
                e.groups[g - 1].push(id);
                e.selected = None;
            }
        });
    }

    /// Hide Tool (never the Move tool).
    pub fn hide(&mut self) {
        self.act(|e, g, i| {
            if e.groups[g][i] != ToolId::Move {
                let id = e.groups[g].remove(i);
                e.hidden.push(id);
                e.selected = None;
            }
        });
    }

    /// A hidden tool back, in a group of its own at the end.
    pub fn restore(&mut self, id: ToolId) {
        if let Some(pos) = self.hidden.iter().position(|h| *h == id) {
            self.hidden.remove(pos);
            self.groups.push(vec![id]);
        }
    }

    /// Restore Defaults.
    pub fn defaults(&mut self, groups: Vec<Vec<ToolId>>) {
        self.groups = groups;
        self.hidden.clear();
        self.selected = None;
    }
}

/// The dialog's body.
pub(crate) struct ToolbarView {
    edit: Rc<RefCell<ToolbarEdit>>,
    names: Rc<dyn Fn(ToolId) -> String>,
    defaults: Vec<Vec<ToolId>>,
    scroll: gpui::ScrollHandle,
}

impl ToolbarView {
    /// A tool's button: its icon and name, 11 px, selected filled (`#4B4B4B`). Its `Margin = 1` rounds on its own to
    /// whole device pixels (2 at 150%, where GPUI's 1.5 on each side left the groups 52 device pixels apart, not 54).
    fn tool_button(&self, id: SharedString, tool: ToolId, label: String, selected: bool) -> gpui::Stateful<gpui::Div> {
        crate::controls::button_frame(id, label.clone(), None)
            .m(px(sharex_ui::layout_round::round(1.0, sharex_ui::border::scale())))
            .when(selected, |d| d.bg(hsla(sharex_theme::photo_editor::colors::ROW_SELECTED)))
            .child(div().flex().items_center().gap(px(4.0)).child(sharex_ui::icon(crate::toolbar::tool_icon(tool), 16.0, c::TEXT)).child(div().text_size(px(11.0)).child(label)))
    }
}

impl Render for ToolbarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let edit = self.edit.borrow().clone();
        let mut toolbar = Vec::new();
        for (g, group) in edit.groups.iter().enumerate() {
            let buttons: Vec<_> = group
                .iter()
                .enumerate()
                .map(|(i, &tool)| {
                    let name = (self.names)(tool).replace(" Tool", "");
                    let state = self.edit.clone();
                    self.tool_button(SharedString::from(format!("pe-tb-{g}-{i}")), tool, name, edit.selected == Some((g, i))).on_click(cx.listener(move |_, _, _, cx| {
                        state.borrow_mut().selected = Some((g, i));
                        cx.notify();
                    }))
                })
                .collect();
            // `Border { BorderBrush = Gray, BorderThickness = 0,0,0,1, Padding = 2 }` round a wrap panel, the padding
            // rounded on its own as the border is.
            let padding = sharex_ui::layout_round::round(2.0, sharex_ui::border::scale());
            toolbar.push(div().scaled_border_b(1.0).border_color(hsla(sharex_theme::Rgba8::rgb(0x808080))).p(px(padding)).flex().flex_wrap().children(buttons).into_any_element());
        }
        let extra: Vec<_> = edit
            .hidden
            .iter()
            .map(|&tool| {
                let state = self.edit.clone();
                self.tool_button(SharedString::from(format!("pe-tb-hidden-{}", tool.name())), tool, (self.names)(tool), false)
                    .tip_styled(tr(s::ToolbarCustomizeDialog_RestoreTip), crate::window::tooltip_style())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        state.borrow_mut().restore(tool);
                        cx.notify();
                    }))
            })
            .collect();
        let action = |id: &'static str, label: sharex_l10n::Key, f: fn(&mut ToolbarEdit), cx: &mut Context<Self>| {
            let state = self.edit.clone();
            crate::controls::button(id, tr(label), None).m(px(2.0)).on_click(cx.listener(move |_, _, _, cx| {
                f(&mut state.borrow_mut());
                cx.notify();
            }))
        };
        let defaults = self.defaults.clone();
        let state = self.edit.clone();
        let restore = crate::controls::button("pe-tb-defaults", tr(s::ToolbarCustomizeDialog_RestoreDefaults), None).m(px(2.0)).on_click(cx.listener(move |_, _, _, cx| {
            state.borrow_mut().defaults(defaults.clone());
            cx.notify();
        }));
        let actions = div()
            .flex()
            .flex_wrap()
            .child(action("pe-tb-up", s::ToolbarCustomizeDialog_MoveGroupUp, ToolbarEdit::group_up, cx))
            .child(action("pe-tb-down", s::ToolbarCustomizeDialog_MoveGroupDown, ToolbarEdit::group_down, cx))
            .child(action("pe-tb-left", s::ToolbarCustomizeDialog_MoveEarlierInGroup, ToolbarEdit::earlier, cx))
            .child(action("pe-tb-split", s::ToolbarCustomizeDialog_OwnGroup, ToolbarEdit::own_group, cx))
            .child(action("pe-tb-merge", s::ToolbarCustomizeDialog_MergeWithGroupAbove, ToolbarEdit::merge_up, cx))
            .child(action("pe-tb-hide", s::ToolbarCustomizeDialog_HideTool, ToolbarEdit::hide, cx))
            .child(restore);
        let list = div().id("pe-tb-scroll").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(div().flex().flex_col().gap(px(4.0)).children(toolbar));
        // `StackPanel { Spacing = 8 }`: the description, the groups in a 360 high scroll viewer, the actions, then the
        // extra tools.
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().child(sharex_ui::line_text::wrapping(tr(s::ToolbarCustomizeDialog_Description))))
            .child(sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().h(px(360.0)).flex().child(list), &self.scroll, cx))
            .child(actions)
            .child(div().child(tr(s::ToolbarCustomizeDialog_ExtraTools)))
            .child(div().flex().flex_wrap().children(extra))
    }
}

impl PhotoEditorWindow {
    /// Edit > Toolbar... (`ToolbarCustomizeDialog.ShowAsync`).
    pub(crate) fn customize_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        // The tools as the toolbar has them now (a manager is made on first use).
        self.with_tools(window, cx, |_, _| {});
        let Some(manager) = self.tools_manager() else { return };
        let groups: Vec<Vec<ToolId>> = manager.groups().iter().map(|g| g.tools.clone()).collect();
        let defaults: Vec<Vec<ToolId>> = manager.default_groups().iter().map(|g| g.tools.clone()).collect();
        let names: std::collections::HashMap<ToolId, String> = manager.all().map(|t| (t.id(), t.name().to_string())).collect();
        let hidden: Vec<ToolId> = self.settings.hidden_tools.iter().filter_map(|n| ToolId::parse(n)).collect();
        let edit = Rc::new(RefCell::new(ToolbarEdit { groups, hidden, selected: None }));
        let names: Rc<dyn Fn(ToolId) -> String> = Rc::new(move |id| names.get(&id).cloned().unwrap_or_else(|| id.name()));
        let (for_view, for_close) = (edit.clone(), edit);
        crate::dialogs::show(
            handle.into(),
            tr(s::ToolbarCustomizeDialog_Title).to_string(),
            move |_, cx| {
                cx.new(|_| ToolbarView { edit: for_view, names, defaults, scroll: gpui::ScrollHandle::new() }).into()
            },
            760.0,
            Some(tr(s::ToolbarCustomizeDialog_Done).to_string()),
            move |ok, cx| {
                if !ok {
                    return;
                }
                let edit = for_close.borrow().clone();
                let _ = handle.update(cx, |v, window, cx| {
                    v.settings.toolbar = edit.groups.iter().map(|g| ToolbarGroupLayout { tools: g.iter().map(|t| t.name()).collect() }).collect();
                    v.settings.hidden_tools = edit.hidden.iter().map(|t| t.name()).collect();
                    // `RebuildToolbar`, then `SaveSettings`.
                    v.apply_toolbar_layout();
                    v.save_settings(window, cx);
                    cx.notify();
                });
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ToolId::*;

    fn edit() -> ToolbarEdit {
        ToolbarEdit { groups: vec![vec![Move, Artboard], vec![Lasso, PolygonalLasso], vec![Crop]], hidden: vec![], selected: None }
    }

    #[test]
    fn the_layout_moves_as_the_buttons_say() {
        let mut e = edit();
        // Nothing selected: nothing moves.
        e.group_up();
        assert_eq!(e, edit());
        e.selected = Some((1, 1));
        e.earlier();
        assert_eq!((e.groups[1].clone(), e.selected), (vec![PolygonalLasso, Lasso], Some((1, 0))));
        e.group_up();
        assert_eq!((e.groups[0].clone(), e.selected), (vec![PolygonalLasso, Lasso], Some((0, 0))));
        e.group_down();
        assert_eq!(e.selected, Some((1, 0)));
        e.own_group();
        assert_eq!((e.groups.len(), e.groups[2].clone(), e.selected), (4, vec![PolygonalLasso], Some((2, 0))));
        e.merge_up();
        assert_eq!((e.groups.len(), e.groups[1].clone(), e.selected), (3, vec![Lasso, PolygonalLasso], None));
        // The Move tool can't be hidden; another tool can, and comes back in a group of its own at the end.
        e.selected = Some((0, 0));
        e.hide();
        assert!(e.hidden.is_empty());
        e.selected = Some((2, 0));
        e.hide();
        assert_eq!((e.hidden.clone(), e.groups.len()), (vec![Crop], 2));
        e.restore(Crop);
        assert_eq!((e.hidden.clone(), e.groups.last().cloned()), (vec![], Some(vec![Crop])));
        e.defaults(edit().groups);
        assert_eq!(e, edit());
        // Own Group on a tool alone in its group changes nothing, and the tool stays the selected one.
        e.selected = Some((2, 0));
        e.own_group();
        assert_eq!((e.groups.clone(), e.selected), (edit().groups, Some((2, 0))));
    }
}
