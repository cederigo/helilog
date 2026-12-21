//! GitHub-style calendar-year flight activity heatmap for the Dashboard.
//!
//! Renders a single GPU `canvas_with` grid (Monday–Sunday rows × 52–54 week columns)
//! using HeliLog's Brand Neon intensity ramp, capped calendar-year selector pills,
//! floating hover tooltips, and click-to-select day navigation.

use std::sync::Arc;

use chrono::{Datelike, Local, NaiveDate, TimeDelta};
use rune::{
    Color, Cursor, Drag, El, Phase, PointerEvent, Shape, TextStyle, Tx, canvas_with, col, el, row,
    spacer, text,
};

use crate::db::stats::{ActivityDay, ActivitySummary};
use crate::format;
use crate::state::{DashboardActivityState, MAX_VISIBLE_ACTIVITY_YEARS, State};
use crate::ui::card;
use crate::ui::theme::{self, BODY_MEDIUM, CAPTION, Palette, SECTION};

const CELL_SIZE: f32 = 13.5;
const CELL_GAP: f32 = 3.0;
const CELL_STEP: f32 = CELL_SIZE + CELL_GAP;
const CELL_RADIUS: f32 = 2.0;
/// Padding around the cells so hover/selection outline rings never clip on edge weeks.
const GRID_PAD: f32 = 2.0;
const DOW_COL_W: f32 = 28.0;
const DOW_GAP: f32 = 8.0;
const TOOLTIP_WIDTH: f32 = 248.0;
const TOOLTIP_MAX_MODELS: usize = 3;

const AXIS_LABEL: TextStyle = TextStyle::new(11.0, 400.0);
const PILL_TEXT: TextStyle = TextStyle::new(12.0, 500.0).features("'tnum' 1");
const CAPTION_NUM: TextStyle = CAPTION.features("'tnum' 1");
const SUMMARY_NUM: TextStyle = BODY_MEDIUM.features("'tnum' 1");
const TOOLTIP_TITLE: TextStyle = TextStyle::new(12.0, 600.0);

/// 5-level Brand Neon color scale (`0` = empty, `1..=4` = quartile intensity).
const HEATMAP_LEVEL_RGB: [[u8; 3]; 5] = [
    [0x20, 0x22, 0x26],
    [0x32, 0x44, 0x08],
    [0x5a, 0x7c, 0x07],
    [0x8f, 0xbe, 0x04],
    [0xc4, 0xfa, 0x00],
];

fn heatmap_color(level: usize) -> Color {
    let [r, g, b] = HEATMAP_LEVEL_RGB[level.min(HEATMAP_LEVEL_RGB.len() - 1)];
    Color::srgb_u8(r, g, b)
}

fn pill_active_bg() -> Color {
    Color::srgb_u8(0x23, 0x26, 0x2b)
}

fn pill_active_border() -> Color {
    Color::srgb_u8(0x49, 0x52, 0x60)
}

/// One cell in the Monday-aligned calendar-year heatmap grid.
#[derive(Clone, Copy, Debug)]
struct GridCell {
    /// `None` for out-of-year padding cells before Jan 1 or after Dec 31.
    date: Option<NaiveDate>,
    /// 0..=4 intensity level (0 for empty or out-of-year).
    level: u8,
}

/// Positioned month header above its starting week column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MonthLabel {
    week_idx: usize,
    label: &'static str,
}

/// Precomputed layout and totals for one calendar year.
struct YearGrid {
    year: i32,
    week_count: usize,
    /// Column-major: `cells[week * 7 + row]` where `row` 0 = Mon .. 6 = Sun.
    cells: Vec<GridCell>,
    months: Vec<MonthLabel>,
    total_flights: i64,
    total_duration: i64,
    active_days: usize,
}

impl YearGrid {
    fn width(&self) -> f32 {
        let count = self.week_count.max(1) as f32;
        GRID_PAD * 2.0 + count * CELL_SIZE + (count - 1.0) * CELL_GAP
    }

    fn height(&self) -> f32 {
        GRID_PAD * 2.0 + 7.0 * CELL_SIZE + 6.0 * CELL_GAP
    }

    fn cell_at(&self, week: usize, row: usize) -> Option<GridCell> {
        if week < self.week_count && row < 7 {
            self.cells.get(week * 7 + row).copied()
        } else {
            None
        }
    }

