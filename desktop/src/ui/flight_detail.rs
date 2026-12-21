//! Flight detail screen — port of `apps/frontend/src/components/FlightDetail.tsx`:
//! header ("← Back", "Flight @ <timestamp>", conditional "Merge with previous" action
//! with inline two-step confirmation), 2-column Flight Details card, and the
//! interactive multi-series Telemetry chart card.

use rune::{Align, Color, Cursor, El, ScrollSpec, Side, TextStyle, col, el, row, spacer, text};

use crate::db::flights::FlightDetail;
use crate::format;
use crate::state::{FlightDetailData, FlightDetailLoad, Route, State};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
use crate::ui::telemetry_chart::telemetry_chart_card;
use crate::ui::theme::{self, BODY, BODY_BOLD, BODY_MEDIUM, CAPTION, H1, PARAGRAPH, Palette, SECTION};

/// Key of the model reassignment trigger (anchored by [`flight_model_dropdown_overlay`]).
const FLIGHT_MODEL_PICKER_KEY: &str = "flight-model-picker";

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

    if let Some(err) = &s.flight_reassign_error {
        children.push(
            text(err.clone())
                .font(BODY)
                .color(p.punch)
                .key("flight-reassign-error"),
        );
    }

    children.push(details_card(s, flight, data.models.len() > 1, p).key("flight-details-card"));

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

fn details_card(s: &State, flight: &FlightDetail, can_reassign: bool, p: &Palette) -> El {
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
    let model_link = text(model_name)
        .font(BODY_MEDIUM)
        .color(p.sky)
        .cursor(Cursor::Pointer)
        .key("flight-model-link")
        .on_press(move |s: &mut State| s.open_model_detail(model_id));

    let model_val: El = if can_reassign {
        let picker_label = if s.flight_reassign_busy {
            "Saving…".to_owned()
        } else {
            let chevron = if s.flight_model_menu_open { "▴" } else { "▾" };
            format!("Change {chevron}")
        };
        let border_color = if s.flight_model_menu_open { p.sky } else { p.border };
        let mut picker = row()
            .key(FLIGHT_MODEL_PICKER_KEY)
            .h(24.0)
            .px(8.0)
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .fill(p.background)
            .border(1.0, border_color)
            .child(
                text(picker_label)
                    .font(CAPTION)
                    .color(if s.flight_reassign_busy {
                        p.muted_foreground
                    } else {
                        p.foreground
                    }),
            );
        if !s.flight_reassign_busy {
            picker = picker
                .hover_fill(p.row_hover)
                .hover_border(p.sky)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| {
                    s.flight_model_menu_open = !s.flight_model_menu_open;
                });
        }
        row().center_y().gap(10.0).child(model_link).child(picker)
    } else {
        model_link
    };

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

/// Root-mounted overlay for assigning a flight to another model on the Flight Detail screen.
pub fn flight_model_dropdown_overlay(s: &State, p: &Palette) -> Option<(El, El)> {
    if !matches!(s.route, Route::FlightDetail(_)) || !s.flight_model_menu_open {
        return None;
    }
    let FlightDetailLoad::Ready(data) = &s.flight_detail else {
        return None;
    };

    let backdrop = el()
        .key("flight-model-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop(FLIGHT_MODEL_PICKER_KEY)
        .on_background_press(|s: &mut State| s.flight_model_menu_open = false);

    let current_id = data.flight.model_id;
    let mut list = col().w_full().shrink().min_h(0.0).scroll(ScrollSpec::default());
    for model in &data.models {
        let model_id = model.id;
        let selected = model_id == current_id;
        let check = if selected { "✓" } else { "" };
        list = list.child(
            row()
                .key(format!("flight-reassign-opt-{model_id}"))
                .w_full()
                .px(12.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .fill(Color::TRANSPARENT)
                .hover_fill(p.row_hover)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.reassign_flight_model(model_id))
                .child(text(check).font(CAPTION).color(p.sky).w(12.0))
                .child(
                    text(model.name.clone())
                        .font(if selected { BODY_MEDIUM } else { BODY })
                        .color(if selected { p.sky } else { p.foreground }),
                ),
        );
    }

    let menu = col()
        .key("flight-model-menu")
        .min_w(200.0)
        .max_w(320.0)
        .max_h(320.0)
        .py(4.0)
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .anchored_fit(FLIGHT_MODEL_PICKER_KEY, Side::Bottom, Align::Start, 4.0)
        .child(list);

    Some((backdrop, menu))
}
