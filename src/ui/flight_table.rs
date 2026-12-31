//! Flight table: an uppercase `text-xs` header row over `text-sm` rows with
//! hairline separators, hover fill, optional sortable Date/Duration headers, and
//! clickable model + flight links.

use rune::{Color, Cursor, El, col, row, text};

use crate::db::flights::{Flight, FlightSortColumn, FlightSortOrder};
use crate::format;
use crate::state::State;

use super::table::{hairline, head_cell};
use super::theme::{BODY_MEDIUM, FontFamily, NUMBER, Palette, TABLE_HEAD};

/// Fixed column widths in points (content + `px-4` padding, header included); the
/// Model column (or Date column when Model is hidden) absorbs the remaining width.
const COL_DATE: f32 = 190.0;
const COL_DURATION: f32 = 115.0;
const COL_RPM: f32 = 105.0;
const COL_POWER: f32 = 115.0;
const COL_CHARGE: f32 = 130.0;

/// Scale fixed numeric/timestamp column widths for larger font sizes or wider
/// monospace typefaces so cells never collide with the adjacent column.
fn col_w(p: &Palette, base: f32) -> f32 {
    let size_mult = p.typography.size.scale().max(1.0);
    let mono_mult = match p.typography.family {
        FontFamily::Mono | FontFamily::SystemMono => 1.15,
        _ => 1.0,
    };
    (base * size_mult * mono_mult).round()
}

/// Display & interaction options for [`flight_table_with`].
#[derive(Clone, Copy, Default)]
pub struct FlightTableOptions {
    /// Hide the Model column (used on the Model Detail screen).
    pub hide_model: bool,
    /// When `Some`, makes the Date and Duration headers clickable to sort the
    /// Flights list and renders an `↑` / `↓` indicator on the active column.
    pub sort: Option<(FlightSortColumn, FlightSortOrder)>,
}

/// Sortable header cell matching `FlightTable.tsx`'s `sortableHead`.
fn sortable_head_cell(
    p: &Palette,
    label: &str,
    width: Option<f32>,
    column: FlightSortColumn,
    sort: Option<(FlightSortColumn, FlightSortOrder)>,
) -> El {
    let Some((active_col, order)) = sort else {
        return head_cell(p, label, width);
    };

    let is_active = active_col == column;
    let arrow = match order {
        FlightSortOrder::Asc => " ↑",
        FlightSortOrder::Desc => " ↓",
    };
    let display = if is_active {
        format!("{}{arrow}", label.to_uppercase())
    } else {
        label.to_uppercase()
    };
    let key = match column {
        FlightSortColumn::Date => "flights-sort-date",
        FlightSortColumn::Duration => "flights-sort-duration",
    };

    let mut cell = row()
        .key(key)
        .h(48.0)
        .px(16.0)
        .center_y()
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.toggle_flights_sort(column))
        .child(
            text(display)
                .font(p.font(TABLE_HEAD))
                .color(if is_active { p.foreground } else { p.muted_foreground }),
        );
    cell = match width {
        Some(w) => cell.w(w),
        None => cell.grow(1.0),
    };
    cell
}

/// One data row: `px-4 py-4` cells, tabular numerals, `hover:bg-muted/50` fill,
/// clickable to open the flight's detail screen (with the model name linking to
/// the model's detail screen).
fn data_row(p: &Palette, flight: &Flight, hide_model: bool) -> El {
    let flight_id = flight.id;
    let model_id = flight.model.id;
    let cell = |width: Option<f32>, content: El| {
        let mut c = row().px(16.0).py(16.0).center_y().child(content);
        c = match width {
            Some(w) => c.w(w),
            None => c.grow(1.0),
        };
        c
    };

    let date_width = if hide_model { None } else { Some(col_w(p, COL_DATE)) };
    let mut line = row()
        .key(format!("flight-row-{flight_id}"))
        .w_full()
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.open_flight_detail(flight_id))
        .child(cell(date_width, numeric(p, format::timestamp(flight.date))));

    if !hide_model {
        let model_label = if flight.model.name.is_empty() {
            format!("Model #{model_id}")
        } else {
            flight.model.name.clone()
        };
        line = line.child(cell(
            None,
            text(model_label)
                .key(format!("flight-model-link-{flight_id}"))
                .font(p.font(BODY_MEDIUM))
                .color(p.secondary)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.open_model_detail(model_id)),
        ));
    }

    line.child(cell(Some(col_w(p, COL_DURATION)), numeric(p, format::duration(flight.duration))))
        .child(cell(Some(col_w(p, COL_RPM)), muted_numeric(p, format::rpm(flight.max_rpm))))
        .child(cell(Some(col_w(p, COL_POWER)), muted_numeric(p, format::power(flight.max_power))))
        .child(cell(Some(col_w(p, COL_CHARGE)), muted_numeric(p, format::charge(flight.charge_used))))
}

/// Foreground numeric cell text (`tabular-nums`).
fn numeric(p: &Palette, value: String) -> El {
    text(value).font(p.font(NUMBER)).color(p.foreground)
}

/// Muted numeric cell text (`tabular-nums text-muted-foreground`).
fn muted_numeric(p: &Palette, value: String) -> El {
    text(value).font(p.font(NUMBER)).color(p.muted_foreground)
}

/// Default flight table (all columns, non-sortable — used on the Dashboard).
pub fn flight_table(p: &Palette, flights: &[Flight]) -> El {
    flight_table_with(p, flights, FlightTableOptions::default())
}

/// Configurable flight table supporting hidden model column and sortable Date/Duration headers.
pub fn flight_table_with(p: &Palette, flights: &[Flight], opts: FlightTableOptions) -> El {
    let date_width = if opts.hide_model { None } else { Some(col_w(p, COL_DATE)) };
    let mut header = row()
        .w_full()
        .child(sortable_head_cell(
            p,
            "Date",
            date_width,
            FlightSortColumn::Date,
            opts.sort,
        ));
    if !opts.hide_model {
        header = header.child(head_cell(p, "Model", None));
    }
    header = header
        .child(sortable_head_cell(
            p,
            "Duration",
            Some(col_w(p, COL_DURATION)),
            FlightSortColumn::Duration,
            opts.sort,
        ))
        .child(head_cell(p, "Max RPM", Some(col_w(p, COL_RPM))))
        .child(head_cell(p, "Max Power", Some(col_w(p, COL_POWER))))
        .child(head_cell(p, "Charge Used", Some(col_w(p, COL_CHARGE))));

    let mut table = col().w_full().child(header);
    for (i, flight) in flights.iter().enumerate() {
        if i > 0 {
            table = table.child(hairline(p).key(format!("flight-sep-{}", flight.id)));
        }
        table = table.child(data_row(p, flight, opts.hide_model));
    }
    table
}
