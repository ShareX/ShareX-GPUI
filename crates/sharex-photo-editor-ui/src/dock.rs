//! The right-hand dock (`UI/Panels/PanelDock.cs`): stacked groups of tabbed panels, each group collapsible and as
//! tall as its share of the dock, with splitters between them; panels move between groups or close through the
//! tab's menu and the Window menu. The layout is the settings' `Panels`.
//!
//! The layout's operations are here, without the window; the window draws the groups and their panels.

use crate::settings::PanelGroupLayout;
use sharex_l10n::{photo_editor as s, Key};

/// Every panel, by id, with its title (`EditorPanel.Id`, `Title`).
pub const PANELS: &[(&str, Key)] = &[
    ("color", s::EditorCommands_Color),
    ("swatches", s::EditorCommands_Swatches),
    ("properties", s::EditorCommands_Properties),
    ("adjustments", s::EditorCommands_Adjustments),
    ("brushes", s::EditorCommands_Brushes),
    ("layers", s::EditorCommands_Layers),
    ("channels", s::EditorCommands_Channels),
    ("paths", s::EditorCommands_Paths),
    ("history", s::EditorCommands_History),
    ("navigator", s::EditorCommands_Navigator),
    ("info", s::EditorCommands_Info),
];

/// The splitters' height: `GridSplitter` with `Height = 2` is held at Fluent's `MinHeight` of 6 (as the dock's own
/// splitter is at its `MinWidth`), measured on the reference.
pub const SPLITTER: f32 = 6.0;

/// A panel's title.
pub fn title(id: &str) -> Option<Key> {
    PANELS.iter().find(|(p, _)| *p == id).map(|(_, k)| *k)
}

/// `DefaultLayout`: Color and Swatches; Properties, Adjustments and Brushes; Layers, Channels and Paths; History,
/// Navigator and Info.
pub fn default_layout() -> Vec<PanelGroupLayout> {
    let group = |panels: &[&str], height: f64| PanelGroupLayout {
        panels: panels.iter().map(|p| p.to_string()).collect(),
        selected: Some(panels[0].to_string()),
        collapsed: false,
        height,
    };
    vec![
        group(&["color", "swatches"], 1.05),
        group(&["properties", "adjustments", "brushes"], 1.25),
        group(&["layers", "channels", "paths"], 1.6),
        group(&["history", "navigator", "info"], 0.9),
    ]
}

/// The layout the dock starts with: the saved one when it has groups and knows every panel in them, else the default.
pub fn from_settings(saved: &[PanelGroupLayout]) -> Vec<PanelGroupLayout> {
    if saved.is_empty() || saved.iter().flat_map(|g| &g.panels).any(|p| title(p).is_none()) {
        return default_layout();
    }
    let mut layout = saved.to_vec();
    for group in &mut layout {
        // `group.Selected ??= group.Panels.FirstOrDefault()`.
        if group.selected.is_none() {
            group.selected = group.panels.first().cloned();
        }
    }
    layout
}

/// `IsPanelVisible`: whether a group holds the panel.
pub fn is_visible(layout: &[PanelGroupLayout], id: &str) -> bool {
    layout.iter().any(|g| g.panels.iter().any(|p| p == id))
}

/// `ShowPanel`: the panel's tab selected and its group expanded; a hidden panel joins the last group.
pub fn show(layout: &mut Vec<PanelGroupLayout>, id: &str) {
    let index = match layout.iter().position(|g| g.panels.iter().any(|p| p == id)) {
        Some(i) => i,
        None => {
            if layout.is_empty() {
                layout.push(PanelGroupLayout::default());
            }
            let last = layout.len() - 1;
            layout[last].panels.push(id.to_string());
            last
        }
    };
    let group = &mut layout[index];
    group.selected = Some(id.to_string());
    group.collapsed = false;
}

