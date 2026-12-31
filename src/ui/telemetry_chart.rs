//! Interactive multi-series flight telemetry chart:
//! - 6 independently auto-scaled series with matching brand colors
//! - Clickable legend to toggle any series on/off
//! - LTTB downsampling for smooth rendering on dense logs
//! - Hover vertical crosshair + axis tooltip card with exact sample values
//! - Pinch / Ctrl+wheel zoom, horizontal drag pan, and bottom range slider

use std::sync::Arc;

use chrono::DateTime;
use rune::{
    Color, Cursor, Drag, El, LineCap, MagnifyEvent, Phase, PointerEvent, Shape, TextStyle, Tx,
    WheelEvent, canvas_with, col, el, row, spacer, text,
};

use crate::db::flights::TelemetryPoint;
use crate::format;
use crate::state::{CHART_MIN_ZOOM_SPAN, ChartDragMode, State, TelemetryChartState};
use crate::ui::card;
use crate::ui::theme::{self, CAPTION, Palette};

/// Number of series rendered by the telemetry chart.
pub const SERIES_COUNT: usize = 6;

const PLOT_HEIGHT: f32 = 300.0;
const PLOT_PAD_Y: f32 = 14.0;
const SLIDER_HEIGHT: f32 = 28.0;
const TICK_COUNT: usize = 6;
const TOOLTIP_WIDTH: f32 = 204.0;
const MAX_DRAWN_POINTS: usize = 480;

const CAPTION_NUM: TextStyle = CAPTION.features("'tnum' 1");
const TOOLTIP_TIME: TextStyle = TextStyle::new(12.0, 600.0).features("'tnum' 1");

/// Metadata + extractor + formatter for one telemetry channel.
struct SeriesSpec {
    name: &'static str,
    dark_rgb: [u8; 3],
    light_rgb: [u8; 3],
    extract: fn(&TelemetryPoint) -> f64,
    format_val: fn(&TelemetryPoint) -> String,
}

impl SeriesSpec {
    fn color(&self, is_light: bool) -> Color {
        let [r, g, b] = if is_light { self.light_rgb } else { self.dark_rgb };
        Color::srgb_u8(r, g, b)
    }
}

const SERIES: [SeriesSpec; SERIES_COUNT] = [
    SeriesSpec {
        name: "Current (A)",
        dark_rgb: [0xf9, 0x73, 0x16],
        light_rgb: [0xea, 0x58, 0x0c],
        extract: |p| p.current,
        format_val: |p| format!("{:.1} A", p.current),
    },
    SeriesSpec {
        name: "Headspeed (RPM)",
        dark_rgb: [0x22, 0xc5, 0x5e],
        light_rgb: [0x15, 0x80, 0x3d],
        extract: |p| p.headspeed as f64,
        format_val: |p| format!("{} rpm", format::grouped_int(p.headspeed)),
    },
    SeriesSpec {
        name: "Voltage (V)",
        dark_rgb: [0x3b, 0x82, 0xf6],
        light_rgb: [0x25, 0x63, 0xeb],
        extract: |p| p.voltage,
        format_val: |p| format!("{:.2} V", p.voltage),
    },
    SeriesSpec {
        name: "Temp (°C)",
        dark_rgb: [0xef, 0x44, 0x44],
        light_rgb: [0xdc, 0x26, 0x26],
        extract: |p| p.temp,
        format_val: |p| format!("{:.1} °C", p.temp),
    },
    SeriesSpec {
        name: "PWM (%)",
        dark_rgb: [0xa8, 0x55, 0xf7],
        light_rgb: [0x7e, 0x22, 0xce],
        extract: |p| p.pwm as f64,
        format_val: |p| format!("{} %", p.pwm),
    },
    SeriesSpec {
        name: "Charge Used (mAh)",
        dark_rgb: [0xea, 0xb3, 0x08],
        light_rgb: [0xb4, 0x74, 0x00],
        extract: |p| p.charge_used,
        format_val: |p| format!("{} mAh", p.charge_used.round() as i64),
    },
];