    /// Map a local pointer position `(x, y)` inside the canvas to its calendar date.
    fn date_at_point(&self, x: f32, y: f32) -> Option<NaiveDate> {
        let lx = x - GRID_PAD;
        let ly = y - GRID_PAD;
        if lx < 0.0 || ly < 0.0 {
            return None;
        }
        let week = (lx / CELL_STEP).floor() as usize;
        let row = (ly / CELL_STEP).floor() as usize;
        if week >= self.week_count || row >= 7 {
            return None;
        }
        // Ignore clicks/hovers landing strictly in the gap between cells unless very close.
        let within_x = lx - week as f32 * CELL_STEP;
        let within_y = ly - row as f32 * CELL_STEP;
        if within_x > CELL_SIZE + 1.0 || within_y > CELL_SIZE + 1.0 {
            return None;
        }
        self.cell_at(week, row).and_then(|c| c.date)
    }

    /// Top-left `(x, y)` of `target` inside the canvas, if present in this year.
    fn cell_origin(&self, target: NaiveDate) -> Option<(f32, f32)> {
        if target.year() != self.year {
            return None;
        }
        for week in 0..self.week_count {
            for row in 0..7 {
                if self.cells[week * 7 + row].date == Some(target) {
                    return Some((
                        GRID_PAD + week as f32 * CELL_STEP,
                        GRID_PAD + row as f32 * CELL_STEP,
                    ));
                }
            }
        }
        None
    }
}

/// Full Dashboard "Flight Activity" card.
pub fn activity_heatmap_card(
    p: &Palette,
    activity: &ActivitySummary,
    ui: &DashboardActivityState,
) -> El {
    let year = ui
        .selected_year
        .or_else(|| activity.available_years.first().copied())
        .unwrap_or_else(|| Local::now().year());

    let grid = Arc::new(build_year_grid(year, activity));

    let count_caption = format!(
        "{} {} in {year}",
        grid.total_flights,
        if grid.total_flights == 1 { "flight" } else { "flights" }
    );

    let header = row()
        .key("activity-header")
        .w_full()
        .px(24.0)
        .pt(16.0)
        .pb(12.0)
        .center_y()
        .gap(12.0)
        .child(text("FLIGHT ACTIVITY").font(SECTION).color(p.muted_foreground))
        .child(
            text(count_caption)
                .key("activity-year-count")
                .font(SUMMARY_NUM)
                .color(p.foreground),
        )
        .child(spacer())
        .child(year_pills(p, &activity.available_years, year, ui.year_page_offset));

    let grid_w = grid.width();
    let grid_h = grid.height();

    // Month headers positioned directly above their starting week column.
    let mut month_strip = el().key("activity-months").w(grid_w).h(16.0);
    for m in &grid.months {
        let x = GRID_PAD + m.week_idx as f32 * CELL_STEP;
        month_strip = month_strip.child(
            text(m.label)
                .key(format!("month-{}-{}", year, m.week_idx))
                .font(AXIS_LABEL)
                .color(p.muted_foreground)
                .absolute(x, 0.0),
        );
    }
    let month_row = row()
        .w_full()
        .mb(4.0)
        .child(el().w(DOW_COL_W + DOW_GAP).h(16.0))
        .child(month_strip);

    // Day-of-week column: Mon (row 0), Wed (row 2), Fri (row 4), vertically centered on each row.
    let mut dow_col = el().key("activity-dow").w(DOW_COL_W).h(grid_h);
    for (row_idx, label) in [(0usize, "Mon"), (2usize, "Wed"), (4usize, "Fri")] {
        let y = GRID_PAD + row_idx as f32 * CELL_STEP;
        dow_col = dow_col.child(
            row()
                .key(format!("dow-{row_idx}"))
                .w(DOW_COL_W)
                .h(CELL_SIZE)
                .center_y()
                .justify_end()
                .child(text(label).font(AXIS_LABEL).color(p.muted_foreground))
                .absolute(0.0, y),
        );
    }

    let canvas_grid = Arc::clone(&grid);
    let hover_grid = Arc::clone(&grid);
    let click_grid = Arc::clone(&grid);
    let hover_date = ui.hover_date;
    let selected_date = ui.selected_date;
    let ring_color = p.foreground;
    let hover_ring_color = p.foreground.alpha(0.75);

    let grid_canvas = canvas_with(move |_size, _| {
        build_grid_shape(
            &canvas_grid,
            hover_date,
            selected_date,
            ring_color,
            hover_ring_color,
        )
    })
    .key("activity-canvas")
    .w(grid_w)
    .h(grid_h)
    .cursor(Cursor::Pointer)
    .on_layout(|s: &mut State, rect| {
        if rect[2] > 1.0 && (s.dashboard_activity.grid_width - rect[2]).abs() > 0.5 {
            s.dashboard_activity.grid_width = rect[2];
        }
    })
    .on_pointer_move_local(move |s: &mut State, ev: PointerEvent, _tx: &mut Tx| {
        s.dashboard_activity.hover_date = hover_grid.date_at_point(ev.x, ev.y);
    })
    .on_hover_change(|s: &mut State, inside: bool, _tx: &mut Tx| {
        if !inside {
            s.dashboard_activity.hover_date = None;
        }
    })
    .on_drag(move |s: &mut State, d: &mut Drag, _tx: &mut Tx| {
        if d.phase == Phase::Down {
            if let Some(date) = click_grid.date_at_point(d.x, d.y) {
                s.select_activity_day(date);
            }
        }
    });

    let mut canvas_wrap = el()
        .key("activity-canvas-wrap")
        .w(grid_w)
        .h(grid_h)
        .child(grid_canvas);

    // Floating hover tooltip positioned beside the hovered cell without overflowing right edge.
    if let Some(hovered) = ui.hover_date {
        if let Some((cx, cy)) = grid.cell_origin(hovered) {
            let max_w = ui.grid_width.max(grid_w);
            let tip_x = if cx + CELL_SIZE + 10.0 + TOOLTIP_WIDTH <= max_w {
                cx + CELL_SIZE + 10.0
            } else {
                (cx - 10.0 - TOOLTIP_WIDTH).max(0.0)
            };
            let day_data = activity.days.get(&hovered);
            let est_h = estimate_tooltip_height(day_data);
            let tip_y = (cy - 6.0).clamp(0.0, (grid_h - est_h).max(0.0));
            canvas_wrap = canvas_wrap
                .child(tooltip_box(p, hovered, day_data).absolute(tip_x, tip_y));
        }
    }

    let grid_row = row()
        .w_full()
        .gap(DOW_GAP)
        .child(dow_col)
        .child(canvas_wrap);

    let footer_summary = if grid.active_days > 0 {
        format!(
            "{} active {} · {} flown",
            grid.active_days,
            if grid.active_days == 1 { "day" } else { "days" },
            format::total_duration(grid.total_duration)
        )
    } else {
        format!("No flights logged in {year}")
    };

    let footer = row()
        .key("activity-footer")
        .w_full()
        .pt(10.0)
        .center_y()
        .child(
            text(footer_summary)
                .font(CAPTION_NUM)
                .color(p.muted_foreground),
        )
        .child(spacer())
        .child(legend(p));

    card::card(p, false)
        .key("flight-activity-card")
        .child(header)
        .child(
            col()
                .w_full()
                .px(24.0)
                .pb(16.0)
                .child(month_row)
                .child(grid_row)
                .child(el().w_full().h(1.0).mt(12.0).fill(p.border.alpha(0.6)))
                .child(footer),
        )
}