/// `TogglePanel`: a panel showing in an expanded group closes; otherwise it shows.
pub fn toggle(layout: &mut Vec<PanelGroupLayout>, id: &str) {
    match layout.iter().find(|g| g.panels.iter().any(|p| p == id)) {
        Some(g) if g.selected.as_deref() == Some(id) && !g.collapsed => close(layout, id),
        _ => show(layout, id),
    }
}

/// Takes the panel out of its group, whose first panel is selected if it was; the group stays, empty or not.
fn take_out(layout: &mut [PanelGroupLayout], id: &str) {
    for group in layout {
        group.panels.retain(|p| p != id);
        if group.selected.as_deref() == Some(id) {
            group.selected = group.panels.first().cloned();
        }
    }
}

/// `ClosePanel`: the panel out of its group (the group's first panel selected if it was), empty groups gone.
pub fn close(layout: &mut Vec<PanelGroupLayout>, id: &str) {
    take_out(layout, id);
    layout.retain(|g| !g.panels.is_empty());
}

/// `MovePanel`: the panel into group `target` (its index when the menu opened), or into a new group at the bottom;
/// the groups left empty go after it's in, as in the reference, so the index still names the group.
pub fn move_to(layout: &mut Vec<PanelGroupLayout>, id: &str, target: Option<usize>) {
    take_out(layout, id);
    let index = match target.filter(|&t| t < layout.len()) {
        Some(t) => t,
        None => {
            layout.push(PanelGroupLayout::default());
            layout.len() - 1
        }
    };
    let group = &mut layout[index];
    group.panels.push(id.to_string());
    group.selected = Some(id.to_string());
    layout.retain(|g| !g.panels.is_empty());
}

/// A tab's press (`tab.PointerPressed`): a double press, or a press on the selected tab of an expanded group, collapses
/// or expands the group; another tab is selected and its group expanded.
pub fn press_tab(group: &mut PanelGroupLayout, id: &str, double: bool) {
    if double || (group.selected.as_deref() == Some(id) && !group.collapsed) {
        group.collapsed = !group.collapsed;
    } else {
        group.selected = Some(id.to_string());
        group.collapsed = false;
    }
}

/// A row of the dock's grid while splitters move it (`RowDefinition.Height`): a star row (its stars), a pixel row,
/// or an automatic one (a collapsed group's header).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Star(f64),
    Px(f32),
    Auto,
}

/// A group's own row (`Rebuild`): a collapsed group is automatic, an expanded one has its `Height` in stars, at least
/// 0.2.
pub fn group_row(group: &PanelGroupLayout) -> Row {
    if group.collapsed { Row::Auto } else { Row::Star(group.height.max(0.2)) }
}

/// The row definitions now: as a splitter left them, else each group's ([`group_row`]).
pub fn start_rows(layout: &[PanelGroupLayout], live: Option<&[Row]>) -> Vec<Row> {
    match live {
        Some(rows) if rows.len() == layout.len() => rows.to_vec(),
        _ => layout.iter().map(group_row).collect(),
    }
}

/// The splitter between rows `above` and `above + 1` moved by `d` from `start` (their drawn `heights`), as
/// `GridSplitter` moves it (`GetDeltaConstraints`, `MoveSplitter`, `SetLengths`): the move is kept so that neither
/// row goes under its minimum (60 for a star row, 0 for an automatic or pixel one). Two star rows then split their
/// pixels, and every star row's stars become its drawn height. Otherwise only one row changes, to a pixel height:
/// the upper one unless it is the only star row (`Resize1`), else the lower one (`Resize2`).
pub fn move_rows(start: &[Row], heights: &[f32], above: usize, d: f32) -> Vec<Row> {
    const MIN: f32 = 60.0;
    let mut out = start.to_vec();
    let below = above + 1;
    if below >= start.len() || below >= heights.len() {
        return out;
    }
    let (ha, hb) = (heights[above], heights[below]);
    let min = |r: Row| if matches!(r, Row::Star(_)) { MIN } else { 0.0 };
    // `delta = Min(Max(delta, -(len1 - min1)), len2 - min2)`, the maximums being unset.
    let delta = d.max(-(ha - min(start[above]))).min(hb - min(start[below]));
    match (start[above], start[below]) {
        (Row::Star(_), Row::Star(_)) => {
            for (row, h) in out.iter_mut().zip(heights) {
                if matches!(row, Row::Star(_)) {
                    *row = Row::Star(*h as f64);
                }
            }
            out[above] = Row::Star((ha + delta) as f64);
            out[below] = Row::Star((hb - delta) as f64);
        }
        (Row::Star(_), _) => out[below] = Row::Px(hb - delta),
        _ => out[above] = Row::Px(ha + delta),
    }
    out
}