/// Full Telemetry card (hidden when `points` is empty, matching the web component),
/// optionally displaying peak current & minimum voltage inline in the card header.
pub fn telemetry_chart_card(
    p: &Palette,
    points: &Arc<Vec<TelemetryPoint>>,
    chart: &TelemetryChartState,
    max_current: Option<f64>,
    min_voltage: Option<f64>,
) -> Option<El> {
    if points.is_empty() {
        return None;
    }

    let mut header = row()
        .w_full()
        .px(24.0)
        .pt(16.0)
        .pb(8.0)
        .center_y()
        .gap(16.0)
        .child(
            text("TELEMETRY")
                .font(p.font(theme::SECTION))
                .color(p.muted_foreground),
        );

    if max_current.is_some() || min_voltage.is_some() {
        header = header.child(el().w(1.0).h(14.0).fill(p.border));
        if max_current.is_some() {
            header = header.child(
                row()
                    .center_y()
                    .gap(6.0)
                    .child(
                        text("PEAK CURRENT")
                            .font(p.font(theme::SECTION))
                            .color(p.muted_foreground),
                    )
                    .child(
                        text(format::current(max_current))
                            .font(p.font(CAPTION_NUM))
                            .color(p.foreground),
                    ),
            );
        }
        if min_voltage.is_some() {
            header = header.child(
                row()
                    .center_y()
                    .gap(6.0)
                    .child(
                        text("MIN VOLTAGE")
                            .font(p.font(theme::SECTION))
                            .color(p.muted_foreground),
                    )
                    .child(
                        text(format::voltage(min_voltage))
                            .font(p.font(CAPTION_NUM))
                            .color(p.foreground),
                    ),
            );
        }
    }

    header = header.child(spacer());

    if chart.is_zoomed() {
        header = header.child(
            text("Reset zoom")
                .key("chart-reset-zoom")
                .font(p.font(CAPTION))
                .color(p.secondary)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| s.flight_chart.reset_zoom()),
        );
    }

    Some(
        card::card(p, false)
            .key("telemetry-card")
            .child(header)
            .child(
                col()
                    .w_full()
                    .px(24.0)
                    .pb(20.0)
                    .pt(4.0)
                    .gap(10.0)
                    .child(legend_row(p, chart))
                    .child(plot_area(p, points, chart))
                    .child(x_axis_labels(p, points, chart))
                    .child(range_slider(p, points, chart)),
            ),
    )
}

/// Centered interactive legend matching ECharts' horizontal `roundRect` pills.
fn legend_row(p: &Palette, chart: &TelemetryChartState) -> El {
    let mut items = row()
        .key("telemetry-legend")
        .w_full()
        .justify_center()
        .center_y()
        .gap(16.0)
        .pb(4.0);

    for (idx, spec) in SERIES.iter().enumerate() {
        let active = chart.visible[idx];
        let swatch_color = if active {
            spec.color(p.is_light())
        } else {
            p.muted_foreground.alpha(0.35)
        };
        let label_color = if active {
            p.muted_foreground
        } else {
            p.muted_foreground.alpha(0.4)
        };
        items = items.child(
            row()
                .key(format!("legend-{idx}"))
                .center_y()
                .gap(6.0)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.flight_chart.toggle_series(idx))
                .child(el().size(12.0, 4.0).radius(2.0).fill(swatch_color))
                .child(text(spec.name).font(p.font(CAPTION)).color(label_color)),
        );
    }
    items
}