/// Capped year pill strip (max `MAX_VISIBLE_ACTIVITY_YEARS` visible, with `‹`/`›` paging when more exist).
fn year_pills(p: &Palette, available_years: &[i32], active_year: i32, offset: usize) -> El {
    let years_slice = visible_years_window(available_years, active_year, offset);
    let show_pager = available_years.len() > MAX_VISIBLE_ACTIVITY_YEARS;
    let max_offset = available_years
        .len()
        .saturating_sub(MAX_VISIBLE_ACTIVITY_YEARS);
    let clamped_offset = offset.min(max_offset);

    let mut strip = row().key("activity-year-pills").center_y().gap(4.0);

    if show_pager {
        strip = strip.child(pager_pill(p, "activity-years-newer", "‹", clamped_offset > 0, -1));
    }

    for &year in &years_slice {
        let is_active = year == active_year;
        let mut pill = row()
            .key(format!("activity-year-{year}"))
            .px(10.0)
            .py(4.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(if is_active { pill_active_bg() } else { p.background })
            .border(1.0, if is_active { pill_active_border() } else { p.border })
            .cursor(Cursor::Pointer)
            .child(
                text(year.to_string())
                    .font(PILL_TEXT)
                    .color(if is_active { p.foreground } else { p.muted_foreground }),
            );
        if !is_active {
            pill = pill
                .hover_fill(p.row_hover)
                .on_press(move |s: &mut State| s.select_activity_year(year));
        }
        strip = strip.child(pill);
    }

    if show_pager {
        strip = strip.child(pager_pill(
            p,
            "activity-years-older",
            "›",
            clamped_offset < max_offset,
            1,
        ));
    }

    strip
}

fn pager_pill(p: &Palette, key: &str, glyph: &str, enabled: bool, delta: isize) -> El {
    let fg = if enabled {
        p.muted_foreground
    } else {
        p.muted_foreground.alpha(0.35)
    };
    let mut pill = row()
        .key(key.to_owned())
        .px(8.0)
        .py(4.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.background)
        .border(1.0, p.border)
        .child(text(glyph.to_owned()).font(PILL_TEXT).color(fg));
    if enabled {
        pill = pill
            .hover_fill(p.row_hover)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.page_activity_years(delta));
    }
    pill
}

