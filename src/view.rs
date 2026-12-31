//! View function for the app shell: seamless custom window chrome over a fixed
//! left sidebar (`216px`) and a centered scrollable content column (`max-w-5xl`).
//! The sidebar, window drag strip, and notification rail stay pinned while only
//! the content pane scrolls. Under `rune dev`, edits to function bodies in this
//! file patch live without restarting.

use rune::{Cx, El, ScrollSpec, col, el, row, spacer, text};

use crate::format;
use crate::state::{DashboardData, DashboardLoad, DayFlightsLoad, Route, State};
use crate::ui::activity_heatmap::activity_heatmap_card;
use crate::ui::button::{Variant, button};
use crate::ui::card;
use crate::ui::flight_detail::{
    flight_detail_screen, flight_model_dropdown_overlay, flight_settings_drawer_overlay,
};
use crate::ui::flight_table::flight_table;
use crate::ui::flights_list::{flights_list_screen, flights_model_dropdown_overlay};
use crate::ui::import::import_screen;
use crate::ui::model_detail::{
    model_delete_target_dropdown_overlay, model_detail_screen, model_photo_lightbox_overlay,
    model_settings_drawer_overlay,
};
use crate::ui::nav::sidebar;
use crate::ui::notifications::notification_rail;
use crate::ui::settings::{
    settings_color_picker_overlay, settings_font_dropdown_overlay, settings_preset_dropdown_overlay,
    settings_screen,
};
use crate::ui::theme::{self, BODY_MEDIUM, CAPTION, H1, PARAGRAPH, Palette, SECTION};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let system_dark = cx.system_dark();
    let p = s.active_palette(system_dark);
    // Keep Rune's own-frame window controls (minimize/maximize/close) legible across
    // both dark and light HeliLog themes whenever the user switches appearance.
    cx.caption_color(p.foreground);

    let [safe_top, _, bottom, _] = cx.safe_area();
    let insets = cx.chrome_insets();
    let top = safe_top.max(insets.top);

    let mut content_pane = col()
        .key("content-pane")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.background);

    // Seamless custom titlebar drag band when Rune owns the window frame: gives
    // users a full-width drag surface and keeps caption buttons clear of banners
    // and page headers.
    let has_custom_chrome = insets.height > 0.0;
    if has_custom_chrome {
        content_pane = content_pane.child(
            el()
                .key("window-drag-strip")
                .w_full()
                .h(insets.height)
                .window_drag(),
        );
    }

    if let Some(rail) = notification_rail(s, &p) {
        content_pane = content_pane.child(rail);
    }

    let content_top_pad = if has_custom_chrome { 8.0 } else { 32.0 };

    // Only the content pane scrolls; the sidebar, drag band, and notification rail
    // stay pinned like native app chrome.
    content_pane = content_pane.child(
        col()
            .key("content-scroll")
            .w_full()
            .grow(1.0)
            .scroll(ScrollSpec::default())
            // `items_center` + `max_w` reproduce `main.max-w-5xl.mx-auto`.
            .child(
                col()
                    .w_full()
                    .items_center()
                    .child(
                        col()
                            .w_full()
                            .max_w(theme::CONTENT_MAX_W)
                            .px(24.0)
                            .pt(content_top_pad)
                            .pb(32.0 + bottom)
                            .child(screen(s, &p, system_dark)),
                    ),
            ),
    );

    let mut root = row()
        .w_full()
        .h_full()
        .fill(p.background)
        .pt(top)
        .child(sidebar(&p, s.route, insets).key("sidebar"))
        .child(el().w(1.0).h_full().fill(p.border).key("sidebar-sep"))
        .child(content_pane);

    if let Some((backdrop, menu)) = flights_model_dropdown_overlay(s, &p) {
        root = root.child(backdrop).child(menu);
    }
    if let Some(drawer) = model_settings_drawer_overlay(s, &p) {
        root = root.child(drawer);
    }
    if let Some(drawer) = flight_settings_drawer_overlay(s, &p) {
        root = root.child(drawer);
    }
    if let Some((backdrop, menu)) = flight_model_dropdown_overlay(s, &p) {
        root = root.child(backdrop).child(menu);
    }
    if let Some((backdrop, menu)) = model_delete_target_dropdown_overlay(s, &p) {
        root = root.child(backdrop).child(menu);
    }
    if let Some((backdrop, menu)) = settings_preset_dropdown_overlay(s, &p, system_dark) {
        root = root.child(backdrop).child(menu);
    }
    if let Some((backdrop, menu)) = settings_font_dropdown_overlay(s, &p) {
        root = root.child(backdrop).child(menu);
    }
    if let Some((backdrop, picker)) = settings_color_picker_overlay(s, &p, system_dark) {
        root = root.child(backdrop).child(picker);
    }
    if let Some(lightbox) = model_photo_lightbox_overlay(s, &p) {
        root = root.child(lightbox);
    }

    root
}

