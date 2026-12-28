//! The Stats window (`StatsWindow.axaml`, `StatsCharts.cs`): totals, highlights, a calendar heat map, the time of
//! day chart and the breakdowns by day of week, application, destination and file type.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use chrono::{Datelike, Duration, Local, NaiveDate, Weekday};
use gpui::{
    canvas, div, fill, point, prelude::FluentBuilder, px, relative, size, App, AppContext, Bounds, Context, Corners, FontWeight,
    Global, Hsla, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, TextAlign, Window, WindowHandle,
};
use sharex_core::locale;
use sharex_history::dashboard::{HistoryStats, StatsEntry, StatsFilter, StatsKind, Tally};
use sharex_history::History;
use sharex_icons::app as i;
use sharex_l10n::{history as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::controls::button_frame;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::fields::by_value;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{hsla, icon, Theme};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

mod snapshot;

/// What the Share button does with the picture of the page (`StatsWindow`'s `shareImage`): ShareX runs the after
/// capture tasks on it.
pub type ShareImage = Rc<dyn Fn(image::RgbaImage, &mut App)>;

const PAST_YEAR: i32 = 0;
const ALL_YEARS: i32 = -1;

// --- Palette (`StatsPalette`) ---

#[derive(Clone)]
struct StatsColors {
    series: [Rgba8; 3],
    peak: [Rgba8; 3],
    ramp: [Rgba8; 5],
}

fn mix(a: Rgba8, b: Rgba8, t: f32) -> Rgba8 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Rgba8 { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: 255 }
}

/// Hue (degrees), saturation and value.
fn hsv(c: Rgba8) -> (f32, f32, f32) {
    let (r, g, b) = (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (if h < 0.0 { h + 360.0 } else { h }, if max == 0.0 { 0.0 } else { d / max }, max)
}

impl StatsColors {
    fn new(dark: bool, accent: Rgba8) -> Self {
        let candidates: [Rgba8; 5] = if dark {
            [Rgba8::rgb(0xD95926), Rgba8::rgb(0x199E70), Rgba8::rgb(0x9085E9), Rgba8::rgb(0xD55181), Rgba8::rgb(0xC98500)]
        } else {
            [Rgba8::rgb(0xEB6834), Rgba8::rgb(0x1BAF7A), Rgba8::rgb(0x6250D6), Rgba8::rgb(0xE87BA4), Rgba8::rgb(0xEDA100)]
        };
        let (ah, as_, av) = hsv(accent);
        let has_hue = as_ > 0.2 && av > 0.2;
        let distance = |a: f32, b: f32| {
            let d = (a - b).abs() % 360.0;
            if d > 180.0 { 360.0 - d } else { d }
        };
        let mut others: Vec<Rgba8> = candidates.iter().copied().filter(|c| !has_hue || distance(hsv(*c).0, ah) >= 45.0).take(2).collect();
        if others.len() < 2 {
            others = candidates[..2].to_vec();
        }
        let peak = |c: Rgba8| if dark { mix(c, Rgba8::WHITE, 0.45) } else { mix(c, Rgba8::BLACK, 0.35) };
        let series = [accent, others[0], others[1]];
        let empty = if dark { Rgba8::rgb(0x313131) } else { Rgba8::rgb(0xEBEBEF) };
        Self {
            series,
            peak: series.map(peak),
            ramp: [empty, mix(empty, accent, if dark { 0.38 } else { 0.3 }), mix(empty, accent, if dark { 0.66 } else { 0.6 }), accent, peak(accent)],
        }
    }

    fn series(&self, kind: StatsKind) -> Rgba8 {
        self.series[kind_index(kind)]
    }

    fn peak(&self, kind: StatsKind) -> Rgba8 {
        self.peak[kind_index(kind)]
    }
}

fn kind_index(kind: StatsKind) -> usize {
    match kind {
        StatsKind::Image => 0,
        StatsKind::Recording => 1,
        StatsKind::Other => 2,
    }
}

const KINDS: [StatsKind; 3] = [StatsKind::Image, StatsKind::Recording, StatsKind::Other];

// --- Formatting (`StatsFormat`) ---

fn number(n: usize) -> String {
    locale::number(n as i64)
}

fn share(value: usize, total: usize) -> String {
    if total == 0 {
        return "0%".into();
    }
    let share = value as f64 * 100.0 / total as f64;
    if (share > 0.0 && share < 10.0) || (share > 99.0 && share < 100.0) {
        format!("{}%", locale::decimal_up_to(share, 1))
    } else {
        format!("{}%", share.round())
    }
}

fn days(count: usize) -> String {
    tr(if count == 1 { s::StatsWindow_OneDay } else { s::StatsWindow_Days }).replace("{0}", &number(count))
}

/// The dates and day names of the page, which stand in translated texts.
fn dates() -> locale::Dates {
    locale::Dates::in_shown_language()
}

fn short_long_pattern(with_day: bool) -> String {
    let pattern = dates().long_date_pattern().replace("MMMM", "MMM");
    if pattern.contains("dddd") {
        if with_day {
            pattern.replace("dddd", "ddd")
        } else {
            // Remove the day of the week and the separators around it.
            let pos = pattern.find("dddd").unwrap_or(0);
            let is_sep = |c: char| c.is_whitespace() || c == ',' || c == '،';
            let before = pattern[..pos].trim_end_matches(is_sep);
            let after = pattern[pos + 4..].trim_start_matches(is_sep);
            format!("{before} {after}").trim().to_string()
        }
    } else if with_day {
        format!("ddd {pattern}")
    } else {
        pattern
    }
}

fn date(d: NaiveDate) -> String {
    dates().format(&d, &short_long_pattern(false))
}

fn date_with_day(d: NaiveDate) -> String {
    dates().format(&d, &short_long_pattern(true))
}

fn long_date_with_day(d: NaiveDate) -> String {
    let pattern = dates().long_date_pattern();
    dates().format(&d, &if pattern.contains("dddd") { pattern } else { format!("dddd {pattern}") })
}

fn hour(h: usize) -> String {
    format!("{:02}:00", h % 24)
}

fn hour_span(h: usize) -> String {
    format!("{}–{}", hour(h), hour(h + 1))
}

fn compact(v: f64) -> String {
    if v >= 1_000_000.0 {
        format!("{}M", locale::decimal_up_to(v / 1_000_000.0, 1))
    } else if v >= 1_000.0 {
        format!("{}k", locale::decimal_up_to(v / 1_000.0, 1))
    } else {
        locale::decimal(v, 0)
    }
}

fn series_name(kind: StatsKind) -> &'static str {
    match kind {
        StatsKind::Image => tr(s::StatsWindow_Images),
        StatsKind::Recording => tr(s::StatsWindow_Recordings),
        StatsKind::Other => tr(s::StatsWindow_OtherFiles),
    }
}

