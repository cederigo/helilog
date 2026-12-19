//! Flight table mirroring `apps/frontend/src/components/FlightTable.tsx`: an uppercase
//! `text-xs` header row over `text-sm` rows with hairline separators and a hover fill.

use rune::{Color, El, col, el, row, text};

use crate::db::flights::Flight;
use crate::format;

use super::theme::{BODY_MEDIUM, NUMBER, Palette, TABLE_HEAD};

/// Fixed column widths in points (content + `px-4` padding, header included); the
/// Model column absorbs the remaining width.
const COL_DATE: f32 = 190.0;
const COL_DURATION: f32 = 105.0;
const COL_RPM: f32 = 100.0;
const COL_POWER: f32 = 115.0;
const COL_CHARGE: f32 = 130.0;

/// (header label, fixed width or `None` for the flexible Model column).
const COLUMNS: [(&str, Option<f32>); 6] = [
    ("Date", Some(COL_DATE)),
    ("Model", None),
    ("Duration", Some(COL_DURATION)),
    ("Max RPM", Some(COL_RPM)),
    ("Max Power", Some(COL_POWER)),
    ("Charge Used", Some(COL_CHARGE)),
];

/// One header cell: `h-12 px-4`, vertically centered, uppercase muted caption.
fn head_cell(p: &Palette, label: &str, width: Option<f32>) -> El {
    let mut cell = row()
        .h(48.0)
        .px(16.0)
        .center_y()
        .child(text(label.to_uppercase()).font(TABLE_HEAD).color(p.muted_foreground));
    cell = match width {
        Some(w) => cell.w(w),
        None => cell.grow(1.0),
    };
    cell
}

/// One data row: `px-4 py-4` cells, tabular numerals, `hover:bg-muted/50` fill.
fn data_row(p: &Palette, flight: &Flight) -> El {
    let cell = |width: Option<f32>, content: El| {
        let mut c = row().px(16.0).py(16.0).center_y().child(content);
        c = match width {
            Some(w) => c.w(w),
            None => c.grow(1.0),
        };
        c
    };
    row()
        .w_full()
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .child(cell(Some(COL_DATE), numeric(p, format::timestamp(flight.date))))
        .child(cell(None, text(&flight.model.name).font(BODY_MEDIUM).color(p.sky)))
        .child(cell(Some(COL_DURATION), numeric(p, format::duration(flight.duration))))
        .child(cell(Some(COL_RPM), muted_numeric(p, format::rpm(flight.max_rpm))))
        .child(cell(Some(COL_POWER), muted_numeric(p, format::power(flight.max_power))))
        .child(cell(Some(COL_CHARGE), muted_numeric(p, format::charge(flight.charge_used))))
}

/// Foreground numeric cell text (`tabular-nums`).
fn numeric(p: &Palette, value: String) -> El {
    text(value).font(NUMBER).color(p.foreground)
}

/// Muted numeric cell text (`tabular-nums text-muted-foreground`).
fn muted_numeric(p: &Palette, value: String) -> El {
    text(value).font(NUMBER).color(p.muted_foreground)
}

fn hairline(p: &Palette) -> El {
    el().w_full().h(1.0).fill(p.border)
}

/// The whole table: header row, hairline, then one hairline-separated row per flight.
pub fn flight_table(p: &Palette, flights: &[Flight]) -> El {
    let mut table = col()
        .w_full()
        .child(row().w_full().children(
            COLUMNS
                .iter()
                .map(|(label, width)| head_cell(p, label, *width)),
        ));
    for (i, flight) in flights.iter().enumerate() {
        if i > 0 {
            table = table.child(hairline(p));
        }
        table = table.child(data_row(p, flight));
    }
    table
}