fn screen(s: &State, p: &Palette, system_dark: bool) -> El {
    match s.route {
        Route::Dashboard => dashboard(s, p).key("screen-dashboard"),
        Route::Flights => flights_list_screen(s, p).key("screen-flights"),
        Route::FlightDetail(id) => flight_detail_screen(s, p).key(format!("screen-flight-{id}")),
        Route::ModelDetail(id) => model_detail_screen(s, p).key(format!("screen-model-{id}")),
        Route::Import => import_screen(s, p).key("screen-import"),
        Route::Settings => settings_screen(s, p, system_dark).key("screen-settings"),
        _ => placeholder(s, p).key("screen-placeholder"),
    }
}

// ---------------------------------------------------------------------------
// Activity (home screen)
// ---------------------------------------------------------------------------

fn dashboard(s: &State, p: &Palette) -> El {
    let header = row()
        .w_full()
        .mb(28.0)
        .center_y()
        .child(text("Activity").font(p.font(H1)).color(p.foreground));

    let body: El = match &s.dashboard {
        DashboardLoad::Idle | DashboardLoad::Loading => {
            centered_note(p, "Loading activity…", p.muted_foreground)
        }
        DashboardLoad::Error(msg) => col()
            .w_full()
            .gap(12.0)
            .child(centered_note(p, &format!("Error: {msg}"), p.danger))
            .child(
                button(p, "Retry", Variant::Outline)
                    .on_press(|s: &mut State| s.refresh_dashboard()),
            ),
        DashboardLoad::Ready(data) => dashboard_ready(s, data, p),
    };

    col().w_full().child(header).child(body)
}

/// `py-12 text-center` paragraph used by the web's loading/error states.
fn centered_note(p: &Palette, message: &str, color: rune::Color) -> El {
    row()
        .w_full()
        .py(48.0)
        .center()
        .child(text(message.to_owned()).font(p.font(PARAGRAPH)).color(color))
}

fn dashboard_ready(s: &State, data: &DashboardData, p: &Palette) -> El {
    let stats = &data.stats;
    let streaks = data.activity.streaks;

    let stat_cards = row()
        .key("stat-cards")
        .w_full()
        .gap(theme::GAP)
        .mb(24.0)
        .child(stat_tile(p, "Total Flights", stats.total_flights.to_string()))
        .child(stat_tile(p, "Total Hours", format::hours(stats.total_hours)))
        .child(stat_tile(p, "Flights This Month", stats.flights_this_month.to_string()))
        .child(
            card::streak_stat_card(p, streaks.current_days, streaks.best_days)
                .key("stat-streak")
                .grow(1.0),
        );

    col()
        .w_full()
        .child(stat_cards)
        .child(
            activity_heatmap_card(p, &data.activity, &s.dashboard_activity)
                .mb(16.0),
        )
        .child(selected_day_flights_card(s, data, p).key("day-flights-card"))
}

/// One equal-width stat tile (`grid-cols-4` cells).
fn stat_tile(p: &Palette, label: &str, value: String) -> El {
    card::stat_card(p, label, &value).grow(1.0)
}