fn tally_tooltip(title: &str, tally: &Tally) -> String {
    let mut out = title.to_string();
    if tally.total() == 0 {
        out.push('\n');
        out.push_str(tr(s::StatsWindow_NothingYet));
        return out;
    }
    out.push('\n');
    out.push_str(&tr(s::StatsWindow_TotalCount).replace("{0}", &number(tally.total())));
    for kind in KINDS {
        if tally.count(kind) > 0 {
            out.push_str(&format!("\n{}: {}", series_name(kind), number(tally.count(kind))));
        }
    }
    out
}

fn tally_summary(tally: &Tally) -> String {
    if tally.total() == 0 {
        return tr(s::StatsWindow_NothingYet).into();
    }
    KINDS.iter().filter(|k| tally.count(**k) > 0).map(|k| format!("{} {}", series_name(*k), number(tally.count(*k)))).collect::<Vec<_>>().join(" · ")
}

/// "about 26 a day", or a week for the occasional user.
fn rate(total: usize, days: usize) -> String {
    let per_day = total as f64 / days.max(1) as f64;
    let round = |v: f64| {
        if v >= 10.0 {
            locale::number(v.round() as i64)
        } else {
            locale::decimal_up_to(v, 1)
        }
    };
    if per_day >= 1.0 {
        tr(s::StatsWindow_AboutADay).replace("{0}", &round(per_day))
    } else {
        tr(s::StatsWindow_AboutAWeek).replace("{0}", &round(per_day * 7.0))
    }
}

fn weekday_from_sunday(i: usize) -> Weekday {
    [Weekday::Sun, Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat][i % 7]
}

// --- The page's texts, for the window and for the picture of it ---

/// "Counting since", under the title.
fn counting_since(stats: &HistoryStats) -> String {
    stats.first_day.map(|f| tr(s::StatsWindow_CountingSince).replace("{0}", &date(f)).replace("{1}", &days(stats.days_counted()))).unwrap_or_default()
}

/// The line under a highlight's number.
enum AnyNote {
    Text(String),
    /// A change in percent, whether it is up, and the text after it.
    Change(String, bool, String),
}