/// `SaveLayout`: each group whose row is in stars now gets the share of the dock its row takes, times the number of
/// groups; a pixel or automatic row keeps the group's `Height`.
pub fn saved_heights(layout: &mut [PanelGroupLayout], rows: &[Row], heights: &[f32], dock_height: f32) {
    let count = layout.len() as f32;
    for ((group, row), h) in layout.iter_mut().zip(rows).zip(heights) {
        if matches!(row, Row::Star(_)) && dock_height > 0.0 {
            group.height = (h / dock_height.max(1.0) * count) as f64;
        }
    }
}

/// The dock's width as its splitter moves it by `d` (left is negative): at least 200 (`MinWidth`) and at most the
/// width it had and the centre column's (`budget`) together.
pub fn dock_width(start: f32, d: f32, budget: f32) -> f32 {
    (start - d).clamp(200.0, budget.max(200.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(layout: &[PanelGroupLayout]) -> Vec<Vec<&str>> {
        layout.iter().map(|g| g.panels.iter().map(String::as_str).collect()).collect()
    }

    #[test]
    fn toggling_a_shown_panel_closes_it_and_again_brings_it_to_the_last_group() {
        let mut l = default_layout();
        toggle(&mut l, "color");
        assert_eq!(ids(&l)[0], vec!["swatches"]);
        assert_eq!(l[0].selected.as_deref(), Some("swatches"));
        toggle(&mut l, "color");
        assert_eq!(ids(&l)[3], vec!["history", "navigator", "info", "color"]);
        assert_eq!(l[3].selected.as_deref(), Some("color"));
    }

    #[test]
    fn toggling_a_panel_behind_another_tab_selects_it() {
        let mut l = default_layout();
        toggle(&mut l, "swatches");
        assert_eq!(l[0].selected.as_deref(), Some("swatches"));
        assert!(is_visible(&l, "swatches"));
    }

    #[test]
    fn moving_the_last_panel_out_of_a_group_drops_the_group() {
        let mut l = default_layout();
        move_to(&mut l, "color", Some(1));
        move_to(&mut l, "swatches", Some(1));
        assert_eq!(l.len(), 3);
        assert_eq!(ids(&l)[0], vec!["properties", "adjustments", "brushes", "color", "swatches"]);
        move_to(&mut l, "info", None);
        assert_eq!(ids(&l).last().unwrap(), &vec!["info"]);
    }

    #[test]
    fn a_press_on_the_selected_tab_collapses_its_group() {
        let mut g = default_layout().remove(0);
        press_tab(&mut g, "color", false);
        assert!(g.collapsed);
        press_tab(&mut g, "swatches", false);
        assert!(!g.collapsed);
        assert_eq!(g.selected.as_deref(), Some("swatches"));
        press_tab(&mut g, "color", true);
        assert!(g.collapsed);
    }

    #[test]
    fn a_splitter_moves_pixels_between_its_two_rows_only() {
        // Rows 60, 120, 120 (stars 0.2, 1, 1): the first splitter down 10 gives 70, 110, 120.
        let l = vec![
            PanelGroupLayout { panels: vec!["color".into()], height: 0.2, ..Default::default() },
            PanelGroupLayout { panels: vec!["layers".into()], height: 1.0, ..Default::default() },
            PanelGroupLayout { panels: vec!["history".into()], height: 1.0, ..Default::default() },
        ];
        let heights = [60.0, 120.0, 120.0];
        let rows = move_rows(&start_rows(&l, None), &heights, 0, 10.0);
        assert_eq!(rows, vec![Row::Star(70.0), Row::Star(110.0), Row::Star(120.0)]);
        // Never under 60.
        let rows = move_rows(&start_rows(&l, None), &heights, 0, 90.0);
        assert_eq!(rows[1], Row::Star(60.0));
        let rows = move_rows(&start_rows(&l, None), &heights, 0, -30.0);
        assert_eq!(rows[0], Row::Star(60.0));
    }

    #[test]
    fn beside_a_pixel_or_automatic_row_only_that_row_changes_within_both_minimums() {
        let mut l = default_layout();
        l[0].collapsed = true;
        l[1].collapsed = true;
        let heights = [26.0, 26.0, 400.0, 300.0];
        let start = start_rows(&l, None);
        assert_eq!(start, vec![Row::Auto, Row::Auto, Row::Star(1.6), Row::Star(0.9)]);
        // Two automatic rows: the upper one grows, with no limit, and the star rows keep their stars.
        let rows = move_rows(&start, &heights, 0, 10.0);
        assert_eq!(rows, vec![Row::Px(36.0), Row::Auto, Row::Star(1.6), Row::Star(0.9)]);
        // An automatic row over a star row grows until the star row is at its 60.
        let rows = move_rows(&start, &heights, 1, 1000.0);
        assert_eq!(rows[1], Row::Px(366.0));
        assert_eq!(rows[2], Row::Star(1.6));
        // And shrinks to 0 at most.
        assert_eq!(move_rows(&start, &heights, 1, -100.0)[1], Row::Px(0.0));
        // A star row over an automatic one: the lower one changes, at least 0.
        let mut l = default_layout();
        l[3].collapsed = true;
        let heights = [200.0, 200.0, 200.0, 26.0];
        let rows = move_rows(&start_rows(&l, None), &heights, 2, 100.0);
        assert_eq!(rows[3], Row::Px(0.0));
        assert_eq!(rows[2], Row::Star(1.6));
        // Every group collapsed: Down on the first splitter makes the first row 36.
        let mut l = default_layout();
        l.iter_mut().for_each(|g| g.collapsed = true);
        let rows = move_rows(&start_rows(&l, None), &[26.0; 4], 0, 10.0);
        assert_eq!(rows[0], Row::Px(36.0));
    }

    #[test]
    fn saving_keeps_each_star_rows_share() {
        let mut l = default_layout();
        let rows = [Row::Star(1.0), Row::Px(210.0), Row::Star(1.0), Row::Star(1.0)];
        saved_heights(&mut l, &rows, &[176.0, 210.0, 269.0, 151.0], 824.0);
        assert!((l[0].height - 176.0 / 824.0 * 4.0).abs() < 1e-6);
        // The pixel row keeps the group's stars.
        assert_eq!(l[1].height, default_layout()[1].height);
    }

    #[test]
    fn the_dock_width_stays_in_its_budget() {
        assert_eq!(dock_width(300.0, -100.0, 1200.0), 400.0);
        assert_eq!(dock_width(300.0, -2000.0, 1200.0), 1200.0);
        assert_eq!(dock_width(300.0, 500.0, 1200.0), 200.0);
    }

    #[test]
    fn moving_into_a_group_after_an_emptied_one_finds_it_by_index() {
        let mut l = vec![
            PanelGroupLayout { panels: vec!["color".into()], selected: Some("color".into()), ..Default::default() },
            PanelGroupLayout { panels: vec!["layers".into()], selected: Some("layers".into()), ..Default::default() },
        ];
        move_to(&mut l, "color", Some(1));
        assert_eq!(ids(&l), vec![vec!["layers", "color"]]);
    }

    #[test]
    fn a_saved_layout_with_an_unknown_panel_falls_back_to_the_default() {
        let mut saved = default_layout();
        saved[0].panels.push("timeline".into());
        assert_eq!(ids(&from_settings(&saved)), ids(&default_layout()));
    }
}
