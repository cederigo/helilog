//! Flight detail screen — matching Model Detail's top bar (`← BACK` + `⚙ SETTINGS`),
//! 220px editorial cover-photo hero banner (`Flight #N` + calm date bottom-left,
//! matching model / cell / battery pills bottom-right), 4-card KPI strip, Telemetry
//! chart with inline electrical peaks, and slide-over Flight Settings drawer.

use rune::{Align, Color, Cursor, El, ScrollSpec, Side, TextStyle, col, el, row, spacer, text};

use crate::format;
use crate::state::{FlightDetailData, FlightDetailLoad, Route, State};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::detail_chrome::{
    HERO_TITLE, banner_pill, cover_hero_banner, detail_top_bar, drawer_divider,
    drawer_section_label, kpi_card, photo_foreground, settings_drawer_overlay,
};
use crate::ui::telemetry_chart::telemetry_chart_card;
use crate::ui::theme::{self, BODY, BODY_MEDIUM, CAPTION, PARAGRAPH, Palette};

/// Key of the Assigned Model select trigger inside Flight Settings (anchored by
/// [`flight_model_dropdown_overlay`]).
const FLIGHT_MODEL_PICKER_KEY: &str = "flight-model-picker";

/// Calm tabular timestamp subtitle sitting directly below `Flight #N` on the hero banner,
/// matching Model Detail's `CAPTION` subtitle treatment.
const BANNER_DATE: TextStyle = CAPTION.features("'tnum' 1");

/// Top-level Flight Detail screen.
pub fn flight_detail_screen(s: &State, p: &Palette) -> El {
    match &s.flight_detail {
        FlightDetailLoad::Idle | FlightDetailLoad::Loading(_) => {
            centered_note(p, "Loading flight…", p.muted_foreground)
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
            .child(centered_note(p, &format!("Error: {msg}"), p.danger)),
        FlightDetailLoad::Ready(data) => flight_detail_ready(s, data, p),
    }
}

fn centered_note(p: &Palette, message: &str, color: Color) -> El {
    row()
        .w_full()
        .py(48.0)
        .center()
        .child(text(message.to_owned()).font(p.font(PARAGRAPH)).color(color))
}

fn flight_detail_ready(s: &State, data: &FlightDetailData, p: &Palette) -> El {
    let flight = &data.flight;

    let top_bar = detail_top_bar(
        p,
        "flight-back",
        |s: &mut State| s.flight_detail_back(),
        "flight-settings-open",
        data.merge_into_id.is_some(),
        |s: &mut State| s.open_flight_settings(),
    )
    .key("flight-detail-header");

    let mut page = col()
        .w_full()
        .gap(16.0)
        .child(top_bar)
        .child(hero_banner(data, p))
        .child(kpi_strip(data, p));

    if let Some(chart_card) = telemetry_chart_card(
        p,
        &data.telemetry,
        &s.flight_chart,
        flight.max_current,
        flight.min_voltage,
    ) {
        page = page.child(chart_card);
    }

    page
}

fn hero_banner(data: &FlightDetailData, p: &Palette) -> El {
    let flight = &data.flight;
    let has_cover = data.cover_image.is_some();

    let (title_color, date_color, pill_link_color, pill_fg) = if has_cover {
        let fg = photo_foreground();
        (fg, fg.alpha(0.82), p.photo_secondary(), fg)
    } else {
        (p.foreground, p.muted_foreground, p.secondary, p.foreground)
    };

    let bottom_left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            text(format!("Flight #{}", data.flight_number))
                .key("flight-hero-title")
                .font(p.font(HERO_TITLE))
                .color(title_color),
        )
        .child(
            text(format::flight_banner_timestamp(flight.date))
                .key("flight-hero-date")
                .font(p.font(BANNER_DATE))
                .color(date_color),
        );

    let model_name = if flight.model.name.is_empty() {
        format!("Model #{}", flight.model_id)
    } else {
        flight.model.name.clone()
    };
    let model_id = flight.model_id;

    let mut pills = row().center_y().gap(8.0).child(
        banner_pill(p, model_name, pill_link_color, has_cover, true)
            .key("flight-model-link")
            .on_press(move |s: &mut State| s.open_model_detail(model_id)),
    );

    if let Some(cells) = flight.cells_detected {
        pills = pills.child(
            banner_pill(p, format::cells(Some(cells)), pill_fg, has_cover, false)
                .key("flight-cells-pill"),
        );
    }

    if let Some(bat) = &flight.battery {
        let label = format!("{} ({} mAh)", bat.name, bat.capacity);
        pills = pills.child(
            banner_pill(p, label, pill_link_color, has_cover, true)
                .key("flight-battery-link")
                .on_press(|s: &mut State| s.route = Route::Batteries),
        );
    }

    cover_hero_banner(
        p,
        "flight-hero-banner",
        data.cover_image.as_ref(),
        p.secondary,
        bottom_left,
        Some(pills),
    )
}