/// The title, value and note of each highlight.
fn highlight_texts(stats: &HistoryStats) -> [(&'static str, String, AnyNote); 4] {
    let week_note = if stats.previous_7_days == 0 {
        AnyNote::Text(tr(if stats.past_7_days == 0 { s::StatsWindow_NonePrevious7DaysEither } else { s::StatsWindow_NoneInPrevious7Days }).into())
    } else {
        let change = (stats.past_7_days as f64 - stats.previous_7_days as f64) * 100.0 / stats.previous_7_days as f64;
        let up = change >= 0.0;
        AnyNote::Change(format!("{}{}%", if up { "▲ " } else { "▼ " }, change.abs().round()), up, tr(s::StatsWindow_VsPrevious7Days).into())
    };
    let streak_note = if stats.longest_streak == 0 {
        String::new()
    } else if stats.streak >= stats.longest_streak {
        tr(s::StatsWindow_LongestYet).into()
    } else {
        tr(s::StatsWindow_LongestStreak).replace("{0}", &number(stats.longest_streak)).replace("{1}", &date(stats.longest_streak_end))
    };
    let (busiest, busiest_note) = match stats.busiest_day {
        Some(d) => (number(stats.busiest_day_count), date_with_day(d)),
        None => ("—".into(), tr(s::StatsWindow_NothingYet).into()),
    };
    [
        (tr(s::StatsWindow_Today), number(stats.today_tally.total()), AnyNote::Text(tally_summary(&stats.today_tally))),
        (tr(s::StatsWindow_Past7Days), number(stats.past_7_days), week_note),
        (tr(s::StatsWindow_Streak), days(stats.streak), AnyNote::Text(streak_note)),
        (tr(s::StatsWindow_BusiestDay), busiest, AnyNote::Text(busiest_note)),
    ]
}

/// The chosen span, or the past year when the history has none of it.
fn shown_span(spans: &[(i32, String)], chosen: i32) -> i32 {
    if spans.iter().any(|(v, _)| *v == chosen) { chosen } else { PAST_YEAR }
}

/// How many days of the span have anything in them.
fn active_days(stats: &HistoryStats, span: i32) -> String {
    let Some((from, to)) = calendar_range(stats, span) else { return String::new() };
    let total_days = (to - from).num_days().max(0) as usize + 1;
    tr(s::StatsWindow_ActiveDays).replace("{0}", &number(stats.count_days(from, to, |t| t.total() > 0))).replace("{1}", &days(total_days))
}

fn busiest_time(h: usize) -> String {
    tr(s::StatsWindow_BusiestTime).replace("{0}", &hour_span(h))
}

/// The most of any day of the week, and which day (from Sunday) that is when there is one.
fn weekday_peak(stats: &HistoryStats) -> (usize, Option<usize>) {
    let max = stats.weekdays.iter().map(|t| t.total()).max().unwrap_or(0);
    (max, stats.weekdays.iter().position(|t| max > 0 && t.total() == max))
}

fn busiest_on(day: usize) -> String {
    tr(s::StatsWindow_BusiestOn).replace("{0}", &dates().day_name(weekday_from_sunday(day), false))
}

fn entry_name(e: &StatsEntry) -> &str {
    if e.name.is_empty() { tr(s::StatsWindow_Other) } else { &e.name }
}

/// The color of the charts' own labels.
fn muted(p: &Palette) -> Rgba8 {
    p.text.with_alpha(158)
}

/// The first of the month after the one that starts on `month`.
fn next_month(month: NaiveDate) -> NaiveDate {
    month.checked_add_months(chrono::Months::new(1)).unwrap_or(NaiveDate::MAX)
}

// --- Calendar (`StatsCalendar`) ---

const CAL_GAP: f32 = 3.0;
const CAL_MIN_STEP: f32 = 11.0;
const CAL_MAX_STEP: f32 = 20.0;
const MONTH_ROW: f32 = 18.0;
const RUN_GAP: f32 = 14.0;

struct Run {
    label: Option<String>,
    week_start: NaiveDate,
    from: NaiveDate,
    to: NaiveDate,
}

struct CalendarLayout {
    runs: Vec<Run>,
    left: f32,
    step: f32,
    steps: [usize; 3],
}

fn calendar_range(stats: &HistoryStats, span: i32) -> Option<(NaiveDate, NaiveDate)> {
    let first = stats.first_day?;
    let today = stats.today;
    Some(match span {
        PAST_YEAR => {
            let year_ago = today.with_year(today.year() - 1).unwrap_or(today - Duration::days(365)) + Duration::days(1);
            (first.max(year_ago), today)
        }
        ALL_YEARS => (first, today),
        y => (first.max(NaiveDate::from_ymd_opt(y, 1, 1)?), today.min(NaiveDate::from_ymd_opt(y, 12, 31)?)),
    })
}

fn calendar_layout(stats: &HistoryStats, span: i32, width: f32) -> Option<CalendarLayout> {
    let first = stats.first_day?;
    if width <= 0.0 {
        return None;
    }
    let today = stats.today;
    let left = if span == ALL_YEARS { 40.0 } else { 32.0 };
    let room = width - left + CAL_GAP;
    let mut runs = Vec::new();
    let step;
    if span == PAST_YEAR {
        let weeks = ((room / CAL_MIN_STEP) as i64).clamp(1, 53);
        step = CAL_MAX_STEP.min(room / weeks as f32);
        let week_start = stats.week_start(today) - Duration::days(7 * (weeks - 1));
        runs.push(Run { label: None, week_start, from: week_start, to: today });
    } else {
        step = (room / 54.0).clamp(6.0, CAL_MAX_STEP);
        let years: Vec<i32> = if span == ALL_YEARS { (first.year()..=today.year()).rev().collect() } else { vec![span] };
        for year in years {
            let from = NaiveDate::from_ymd_opt(year, 1, 1)?;
            let to = NaiveDate::from_ymd_opt(year, 12, 31)?.min(today);
            runs.push(Run { label: (span == ALL_YEARS).then(|| year.to_string()), week_start: stats.week_start(from), from, to });
        }
    }
    let mut busy: Vec<usize> =
        runs.iter().flat_map(|r| stats.daily.range(r.from..=r.to).map(|(_, t)| t.total()).filter(|c| *c > 0).collect::<Vec<_>>()).collect();
    busy.sort();
    let steps = if busy.is_empty() {
        [0, 0, 0]
    } else {
        let n = busy.len() - 1;
        [busy[n / 4], busy[n / 2], busy[n * 3 / 4]]
    };
    Some(CalendarLayout { runs, left, step, steps })
}

fn calendar_height(layout: &CalendarLayout) -> f32 {
    let n = layout.runs.len() as f32;
    n * (MONTH_ROW + 7.0 * layout.step - CAL_GAP) + (n - 1.0).max(0.0) * RUN_GAP
}

fn level(count: usize, steps: &[usize; 3]) -> usize {
    match count {
        0 => 0,
        c if c <= steps[0] => 1,
        c if c <= steps[1] => 2,
        c if c <= steps[2] => 3,
        _ => 4,
    }
}

// --- Hour chart (`StatsHourChart`) ---

const PLOT_TOP: f32 = 8.0;
const AXIS_LABEL: f32 = 20.0;
const DAY_PARTS: f32 = 34.0;
const HOUR_CHART_HEIGHT: f32 = 230.0;

fn scale(max: usize) -> (f64, f64) {
    if max == 0 {
        return (1.0, 1.0);
    }
    let rough = max as f64 / 2.0;
    let magnitude = 10f64.powf(rough.log10().floor());
    let n = rough / magnitude;
    let step = ((if n <= 1.0 { 1.0 } else if n <= 2.0 { 2.0 } else if n <= 5.0 { 5.0 } else { 10.0 }) * magnitude).max(1.0);
    (step, (max as f64 / step).ceil() * step)
}

// --- The window ---

#[derive(Clone, PartialEq)]
enum Hover {
    Day(NaiveDate),
    Hour(usize),
}

pub struct StatsView {
    db_path: PathBuf,
    /// Shared, so a render (one per hover change) copies a pointer instead of every day of the history.
    stats: Option<Rc<HistoryStats>>,
    error: Option<String>,
    loading: bool,
    span: i32,
    span_open: bool,
    filter: StatsFilter,
    hover: Option<(Hover, Point<Pixels>, String)>,
    /// Where the charts were painted, for finding what the pointer is over.
    calendar_bounds: Rc<Cell<Bounds<Pixels>>>,
    hour_plot: Rc<Cell<(Bounds<Pixels>, f32)>>,
    /// The Share button's action; without one the button is hidden.
    share: Option<ShareImage>,
    /// A picture is being drawn.
    sharing: bool,
    focus: gpui::FocusHandle,
}

#[derive(Default)]
struct OpenStats(Option<WindowHandle<StatsView>>);
impl Global for OpenStats {}

/// Opens the Stats window, or activates it when it is open (`HistoryIntegration.ShowStatsWindow`). `share` is what the
/// Share button does with the picture of the page; without it the button is hidden.
pub fn open_stats_window(db_path: PathBuf, share: Option<ShareImage>, cx: &mut App) {
    cx.default_global::<OpenStats>();
    if let Some(handle) = cx.global::<OpenStats>().0
        && handle.update(cx, |_, w, _| w.activate_window()).is_ok()
    {
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("statistics", cx) else { return };
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(1060.0), px(900.0)), cx);
    let title = SharedString::from(tr(s::StatsWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(720.0), px(480.0))),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<OpenStats>().0 = window.window_handle().downcast::<StatsView>();
        cx.new(|cx| {
            let mut view = StatsView { db_path, stats: None, error: None, loading: false, span: PAST_YEAR, span_open: false, filter: StatsFilter::All, hover: None, calendar_bounds: Rc::default(), hour_plot: Rc::default(), share, sharing: false, focus: sharex_ui::focus::initial_focus(window, cx) };
            view.refresh(cx);
            view
        })
    });
    opening.detached(opened, "statistics window", cx);
}

