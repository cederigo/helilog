//! "View All Flights" screen — port of `apps/frontend/src/components/FlightList.tsx`:
//! header with total count, search + model filter dropdown + Clear action,
//! sortable paginated [`FlightTable`], empty states, and Previous/Next pagination.

use rune::{
    Align, Color, Cursor, El, ScrollSpec, Side, Tx, col, el, row, spacer, text, text_input,
};

use crate::db::models::ModelRef;
use crate::state::{FlightsListData, FlightsListLoad, Route, State};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
use crate::ui::flight_table::{FlightTableOptions, flight_table_with};
use crate::ui::table::hairline;
use crate::ui::theme::{self, BODY, BODY_MEDIUM, CAPTION, H1, PARAGRAPH, Palette};

/// Key of the model filter trigger button (anchored by [`flights_model_dropdown_overlay`]).
const MODEL_FILTER_KEY: &str = "flights-model-filter";

/// Top-level Flights list screen.
pub fn flights_list_screen(s: &State, p: &Palette) -> El {
    match &s.flights_list {
        FlightsListLoad::Idle | FlightsListLoad::Loading => {
            centered_note("Loading flights…", p.muted_foreground)
        }
        FlightsListLoad::Error(msg) => col()
            .w_full()
            .gap(12.0)
            .child(centered_note(&format!("Error: {msg}"), p.punch))
            .child(
                row().w_full().center().child(
                    button(p, "Retry", Variant::Outline)
                        .key("flights-retry")
                        .on_press(|s: &mut State| s.refresh_flights_list()),
                ),
            ),
        FlightsListLoad::Ready(data) => flights_list_ready(s, data, p),
    }
}

/// Root-mounted overlay for the model filter dropdown (dismiss backdrop + anchored menu)
/// so it escapes the scroll container's clip and renders reliably on every platform.
pub fn flights_model_dropdown_overlay(s: &State, p: &Palette) -> Option<(El, El)> {
    if s.route != Route::Flights || !s.flights_model_menu_open {
        return None;
    }
    let FlightsListLoad::Ready(data) = &s.flights_list else {
        return None;
    };

    let backdrop = el()
        .key("flights-model-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop(MODEL_FILTER_KEY)
        .on_background_press(|s: &mut State| s.flights_model_menu_open = false);

    let mut list = col().w_full().shrink().min_h(0.0).scroll(ScrollSpec::default());
    list = list.child(model_option_row(
        p,
        "flights-model-opt-all",
        "All models",
        s.flights_model_filter.is_none(),
        None,
    ));
    for model in &data.models {
        let selected = s.flights_model_filter == Some(model.id);
        list = list.child(model_option_row(
            p,
            &format!("flights-model-opt-{}", model.id),
            &model.name,
            selected,
            Some(model.id),
        ));
    }

    let menu = col()
        .key("flights-model-menu")
        .min_w(200.0)
        .max_w(320.0)
        .max_h(320.0)
        .py(4.0)
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .anchored_fit(MODEL_FILTER_KEY, Side::Bottom, Align::Start, 4.0)
        .child(list);

    Some((backdrop, menu))
}

fn model_option_row(
    p: &Palette,
    key: &str,
    label: &str,
    selected: bool,
    model_id: Option<i64>,
) -> El {
    let check = if selected { "✓" } else { "" };
    row()
        .key(key.to_owned())
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.set_flights_model_filter(model_id))
        .child(
            text(check)
                .font(CAPTION)
                .color(p.sky)
                .w(12.0),
        )
        .child(
            text(label.to_owned())
                .font(if selected { BODY_MEDIUM } else { BODY })
                .color(if selected { p.sky } else { p.foreground }),
        )
}

fn centered_note(message: &str, color: rune::Color) -> El {
    row()
        .w_full()
        .py(48.0)
        .center()
        .child(text(message.to_owned()).font(PARAGRAPH).color(color))
}

fn flights_list_ready(s: &State, data: &FlightsListData, p: &Palette) -> El {
    let page = &data.page;
    let has_filters = s.flights_has_filters();

    let count_label = format!(
        "{} {}",
        page.total,
        if page.total == 1 { "flight" } else { "flights" }
    );

    let header = row()
        .key("flights-header")
        .w_full()
        .mb(24.0)
        .center_y()
        .justify_between()
        .child(text("Flights").font(H1).color(p.foreground))
        .child(
            text(count_label)
                .font(BODY)
                .color(p.muted_foreground)
                .key("flights-total-count"),
        );

    let filters = filters_bar(s, &data.models, page.page, p);

    let table_body: El = if page.flights.is_empty() {
        empty_state(p, has_filters)
    } else {
        flight_table_with(
            p,
            &page.flights,
            FlightTableOptions {
                hide_model: false,
                sort: Some((s.flights_sort_by, s.flights_sort_order)),
            },
        )
    };

    let mut table_card = card::card(p, false)
        .key("flights-table-card")
        .child(table_body);

    if page.total_pages > 1 {
        table_card = table_card
            .child(hairline(p).key("flights-pagination-sep"))
            .child(pagination_bar(p, page.page, page.total_pages));
    }

    col()
        .w_full()
        .child(header)
        .child(filters)
        .child(table_card)
}