fn kpi_strip(data: &FlightDetailData, p: &Palette) -> El {
    let flight = &data.flight;
    let charge_accent = if flight.charge_used.is_some() {
        p.primary
    } else {
        p.border
    };

    row()
        .key("flight-kpi-strip")
        .w_full()
        .gap(theme::GAP)
        .child(kpi_card(
            p,
            "flight-kpi-duration",
            "Duration",
            format::duration(flight.duration),
            None,
            p.secondary,
        ))
        .child(kpi_card(
            p,
            "flight-kpi-rpm",
            "Max RPM",
            format::rpm(flight.max_rpm),
            None,
            p.secondary,
        ))
        .child(kpi_card(
            p,
            "flight-kpi-power",
            "Max Power",
            format::power(flight.max_power),
            None,
            p.secondary,
        ))
        .child(kpi_card(
            p,
            "flight-kpi-charge",
            "Charge Used",
            format::charge(flight.charge_used),
            None,
            charge_accent,
        ))
}

// ---------------------------------------------------------------------------
// Root-mounted Flight Settings Slide-Over Drawer
// ---------------------------------------------------------------------------

/// Right-hand slide-over Flight Settings drawer for infrequent actions:
/// reassigning the flight to another model and merging with a preceding continuation flight.
pub fn flight_settings_drawer_overlay(s: &State, p: &Palette) -> Option<El> {
    if !matches!(s.route, Route::FlightDetail(_)) || !s.flight_settings_open {
        return None;
    }
    let FlightDetailLoad::Ready(data) = &s.flight_detail else {
        return None;
    };

    let body = col()
        .w_full()
        .gap(20.0)
        .child(drawer_model_section(s, data, p))
        .child(drawer_divider(p))
        .child(drawer_merge_section(s, data, p));

    Some(settings_drawer_overlay(
        p,
        "flight-settings-backdrop",
        "flight-settings-drawer",
        "flight-settings-close",
        "Flight Settings",
        |s: &mut State| s.close_flight_settings(),
        body,
    ))
}

fn drawer_model_section(s: &State, data: &FlightDetailData, p: &Palette) -> El {
    let selected_id = s.flight_reassign_target_id.unwrap_or(data.flight.model_id);
    let selected_name = data
        .models
        .iter()
        .find(|m| m.id == selected_id)
        .map(|m| m.name.clone())
        .unwrap_or_else(|| data.flight.model.name.clone());

    let can_pick = data.models.len() > 1 && !s.flight_reassign_busy;
    let chevron = if s.flight_model_menu_open { "▴" } else { "▾" };
    let picker_border = if s.flight_model_menu_open {
        p.secondary
    } else {
        p.border
    };

    let mut picker = row()
        .key(FLIGHT_MODEL_PICKER_KEY)
        .grow(1.0)
        .min_w(0.0)
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .fill(p.background)
        .border(1.0, picker_border)
        .radius(theme::RADIUS_CONTROL)
        .child(text(selected_name).font(p.font(BODY)).color(p.foreground))
        .child(spacer())
        .child(text(chevron).font(p.font(CAPTION)).color(p.muted_foreground));

    if can_pick {
        picker = picker
            .hover_fill(p.row_hover)
            .hover_border(p.secondary)
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut State| {
                s.flight_model_menu_open = !s.flight_model_menu_open;
            });
    } else {
        picker = picker.opacity(0.6);
    }

    let save_btn = if s.flight_reassign_busy {
        disabled_button(p, "Saving…", Variant::Primary).key("flight-model-save")
    } else if s.flight_reassign_can_submit() {
        button(p, "Save", Variant::Primary)
            .key("flight-model-save")
            .on_press(|s: &mut State| s.submit_flight_reassign())
    } else {
        disabled_button(p, "Save", Variant::Primary).key("flight-model-save")
    };

    let mut section = col()
        .key("flight-drawer-model-section")
        .w_full()
        .gap(8.0)
        .child(drawer_section_label(p, "Assigned Model", p.muted_foreground))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(picker)
                .child(save_btn),
        )
        .child(
            text("Reassign this flight if it was logged under a different model.")
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .wrap(),
        );

    if let Some(err) = &s.flight_reassign_error {
        section = section.child(
            text(err.clone())
                .key("flight-reassign-error")
                .font(p.font(CAPTION))
                .color(p.danger)
                .wrap(),
        );
    }

    section
}