impl StatsView {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let path = self.db_path.clone();
        let now = Local::now().naive_local();
        let first_day = locale::first_day_of_week();
        let task = sharex_ui::large_stack::spawn_fallible("history-stats-load", move || {
            let items = History::open(&path)?.load()?;
            anyhow::Ok(HistoryStats::calculate(&items, now, first_day))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(stats) => {
                        this.stats = Some(Rc::new(stats));
                        this.error = None;
                    }
                    Err(e) => {
                        log::error!("loading the statistics failed: {e:#}");
                        this.error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn spans(stats: &HistoryStats) -> Vec<(i32, String)> {
        let mut spans = vec![(PAST_YEAR, tr(s::StatsWindow_PastYear).to_string())];
        let first_year = stats.first_day.map(|d| d.year()).unwrap_or(stats.today.year());
        if first_year < stats.today.year() {
            spans.push((ALL_YEARS, tr(s::StatsWindow_AllYears).to_string()));
            for y in (first_year..=stats.today.year()).rev() {
                spans.push((y, y.to_string()));
            }
        }
        spans
    }
}

fn card(p: &Palette) -> gpui::Div {
    div().bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(6.0)).p(px(12.0))
}

fn section_title(text: &str, p: &Palette) -> gpui::Div {
    div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(SharedString::from(text.to_string()))
}

fn hint(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div().text_size(px(12.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(text.into())
}

fn stat_value(text: impl Into<SharedString>, size: f32, p: &Palette) -> gpui::Div {
    div().text_size(px(size)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(text.into())
}

fn swatch(color: Rgba8) -> gpui::Div {
    div().size(px(10.0)).flex_none().rounded(px(2.0)).bg(hsla(color))
}

/// A `StatsRow`: label, meter and share.
fn stats_row(id: SharedString, label: String, label_width: f32, fraction: f32, value: String, tooltip: String, peak: bool, colors: &StatsColors, p: &Palette) -> impl IntoElement {
    let hover = hsla(p.control_background_hover);
    let fill_color = if peak { colors.peak(StatsKind::Image) } else { colors.series(StatsKind::Image) };
    let tooltip = SharedString::from(tooltip);
    div()
        .id(id)
        .h(px(26.0))
        .px(px(4.0))
        .rounded(px(4.0))
        .hover(move |s| s.bg(hover))
        .flex()
        .items_center()
        .gap(px(10.0))
        .tip(tooltip)
        .child(
            div()
                .w(px(label_width))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_weight(if peak { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(hsla(p.text))
                .child(label),
        )
        .child(
            div().flex_1().h(px(10.0)).rounded(px(3.0)).bg(hsla(colors.ramp[0])).child(
                div().h_full().min_w(px(5.0)).w(relative(fraction.clamp(0.0, 1.0))).rounded(px(3.0)).bg(hsla(fill_color)).when(fraction <= 0.0, |d| d.invisible()),
            ),
        )
        .child(div().min_w(px(44.0)).text_right().text_size(px(12.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(value))
}

fn paint_text(text: &str, origin: Point<Pixels>, size: f32, color: Hsla, weight: FontWeight, family: &'static str, window: &mut Window, cx: &mut App) -> f32 {
    let font = gpui::Font { weight, ..sharex_ui::fonts::font(family) };
    let text = SharedString::from(text.to_string());
    let run = gpui::TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text, px(size), &[run], None);
    let width = f32::from(line.width);
    let _ = line.paint(origin, px(size * 1.33), TextAlign::Left, None, window, cx);
    width
}

fn measure_text(text: &str, size: f32, family: &'static str, window: &mut Window) -> f32 {
    let text = SharedString::from(text.to_string());
    let run = gpui::TextRun { len: text.len(), font: sharex_ui::fonts::font(family), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().shape_line(text, px(size), &[run], None).width)
}

fn rounded(bounds: Bounds<Pixels>, radius: f32, color: Hsla) -> gpui::PaintQuad {
    gpui::quad(bounds, Corners::all(px(radius)), color, gpui::Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid)
}

impl StatsView {
    fn title_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let subtitle = self.stats.as_deref().map(counting_since).unwrap_or_default();
        let action = |id: &'static str, icon_key: &'static str, label: &'static str, disabled: bool| {
            sharex_ui::a11y::name(button_frame(id, &p, false, disabled), label)
                .h(px(40.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, !disabled, &p).rest))
                .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(icon_key, size, false, !disabled, &p), sharex_ui::rounded_text::rounded_text(label)))
        };
        let share_disabled = !self.can_share();
        div()
            .mb(px(14.0))
            .flex()
            .items_center()
            .gap(px(9.0))
            .child(icon(i::BAR_CHART, 22.0, p.accent_icon))
            .child(div().text_size(px(24.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.accent_text)).child(tr(s::StatsWindow_Stats)))
            .child(div().flex_1().ml(px(6.0)).mt(px(4.0)).child(hint(subtitle, &p)))
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(action("stats-refresh", i::REFRESH, tr(s::StatsWindow_Refresh), self.loading).when(!self.loading, |d| d.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))))
                    .when(self.share.is_some(), |d| {
                        let tip = SharedString::from(tr(s::StatsWindow_ShareToolTip));
                        d.child(
                            action("stats-share", i::SHARE, tr(s::StatsWindow_Share), share_disabled)
                                .button_tip_if_enabled(!share_disabled, tip)
                                .when(!share_disabled, |d| d.on_click(cx.listener(|this, _, window, cx| this.share_page(window, cx)))),
                        )
                    }),
            )
    }

    /// Whether the page shows stats to take a picture of (`ShareButton.IsEnabled`).
    fn can_share(&self) -> bool {
        !self.sharing && self.error.is_none() && self.stats.as_ref().is_some_and(|st| st.total.total() > 0 && st.first_day.is_some())
    }