fn filters_bar(s: &State, models: &[ModelRef], current_page: i64, p: &Palette) -> El {
    let search_input = row()
        .key("flights-search-box")
        .w(256.0)
        .h(36.0)
        .px(12.0)
        .center_y()
        .fill(p.background)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CONTROL)
        .cursor(Cursor::Text)
        .on_background_press(|_s: &mut State, tx: &mut Tx| tx.focus("flights-search", true))
        .child(
            text_input(&s.flights_search, BODY.lh(18.0))
                .key("flights-search")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(p.foreground)
                .placeholder("Search by model…", p.muted_foreground)
                .on_edit(|s: &mut State| &mut s.flights_search)
                .on_submit(|s: &mut State, _tx: &mut Tx| s.ensure_flights_list_synced()),
        );

    let model_picker = model_filter_picker(s, models, p);

    let mut bar = row()
        .key("flights-filters")
        .w_full()
        .mb(16.0)
        .center_y()
        .gap(8.0)
        .child(search_input)
        .child(model_picker);

    if s.flights_has_filters() || current_page > 1 {
        bar = bar.child(
            button(p, "Clear", Variant::Ghost)
                .key("flights-clear-filters")
                .on_press(|s: &mut State| s.clear_flights_filters()),
        );
    }

    bar
}

/// Model filter trigger button; opening mounts [`flights_model_dropdown_overlay`] at root.
fn model_filter_picker(s: &State, models: &[ModelRef], p: &Palette) -> El {
    let selected_label = s
        .flights_model_filter
        .and_then(|id| models.iter().find(|m| m.id == id))
        .map(|m| m.name.clone())
        .unwrap_or_else(|| "All models".to_owned());

    let border_color = if s.flights_model_menu_open { p.sky } else { p.border };
    let chevron = if s.flights_model_menu_open { "▴" } else { "▾" };

    row()
        .key(MODEL_FILTER_KEY)
        .h(36.0)
        .min_w(168.0)
        .px(12.0)
        .gap(12.0)
        .center_y()
        .fill(p.background)
        .hover_fill(p.row_hover)
        .border(1.0, border_color)
        .hover_border(p.sky)
        .radius(theme::RADIUS_CONTROL)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| {
            s.flights_model_menu_open = !s.flights_model_menu_open;
        })
        .child(text(selected_label).font(BODY).color(p.foreground))
        .child(spacer())
        .child(text(chevron).font(CAPTION).color(p.muted_foreground))
}

fn empty_state(p: &Palette, has_filters: bool) -> El {
    let mut inner = col().w_full().py(32.0).items_center().gap(12.0);
    if has_filters {
        inner = inner.child(
            text("No flights match your filters")
                .font(BODY)
                .color(p.muted_foreground),
        );
    } else {
        inner = inner
            .child(
                text("No flights logged yet")
                    .font(BODY)
                    .color(p.muted_foreground),
            )
            .child(
                button(p, "Log flight", Variant::Primary)
                    .key("flights-empty-log")
                    .on_press(|s: &mut State| s.open_import()),
            );
    }
    inner
}

fn pagination_bar(p: &Palette, page: i64, total_pages: i64) -> El {
    let prev_btn = if page <= 1 {
        disabled_button(p, "Previous", Variant::Outline).key("flights-prev-page")
    } else {
        button(p, "Previous", Variant::Outline)
            .key("flights-prev-page")
            .on_press(move |s: &mut State| s.set_flights_page(page - 1))
    };
    let next_btn = if page >= total_pages {
        disabled_button(p, "Next", Variant::Outline).key("flights-next-page")
    } else {
        button(p, "Next", Variant::Outline)
            .key("flights-next-page")
            .on_press(move |s: &mut State| s.set_flights_page(page + 1))
    };

    row()
        .key("flights-pagination")
        .w_full()
        .px(16.0)
        .py(12.0)
        .center_y()
        .justify_between()
        .child(
            text(format!("Page {page} of {total_pages}"))
                .font(CAPTION)
                .color(p.muted_foreground),
        )
        .child(row().gap(8.0).child(prev_btn).child(next_btn))
}