/// Main vector plot + hover crosshair + floating tooltip overlay.
fn plot_area(
    p: &Palette,
    points: &Arc<Vec<TelemetryPoint>>,
    chart: &TelemetryChartState,
) -> El {
    let plot_points = Arc::clone(points);
    let chart_copy = *chart;
    let is_light = p.is_light();
    let grid_color = p.border.alpha(0.45);
    let axis_color = p.muted_foreground.alpha(0.6);
    let crosshair_color = p.muted_foreground.alpha(0.75);
    let dot_ring_color = p.card;

    let cursor = if chart.is_zoomed() {
        Cursor::Grab
    } else {
        Cursor::Crosshair
    };

    let plot_canvas = canvas_with(move |size, _| {
        build_plot_shape(
            &plot_points,
            &chart_copy,
            size,
            is_light,
            grid_color,
            axis_color,
            crosshair_color,
            dot_ring_color,
        )
    })
    .key("telemetry-canvas")
    .w_full()
    .h(PLOT_HEIGHT)
    .cursor(cursor)
    .on_layout(|s: &mut State, rect| {
        if rect[2] > 1.0 && (s.flight_chart.plot_width - rect[2]).abs() > 0.5 {
            s.flight_chart.plot_width = rect[2];
        }
    })
    .on_pointer_move_local(|s: &mut State, ev: PointerEvent, _tx: &mut Tx| {
        if ev.w > 1.0 {
            s.flight_chart.hover_t = Some((ev.x / ev.w).clamp(0.0, 1.0));
        }
    })
    .on_hover_change(|s: &mut State, inside: bool, _tx: &mut Tx| {
        if !inside {
            s.flight_chart.hover_t = None;
        }
    })
    .on_magnify(|s: &mut State, ev: MagnifyEvent, _tx: &mut Tx| {
        let w = s.flight_chart.plot_width.max(1.0);
        let anchor = (ev.x / w).clamp(0.0, 1.0);
        let factor = (1.0 + ev.delta).clamp(0.2, 5.0);
        s.flight_chart.zoom_at(factor, anchor);
        true
    })
    .on_wheel(|s: &mut State, ev: WheelEvent, _tx: &mut Tx| {
        // Horizontal scroll pans when zoomed; vertical scroll passes through so the
        // page itself scrolls naturally without getting trapped over the chart.
        if s.flight_chart.is_zoomed() && ev.dx.abs() > ev.dy.abs() && ev.dx.abs() > 0.1 {
            let w = s.flight_chart.plot_width.max(1.0);
            let span = (s.flight_chart.zoom_end - s.flight_chart.zoom_start)
                .max(CHART_MIN_ZOOM_SPAN);
            let delta = -(ev.dx / w) * span;
            let start = (s.flight_chart.zoom_start, s.flight_chart.zoom_end);
            s.flight_chart.pan_window_from(start, delta);
            return true;
        }
        false
    })
    .on_drag(|s: &mut State, d: &mut Drag, _tx: &mut Tx| {
        if d.clicks >= 2 && d.phase == Phase::Down {
            s.flight_chart.reset_zoom();
            s.flight_chart.drag_mode = ChartDragMode::None;
            return;
        }
        if !s.flight_chart.is_zoomed() {
            return;
        }
        match d.phase {
            Phase::Down => {
                s.flight_chart.drag_mode = ChartDragMode::PlotPan {
                    start_zoom: (s.flight_chart.zoom_start, s.flight_chart.zoom_end),
                };
            }
            Phase::Move | Phase::Up => {
                if let ChartDragMode::PlotPan { start_zoom } = s.flight_chart.drag_mode {
                    if d.phase == Phase::Up && d.cancelled() {
                        s.flight_chart.zoom_start = start_zoom.0;
                        s.flight_chart.zoom_end = start_zoom.1;
                    } else if d.w > 1.0 {
                        let span = (start_zoom.1 - start_zoom.0).max(CHART_MIN_ZOOM_SPAN);
                        let delta = -(d.dx / d.w) * span;
                        s.flight_chart.pan_window_from(start_zoom, delta);
                    }
                }
                if d.phase == Phase::Up {
                    s.flight_chart.drag_mode = ChartDragMode::None;
                }
            }
        }
    });

    let mut wrapper = el()
        .key("telemetry-plot-wrap")
        .w_full()
        .h(PLOT_HEIGHT)
        .clip_rounded(0.0)
        .child(plot_canvas);

    if let Some(hover_t) = chart.hover_t {
        if let Some((sample_idx, sample_x_norm)) = nearest_sample_in_window(points, chart, hover_t) {
            let sample = &points[sample_idx];
            let plot_w = chart.plot_width.max(TOOLTIP_WIDTH + 24.0);
            let cx = sample_x_norm * plot_w;
            let tip_x = if cx + 12.0 + TOOLTIP_WIDTH <= plot_w {
                cx + 12.0
            } else {
                (cx - 12.0 - TOOLTIP_WIDTH).max(4.0)
            };
            wrapper = wrapper.child(tooltip_box(p, sample, chart).absolute(tip_x, 8.0));
        }
    }

    wrapper
}

