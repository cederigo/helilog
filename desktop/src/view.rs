//! View function for the app shell: a fixed top navigation over a centered content
//! column (`max-w-5xl`), with the cards mirroring `apps/frontend/src/App.tsx` +
//! `Dashboard.tsx`. The nav stays pinned while only the content pane scrolls, so the
//! app feels like a native desktop window rather than a scrolling web page.
//! Under `rune dev`, edits to function bodies in this file patch live without restarting.

use rune::{Cx, El, ScrollSpec, col, el, row, text};

use crate::db::flights::Flight;
use crate::format;
use crate::state::{DashboardData, DashboardLoad, Route, State};
use crate::ui::button::{Variant, button};
use crate::ui::card;
use crate::ui::flight_table::flight_table;
use crate::ui::import::import_screen;
use crate::ui::nav::top_nav;
use crate::ui::palette;
use crate::ui::theme::{self, Palette, H1, PARAGRAPH};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let p = palette();
    let [top, _, bottom, _] = cx.safe_area();

    col()
        .w_full()
        .h_full()
        .fill(p.background)
        .pt(top)
        .child(top_nav(&p))
        .child(el().w_full().h(1.0).fill(p.border))
        // Only the content pane scrolls; the nav stays pinned like native app chrome.
        .child(
            col()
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
                                .py(32.0)
                                .pb(32.0 + bottom)
                                .child(screen(s, &p)),
                        ),
                ),
        )
}

fn screen(s: &State, p: &Palette) -> El {
    match s.route {
        Route::Dashboard => dashboard(s, p),
        Route::Import => import_screen(s, p),
        _ => placeholder(s, p),
    }
}

// ---------------------------------------------------------------------------
// Dashboard
// ---------------------------------------------------------------------------

fn dashboard(s: &State, p: &Palette) -> El {
    let header = row()
        .w_full()
        .mb(32.0)
        .center_y()
        .justify_between()
        .child(text("Dashboard").font(H1).color(p.foreground))
        .child(
            button(p, "Log flight", Variant::Primary)
                .key("log-flight")
                .on_press(|s: &mut State| s.open_import()),
        );

    let body: El = match &s.dashboard {
        DashboardLoad::Idle | DashboardLoad::Loading => {
            centered_note("Loading dashboard…", p.muted_foreground)
        }
        DashboardLoad::Error(msg) => col()
            .w_full()
            .gap(12.0)
            .child(centered_note(&format!("Error: {msg}"), p.punch))
            .child(
                button(p, "Retry", Variant::Outline)
                    .on_press(|s: &mut State| s.refresh_dashboard()),
            ),
        DashboardLoad::Ready(data) => dashboard_ready(data, p),
    };

    col().w_full().child(header).child(body)
}

/// `py-12 text-center` paragraph used by the web's loading/error states.
fn centered_note(message: &str, color: rune::Color) -> El {
    row()
        .w_full()
        .py(48.0)
        .center()
        .child(text(message.to_owned()).font(PARAGRAPH).color(color))
}

fn dashboard_ready(data: &DashboardData, p: &Palette) -> El {
    let stats = &data.stats;

    let stat_cards = row()
        .key("stat-cards")
        .w_full()
        .gap(theme::GAP)
        .mb(24.0)
        .child(stat_tile(p, "Total Flights", stats.total_flights.to_string()))
        .child(stat_tile(p, "Total Hours", format::hours(stats.total_hours)))
        .child(stat_tile(p, "Avg Duration", format::avg_duration_minutes(stats.average_duration)))
        .child(stat_tile(p, "Flights This Month", stats.flights_this_month.to_string()));

    let mut cards = vec![stat_cards];

    if !stats.top_models.is_empty() {
        cards.push(
            card::list_card(
                p,
                "Most Flown (Top 5)",
                None,
                stats
                    .top_models
                    .iter()
                    .enumerate()
                    .map(|(i, model)| {
                        ranked_row(p, i + 1, &model.name, model.flight_count, Route::Models)
                            .key(format!("model-{}", model.id))
                    })
                    .collect(),
            )
            .key("top-models")
            .mb(16.0),
        );
    }

    // The db sorts most-used first; unused packs (usage == None) are skipped, like the web.
    let top_batteries: Vec<_> = data
        .batteries
        .iter()
        .filter(|battery| battery.usage.is_some())
        .take(5)
        .collect();
    if !top_batteries.is_empty() {
        cards.push(
            card::list_card(
                p,
                "Most-used Batteries (Top 5)",
                Some(view_all(p, Route::Batteries)),
                top_batteries
                    .iter()
                    .enumerate()
                    .map(|(i, battery)| {
                        let flights = battery.usage.as_ref().map_or(0, |usage| usage.flight_count);
                        ranked_row(p, i + 1, &battery.battery.name, flights, Route::Batteries)
                            .key(format!("battery-{}", battery.battery.id))
                    })
                    .collect(),
            )
            .key("top-batteries")
            .mb(16.0),
        );
    }

    cards.push(recent_flights_card(&data.recent_flights, p).key("recent-flights"));

    col().w_full().children(cards)
}

/// One equal-width stat tile (`grid-cols-4` cells).
fn stat_tile(p: &Palette, label: &str, value: String) -> El {
    card::stat_card(p, label, &value).grow(1.0)
}

/// Ranked list row whose name links to `route`, like the web's model/battery links.
fn ranked_row(p: &Palette, rank: usize, name: &str, count: i64, route: Route) -> El {
    card::rank_row(
        p,
        rank,
        card::link_name(p, name).on_press(move |s: &mut State| s.route = route),
        &card::flights_caption(count),
    )
}

/// The small sky-colored "View All" header action.
fn view_all(p: &Palette, route: Route) -> El {
    text("View All")
        .font(theme::CAPTION)
        .color(p.sky)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State| s.route = route)
}

fn recent_flights_card(flights: &[Flight], p: &Palette) -> El {
    let body: El = if flights.is_empty() {
        row()
            .w_full()
            .py(32.0)
            .center()
            .child(
                text("No recent flights")
                    .font(theme::BODY)
                    .color(p.muted_foreground),
            )
    } else {
        flight_table(p, flights)
    };

    card::card(p, false)
        .child(card::card_header(
            p,
            "Recent Flights",
            Some(view_all(p, Route::Flights)),
        ))
        .child(body)
}

// ---------------------------------------------------------------------------
// Not-implemented placeholder (keeps the connection test reachable until Settings exists)
// ---------------------------------------------------------------------------

fn placeholder(s: &State, p: &Palette) -> El {
    col()
        .grow(1.0)
        .gap(12.0)
        .child(text(s.route.title()).font(H1).color(p.foreground))
        .child(
            text(&s.config.api_base_url)
                .font(theme::CAPTION.mono())
                .color(p.muted_foreground),
        )
        .child(connection_row(s, p))
}

fn connection_row(s: &State, p: &Palette) -> El {
    let status = match &s.ping {
        None => "Not tested yet".to_owned(),
        Some(Ok(count)) => format!("Connected — {count} model(s)"),
        Some(Err(err)) => format!("Failed: {err}"),
    };
    row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(
            button(p, "Test connection", Variant::Primary)
                .on_press(|s: &mut State| s.test_connection()),
        )
        .child(
            text(status).font(theme::BODY).color(if s.ping.as_ref().is_some_and(Result::is_err) {
                p.punch
            } else {
                p.muted_foreground
            }),
        )
}