    /// `OnShareClick`: draws the whole page, without the buttons in the title, and hands the picture to the Share
    /// action. Drawing takes a moment (the fonts load on first use), so it runs in the background.
    fn share_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(share), Some(stats)) = (self.share.clone(), self.stats.as_deref().cloned()) else { return };
        if !self.can_share() {
            return;
        }
        let theme = Theme::get(cx);
        let actions = vec![tr(s::StatsWindow_Refresh).to_string(), tr(s::StatsWindow_Share).to_string()];
        let request = snapshot::Snapshot {
            stats,
            span: self.span,
            filter: self.filter,
            width: f32::from(window.viewport_size().width),
            scale: window.scale_factor(),
            palette: theme.palette.clone(),
            font_family: theme.font_family,
            line_height: theme.line_height,
            icon_pack: theme.icon_pack,
            actions,
        };
        self.sharing = true;
        cx.notify();
        let task = sharex_ui::large_stack::spawn_opt("history-stats-share", move || snapshot::render(&request));
        cx.spawn(async move |this, cx| {
            let image = task.await;
            let _ = this.update(cx, |this, cx| {
                this.sharing = false;
                cx.notify();
            });
            // Shared even when the window was closed meanwhile: the click was accepted.
            match image {
                Some(image) => {
                    cx.update(|cx| share(image, cx));
                }
                None => log::error!("drawing the Stats page for sharing failed"),
            }
        })
        .detach();
    }

    fn total_card(&self, stats: &HistoryStats, colors: &StatsColors, p: &Palette) -> impl IntoElement {
        let total = stats.total;
        let mut bar = div().h(px(10.0)).flex().gap(px(2.0));
        for kind in KINDS {
            let count = total.count(kind);
            if count == 0 {
                continue;
            }
            let tip = SharedString::from(format!("{}: {} ({})", series_name(kind), number(count), share(count, total.total())));
            let (normal, peak) = (hsla(colors.series(kind)), hsla(colors.peak(kind)));
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("split-{}", kind_index(kind))))
                    .h_full()
                    .min_w(px(4.0))
                    .flex_basis(relative(count as f32 / total.total() as f32))
                    .flex_grow(1.0)
                    .rounded(px(3.0))
                    .bg(normal)
                    .hover(move |s| s.bg(peak))
                    .tip(tip),
            );
        }
        let legend = KINDS.iter().map(|&kind| {
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(swatch(colors.series(kind)))
                .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text)).child(series_name(kind)))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(number(total.count(kind))))
                .child(hint(share(total.count(kind), total.total()), p))
        });
        card(p).child(
            div()
                .flex()
                .gap(px(32.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(section_title(tr(s::StatsWindow_Total), p).mb(px(3.0)))
                        .child(stat_value(number(total.total()), 32.0, p))
                        .child(hint(rate(total.total(), stats.days_counted()), p)),
                )
                .child(div().flex_1().flex().flex_col().justify_center().gap(px(12.0)).child(bar).child(div().flex().flex_wrap().gap_x(px(22.0)).gap_y(px(4.0)).children(legend))),
        )
    }

    fn highlights(&self, stats: &HistoryStats, p: &Palette) -> impl IntoElement {
        // `SetNote`: the note's text is also its tooltip, none when it's empty.
        let note_text = |id: &'static str, text: SharedString| {
            let tip = (!text.is_empty()).then(|| text.clone());
            hint(text, p).id(id).when_some(tip, |d, t| d.tip(t))
        };
        let highlight = |id: &'static str, title: &str, value: String, note: AnyNote| {
            card(p).flex_1().min_w_0().child(section_title(title, p).mb(px(3.0))).child(stat_value(value, 26.0, p)).child(match note {
                AnyNote::Text(t) => note_text(id, t.into()).into_any_element(),
                AnyNote::Change(change, up, note) => div()
                    .flex()
                    .gap(px(5.0))
                    .child(hint(change, p).font_weight(FontWeight::SEMIBOLD).text_color(hsla(if up { p.status_success } else { p.status_error })))
                    // The `*` column.
                    .child(note_text(id, note.into()).flex_1().min_w_0())
                    .into_any_element(),
            })
        };
        let ids = ["stats-today-note", "stats-week-note", "stats-streak-note", "stats-busiest-note"];
        div().flex().gap(px(8.0)).children(highlight_texts(stats).into_iter().zip(ids).map(|((title, value, note), id)| highlight(id, title, value, note)))
    }

    fn calendar_card(&self, stats: &Rc<HistoryStats>, colors: &StatsColors, width: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let family = Theme::get(cx).font_family;
        let spans = Self::spans(stats);
        let span = shown_span(&spans, self.span);
        let note = active_days(stats, span);
        let layout = calendar_layout(stats, span, width);
        let height = layout.as_ref().map(calendar_height).unwrap_or(0.0);
        let hover = self.hover.as_ref().and_then(|(h, _, _)| match h {
            Hover::Day(d) => Some(*d),
            _ => None,
        });
        let st = stats.clone();
        let c = colors.clone();
        let pal = p.clone();
        let cal_bounds = self.calendar_bounds.clone();
        let chart = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                cal_bounds.set(bounds);
                let Some(layout) = calendar_layout(&st, span, f32::from(bounds.size.width)) else { return };
                let muted = hsla(muted(&pal));
                let text = hsla(pal.text);
                let cell_size = layout.step - CAL_GAP;
                let o = bounds.origin;
                let mut top = 0.0;
                for run in &layout.runs {
                    let grid_top = top + MONTH_ROW;
                    if let Some(label) = &run.label {
                        paint_text(label, o + point(px(0.0), px(top)), 11.0, text, FontWeight::SEMIBOLD, family, window, cx);
                    }
                    for row in (0..7).step_by(2) {
                        let name = dates().day_name(weekday_from_sunday(st.first_day_of_week.num_days_from_sunday() as usize + row), true);
                        paint_text(&name, o + point(px(0.0), px(grid_top + row as f32 * layout.step + (cell_size - 13.3) / 2.0)), 10.0, muted, FontWeight::NORMAL, family, window, cx);
                    }
                    let mut last_month_x = f32::NEG_INFINITY;
                    let mut month = NaiveDate::from_ymd_opt(run.from.year(), run.from.month(), 1).unwrap_or(run.from);
                    while month <= run.to {
                        if month >= run.from {
                            let x = layout.left + ((month - run.week_start).num_days() / 7) as f32 * layout.step;
                            if x - last_month_x >= 3.0 * layout.step {
                                paint_text(&dates().month_name(month.month(), true), o + point(px(x), px(top)), 10.0, muted, FontWeight::NORMAL, family, window, cx);
                                last_month_x = x;
                            }
                        }
                        month = next_month(month);
                    }
                    let mut day = run.from;
                    while day <= run.to {
                        let index = (day - run.week_start).num_days();
                        let cell = Bounds::new(o + point(px(layout.left + (index / 7) as f32 * layout.step), px(grid_top + (index % 7) as f32 * layout.step)), size(px(cell_size), px(cell_size)));
                        if st.first_day.is_some_and(|f| day < f) {
                            window.paint_quad(gpui::quad(cell, Corners::all(px(3.0)), gpui::transparent_black(), gpui::Edges::all(px(1.0)), hsla(c.ramp[0]), gpui::BorderStyle::Solid));
                        } else {
                            window.paint_quad(rounded(cell, 3.0, hsla(c.ramp[level(st.day(day).total(), &layout.steps)])));
                            if hover == Some(day) {
                                let outer = Bounds::new(cell.origin - point(px(1.0), px(1.0)), cell.size + size(px(2.0), px(2.0)));
                                window.paint_quad(gpui::quad(outer, Corners::all(px(4.0)), gpui::transparent_black(), gpui::Edges::all(px(1.5)), text, gpui::BorderStyle::Solid));
                            }
                        }
                        day += Duration::days(1);
                    }
                    top = grid_top + 7.0 * layout.step - CAL_GAP + RUN_GAP;
                }
            },
        )
        .w_full()
        .h(px(height));
        let stats_for_hit = stats.clone();
        let ramp = colors.ramp;
        let span_names: Vec<(i32, String)> = spans.clone();
        let current_name = spans.iter().find(|(v, _)| *v == span).map(|(_, n)| n.clone()).unwrap_or_default();
        card(&p).child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mb(px(10.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_1().flex().gap(px(10.0)).items_center().child(section_title(tr(s::StatsWindow_EveryDay), &p)).child(hint(note, &p)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(hint(tr(s::StatsWindow_Less), &p).text_size(px(11.0)))
                                .child(div().flex().gap(px(3.0)).children(ramp.map(swatch)))
                                .child(hint(tr(s::StatsWindow_More), &p).text_size(px(11.0))),
                        )
                        .when(span_names.len() > 1, |d| {
                            let index = span_names.iter().position(|(v, _)| *v == span).unwrap_or(0);
                            let names: Vec<SharedString> = span_names.iter().map(|(_, n)| SharedString::from(n.clone())).collect();
                            let values: Vec<i32> = span_names.iter().map(|(v, _)| *v).collect();
                            let select = Rc::new(by_value(cx, move |this: &mut Self, i: usize, _, cx| {
                                this.span = values.get(i).copied().unwrap_or(PAST_YEAR);
                                this.span_open = false;
                                cx.notify();
                            }));
                            let set_open = by_value(cx, |this: &mut Self, open: bool, _, cx| {
                                this.span_open = open;
                                cx.notify();
                            });
                            let nav = combo::state("span-combo", window, cx);
                            let keys = ComboKeys::new(self.span_open, names.clone(), Some(index), set_open, {
                                let select = select.clone();
                                move |i, w, cx| select(i, w, cx)
                            });
                            // Named after the card's title it sits beside.
                            let trigger = sharex_ui::a11y::name(sharex_ui::form::combo_box("span-combo", current_name.clone(), 140.0, true, self.span_open, &p), tr(s::StatsWindow_EveryDay)).on_click(cx.listener(|this, _, _, cx| {
                                this.span_open = !this.span_open;
                                cx.notify();
                            }));
                            let trigger = combo::keyboard(trigger, &nav, keys, &p, window, cx);
                            let list_keys = nav.read(cx).list();
                            d.child(div().relative().child(trigger).when(self.span_open, |d| {
                                let list = sharex_ui::form::combo_list("span-list", names, index, 140.0, list_keys, &p, move |i, w, cx| select(i, w, cx));
                                sharex_ui::combo::with_drop_down(d, list, 2)
                            }))
                        }),
                )
                .child(
                    div()
                        .id("calendar")
                        .child(chart)
                        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| this.calendar_hover(&stats_for_hit, span, e.position, cx)))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            if !*hovered {
                                this.set_hover(None, cx);
                            }
                        })),
                ),
        )
    }

    /// Finds the day under the pointer (`StatsCalendar.HitTest`).
    fn calendar_hover(&mut self, stats: &HistoryStats, span: i32, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let bounds = self.calendar_bounds.get();
        let (x, y) = (f32::from(pos.x - bounds.origin.x), f32::from(pos.y - bounds.origin.y));
        let hit = calendar_layout(stats, span, f32::from(bounds.size.width)).and_then(|layout| {
            if x < layout.left {
                return None;
            }
            let mut top = 0.0;
            for run in &layout.runs {
                let grid_top = top + MONTH_ROW;
                let grid_bottom = grid_top + 7.0 * layout.step - CAL_GAP;
                if y >= grid_top && y < grid_bottom {
                    let column = ((x - layout.left) / layout.step) as i64;
                    let row = (((y - grid_top) / layout.step) as i64).min(6);
                    let day = run.week_start + Duration::days(column * 7 + row);
                    return (day >= run.from && day <= run.to).then_some(day);
                }
                top = grid_bottom + RUN_GAP;
            }
            None
        });
        let hover = hit.map(|day| {
            let title = long_date_with_day(day);
            let tip = if stats.first_day.is_some_and(|f| day < f) {
                format!("{title}\n{}", tr(s::StatsWindow_BeforeHistory))
            } else {
                tally_tooltip(&title, &stats.day(day))
            };
            (Hover::Day(day), pos, tip)
        });
        self.set_hover(hover, cx);
    }

    fn hour_hover(&mut self, stats: &HistoryStats, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (bounds, left) = self.hour_plot.get();
        let (x, y) = (f32::from(pos.x - bounds.origin.x), f32::from(pos.y - bounds.origin.y));
        let right = f32::from(bounds.size.width);
        let bottom = f32::from(bounds.size.height) - AXIS_LABEL - DAY_PARTS;
        let hover = (x >= left && x < right && y <= bottom + AXIS_LABEL).then(|| {
            let h = (((x - left) / ((right - left) / 24.0)) as usize).min(23);
            (Hover::Hour(h), pos, tally_tooltip(&hour_span(h), &stats.hours[h]))
        });
        self.set_hover(hover, cx);
    }

    fn set_hover(&mut self, hover: Option<(Hover, Point<Pixels>, String)>, cx: &mut Context<Self>) {
        let same = match (&self.hover, &hover) {
            (Some((a, _, _)), Some((b, _, _))) => a == b,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.hover = hover;
            cx.notify();
        }
    }

    fn hour_card(&self, stats: &Rc<HistoryStats>, colors: &StatsColors, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let family = Theme::get(cx).font_family;
        let filter = self.filter;
        let peak = stats.peak_hour(filter);
        let note = peak.map(busiest_time).unwrap_or_default();
        let filter_button = |id: &'static str, label: &'static str, f: StatsFilter, cx: &mut Context<Self>| {
            let active = filter == f;
            sharex_ui::a11y::name(button_frame(id, &p, active, false), label)
                .h(px(32.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(if active { p.accent_foreground } else { p.text }))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = f;
                    cx.notify();
                }))
        };
        let hover = self.hover.as_ref().and_then(|(h, _, _)| match h {
            Hover::Hour(h) => Some(*h),
            _ => None,
        });
        let hit_stats = stats.clone();
        let st = stats.clone();
        let c = colors.clone();
        let pal = p.clone();
        let plot = self.hour_plot.clone();
        let chart = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let kind = if filter == StatsFilter::Recordings { StatsKind::Recording } else { StatsKind::Image };
                let muted = hsla(muted(&pal));
                let text = hsla(pal.text);
                let values: Vec<usize> = st.hours.iter().map(|t| t.get(filter)).collect();
                let (step, top) = scale(values.iter().copied().max().unwrap_or(0));
                let label_width = measure_text(&compact(top), 10.0, family, window);
                let o = bounds.origin;
                let (left, right) = (label_width + 12.0, f32::from(bounds.size.width));
                plot.set((bounds, left));
                let bottom = f32::from(bounds.size.height) - AXIS_LABEL - DAY_PARTS;
                let slot = (right - left) / 24.0;
                let mut v = 0.0;
                while v <= top + step / 2.0 {
                    let y = bottom - (bottom - PLOT_TOP) * (v / top) as f32;
                    window.paint_quad(fill(Bounds::new(o + point(px(left), px(y.round())), size(px(right - left), px(1.0))), hsla(pal.separator)));
                    let label = compact(v);
                    let w = measure_text(&label, 10.0, family, window);
                    paint_text(&label, o + point(px(left - 8.0 - w), px(y - 6.65)), 10.0, muted, FontWeight::NORMAL, family, window, cx);
                    v += step;
                }
                for (h, &value) in values.iter().enumerate() {
                    let col_x = left + h as f32 * slot;
                    if hover == Some(h) {
                        window.paint_quad(rounded(Bounds::new(o + point(px(col_x), px(PLOT_TOP)), size(px(slot), px(bottom - PLOT_TOP))), 3.0, hsla(pal.control_background_hover)));
                    }
                    if value > 0 {
                        let gap = (slot * 0.22).max(2.0);
                        let height = ((bottom - PLOT_TOP) * (value as f64 / top) as f32).max(2.0);
                        let bar = Bounds::new(o + point(px(col_x + gap / 2.0), px(bottom - height)), size(px(slot - gap), px(height)));
                        let color = if Some(h) == peak { c.peak(kind) } else { c.series(kind) };
                        let r = px(4.0_f32.min((slot - gap) / 2.0).min(height));
                        window.paint_quad(gpui::quad(bar, Corners { top_left: r, top_right: r, bottom_left: px(0.0), bottom_right: px(0.0) }, hsla(color), gpui::Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                    }
                    if h % 3 == 0 {
                        let label = hour(h);
                        let w = measure_text(&label, 10.0, family, window);
                        paint_text(&label, o + point(px(col_x + slot / 2.0 - w / 2.0), px(bottom + 4.0)), 10.0, muted, FontWeight::NORMAL, family, window, cx);
                    }
                }
                let parts = [tr(s::StatsWindow_Night), tr(s::StatsWindow_Morning), tr(s::StatsWindow_Afternoon), tr(s::StatsWindow_Evening)];
                let total: usize = values.iter().sum();
                let quarter = (right - left) / 4.0;
                let parts_top = bottom + AXIS_LABEL + 6.0;
                for (i, part) in parts.iter().enumerate() {
                    let x0 = left + i as f32 * quarter + 2.0;
                    let x1 = left + (i + 1) as f32 * quarter - 2.0;
                    window.paint_quad(fill(Bounds::new(o + point(px(x0), px(parts_top - 1.0)), size(px(x1 - x0), px(2.0))), hsla(pal.separator)));
                    let share_text = share(values[i * 6..i * 6 + 6].iter().sum(), total);
                    let nw = measure_text(part, 11.0, family, window);
                    let sw = measure_text(&share_text, 11.0, family, window);
                    let x = (x0 + x1 - nw - 4.0 - sw) / 2.0;
                    paint_text(part, o + point(px(x), px(parts_top + 6.0)), 11.0, muted, FontWeight::NORMAL, family, window, cx);
                    paint_text(&share_text, o + point(px(x + nw + 4.0), px(parts_top + 6.0)), 11.0, text, FontWeight::SEMIBOLD, family, window, cx);
                }
            },
        )
        .w_full()
        .h(px(HOUR_CHART_HEIGHT));
        card(&p).child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mb(px(10.0))
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .child(div().flex_1().flex().gap(px(10.0)).items_center().pt(px(2.0)).child(section_title(tr(s::StatsWindow_TimeOfDay), &p)).child(hint(note, &p)))
                        .child(
                            div()
                                .flex()
                                .gap(px(6.0))
                                .child(filter_button("filter-all", tr(s::StatsWindow_All), StatsFilter::All, cx))
                                .child(filter_button("filter-images", tr(s::StatsWindow_Images), StatsFilter::Images, cx))
                                .child(filter_button("filter-recordings", tr(s::StatsWindow_Recordings), StatsFilter::Recordings, cx)),
                        ),
                )
                .child(
                    div()
                        .id("hour-chart")
                        .child(chart)
                        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| this.hour_hover(&hit_stats, e.position, cx)))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            if !*hovered {
                                this.set_hover(None, cx);
                            }
                        })),
                ),
        )
    }

    fn weekdays_card(&self, stats: &HistoryStats, colors: &StatsColors, p: &Palette) -> impl IntoElement {
        let total: usize = stats.weekdays.iter().map(|t| t.total()).sum();
        let (max, peak) = weekday_peak(stats);
        let first = stats.first_day_of_week.num_days_from_sunday() as usize;
        let rows = (0..7).map(|i| {
            let index = (first + i) % 7;
            let day = weekday_from_sunday(index);
            let tally = stats.weekdays[index];
            stats_row(
                SharedString::from(format!("weekday-{index}")),
                dates().day_name(day, true),
                44.0,
                if max > 0 { tally.total() as f32 / max as f32 } else { 0.0 },
                share(tally.total(), total),
                tally_tooltip(&dates().day_name(day, false), &tally),
                Some(index) == peak,
                colors,
                p,
            )
        });
        let note = peak.map(busiest_on).unwrap_or_default();
        card(p)
            .flex_1()
            .min_w_0()
            .child(div().mb(px(10.0)).flex().items_center().gap(px(10.0)).child(section_title(tr(s::StatsWindow_DayOfWeek), p)).child(hint(note, p)))
            .children(rows)
    }

    fn entries_card(&self, id: &'static str, title: &str, entries: &[StatsEntry], colors: &StatsColors, p: &Palette) -> impl IntoElement {
        let total: usize = entries.iter().map(|e| e.count).sum();
        let max = entries.iter().map(|e| e.count).max().unwrap_or(0);
        let rows = entries.iter().enumerate().map(|(n, e)| {
            let name = entry_name(e).to_string();
            let share_text = share(e.count, total);
            let tip = format!("{name}: {} ({share_text})", number(e.count));
            stats_row(SharedString::from(format!("{id}-{n}")), name, 150.0, if max > 0 { e.count as f32 / max as f32 } else { 0.0 }, share_text, tip, false, colors, p)
        });
        card(p)
            .flex_1()
            .min_w_0()
            .child(div().mb(px(10.0)).child(section_title(title, p)))
            .children(rows)
            .when(entries.is_empty(), |d| d.child(hint(tr(s::StatsWindow_NoData), p)))
    }
}

