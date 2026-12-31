//! Fixed-width left sidebar navigation shell:
//! - Flat canvas (`p.background`) separated from the content pane by a hairline
//! - Compact `44×44` theme-adaptive TX15 brand logo + `HELILOG` wordmark at top
//! - Minimal icon-accent-only navigation (`Activity`, `Flights`, `Models`, `Batteries`)
//! - Primary `+ Log Flight` CTA pinned above `Settings` in the bottom footer

use rune::{ChromeInsets, Color, Cursor, El, Icon, TextStyle, col, el, icon, row, spacer, text};

use crate::state::{Route, State};

use super::logo::brand_logo;
use super::theme::{self, BODY_BOLD, BODY_MEDIUM, BUTTON, Palette};

/// Fixed sidebar width in logical points.
pub const SIDEBAR_W: f32 = 216.0;

/// Compact sidebar wordmark (`16px` black uppercase, generous tracking).
const SIDEBAR_WORDMARK: TextStyle = TextStyle::new(16.0, 900.0).tracking(2.4);

/// Subtle brand subtitle (`11px` regular).
const SIDEBAR_SUBTITLE: TextStyle = TextStyle::new(11.0, 400.0);

static ICON_ACTIVITY: Icon = Icon {
    name: "nav-activity",
    view: 24.0,
    body: r#"<polyline points="22 12 18 12 15 21 9 3 6 12 2 12" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static ICON_FLIGHTS: Icon = Icon {
    name: "nav-flights",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M8 6h13"/><path d="M8 12h13"/><path d="M8 18h13"/><circle cx="4" cy="6" r="1"/><circle cx="4" cy="12" r="1"/><circle cx="4" cy="18" r="1"/></g>"#,
};

static ICON_MODELS: Icon = Icon {
    name: "nav-models",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7h18"/><path d="M12 7v4"/><path d="M6 13c0-1.5 2-2.5 5-2.5h4c2.5 0 4 1.2 4 2.8S17.5 16 15 16H9.5L4 14.5"/><path d="M4 12.5v4"/><path d="M9 19h8"/><path d="M11 16v3"/><path d="M15 16v3"/></g>"#,
};

static ICON_BATTERIES: Icon = Icon {
    name: "nav-batteries",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="7" width="17" height="10" rx="1.5"/><path d="M22 10v4"/><path d="M7 10v4"/><path d="M11 10v4"/></g>"#,
};

static ICON_SETTINGS: Icon = Icon {
    name: "nav-settings",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l-.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09c-.66 0-1.25.4-1.51 1z"/></g>"#,
};

static ICON_PLUS: Icon = Icon {
    name: "nav-plus",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14"/><path d="M5 12h14"/></g>"#,
};

/// Fixed-width left sidebar without its right hairline (the shell places a 1px
/// vertical divider beside it).
pub fn sidebar(p: &Palette, active: Route, insets: ChromeInsets) -> El {
    let mut rail = col()
        .w(SIDEBAR_W)
        .h_full()
        .fill(p.background);

    // On macOS or Linux desktops with left-aligned window buttons, keep a clean
    // draggable clearance band above the brand header so OS controls never overlap
    // the square logo.
    if insets.leading > 0.0 {
        let drag_h = insets.height.max(36.0);
        rail = rail.child(
            el()
                .key("sidebar-chrome-clearance")
                .w_full()
                .h(drag_h)
                .window_drag(),
        );
    }

    let brand_header = row()
        .key("nav-logo")
        .w_full()
        .px(14.0)
        .pt(if insets.leading > 0.0 { 4.0 } else { 14.0 })
        .pb(14.0)
        .center_y()
        .gap(12.0)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| s.navigate_top_level(Route::Dashboard))
        .child(brand_logo(p, 44.0).key("brand-square-logo"))
        .child(
            col()
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("HELILOG")
                        .font(p.font(SIDEBAR_WORDMARK))
                        .color(p.primary_text),
                )
                .child(
                    text("Flight Logbook")
                        .font(p.font(SIDEBAR_SUBTITLE))
                        .color(p.muted_foreground),
                ),
        );

    let primary_nav = col()
        .key("sidebar-primary-nav")
        .w_full()
        .py(10.0)
        .gap(2.0)
        .child(nav_item(
            p,
            Route::Dashboard,
            &ICON_ACTIVITY,
            is_nav_active(active, Route::Dashboard),
        ))
        .child(nav_item(
            p,
            Route::Flights,
            &ICON_FLIGHTS,
            is_nav_active(active, Route::Flights),
        ))
        .child(nav_item(
            p,
            Route::Models,
            &ICON_MODELS,
            is_nav_active(active, Route::Models),
        ))
        .child(nav_item(
            p,
            Route::Batteries,
            &ICON_BATTERIES,
            is_nav_active(active, Route::Batteries),
        ));

    // Pinned primary CTA above Settings so "Log flight" is always one click away
    // without competing with the top-level nav right below the logo.
    let log_flight_cta = col()
        .key("sidebar-log-flight-wrap")
        .w_full()
        .px(12.0)
        .py(12.0)
        .child(
            row()
                .key("log-flight")
                .w_full()
                .h(34.0)
                .px(12.0)
                .center()
                .gap(7.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(p.primary)
                .hover_fill(p.primary_hover())
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| s.open_import())
                .child(icon(&ICON_PLUS, 14.0).color(p.primary_foreground))
                .child(
                    text("LOG FLIGHT")
                        .font(p.font(BUTTON))
                        .color(p.primary_foreground),
                ),
        );

    let footer = col()
        .key("sidebar-footer")
        .w_full()
        .py(8.0)
        .child(nav_item(
            p,
            Route::Settings,
            &ICON_SETTINGS,
            is_nav_active(active, Route::Settings),
        ));

    rail.child(brand_header)
        .child(el().w_full().h(1.0).fill(p.border).key("sidebar-brand-sep"))
        .child(primary_nav)
        .child(spacer().window_drag())
        .child(log_flight_cta)
        .child(el().w_full().h(1.0).fill(p.border).key("sidebar-footer-sep"))
        .child(footer)
}

/// True when `target` is the active sidebar section for the current `route`
/// (including nested detail screens such as `FlightDetail` → `Flights` and
/// `ModelDetail` → `Models`).
fn is_nav_active(current: Route, target: Route) -> bool {
    match target {
        Route::Dashboard => current == Route::Dashboard,
        Route::Flights => matches!(current, Route::Flights | Route::FlightDetail(_)),
        Route::Models => matches!(current, Route::Models | Route::ModelDetail(_)),
        Route::Batteries => current == Route::Batteries,
        Route::Settings => current == Route::Settings,
        _ => current == target,
    }
}

/// Minimal (icon-accent-only) navigation row: transparent at rest, subtle hover
/// wash, active state highlighted by primary icon color + foreground label.
fn nav_item(p: &Palette, target: Route, glyph: &'static Icon, active: bool) -> El {
    let icon_color = if active { p.primary_text } else { p.muted_foreground };
    let label_color = if active { p.foreground } else { p.muted_foreground };
    let label_font = if active { BODY_BOLD } else { BODY_MEDIUM };

    row()
        .key(format!("nav-{}", target.title().to_lowercase()))
        .w_full()
        .h(34.0)
        .px(14.0)
        .center_y()
        .gap(10.0)
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.navigate_top_level(target))
        .child(icon(glyph, 16.0).color(icon_color))
        .child(text(target.title()).font(p.font(label_font)).color(label_color))
}