fn legend(p: &Palette) -> El {
    let mut row_el = row()
        .key("activity-legend")
        .center_y()
        .gap(4.0)
        .child(text("Less").font(CAPTION).color(p.muted_foreground));
    for idx in 0..HEATMAP_LEVEL_RGB.len() {
        row_el = row_el.child(
            el().key(format!("legend-lvl-{idx}"))
                .size(11.0, 11.0)
                .radius(CELL_RADIUS)
                .fill(heatmap_color(idx)),
        );
    }
    row_el.child(text("More").font(CAPTION).color(p.muted_foreground))
}

fn format_tooltip_models(models: &[(String, i64)]) -> String {
    let mut parts: Vec<String> = models
        .iter()
        .take(TOOLTIP_MAX_MODELS)
        .map(|(name, count)| format!("{name} ×{count}"))
        .collect();
    if models.len() > TOOLTIP_MAX_MODELS {
        parts.push(format!("+{} more", models.len() - TOOLTIP_MAX_MODELS));
    }
    parts.join(" · ")
}

fn estimate_tooltip_height(day: Option<&ActivityDay>) -> f32 {
    let Some(day) = day else {
        return 54.0;
    };
    if day.models.is_empty() {
        return 54.0;
    }
    let summary_len = format_tooltip_models(&day.models).chars().count();
    // ~34 chars fit on a 228pt CAPTION line; clamp to keep tooltip inside grid height.
    let lines = ((summary_len as f32) / 34.0).ceil().clamp(1.0, 3.0);
    54.0 + lines * 16.0
}

fn tooltip_box(p: &Palette, date: NaiveDate, day: Option<&ActivityDay>) -> El {
    let mut box_el = col()
        .key("activity-tooltip")
        .w(TOOLTIP_WIDTH)
        .px(10.0)
        .py(8.0)
        .gap(3.0)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .fill(p.background.alpha(0.95))
        .border(1.0, p.border)
        .child(
            text(format::naive_date_long(date))
                .font(TOOLTIP_TITLE)
                .color(p.foreground),
        );

    if let Some(day) = day {
        let flights_word = if day.flight_count == 1 { "flight" } else { "flights" };
        box_el = box_el.child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(format!("{} {flights_word}", day.flight_count))
                        .font(TOOLTIP_TITLE)
                        .color(p.neon),
                )
                .child(
                    text(format!("· {}", format::total_duration(day.total_duration)))
                        .font(CAPTION_NUM)
                        .color(p.foreground),
                ),
        );
        if !day.models.is_empty() {
            let models_summary = format_tooltip_models(&day.models);
            box_el = box_el.child(
                text(models_summary)
                    .font(CAPTION)
                    .color(p.muted_foreground)
                    .w_full()
                    .min_w(0.0)
                    .wrap(),
            );
        }
    } else {
        box_el = box_el.child(
            text("No flights")
                .font(CAPTION)
                .color(p.muted_foreground),
        );
    }

    box_el
}

// ---------------------------------------------------------------------------
// Pure grid geometry, bucketing, and vector shape builders
// ---------------------------------------------------------------------------

fn visible_years_window(available_years: &[i32], active_year: i32, offset: usize) -> Vec<i32> {
    if available_years.is_empty() {
        return vec![active_year];
    }
    if available_years.len() <= MAX_VISIBLE_ACTIVITY_YEARS {
        return available_years.to_vec();
    }
    let max_offset = available_years.len() - MAX_VISIBLE_ACTIVITY_YEARS;
    let start = offset.min(max_offset);
    available_years[start..start + MAX_VISIBLE_ACTIVITY_YEARS].to_vec()
}