/// Floating tooltip showing the hovered timestamp and every visible series' value.
fn tooltip_box(p: &Palette, sample: &TelemetryPoint, chart: &TelemetryChartState) -> El {
    let mut box_el = col()
        .key("telemetry-tooltip")
        .w(TOOLTIP_WIDTH)
        .px(10.0)
        .py(8.0)
        .gap(4.0)
        .radius(theme::RADIUS_CARD)
        .fill(p.background.alpha(0.94))
        .border(1.0, p.border)
        .child(
            text(format::time_hms(sample.timestamp))
                .font(p.font(TOOLTIP_TIME))
                .color(p.foreground)
                .pb(2.0),
        );

    for (idx, spec) in SERIES.iter().enumerate() {
        if !chart.visible[idx] {
            continue;
        }
        box_el = box_el.child(
            row()
                .key(format!("tip-{idx}"))
                .w_full()
                .center_y()
                .gap(6.0)
                .child(el().size(7.0, 7.0).radius(3.5).fill(spec.color(p.is_light())))
                .child(text(spec.name).font(p.font(CAPTION)).color(p.muted_foreground))
                .child(spacer())
                .child(
                    text((spec.format_val)(sample))
                        .font(p.font(CAPTION_NUM))
                        .color(p.foreground),
                ),
        );
    }

    box_el
}

/// Evenly spaced local-time labels (`HH:MM:SS`) along the bottom of the plot.
fn x_axis_labels(
    p: &Palette,
    points: &[TelemetryPoint],
    chart: &TelemetryChartState,
) -> El {
    let (win_start, win_end) = time_window(points, chart);
    let mut labels = row().key("telemetry-x-axis").w_full().justify_between();
    for i in 0..TICK_COUNT {
        let frac = i as f64 / (TICK_COUNT - 1) as f64;
        let ms = (win_start + frac * (win_end - win_start)).round() as i64;
        let label = DateTime::from_timestamp_millis(ms)
            .map(|dt| format::time_hms(dt.naive_utc()))
            .unwrap_or_default();
        labels = labels.child(
            text(label)
                .key(format!("xtick-{i}"))
                .font(p.font(CAPTION_NUM))
                .color(p.muted_foreground),
        );
    }
    labels
}