/// Unified flight table below the activity heatmap showing flights for the selected day
/// (auto-populated with the most recent active day by default).
fn selected_day_flights_card(s: &State, data: &DashboardData, p: &Palette) -> El {
    let selected_date = s.dashboard_activity.selected_date;
    let latest_date = data.activity.latest_active_date;

    let title = match selected_date {
        Some(date) => format!("FLIGHTS ON {}", format::naive_date_long(date).to_uppercase()),
        None => "FLIGHTS".to_owned(),
    };

    let (summary_caption, body): (Option<String>, El) = match &s.dashboard_day_flights {
        DayFlightsLoad::Loading(_) => (
            None,
            row()
                .w_full()
                .py(32.0)
                .center()
                .child(
                    text("Loading flights…")
                        .font(p.font(theme::BODY))
                        .color(p.muted_foreground),
                ),
        ),
        DayFlightsLoad::Error(msg) => (
            None,
            row()
                .w_full()
                .py(32.0)
                .center()
                .child(text(format!("Error: {msg}")).font(p.font(theme::BODY)).color(p.danger)),
        ),
        DayFlightsLoad::Ready(date, flights) => {
            if flights.is_empty() {
                (
                    None,
                    row()
                        .w_full()
                        .py(32.0)
                        .center()
                        .child(
                            text(format!(
                                "No flights logged on {}",
                                format::naive_date_long(*date)
                            ))
                            .font(p.font(theme::BODY))
                            .color(p.muted_foreground),
                        ),
                )
            } else {
                let total_sec: i64 = flights.iter().map(|f| f.duration).sum();
                let count_word = if flights.len() == 1 { "flight" } else { "flights" };
                let caption = format!(
                    "{} {count_word} · {}",
                    flights.len(),
                    format::total_duration(total_sec)
                );
                (Some(caption), flight_table(p, flights))
            }
        }
        DayFlightsLoad::Idle => (
            None,
            row()
                .w_full()
                .py(32.0)
                .center()
                .child(
                    text("No flights logged yet")
                        .font(p.font(theme::BODY))
                        .color(p.muted_foreground),
                ),
        ),
    };

    let mut actions = row().center_y().gap(16.0);
    if latest_date.is_some() && selected_date != latest_date {
        actions = actions.child(
            text("Latest")
                .key("jump-latest-day")
                .font(p.font(CAPTION))
                .color(p.secondary)
                .cursor(rune::Cursor::Pointer)
                .on_press(|s: &mut State| s.select_latest_activity_day()),
        );
    }
    actions = actions.child(
        text("View All")
            .key("view-all-flights")
            .font(p.font(CAPTION))
            .color(p.secondary)
            .cursor(rune::Cursor::Pointer)
            .on_press(|s: &mut State| s.open_flights()),
    );

    let mut header = row()
        .w_full()
        .px(24.0)
        .pt(16.0)
        .pb(8.0)
        .center_y()
        .gap(12.0)
        .child(text(title).font(p.font(SECTION)).color(p.muted_foreground));
    if let Some(caption) = summary_caption {
        header = header.child(
            text(caption)
                .font(p.font(BODY_MEDIUM.features("'tnum' 1")))
                .color(p.foreground),
        );
    }
    header = header.child(spacer()).child(actions);

    card::card(p, false).child(header).child(body)
}

// ---------------------------------------------------------------------------
// Placeholder for screens not yet implemented
// ---------------------------------------------------------------------------

fn placeholder(s: &State, p: &Palette) -> El {
    col()
        .grow(1.0)
        .gap(12.0)
        .child(text(s.route.title()).font(p.font(H1)).color(p.foreground))
        .child(
            text("This screen is not implemented yet.")
                .font(p.font(theme::BODY))
                .color(p.muted_foreground),
        )
        .child(
            button(p, "Back to Activity", Variant::Outline)
                .on_press(|s: &mut State| s.route = Route::Dashboard),
        )
}