fn intensity_level(count: i64, max_count: i64) -> u8 {
    if count <= 0 {
        return 0;
    }
    let ratio = count as f64 / max_count.max(1) as f64;
    if ratio <= 0.25 {
        1
    } else if ratio <= 0.50 {
        2
    } else if ratio <= 0.75 {
        3
    } else {
        4
    }
}

fn month_short(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

fn build_year_grid(year: i32, activity: &ActivitySummary) -> YearGrid {
    let jan1 = NaiveDate::from_ymd_opt(year, 1, 1).expect("Jan 1 exists");
    let dec31 = NaiveDate::from_ymd_opt(year, 12, 31).expect("Dec 31 exists");

    let mut total_flights: i64 = 0;
    let mut total_duration: i64 = 0;
    let mut active_days: usize = 0;
    let mut max_day_flights: i64 = 0;

    for (&date, day) in &activity.days {
        if date.year() == year {
            total_flights += day.flight_count;
            total_duration += day.total_duration;
            active_days += 1;
            max_day_flights = max_day_flights.max(day.flight_count);
        }
    }

    // Align grid start to Monday on or before Jan 1, end to Sunday on or after Dec 31.
    let start_offset = jan1.weekday().num_days_from_monday() as i64;
    let end_offset = (6 - dec31.weekday().num_days_from_monday()) as i64;
    let grid_start = jan1 - TimeDelta::days(start_offset);
    let grid_end = dec31 + TimeDelta::days(end_offset);

    let total_days = (grid_end - grid_start).num_days() + 1;
    let week_count = (total_days / 7) as usize;
    let mut cells = Vec::with_capacity(week_count * 7);
    let mut months: Vec<MonthLabel> = Vec::with_capacity(12);
    let mut last_month: u32 = 0;

    for week in 0..week_count {
        for row in 0..7 {
            let offset_days = (week * 7 + row) as i64;
            let date = grid_start + TimeDelta::days(offset_days);
            if date.year() == year {
                let count = activity
                    .days
                    .get(&date)
                    .map_or(0, |day| day.flight_count);
                let level = intensity_level(count, max_day_flights);

                let m = date.month();
                if m != last_month && (date.day() <= 7 || week == 0) {
                    let far_enough = months
                        .last()
                        .is_none_or(|prev| week.saturating_sub(prev.week_idx) >= 3);
                    if far_enough {
                        months.push(MonthLabel {
                            week_idx: week,
                            label: month_short(m),
                        });
                    }
                    last_month = m;
                }

                cells.push(GridCell { date: Some(date), level });
            } else {
                cells.push(GridCell { date: None, level: 0 });
            }
        }
    }

    YearGrid {
        year,
        week_count,
        cells,
        months,
        total_flights,
        total_duration,
        active_days,
    }
}

fn build_grid_shape(
    grid: &YearGrid,
    hover_date: Option<NaiveDate>,
    selected_date: Option<NaiveDate>,
    ring_color: Color,
    hover_ring_color: Color,
) -> Shape {
    let mut shape = Shape::new();
    let mut hovered_rect: Option<([f32; 4], Color)> = None;
    let mut selected_rect: Option<([f32; 4], Color)> = None;

    for week in 0..grid.week_count {
        let x = GRID_PAD + week as f32 * CELL_STEP;
        for row in 0..7 {
            let cell = grid.cells[week * 7 + row];
            let Some(date) = cell.date else {
                continue;
            };
            let y = GRID_PAD + row as f32 * CELL_STEP;
            let fill = heatmap_color(cell.level as usize);
            let rect = [x, y, CELL_SIZE, CELL_SIZE];
            shape = shape.rounded_rect(rect, CELL_RADIUS, fill);

            if selected_date == Some(date) {
                selected_rect = Some((rect, fill));
            } else if hover_date == Some(date) {
                hovered_rect = Some((rect, fill));
            }
        }
    }

    // Draw hover and selection outlines on top so neighboring cells never clip them.
    if let Some(([x, y, w, h], fill)) = hovered_rect {
        shape = shape
            .rounded_rect([x - 1.5, y - 1.5, w + 3.0, h + 3.0], CELL_RADIUS + 1.0, hover_ring_color)
            .rounded_rect([x, y, w, h], CELL_RADIUS, fill);
    }
    if let Some(([x, y, w, h], fill)) = selected_rect {
        shape = shape
            .rounded_rect([x - 1.75, y - 1.75, w + 3.5, h + 3.5], CELL_RADIUS + 1.0, ring_color)
            .rounded_rect([x, y, w, h], CELL_RADIUS, fill);
    }

    shape
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::db::stats::DailyStreaks;

    fn sample_activity() -> ActivitySummary {
        let mut days = BTreeMap::new();
        let d1 = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 6, 14).unwrap();
        let d3 = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        days.insert(
            d1,
            ActivityDay { date: d1, flight_count: 1, total_duration: 300, models: vec![] },
        );
        days.insert(
            d2,
            ActivityDay { date: d2, flight_count: 8, total_duration: 2400, models: vec![] },
        );
        days.insert(
            d3,
            ActivityDay { date: d3, flight_count: 4, total_duration: 1200, models: vec![] },
        );
        ActivitySummary {
            days,
            available_years: vec![2026, 2025, 2024, 2023, 2022, 2021, 2020],
            latest_active_date: Some(d3),
            streaks: DailyStreaks { current_days: 1, best_days: 1 },
        }
    }

    #[test]
    fn year_grid_covers_all_days_and_hit_tests_accurately() {
        let activity = sample_activity();
        let grid = build_year_grid(2026, &activity);

        assert_eq!(grid.total_flights, 13);
        assert_eq!(grid.total_duration, 3900);
        assert_eq!(grid.active_days, 3);
        assert_eq!(grid.months.first().map(|m| m.label), Some("Jan"));
        assert_eq!(grid.months.last().map(|m| m.label), Some("Dec"));

        let in_year_days = grid.cells.iter().filter(|c| c.date.is_some()).count();
        assert_eq!(in_year_days, 365);

        // Leap year 2024 has 366 days.
        let leap = build_year_grid(2024, &activity);
        assert_eq!(leap.cells.iter().filter(|c| c.date.is_some()).count(), 366);

        // Round-trip cell origin -> pointer hit test.
        let jun14 = NaiveDate::from_ymd_opt(2026, 6, 14).unwrap();
        let (x, y) = grid.cell_origin(jun14).expect("jun14 origin");
        assert_eq!(grid.date_at_point(x + 4.0, y + 4.0), Some(jun14));
        assert_eq!(grid.date_at_point(-10.0, -10.0), None);
    }

    #[test]
    fn intensity_levels_follow_quartiles() {
        assert_eq!(intensity_level(0, 8), 0);
        assert_eq!(intensity_level(1, 8), 1);
        assert_eq!(intensity_level(2, 8), 1);
        assert_eq!(intensity_level(3, 8), 2);
        assert_eq!(intensity_level(4, 8), 2);
        assert_eq!(intensity_level(5, 8), 3);
        assert_eq!(intensity_level(6, 8), 3);
        assert_eq!(intensity_level(7, 8), 4);
        assert_eq!(intensity_level(8, 8), 4);
    }

    #[test]
    fn visible_years_caps_and_clamps_offset() {
        let years = vec![2026, 2025, 2024, 2023, 2022, 2021, 2020];
        assert_eq!(
            visible_years_window(&years, 2026, 0),
            vec![2026, 2025, 2024, 2023, 2022]
        );
        assert_eq!(
            visible_years_window(&years, 2026, 2),
            vec![2024, 2023, 2022, 2021, 2020]
        );
        assert_eq!(
            visible_years_window(&years, 2026, 99),
            vec![2024, 2023, 2022, 2021, 2020]
        );
        assert_eq!(visible_years_window(&[], 2026, 0), vec![2026]);
    }

    #[test]
    fn tooltip_models_formats_and_summarizes_overflow() {
        let one = vec![("Logo 700".to_owned(), 2)];
        assert_eq!(format_tooltip_models(&one), "Logo 700 ×2");

        let three = vec![
            ("Logo 700".to_owned(), 2),
            ("Logo 550SX".to_owned(), 1),
            ("Oxy 3".to_owned(), 1),
        ];
        assert_eq!(
            format_tooltip_models(&three),
            "Logo 700 ×2 · Logo 550SX ×1 · Oxy 3 ×1"
        );

        let five = vec![
            ("Logo 700".to_owned(), 3),
            ("Logo 550SX".to_owned(), 2),
            ("Oxy 3".to_owned(), 2),
            ("Goblin Raw".to_owned(), 1),
            ("Goosky S2".to_owned(), 1),
        ];
        assert_eq!(
            format_tooltip_models(&five),
            "Logo 700 ×3 · Logo 550SX ×2 · Oxy 3 ×2 · +2 more"
        );
    }
}