/// Interactive range zoom slider below the x-axis (mirrors ECharts `dataZoom: slider`).
fn range_slider(
    p: &Palette,
    points: &Arc<Vec<TelemetryPoint>>,
    chart: &TelemetryChartState,
) -> El {
    let slider_points = Arc::clone(points);
    let chart_copy = *chart;
    let bg = p.background;
    let border = p.border;
    let spark_color = p.muted_foreground.alpha(0.35);
    let window_fill = p.secondary.alpha(0.16);
    let window_edge = p.secondary.alpha(0.75);
    let handle_fill = p.secondary;

    canvas_with(move |size, _| {
        build_slider_shape(
            &slider_points,
            &chart_copy,
            size,
            bg,
            border,
            spark_color,
            window_fill,
            window_edge,
            handle_fill,
        )
    })
    .key("telemetry-slider")
    .w_full()
    .h(SLIDER_HEIGHT)
    .mt(4.0)
    .radius(theme::RADIUS_CONTROL)
    .cursor(Cursor::Pointer)
    .on_drag(|s: &mut State, d: &mut Drag, _tx: &mut Tx| {
        if d.w <= 1.0 {
            return;
        }
        let t = (d.x / d.w).clamp(0.0, 1.0);
        match d.phase {
            Phase::Down => {
                if d.clicks >= 2 {
                    s.flight_chart.reset_zoom();
                    s.flight_chart.drag_mode = ChartDragMode::None;
                    return;
                }
                let lx = s.flight_chart.zoom_start * d.w;
                let rx = s.flight_chart.zoom_end * d.w;
                const HANDLE_HIT: f32 = 10.0;
                if (d.x - lx).abs() <= HANDLE_HIT {
                    s.flight_chart.drag_mode = ChartDragMode::SliderLeft;
                } else if (d.x - rx).abs() <= HANDLE_HIT {
                    s.flight_chart.drag_mode = ChartDragMode::SliderRight;
                } else if d.x >= lx && d.x <= rx {
                    s.flight_chart.drag_mode = ChartDragMode::SliderBody {
                        start_zoom: (s.flight_chart.zoom_start, s.flight_chart.zoom_end),
                    };
                } else {
                    // Clicked outside the selected range: recenter the current window here.
                    let span = (s.flight_chart.zoom_end - s.flight_chart.zoom_start)
                        .clamp(CHART_MIN_ZOOM_SPAN, 1.0);
                    let new_start = (t - span * 0.5).clamp(0.0, 1.0 - span);
                    s.flight_chart.zoom_start = new_start;
                    s.flight_chart.zoom_end = (new_start + span).min(1.0);
                    s.flight_chart.drag_mode = ChartDragMode::SliderBody {
                        start_zoom: (s.flight_chart.zoom_start, s.flight_chart.zoom_end),
                    };
                }
            }
            Phase::Move | Phase::Up => {
                match s.flight_chart.drag_mode {
                    ChartDragMode::SliderLeft => {
                        let max_left = (s.flight_chart.zoom_end - CHART_MIN_ZOOM_SPAN).max(0.0);
                        s.flight_chart.zoom_start = t.clamp(0.0, max_left);
                    }
                    ChartDragMode::SliderRight => {
                        let min_right = (s.flight_chart.zoom_start + CHART_MIN_ZOOM_SPAN).min(1.0);
                        s.flight_chart.zoom_end = t.clamp(min_right, 1.0);
                    }
                    ChartDragMode::SliderBody { start_zoom } => {
                        if d.phase == Phase::Up && d.cancelled() {
                            s.flight_chart.zoom_start = start_zoom.0;
                            s.flight_chart.zoom_end = start_zoom.1;
                        } else {
                            let delta = d.dx / d.w;
                            s.flight_chart.pan_window_from(start_zoom, delta);
                        }
                    }
                    ChartDragMode::None | ChartDragMode::PlotPan { .. } => {}
                }
                if d.phase == Phase::Up {
                    s.flight_chart.drag_mode = ChartDragMode::None;
                }
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Vector geometry & downsampling helpers
// ---------------------------------------------------------------------------

fn point_ms(p: &TelemetryPoint) -> f64 {
    p.timestamp.and_utc().timestamp_millis() as f64
}

fn time_window(points: &[TelemetryPoint], chart: &TelemetryChartState) -> (f64, f64) {
    let t_min = point_ms(&points[0]);
    let t_max = point_ms(&points[points.len() - 1]);
    let total = (t_max - t_min).max(1.0);
    let win_start = t_min + chart.zoom_start as f64 * total;
    let win_end = t_min + chart.zoom_end as f64 * total;
    (win_start, win_end.max(win_start + 1.0))
}

/// Slice bounds `[start..end]` covering the visible time window, including one
/// neighbor outside each edge so lines cross cleanly to the viewport borders.
fn visible_index_range(points: &[TelemetryPoint], win_start: f64, win_end: f64) -> (usize, usize) {
    let first = points.partition_point(|p| point_ms(p) < win_start);
    let last = points.partition_point(|p| point_ms(p) <= win_end);
    let start = first.saturating_sub(1);
    let end = (last + 1).min(points.len());
    (start, end.max(start))
}

/// Find the sample closest in time to `hover_t` (`0.0..=1.0` across the visible
/// window) and return `(index, normalized_x_in_window)`.
fn nearest_sample_in_window(
    points: &[TelemetryPoint],
    chart: &TelemetryChartState,
    hover_t: f32,
) -> Option<(usize, f32)> {
    if points.is_empty() {
        return None;
    }
    let (win_start, win_end) = time_window(points, chart);
    let win_span = (win_end - win_start).max(1.0);
    let target_ms = win_start + hover_t.clamp(0.0, 1.0) as f64 * win_span;

    let pos = points.partition_point(|p| point_ms(p) < target_ms);
    let idx = if pos == 0 {
        0
    } else if pos >= points.len() {
        points.len() - 1
    } else {
        let prev_dist = (target_ms - point_ms(&points[pos - 1])).abs();
        let next_dist = (point_ms(&points[pos]) - target_ms).abs();
        if prev_dist <= next_dist { pos - 1 } else { pos }
    };
    let x_norm = ((point_ms(&points[idx]) - win_start) / win_span) as f32;
    Some((idx, x_norm.clamp(0.0, 1.0)))
}

/// Largest-Triangle-Three-Buckets (LTTB) downsampling, matching ECharts' `sampling: 'lttb'`.
/// Preserves the first and last point plus visually prominent peaks and valleys.
fn downsample_lttb(points: &[[f32; 2]], threshold: usize) -> Vec<[f32; 2]> {
    let n = points.len();
    if threshold < 3 || n <= threshold {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(threshold);
    out.push(points[0]);

    let bucket_size = (n - 2) as f64 / (threshold - 2) as f64;
    let mut a: usize = 0;

    for i in 0..(threshold - 2) {
        let avg_start = (((i + 1) as f64 * bucket_size).floor() as usize + 1).min(n - 1);
        let avg_end = (((i + 2) as f64 * bucket_size).floor() as usize + 1).min(n);
        let avg_len = (avg_end - avg_start).max(1) as f64;
        let mut avg_x = 0.0_f64;
        let mut avg_y = 0.0_f64;
        for pt in &points[avg_start..avg_end] {
            avg_x += pt[0] as f64;
            avg_y += pt[1] as f64;
        }
        avg_x /= avg_len;
        avg_y /= avg_len;

        let range_start = ((i as f64 * bucket_size).floor() as usize + 1).min(n - 1);
        let range_end = (((i + 1) as f64 * bucket_size).floor() as usize + 1).min(n - 1);
        let [ax, ay] = [points[a][0] as f64, points[a][1] as f64];

        let mut max_area = -1.0_f64;
        let mut next_a = range_start;
        for idx in range_start..range_end.max(range_start + 1) {
            let [px, py] = [points[idx][0] as f64, points[idx][1] as f64];
            let area = ((ax - avg_x) * (py - ay) - (ax - px) * (avg_y - ay)).abs();
            if area > max_area {
                max_area = area;
                next_a = idx;
            }
        }
        out.push(points[next_a]);
        a = next_a;
    }

    out.push(points[n - 1]);
    out
}

#[allow(clippy::too_many_arguments)]
fn build_plot_shape(
    points: &[TelemetryPoint],
    chart: &TelemetryChartState,
    size: [f32; 2],
    is_light: bool,
    grid_color: Color,
    axis_color: Color,
    crosshair_color: Color,
    dot_ring_color: Color,
) -> Shape {
    let [w, h] = size;
    if w <= 2.0 || h <= 2.0 || points.is_empty() {
        return Shape::new();
    }

    let mut shape = Shape::new();
    let inner_top = PLOT_PAD_Y;
    let inner_bottom = (h - 10.0).max(inner_top + 1.0);
    let inner_h = inner_bottom - inner_top;

    // Subtle horizontal gridlines.
    for step in 0..4 {
        let y = inner_top + inner_h * (step as f32 / 3.0);
        shape = shape.segment([0.0, y], [w, y], 1.0, LineCap::Butt, grid_color);
    }

    // Bottom x-axis line and ticks.
    let axis_y = h - 4.0;
    shape = shape.segment([0.0, axis_y], [w, axis_y], 1.0, LineCap::Butt, axis_color);
    for i in 0..TICK_COUNT {
        let x = w * (i as f32 / (TICK_COUNT - 1) as f32);
        shape = shape.segment([x, axis_y], [x, h], 1.0, LineCap::Butt, axis_color);
    }

    let (win_start, win_end) = time_window(points, chart);
    let win_span = (win_end - win_start).max(1.0);
    let (i_start, i_end) = visible_index_range(points, win_start, win_end);
    let slice = &points[i_start..i_end];
    if slice.is_empty() {
        return shape;
    }

    let hover_sample = chart
        .hover_t
        .and_then(|ht| nearest_sample_in_window(points, chart, ht));

    let max_pts = (w as usize).clamp(160, MAX_DRAWN_POINTS);

    // Track per-series (min, max) so hover dots align pixel-for-pixel with curves.
    let mut series_ranges: [Option<(f64, f64)>; SERIES_COUNT] = [None; SERIES_COUNT];

    for (idx, spec) in SERIES.iter().enumerate() {
        if !chart.visible[idx] {
            continue;
        }
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for pt in slice {
            let v = (spec.extract)(pt);
            if v.is_finite() {
                min_v = min_v.min(v);
                max_v = max_v.max(v);
            }
        }
        if !min_v.is_finite() || !max_v.is_finite() {
            continue;
        }
        series_ranges[idx] = Some((min_v, max_v));

        let mut coords: Vec<[f32; 2]> = Vec::with_capacity(slice.len());
        for pt in slice {
            let v = (spec.extract)(pt);
            let x = ((point_ms(pt) - win_start) / win_span) as f32 * w;
            let y = map_y(v, min_v, max_v, inner_top, inner_h);
            coords.push([x, y]);
        }
        let drawn = downsample_lttb(&coords, max_pts);
        if drawn.len() >= 2 {
            shape = shape.stroke(drawn, 1.6, spec.color(is_light));
        } else if let Some(&[x, y]) = drawn.first() {
            shape = shape.rounded_rect([x - 2.5, y - 2.5, 5.0, 5.0], 2.5, spec.color(is_light));
        }
    }

    // Crosshair line + per-series hover dots.
    if let Some((sample_idx, x_norm)) = hover_sample {
        let hx = (x_norm * w).clamp(0.5, w - 0.5);
        shape = shape.segment([hx, 0.0], [hx, axis_y], 1.0, LineCap::Butt, crosshair_color);

        let sample = &points[sample_idx];
        for (idx, spec) in SERIES.iter().enumerate() {
            let Some((min_v, max_v)) = series_ranges[idx] else {
                continue;
            };
            let v = (spec.extract)(sample);
            let hy = map_y(v, min_v, max_v, inner_top, inner_h);
            shape = shape
                .rounded_rect([hx - 4.5, hy - 4.5, 9.0, 9.0], 4.5, dot_ring_color)
                .rounded_rect([hx - 3.0, hy - 3.0, 6.0, 6.0], 3.0, spec.color(is_light));
        }
    }

    shape
}

fn map_y(value: f64, min_v: f64, max_v: f64, top: f32, height: f32) -> f32 {
    let span = max_v - min_v;
    if span.abs() < 1e-9 {
        top + height * 0.5
    } else {
        let norm = ((value - min_v) / span).clamp(0.0, 1.0) as f32;
        top + (1.0 - norm) * height
    }
}

#[allow(clippy::too_many_arguments)]
fn build_slider_shape(
    points: &[TelemetryPoint],
    chart: &TelemetryChartState,
    size: [f32; 2],
    bg: Color,
    border: Color,
    spark_color: Color,
    window_fill: Color,
    window_edge: Color,
    handle_fill: Color,
) -> Shape {
    let [w, h] = size;
    if w <= 4.0 || h <= 4.0 || points.is_empty() {
        return Shape::new();
    }

    let mut shape = Shape::new()
        .rounded_rect([0.0, 0.0, w, h], theme::RADIUS_CONTROL, border)
        .rounded_rect([1.0, 1.0, w - 2.0, h - 2.0], theme::RADIUS_CONTROL, bg);

    // Subtle sparkline preview of the first visible series (or Current by default).
    let preview_idx = chart
        .visible
        .iter()
        .position(|&vis| vis)
        .unwrap_or(0);
    let spec = &SERIES[preview_idx];
    let t_min = point_ms(&points[0]);
    let t_max = point_ms(&points[points.len() - 1]);
    let total = (t_max - t_min).max(1.0);

    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for pt in points {
        let v = (spec.extract)(pt);
        min_v = min_v.min(v);
        max_v = max_v.max(v);
    }
    if min_v.is_finite() && max_v.is_finite() {
        let coords: Vec<[f32; 2]> = points
            .iter()
            .map(|pt| {
                let x = 2.0 + ((point_ms(pt) - t_min) / total) as f32 * (w - 4.0);
                let y = map_y((spec.extract)(pt), min_v, max_v, 4.0, h - 8.0);
                [x, y]
            })
            .collect();
        let sampled = downsample_lttb(&coords, (w as usize / 2).clamp(60, 240));
        if sampled.len() >= 2 {
            shape = shape.stroke(sampled, 1.0, spark_color);
        }
    }

    // Selected zoom window & drag handles.
    let lx = (chart.zoom_start * w).clamp(0.0, w);
    let rx = (chart.zoom_end * w).clamp(lx + 4.0, w);
    let win_w = (rx - lx).max(4.0);

    shape = shape
        .rect([lx, 1.0, win_w, h - 2.0], window_fill)
        .segment([lx, 1.5], [rx, 1.5], 1.5, LineCap::Butt, window_edge)
        .segment([lx, h - 1.5], [rx, h - 1.5], 1.5, LineCap::Butt, window_edge);

    let handle_w = 5.0;
    let handle_h = (h - 8.0).max(8.0);
    let hy = (h - handle_h) * 0.5;
    let left_x = (lx - handle_w * 0.5).clamp(1.0, w - handle_w - 1.0);
    let right_x = (rx - handle_w * 0.5).clamp(1.0, w - handle_w - 1.0);

    shape
        .rounded_rect([left_x, hy, handle_w, handle_h], 2.0, handle_fill)
        .rounded_rect([right_x, hy, handle_w, handle_h], 2.0, handle_fill)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, TimeDelta};

    #[test]
    fn lttb_preserves_endpoints_and_reduces_count() {
        let pts: Vec<[f32; 2]> = (0..1000)
            .map(|i| [i as f32, (i as f32 * 0.05).sin() * 50.0])
            .collect();
        let down = downsample_lttb(&pts, 100);
        assert_eq!(down.len(), 100);
        assert_eq!(down[0], pts[0]);
        assert_eq!(down[99], pts[999]);

        // Below threshold returns all points unchanged.
        let small = vec![[0.0, 1.0], [1.0, 2.0], [2.0, 3.0]];
        assert_eq!(downsample_lttb(&small, 10), small);
    }

    #[test]
    fn nearest_sample_respects_zoom_window() {
        let t0 = NaiveDate::from_ymd_opt(2026, 5, 1)
            .expect("date")
            .and_hms_opt(12, 0, 0)
            .expect("time");
        let pts: Vec<TelemetryPoint> = (0..=10)
            .map(|i| TelemetryPoint {
                timestamp: t0 + TimeDelta::seconds(i),
                current: i as f64 * 5.0,
                voltage: 48.0,
                charge_used: i as f64 * 10.0,
                headspeed: 2000,
                pwm: 70,
                temp: 30.0,
            })
            .collect();

        let mut chart = TelemetryChartState::default();
        let (idx, x) = nearest_sample_in_window(&pts, &chart, 0.5).expect("sample");
        assert_eq!(idx, 5);
        assert!((x - 0.5).abs() < 1e-4);

        // Zoom to the second half (seconds 5..=10): midpoint hover_t=0.5 lands on second 7 or 8.
        chart.zoom_start = 0.5;
        chart.zoom_end = 1.0;
        let (idx2, _) = nearest_sample_in_window(&pts, &chart, 0.6).expect("sample");
        assert_eq!(idx2, 8);
    }
}
