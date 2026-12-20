//! Flight detail screen — port of `apps/frontend/src/components/FlightDetail.tsx`:
//! header ("← Back", "Flight @ <timestamp>", conditional "Merge with previous" action
//! with inline two-step confirmation), 2-column Flight Details card, and the
//! interactive multi-series Telemetry chart card.

use rune::{Cursor, El, TextStyle, col, row, spacer, text};

use crate::db::flights::FlightDetail;
use crate::format;
use crate::state::{FlightDetailData, FlightDetailLoad, Route, State};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
use crate::ui::telemetry_chart::telemetry_chart_card;
use crate::ui::theme::{self, BODY, BODY_BOLD, BODY_MEDIUM, H1, PARAGRAPH, Palette, SECTION};

/// `@ <timestamp>` subtitle next to the `Flight` H1 (`text-lg font-normal text-muted-foreground`).
const TIMESTAMP_SUB: TextStyle = TextStyle::new(18.0, 400.0);

/// `<dt>` label in the Flight Details card (`text-xs uppercase tracking-widest`).
const DETAIL_LABEL: TextStyle = TextStyle::new(12.0, 400.0).tracking(1.2);

/// Top-level Flight Detail screen.
pub fn flight_detail_screen(s: &State, p: &Palette) -> El {
    match &s.flight_detail {
        FlightDetailLoad::Idle | FlightDetailLoad::Loading(_) => {
            centered_note("Loading flight…", p.muted_foreground)
        }
        FlightDetailLoad::Error(msg) => col()
            .w_full()
            .gap(16.0)
            .child(
                row().w_full().center_y().child(
                    button(p, "← Back", Variant::Ghost)
                        .key("flight-back")
                        .on_press(|s: &mut State| s.flight_detail_back()),
                ),
            )
            .child(centered_note(&format!("Error: {msg}"), p.punch)),
        FlightDetailLoad::Ready(data) => flight_detail_ready(s, data, p),
    }
}

fn centered_note(message: &str, color: rune::Color) -> El {
    row()
        .w_full()
        .py(48.0)
        .center()
        .child(text(message.to_owned()).font(PARAGRAPH).color(color))
}

fn flight_detail_ready(s: &State, data: &FlightDetailData, p: &Palette) -> El {
    let flight = &data.flight;

    let mut header = row()
        .key("flight-detail-header")
        .w_full()
        .center_y()
        .gap(16.0)
        .child(
            button(p, "← Back", Variant::Ghost)
                .key("flight-back")
                .on_press(|s: &mut State| s.flight_detail_back()),
        )
        .child(
            row()
                .center_y()
                .gap(16.0)
                .child(text("Flight").font(H1).color(p.foreground))
                .child(
                    text(format!("@ {}", format::timestamp(flight.date)))
                        .font(TIMESTAMP_SUB)
                        .color(p.muted_foreground),
                ),
        );

    if data.merge_into_id.is_some() {
        let merge_btn = if s.merge_busy {
            disabled_button(p, "Merging…", Variant::Outline).key("merge-previous")
        } else {
            button(p, "Merge with previous", Variant::Outline)
                .key("merge-previous")
                .on_press(|s: &mut State| s.confirm_merge = !s.confirm_merge)
        };
        header = header.child(spacer()).child(merge_btn);
    }

    let mut children = vec![header];

    // Inline two-step confirmation replacing the web's `window.confirm(...)`.
    if s.confirm_merge && data.merge_into_id.is_some() {
        children.push(merge_confirm_banner(s, p).key("merge-confirm-banner"));
    }

    if let Some(err) = &s.merge_error {
        children.push(
            text(err.clone())
                .font(BODY)
                .color(p.punch)
                .key("merge-error"),
        );
    }

    children.push(details_card(flight, p).key("flight-details-card"));

    if let Some(chart_card) = telemetry_chart_card(p, &data.telemetry, &s.flight_chart) {
        children.push(chart_card);
    }

    col().w_full().gap(24.0).children(children)
}