/// Root-mounted select dropdown overlay for choosing the Assigned Model inside
/// Flight Settings (mounted above the drawer in `view.rs`).
pub fn flight_model_dropdown_overlay(s: &State, p: &Palette) -> Option<(El, El)> {
    if !matches!(s.route, Route::FlightDetail(_))
        || !s.flight_settings_open
        || !s.flight_model_menu_open
    {
        return None;
    }
    let FlightDetailLoad::Ready(data) = &s.flight_detail else {
        return None;
    };
    if data.models.is_empty() {
        return None;
    }

    let backdrop = el()
        .key("flight-model-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop(FLIGHT_MODEL_PICKER_KEY)
        .on_background_press(|s: &mut State| s.flight_model_menu_open = false);

    let selected_id = s.flight_reassign_target_id.unwrap_or(data.flight.model_id);
    let mut list = col().w_full().shrink().min_h(0.0).scroll(ScrollSpec::default());
    for model in &data.models {
        let model_id = model.id;
        let selected = model_id == selected_id;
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
                .on_press(move |s: &mut State| s.set_flight_reassign_target(model_id))
                .child(text(check).font(p.font(CAPTION)).color(p.secondary).w(12.0))
                .child(
                    text(model.name.clone())
                        .font(p.font(if selected { BODY_MEDIUM } else { BODY }))
                        .color(if selected { p.secondary } else { p.foreground }),
                ),
        );
    }

    let menu = col()
        .key("flight-model-menu")
        .min_w(220.0)
        .max_w(320.0)
        .max_h(280.0)
        .py(4.0)
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .anchored_fit(FLIGHT_MODEL_PICKER_KEY, Side::Bottom, Align::Start, 4.0)
        .child(list);

    Some((backdrop, menu))
}

fn drawer_merge_section(s: &State, data: &FlightDetailData, p: &Palette) -> El {
    let mut section = col()
        .key("flight-drawer-merge-section")
        .w_full()
        .gap(10.0);

    if data.merge_into_id.is_some() {
        section = section
            .child(
                row()
                    .center_y()
                    .gap(8.0)
                    .child(el().size(7.0, 7.0).radius(4.0).fill(p.secondary))
                    .child(drawer_section_label(
                        p,
                        "Merge With Previous Flight",
                        p.foreground,
                    )),
            )
            .child(
                text("This looks like the second half of the previous flight (same battery, brief motor-off pause). Merge them into one flight?")
                    .font(p.font(CAPTION))
                    .color(p.muted_foreground)
                    .wrap(),
            );

        if s.confirm_merge {
            let confirm_btn = if s.merge_busy {
                disabled_button(p, "Merging…", Variant::Primary).key("confirm-merge")
            } else {
                button(p, "Confirm merge", Variant::Primary)
                    .key("confirm-merge")
                    .on_press(|s: &mut State| s.merge_with_previous())
            };
            section = section.child(
                row()
                    .gap(8.0)
                    .pt(2.0)
                    .child(confirm_btn)
                    .child(
                        button(p, "Cancel", Variant::Ghost)
                            .key("cancel-merge")
                            .on_press(|s: &mut State| s.confirm_merge = false),
                    ),
            );
        } else {
            let trigger = if s.merge_busy {
                disabled_button(p, "Merging…", Variant::Outline).key("merge-previous")
            } else {
                button(p, "Merge with previous…", Variant::Outline)
                    .key("merge-previous")
                    .on_press(|s: &mut State| s.confirm_merge = true)
            };
            section = section.child(row().pt(2.0).child(trigger));
        }
    } else {
        section = section
            .child(drawer_section_label(p, "Merge Flight", p.muted_foreground))
            .child(
                text("No preceding continuation flight detected.")
                    .font(p.font(CAPTION))
                    .color(p.muted_foreground)
                    .wrap(),
            );
    }

    if let Some(err) = &s.merge_error {
        section = section.child(
            text(err.clone())
                .key("merge-error")
                .font(p.font(CAPTION))
                .color(p.danger)
                .wrap(),
        );
    }

    section
}