impl Render for StatsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let colors = StatsColors::new(p.is_dark(), p.accent_border);
        // The charts span the page (padding 24) inside a card (border 1, padding 12).
        let chart_width = f32::from(window.viewport_size().width) - 48.0 - 26.0;
        let mut page = div().p(px(24.0)).flex().flex_col().child(self.title_row(cx));
        match (&self.stats, &self.error) {
            (_, Some(error)) => page = page.child(card(&p).p(px(24.0)).flex().justify_center().child(hint(error.clone(), &p))),
            (Some(stats), _) if stats.total.total() > 0 && stats.first_day.is_some() => {
                let stats = stats.clone();
                page = page.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(self.total_card(&stats, &colors, &p))
                        .child(self.highlights(&stats, &p))
                        .child(self.calendar_card(&stats, &colors, chart_width, window, cx))
                        .child(self.hour_card(&stats, &colors, cx))
                        .child(div().flex().gap(px(8.0)).child(self.weekdays_card(&stats, &colors, &p)).child(self.entries_card("apps", tr(s::StatsWindow_TopApps), &stats.apps, &colors, &p)))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(self.entries_card("destinations", tr(s::StatsWindow_Destinations), &stats.destinations, &colors, &p))
                                .child(self.entries_card("file-types", tr(s::StatsWindow_FileTypes), &stats.file_types, &colors, &p)),
                        ),
                );
            }
            (stats, _) => {
                let text = if stats.is_some() { tr(s::StatsWindow_NoHistory) } else { tr(s::HistoryWindow_CalculatingStatistics) };
                page = page.child(card(&p).p(px(24.0)).flex().justify_center().child(hint(text, &p)));
            }
        }
        // `StatsChartControl.UpdateHover` opens a `ToolTip` on the chart at once, where the pointer is: Fluent's look, its
        // text SemiBold (the chart isn't a `Button`), 20px below the pointer (measured on the C# app: the 03:00 bar's
        // tooltip at the pointer's x and 20 below it).
        let tip_style = sharex_ui::tooltip::TooltipStyle::theme(sharex_ui::Theme::get(cx)).with_weight(FontWeight::SEMIBOLD);
        let tooltip = self.hover.as_ref().map(|(_, pos, text)| (*pos, sharex_ui::tooltip::Tooltip::content_styled(SharedString::from(text.clone()), tip_style.clone(), window, cx)));
        let scroll = sharex_ui::focus::keyed_scroll("stats-window", window, cx);
        sharex_ui::focus::scroll_viewer(div(), &scroll)
            .id("stats-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            // `OnWindowKeyDown`: Escape closes the open list, then the window. A scroll bar's open menu takes it itself.
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                use sharex_ui::escape::{self, Escape};
                match escape::route(&e.keystroke.key, escape::blocked(window, cx), this.span_open, false) {
                    Escape::ClosePopup => {
                        this.span_open = false;
                        cx.notify();
                    }
                    Escape::CloseWindow => escape::close_window(window, cx, |_, _| true),
                    Escape::Ignore | Escape::CloseModal => return,
                }
                cx.stop_propagation();
            }))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            // Before the body: deferred layers of the same priority stack in the order they are laid out, so the open
            // list or menu in the body stays above the layer that closes it.
            .when(self.span_open, |d| {
                let e = cx.entity().downgrade();
                d.child(sharex_ui::dismiss::window_layer("stats-span-dismiss", sharex_ui::dismiss::Kind::Popup, 2, window.viewport_size(), move |_, cx| {
                    let _ = e.update(cx, |v, cx| {
                        v.span_open = false;
                        cx.notify();
                    });
                }))
            })
            .child(page)
            .vertical_scroll_bar(&scroll, cx)
            .when_some(tooltip, |d, (pos, view)| {
                d.child(sharex_ui::dismiss::popup(gpui::anchored().position(pos + point(px(0.0), px(sharex_ui::tooltip::POINTER_OFFSET))).child(view)).with_priority(4))
            })
    }
}