fn merge_confirm_banner(s: &State, p: &Palette) -> El {
    let confirm_btn = if s.merge_busy {
        disabled_button(p, "Merging…", Variant::Primary).key("confirm-merge")
    } else {
        button(p, "Confirm merge", Variant::Primary)
            .key("confirm-merge")
            .on_press(|s: &mut State| s.merge_with_previous())
    };
    col()
        .w_full()
        .px(16.0)
        .py(14.0)
        .gap(12.0)
        .radius(theme::RADIUS_CARD)
        .fill(p.card)
        .border(1.0, p.sky.alpha(0.6))
        .child(
            text("Merge with previous flight?")
                .font(BODY_BOLD)
                .color(p.foreground),
        )
        .child(
            text(
                "This looks like the second half of the previous flight (same battery, brief motor-off pause). Merge them into one flight?",
            )
            .font(BODY)
            .color(p.muted_foreground)
            .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .child(confirm_btn)
                .child(
                    button(p, "Cancel", Variant::Ghost)
                        .key("cancel-merge")
                        .on_press(|s: &mut State| s.confirm_merge = false),
                ),
        )
}

fn details_card(flight: &FlightDetail, p: &Palette) -> El {
    let model_name = if flight.model.name.is_empty() {
        format!("Model #{}", flight.model_id)
    } else {
        flight.model.name.clone()
    };

    let battery_val: El = match &flight.battery {
        Some(bat) => text(format!("{} ({} mAh · {}S)", bat.name, bat.capacity, bat.cells))
            .font(BODY_MEDIUM)
            .color(p.sky)
            .cursor(Cursor::Pointer)
            .key("flight-battery-link")
            .on_press(|s: &mut State| s.route = Route::Batteries),
        None => value_text(p, "—"),
    };

    let model_id = flight.model_id;
    let model_val = text(model_name)
        .font(BODY_MEDIUM)
        .color(p.sky)
        .cursor(Cursor::Pointer)
        .key("flight-model-link")
        .on_press(move |s: &mut State| s.open_model_detail(model_id));

    let grid_rows = col()
        .w_full()
        .px(24.0)
        .pb(24.0)
        .gap(12.0)
        .child(detail_pair(
            detail_item(p, "Date", value_text(p, &format::timestamp(flight.date))),
            detail_item(p, "Duration", value_text(p, &format::duration(flight.duration))),
        ))
        .child(detail_pair(
            detail_item(p, "Model", model_val),
            detail_item(
                p,
                "Cells (detected)",
                value_text(p, &format::cells(flight.cells_detected)),
            ),
        ))
        .child(detail_pair(
            detail_item(p, "Max RPM", value_text(p, &format::rpm(flight.max_rpm))),
            detail_item(p, "Max Power", value_text(p, &format::power(flight.max_power))),
        ))
        .child(detail_pair(
            detail_item(
                p,
                "Max Current",
                value_text(p, &format::current(flight.max_current)),
            ),
            detail_item(
                p,
                "Min Voltage",
                value_text(p, &format::voltage(flight.min_voltage)),
            ),
        ))
        .child(detail_pair(
            detail_item(
                p,
                "Charge Used",
                value_text(p, &format::charge(flight.charge_used)),
            ),
            detail_item(p, "Battery", battery_val),
        ));

    card::card(p, false)
        .child(
            row()
                .w_full()
                .px(24.0)
                .pt(20.0)
                .pb(24.0)
                .child(text("FLIGHT DETAILS").font(SECTION).color(p.muted_foreground)),
        )
        .child(grid_rows)
}

fn detail_pair(left: El, right: El) -> El {
    row().w_full().gap(32.0).child(left).child(right)
}

fn detail_item(p: &Palette, label: &str, value: El) -> El {
    col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(label.to_uppercase())
                .font(DETAIL_LABEL)
                .color(p.muted_foreground),
        )
        .child(value)
}

fn value_text(p: &Palette, value: &str) -> El {
    text(value.to_owned()).font(BODY_MEDIUM).color(p.foreground)
}
