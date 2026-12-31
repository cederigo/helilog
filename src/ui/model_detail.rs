//! Model detail screen — editorial cover-photo hero banner, 4-card KPI strip,
//! Flights table, slide-over Model Settings drawer (rename, photos + cover picker,
//! import aliases, and in-drawer transfer/delete), and photo lightbox.

use rune::{
    Align, Color, Cursor, El, FileDialogOptions, ScrollSpec, Side, SurfaceFit, TextStyle, Tx, col,
    el, row, spacer, text,
};

use crate::db::import_rules::ModelImportRule;
use crate::db::models::PHOTO_EXTENSIONS;
use crate::format;
use crate::state::{
    ModelDeleteMode, ModelDetailData, ModelDetailLoad, ModelPhotoItem, Route, State,
};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
use crate::ui::detail_chrome::{
    HERO_TITLE, PILL_TEXT, banner_pill, cover_hero_banner, detail_top_bar, drawer_divider,
    drawer_section_label, kpi_card, photo_border, photo_foreground, settings_drawer_overlay,
};
use crate::ui::flight_table::{FlightTableOptions, flight_table_with};
use crate::ui::input::TextInput;
use crate::ui::theme::{self, BODY, BODY_BOLD, BODY_MEDIUM, CAPTION, PARAGRAPH, Palette};

/// Emphasized caption for compact badges and inline confirmation actions.
const CAPTION_BOLD: TextStyle = TextStyle::new(12.0, 600.0);

/// Tiny uppercase pill text for the `COVER` badge over photo thumbnails.
const COVER_BADGE: TextStyle = TextStyle::new(10.0, 700.0).tracking(0.8);

/// Key of the transfer-target model picker button inside the Delete Model flow.
const DELETE_TARGET_PICKER_KEY: &str = "model-delete-target-picker";

/// Top-level Model Detail screen.
pub fn model_detail_screen(s: &State, p: &Palette) -> El {
    match &s.model_detail {
        ModelDetailLoad::Idle | ModelDetailLoad::Loading(_) => {
            centered_note(p, "Loading…", p.muted_foreground)
        }
        ModelDetailLoad::Error(msg) => col()
            .w_full()
            .gap(16.0)
            .child(
                row().w_full().center_y().child(
                    button(p, "← Back", Variant::Ghost)
                        .key("model-back")
                        .on_press(|s: &mut State| s.model_detail_back()),
                ),
            )
            .child(centered_note(p, &format!("Error: {msg}"), p.danger)),
        ModelDetailLoad::Ready(data) => model_detail_ready(s, data, p),
    }
}

fn centered_note(p: &Palette, message: &str, color: Color) -> El {
    row()
        .w_full()
        .py(48.0)
        .center()
        .child(text(message.to_owned()).font(p.font(PARAGRAPH)).color(color))
}

fn model_detail_ready(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let top_bar = detail_top_bar(
        p,
        "model-back",
        |s: &mut State| s.model_detail_back(),
        "model-settings-open",
        false,
        |s: &mut State| s.open_model_settings(),
    )
    .key("model-detail-header");

    let mut page = col()
        .w_full()
        .gap(16.0)
        .child(top_bar)
        .child(hero_banner(s, data, p));

    if let Some(err) = &s.model_photo_error
        && !s.model_settings_open
    {
        page = page.child(
            text(err.clone())
                .key("model-photo-error-inline")
                .font(p.font(CAPTION))
                .color(p.danger)
                .wrap(),
        );
    }

    page.child(kpi_strip(data, p))
        .child(flights_card(data, p).key("model-flights-card"))
}

// ---------------------------------------------------------------------------
// Editorial Cover Hero Banner (220px with cover photo, compact card when 0)
// ---------------------------------------------------------------------------

fn hero_banner(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let model = &data.model;
    let first_flown = data.flights.iter().map(|f| f.date).min();
    let has_cover = data.cover_image.is_some();

    let subtitle = match first_flown {
        Some(first) => format!(
            "In service {} · Maiden {}",
            format::model_age_short(first),
            format::month_year(first)
        ),
        None => "No flights logged yet".to_owned(),
    };

    let (title_color, sub_color) = if has_cover {
        let fg = photo_foreground();
        (fg, fg.alpha(0.82))
    } else {
        (p.foreground, p.muted_foreground)
    };

    let bottom_left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(text(&model.name).font(p.font(HERO_TITLE)).color(title_color))
        .child(text(subtitle).font(p.font(CAPTION)).color(sub_color));

    let bottom_right = hero_photo_controls(s, data, p);

    let mut banner = cover_hero_banner(
        p,
        "model-hero-banner",
        data.cover_image.as_ref(),
        p.secondary,
        bottom_left,
        Some(bottom_right),
    )
    .on_drop_files(|s: &mut State, paths, _tx| s.upload_model_photos(paths.to_vec()))
    .on_drop_hover(|s: &mut State, over, _tx| s.model_photo_hover = over);

    if let Some(cover_photo) = data.photos.first() {
        let cover_id = cover_photo.photo.id;
        banner = banner
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.open_photo_lightbox(cover_id));
    }

    if s.model_photo_hover {
        let drop_overlay = col()
            .key("model-hero-drop-overlay")
            .w_full()
            .h_full()
            .center()
            .gap(4.0)
            .fill(p.background.alpha(0.84))
            .border(1.5, p.secondary)
            .border_dash(6.0, 4.0)
            .radius(theme::RADIUS_CARD)
            .absolute(0.0, 0.0)
            .child(
                text(format!("Drop photos to add to {}", model.name))
                    .font(p.font(BODY_MEDIUM))
                    .color(p.secondary),
            )
            .child(
                text("PNG, JPG, WebP, GIF, or BMP")
                    .font(p.font(CAPTION))
                    .color(p.muted_foreground),
            );
        banner = banner.child(drop_overlay);
    }

    banner
}

fn hero_photo_controls(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let count = data.photos.len();
    let has_cover = data.cover_image.is_some();
    if count == 0 {
        if s.model_photo_busy {
            return banner_pill(p, "Uploading…".to_owned(), p.muted_foreground, has_cover, false)
                .key("model-hero-add-photo");
        }
        return banner_pill(p, "+ Add cover photo".to_owned(), p.secondary, has_cover, true)
            .key("model-hero-add-photo")
            .on_press(|_s: &mut State, tx: &mut Tx| open_photo_picker(tx));
    }

    let mut strip = row().key("model-hero-gallery").center_y().gap(6.0);

    if count > 1 {
        // Show up to 4 mini-thumbs when <= 4 photos, or 3 thumbs + trailing count pill when > 4.
        let max_thumbs = if count <= 4 { count } else { 3 };
        for (idx, item) in data.photos.iter().take(max_thumbs).enumerate() {
            let photo_id = item.photo.id;
            let border_color = if idx == 0 {
                p.primary
            } else if has_cover {
                photo_border()
            } else {
                p.border
            };
            let thumb: El = if let Some(img) = &item.image {
                el().key(format!("model-hero-thumb-{photo_id}"))
                    .w(48.0)
                    .h(32.0)
                    .radius(theme::RADIUS_CONTROL)
                    .clip_rounded(theme::RADIUS_CONTROL)
                    .fill(p.background)
                    .border(1.5, border_color)
                    .hover_border(if has_cover { p.photo_secondary() } else { p.secondary })
                    .pixels_fit(img.pixels(), SurfaceFit::Fill)
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| s.open_photo_lightbox(photo_id))
            } else {
                el().key(format!("model-hero-thumb-missing-{photo_id}"))
                    .w(48.0)
                    .h(32.0)
                    .radius(theme::RADIUS_CONTROL)
                    .fill(p.background)
                    .border(1.0, p.border)
            };
            strip = strip.child(thumb);
        }
    }

    let first_id = data.photos[0].photo.id;
    let pill_label = if count == 1 {
        "View photo".to_owned()
    } else {
        format!("{count} photos")
    };
    let count_fg = if has_cover {
        photo_foreground()
    } else {
        p.foreground
    };
    strip.child(
        banner_pill(p, pill_label, count_fg, has_cover, true)
            .key("model-hero-photo-count")
            .on_press(move |s: &mut State| s.open_photo_lightbox(first_id)),
    )
}

// ---------------------------------------------------------------------------
// 4-Card KPI Strip (Total Flights, Flight Time, Last Flown, Last Maintenance)
// ---------------------------------------------------------------------------

fn kpi_strip(data: &ModelDetailData, p: &Palette) -> El {
    let total_flights = data.flights.len();
    let total_sec: i64 = data.flights.iter().map(|f| f.duration).sum();
    let last_flown = data.flights.iter().map(|f| f.date).max();

    let flight_time_str = if total_flights == 0 {
        "—".to_owned()
    } else {
        format::total_duration(total_sec)
    };
    let last_flown_str = last_flown
        .map(format::date)
        .unwrap_or_else(|| "—".to_owned());

    let maint_configured =
        data.model.maintenance_interval.is_some() || data.model.last_maintenance.is_some();
    let last_maint_str = data
        .model
        .last_maintenance
        .map(format::date)
        .unwrap_or_else(|| "—".to_owned());
    let maint_sub = match data.model.maintenance_interval {
        Some(hours) => Some(format!("Every {}", format::maintenance_interval(Some(hours)))),
        None => Some("No interval set".to_owned()),
    };
    let maint_accent = if maint_configured { p.primary } else { p.border };

    row()
        .key("model-kpi-strip")
        .w_full()
        .gap(theme::GAP)
        .child(kpi_card(
            p,
            "model-kpi-flights",
            "Total Flights",
            total_flights.to_string(),
            None,
            p.secondary,
        ))
        .child(kpi_card(
            p,
            "model-kpi-time",
            "Flight Time",
            flight_time_str,
            None,
            p.secondary,
        ))
        .child(kpi_card(
            p,
            "model-kpi-last-flown",
            "Last Flown",
            last_flown_str,
            None,
            p.secondary,
        ))
        .child(kpi_card(
            p,
            "model-kpi-maintenance",
            "Last Maintenance",
            last_maint_str,
            maint_sub,
            maint_accent,
        ))
}

// ---------------------------------------------------------------------------
// Flights card
// ---------------------------------------------------------------------------

fn flights_card(data: &ModelDetailData, p: &Palette) -> El {
    let count = data.flights.len() as i64;
    let count_caption = text(card::flights_caption(count))
        .font(p.font(CAPTION))
        .color(p.muted_foreground);

    let body: El = if data.flights.is_empty() {
        row()
            .w_full()
            .py(32.0)
            .center()
            .child(
                text("No flights logged")
                    .font(p.font(BODY))
                    .color(p.muted_foreground),
            )
    } else {
        flight_table_with(
            p,
            &data.flights,
            FlightTableOptions { hide_model: true, sort: None },
        )
    };

    card::card(p, false)
        .child(card::card_header(p, "Flights", Some(count_caption)))
        .child(body)
}

// ---------------------------------------------------------------------------
// Root-mounted Model Settings Slide-Over Drawer
// ---------------------------------------------------------------------------

/// Right-hand slide-over Model Settings drawer hosting infrequent management tasks:
/// Display Name, Photos (upload, set cover, two-step delete), Import Aliases, and
/// Danger Zone (in-drawer Transfer or Delete flow).
pub fn model_settings_drawer_overlay(s: &State, p: &Palette) -> Option<El> {
    if !matches!(s.route, Route::ModelDetail(_)) || !s.model_settings_open {
        return None;
    }
    let ModelDetailLoad::Ready(data) = &s.model_detail else {
        return None;
    };

    let body = if s.model_delete_open {
        delete_confirm_drawer_view(s, data, p)
    } else {
        main_settings_drawer_view(s, data, p)
    };

    Some(settings_drawer_overlay(
        p,
        "model-settings-backdrop",
        "model-settings-drawer",
        "model-settings-close",
        "Model Settings",
        |s: &mut State| s.close_model_settings(),
        body,
    ))
}

fn main_settings_drawer_view(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    col()
        .w_full()
        .gap(16.0)
        .child(drawer_rename_section(s, p))
        .child(drawer_divider(p))
        .child(drawer_photos_section(s, data, p))
        .child(drawer_divider(p))
        .child(drawer_aliases_section(s, data, p))
        .child(drawer_divider(p))
        .child(drawer_danger_section(s, data, p))
}

fn drawer_rename_section(s: &State, p: &Palette) -> El {
    let input = TextInput::new("model-rename-input", &s.model_rename_input, |s: &mut State| {
        &mut s.model_rename_input
    })
    .placeholder("e.g. Logo 700")
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_model_rename())
    .build(p)
    .grow(1.0)
    .min_w(0.0);

    let save_btn = if s.model_rename_busy {
        disabled_button(p, "Saving…", Variant::Primary).key("model-rename-save")
    } else if s.model_rename_can_submit() {
        button(p, "Save", Variant::Primary)
            .key("model-rename-save")
            .on_press(|s: &mut State| s.submit_model_rename())
    } else {
        disabled_button(p, "Save", Variant::Primary).key("model-rename-save")
    };

    let mut sec = col()
        .key("drawer-rename-section")
        .w_full()
        .gap(8.0)
        .child(drawer_section_label(p, "Display Name", p.muted_foreground))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(input)
                .child(save_btn),
        )
        .child(
            text("Display name only — renaming does not affect future imports.")
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .wrap(),
        );

    if let Some(err) = &s.model_rename_error {
        sec = sec.child(
            text(err.clone())
                .key("model-rename-error")
                .font(p.font(CAPTION))
                .color(p.danger)
                .wrap(),
        );
    }

    sec
}

fn drawer_photos_section(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let count = data.photos.len();
    let title = format!("Photos ({count})");

    let upload_trigger: El = if s.model_photo_busy {
        text("Uploading…")
            .key("model-photo-upload")
            .font(p.font(CAPTION_BOLD))
            .color(p.muted_foreground)
    } else {
        text("+ Upload photos")
            .key("model-photo-upload")
            .font(p.font(CAPTION_BOLD))
            .color(p.secondary)
            .cursor(Cursor::Pointer)
            .on_press(|_s: &mut State, tx: &mut Tx| open_photo_picker(tx))
    };

    let mut sec = col()
        .key("drawer-photos-section")
        .w_full()
        .gap(10.0)
        .on_drop_files(|s: &mut State, paths, _tx| s.upload_model_photos(paths.to_vec()))
        .on_drop_hover(|s: &mut State, over, _tx| s.model_photo_hover = over)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(drawer_section_label(p, &title, p.muted_foreground))
                .child(upload_trigger),
        );

    if let Some(err) = &s.model_photo_error {
        sec = sec.child(
            text(err.clone())
                .key("model-photo-error")
                .font(p.font(CAPTION))
                .color(p.danger)
                .wrap(),
        );
    }

    if data.photos.is_empty() {
        let border = if s.model_photo_hover { p.secondary } else { p.border };
        sec = sec.child(
            col()
                .key("model-photo-empty-dropzone")
                .w_full()
                .py(18.0)
                .px(12.0)
                .items_center()
                .gap(4.0)
                .radius(theme::RADIUS_CARD)
                .border(1.5, border)
                .border_dash(6.0, 4.0)
                .fill(p.background)
                .cursor(Cursor::Pointer)
                .on_press(|_s: &mut State, tx: &mut Tx| open_photo_picker(tx))
                .child(
                    text("No photos yet")
                        .font(p.font(BODY_MEDIUM))
                        .color(p.foreground),
                )
                .child(
                    text("Click to browse or drop images here.")
                        .font(p.font(CAPTION))
                        .color(p.muted_foreground),
                ),
        );
    } else {
        let mut grid = col().key("model-photo-grid").w_full().gap(10.0);
        const COLS: usize = 2;
        for (row_idx, chunk) in data.photos.chunks(COLS).enumerate() {
            let mut r = row()
                .key(format!("model-photo-row-{row_idx}"))
                .w_full()
                .gap(10.0);
            for (col_idx, item) in chunk.iter().enumerate() {
                let is_cover = row_idx == 0 && col_idx == 0;
                r = r.child(drawer_photo_tile(s, item, is_cover, p));
            }
            for pad in chunk.len()..COLS {
                r = r.child(
                    el().key(format!("photo-pad-{row_idx}-{pad}"))
                        .grow(1.0)
                        .min_w(0.0),
                );
            }
            grid = grid.child(r);
        }
        sec = sec.child(grid);
    }

    sec
}

fn drawer_photo_tile(s: &State, item: &ModelPhotoItem, is_cover: bool, p: &Palette) -> El {
    let photo_id = item.photo.id;

    let mut preview_wrap = el()
        .key(format!("model-photo-img-{photo_id}"))
        .w_full()
        .h(88.0)
        .fill(p.background)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.open_photo_lightbox(photo_id));

    if let Some(img) = &item.image {
        preview_wrap = preview_wrap.child(
            el().w_full()
                .h_full()
                .pixels_fit(img.pixels(), SurfaceFit::Fill),
        );
    } else {
        preview_wrap = preview_wrap.child(
            row()
                .w_full()
                .h_full()
                .center()
                .child(text("Unavailable").font(p.font(CAPTION)).color(p.muted_foreground)),
        );
    }

    if is_cover {
        preview_wrap = preview_wrap.child(
            row()
                .key(format!("model-photo-cover-badge-{photo_id}"))
                .px(6.0)
                .py(2.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(p.primary)
                .absolute(6.0, 6.0)
                .child(text("COVER").font(p.font(COVER_BADGE)).color(p.primary_foreground)),
        );
    }

    let footer: El = if s.model_photo_pending_delete == Some(photo_id) {
        row()
            .w_full()
            .px(8.0)
            .py(6.0)
            .center_y()
            .justify_between()
            .gap(6.0)
            .child(
                text("Confirm")
                    .key(format!("model-photo-confirm-del-{photo_id}"))
                    .font(p.font(CAPTION_BOLD))
                    .color(p.danger)
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| s.delete_model_photo(photo_id)),
            )
            .child(
                text("Cancel")
                    .key(format!("model-photo-cancel-del-{photo_id}"))
                    .font(p.font(CAPTION))
                    .color(p.muted_foreground)
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut State| s.model_photo_pending_delete = None),
            )
    } else {
        let left_action: El = if is_cover {
            text("Cover").font(p.font(CAPTION)).color(p.muted_foreground)
        } else if s.model_photo_busy {
            text("Set cover")
                .font(p.font(CAPTION))
                .color(p.muted_foreground.alpha(0.5))
        } else {
            text("Set cover")
                .key(format!("model-photo-set-cover-{photo_id}"))
                .font(p.font(CAPTION))
                .color(p.secondary)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.set_model_cover_photo(photo_id))
        };

        let del_action: El = if s.model_photo_busy {
            text("Delete")
                .font(p.font(CAPTION))
                .color(p.muted_foreground.alpha(0.5))
        } else {
            text("Delete")
                .key(format!("model-photo-del-{photo_id}"))
                .font(p.font(CAPTION))
                .color(p.danger)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.toggle_model_photo_delete_confirm(photo_id))
        };

        row()
            .w_full()
            .px(8.0)
            .py(6.0)
            .center_y()
            .justify_between()
            .gap(6.0)
            .child(left_action)
            .child(del_action)
    };

    let tile_border = if is_cover { p.primary } else { p.border };

    col()
        .key(format!("model-photo-tile-{photo_id}"))
        .grow(1.0)
        .min_w(0.0)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .fill(p.background)
        .border(1.0, tile_border)
        .hover_border(p.secondary)
        .child(preview_wrap)
        .child(el().w_full().h(1.0).fill(p.border))
        .child(footer)
}

fn drawer_aliases_section(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let mut section = col()
        .key("model-aliases-section")
        .w_full()
        .gap(10.0)
        .child(drawer_section_label(p, "Import Aliases", p.muted_foreground))
        .child(
            text("EdgeTX / VBar model names that map to this model on import.")
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .wrap(),
        );

    if data.aliases.is_empty() {
        section = section.child(
            text("No import aliases — future imports will not automatically map here.")
                .key("model-aliases-empty")
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .wrap(),
        );
    } else {
        let mut chip_rows = col().key("model-aliases-chips").w_full().gap(6.0);
        const CHIPS_PER_ROW: usize = 2;
        for (row_idx, chunk) in data.aliases.chunks(CHIPS_PER_ROW).enumerate() {
            let mut r = row()
                .key(format!("model-alias-row-{row_idx}"))
                .w_full()
                .gap(8.0);
            for rule in chunk {
                r = r.child(alias_chip(s, p, rule));
            }
            chip_rows = chip_rows.child(r);
        }
        section = section.child(chip_rows);
    }

    let input = TextInput::new("model-alias-input", &s.model_alias_input, |s: &mut State| {
        &mut s.model_alias_input
    })
    .placeholder("e.g. Logo700 or L700_VBar")
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_add_model_alias())
    .build(p)
    .grow(1.0)
    .min_w(0.0);

    let add_btn = if s.model_alias_busy {
        disabled_button(p, "Adding…", Variant::Outline).key("model-alias-save")
    } else if s.model_alias_can_submit() {
        button(p, "Add", Variant::Outline)
            .key("model-alias-save")
            .on_press(|s: &mut State| s.submit_add_model_alias())
    } else {
        disabled_button(p, "Add", Variant::Outline).key("model-alias-save")
    };

    section = section.child(
        row()
            .key("model-alias-add-controls")
            .w_full()
            .center_y()
            .gap(8.0)
            .child(input)
            .child(add_btn),
    );

    if let Some(err) = &s.model_alias_error {
        section = section.child(
            text(err.clone())
                .key("model-alias-error")
                .font(p.font(CAPTION))
                .color(p.danger)
                .wrap(),
        );
    }

    section
}

fn alias_chip(s: &State, p: &Palette, rule: &ModelImportRule) -> El {
    let rule_id = rule.id;
    let remove = if s.model_alias_busy {
        text("×")
            .font(p.font(CAPTION_BOLD))
            .color(p.muted_foreground.alpha(0.4))
    } else {
        text("×")
            .key(format!("model-alias-remove-{rule_id}"))
            .font(p.font(CAPTION_BOLD))
            .color(p.muted_foreground)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.remove_model_alias(rule_id))
    };
    row()
        .key(format!("model-alias-chip-{rule_id}"))
        .w_fit()
        .px(10.0)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.background)
        .border(1.0, p.border)
        .child(text(rule.source_name.clone()).font(p.font(CAPTION)).color(p.foreground))
        .child(remove)
}

fn drawer_danger_section(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let flight_count = data.flights.len();
    let desc = if flight_count == 0 {
        "Permanently delete this model and its uploaded photos.".to_owned()
    } else {
        let word = if flight_count == 1 { "flight" } else { "flights" };
        format!("Transfer {flight_count} {word} to another model or permanently delete this model.")
    };

    let trigger = if s.model_delete_busy {
        disabled_button(p, "Delete Model…", Variant::OutlineDanger).key("model-delete-start")
    } else {
        button(p, "Delete Model…", Variant::OutlineDanger)
            .key("model-delete-start")
            .on_press(|s: &mut State| s.toggle_model_delete_panel())
    };

    col()
        .key("drawer-danger-section")
        .w_full()
        .gap(8.0)
        .child(drawer_section_label(p, "Danger Zone", p.danger))
        .child(text(desc).font(p.font(CAPTION)).color(p.muted_foreground).wrap())
        .child(row().pt(2.0).child(trigger))
}

// ---------------------------------------------------------------------------
// In-Drawer Delete Model Flow (Transfer flights or Delete flights)
// ---------------------------------------------------------------------------

fn delete_confirm_drawer_view(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let flight_count = data.flights.len();
    let has_flights = flight_count > 0;
    let has_other_models = !data.other_models.is_empty();
    let flight_word = if flight_count == 1 { "flight" } else { "flights" };

    let mut panel = col()
        .key("model-delete-panel")
        .w_full()
        .gap(14.0)
        .child(
            text("← Back to Model Settings")
                .key("model-delete-back")
                .font(p.font(CAPTION_BOLD))
                .color(p.secondary)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| s.cancel_model_delete()),
        )
        .child(
            text(format!("Delete \"{}\"?", data.model.name))
                .font(p.font(BODY_BOLD))
                .color(p.foreground),
        );

    if !has_flights {
        panel = panel.child(
            text("This model has no logged flights. Deleting it will permanently remove the model and its uploaded photos.")
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .wrap(),
        );
        if !data.aliases.is_empty() {
            panel = panel.child(checkbox_row(
                p,
                "model-delete-ignore-empty",
                s.model_delete_ignore_aliases,
                format!("Ignore {} on future imports", alias_summary(&data.aliases)),
                |s: &mut State| {
                    s.model_delete_ignore_aliases = !s.model_delete_ignore_aliases;
                },
            ));
        }
    } else {
        panel = panel.child(
            text(format!(
                "This model has {flight_count} {flight_word}. Choose how to handle them before deleting:"
            ))
            .font(p.font(CAPTION))
            .color(p.muted_foreground)
            .wrap(),
        );

        // Option 1: Transfer flights to another model.
        let transfer_selected = has_other_models && s.model_delete_mode == ModelDeleteMode::Transfer;
        let transfer_border = if transfer_selected { p.secondary } else { p.border };
        let transfer_dot = if transfer_selected { "●" } else { "○" };
        let mut transfer_body = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(6.0)
            .child(
                text("Transfer flights to another model")
                    .font(p.font(BODY_MEDIUM))
                    .color(if has_other_models {
                        p.foreground
                    } else {
                        p.muted_foreground
                    }),
            )
            .child(
                text(if has_other_models {
                    format!(
                        "Reassign all {flight_count} {flight_word} to the selected model, then delete \"{}\".",
                        data.model.name
                    )
                } else {
                    "No other models exist to transfer flights to.".to_owned()
                })
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .wrap(),
            );

        if transfer_selected {
            let selected_name = s
                .model_delete_target_id
                .and_then(|tid| data.other_models.iter().find(|m| m.id == tid))
                .map(|m| m.name.clone())
                .unwrap_or_else(|| "Select model…".to_owned());
            let chevron = if s.model_delete_target_menu_open { "▴" } else { "▾" };
            let picker_border = if s.model_delete_target_menu_open {
                p.secondary
            } else {
                p.border
            };
            let picker = row()
                .key(DELETE_TARGET_PICKER_KEY)
                .w_full()
                .h(34.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .fill(p.card)
                .hover_fill(p.row_hover)
                .border(1.0, picker_border)
                .hover_border(p.secondary)
                .radius(theme::RADIUS_CONTROL)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| {
                    s.model_delete_target_menu_open = !s.model_delete_target_menu_open;
                })
                .child(text(selected_name).font(p.font(BODY)).color(p.foreground))
                .child(spacer())
                .child(text(chevron).font(p.font(CAPTION)).color(p.muted_foreground));

            transfer_body = transfer_body.child(
                col()
                    .w_full()
                    .mt(4.0)
                    .gap(4.0)
                    .child(text("Target model:").font(p.font(CAPTION)).color(p.muted_foreground))
                    .child(picker),
            );

            if !data.aliases.is_empty() {
                let target_label = s
                    .model_delete_target_id
                    .and_then(|tid| data.other_models.iter().find(|m| m.id == tid))
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| "the selected model".to_owned());
                transfer_body = transfer_body.child(
                    checkbox_row(
                        p,
                        "model-delete-transfer-aliases",
                        s.model_delete_transfer_aliases,
                        format!(
                            "Route future imports ({}) to \"{target_label}\"",
                            alias_summary(&data.aliases)
                        ),
                        |s: &mut State| {
                            s.model_delete_transfer_aliases = !s.model_delete_transfer_aliases;
                        },
                    )
                    .mt(4.0),
                );
            }
        }

        let mut transfer_opt = row()
            .key("model-delete-opt-transfer")
            .w_full()
            .px(12.0)
            .py(12.0)
            .gap(10.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(p.background)
            .border(1.0, transfer_border)
            .child(
                text(transfer_dot)
                    .font(p.font(BODY))
                    .color(if transfer_selected { p.secondary } else { p.muted_foreground }),
            )
            .child(transfer_body);

        if has_other_models {
            transfer_opt = transfer_opt
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| s.set_model_delete_mode(ModelDeleteMode::Transfer));
        } else {
            transfer_opt = transfer_opt.opacity(0.55);
        }

        // Option 2: Delete all flights along with the model.
        let delete_flights_selected = s.model_delete_mode == ModelDeleteMode::DeleteFlights;
        let delete_flights_border = if delete_flights_selected {
            p.danger.alpha(0.8)
        } else {
            p.border
        };
        let delete_flights_dot = if delete_flights_selected { "●" } else { "○" };
        let mut delete_flights_body = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(4.0)
            .child(
                text(format!("Delete all {flight_count} {flight_word}"))
                    .font(p.font(BODY_MEDIUM))
                    .color(p.foreground),
            )
            .child(
                text("Permanently remove this model, all of its flights, telemetry, and photos. This cannot be undone.")
                    .font(p.font(CAPTION))
                    .color(p.muted_foreground)
                    .wrap(),
            );
        if delete_flights_selected && !data.aliases.is_empty() {
            delete_flights_body = delete_flights_body.child(
                checkbox_row(
                    p,
                    "model-delete-ignore-aliases",
                    s.model_delete_ignore_aliases,
                    format!("Ignore {} on future imports", alias_summary(&data.aliases)),
                    |s: &mut State| {
                        s.model_delete_ignore_aliases = !s.model_delete_ignore_aliases;
                    },
                )
                .mt(4.0),
            );
        }
        let delete_flights_opt = row()
            .key("model-delete-opt-delete-flights")
            .w_full()
            .px(12.0)
            .py(12.0)
            .gap(10.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(p.background)
            .border(1.0, delete_flights_border)
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut State| s.set_model_delete_mode(ModelDeleteMode::DeleteFlights))
            .child(
                text(delete_flights_dot)
                    .font(p.font(BODY))
                    .color(if delete_flights_selected {
                        p.danger
                    } else {
                        p.muted_foreground
                    }),
            )
            .child(delete_flights_body);

        panel = panel.child(
            col()
                .w_full()
                .gap(8.0)
                .child(transfer_opt)
                .child(delete_flights_opt),
        );
    }

    if let Some(err) = &s.model_delete_error {
        panel = panel.child(
            text(err.clone())
                .font(p.font(CAPTION))
                .color(p.danger)
                .wrap()
                .key("model-delete-error"),
        );
    }

    let confirm_label = if s.model_delete_busy {
        "Deleting…"
    } else if !has_flights {
        "Delete model"
    } else if s.model_delete_mode == ModelDeleteMode::Transfer {
        "Transfer & delete"
    } else {
        "Delete model & flights"
    };

    let confirm_btn = if s.model_delete_can_submit() {
        button(p, confirm_label, Variant::Danger)
            .key("model-delete-confirm")
            .on_press(|s: &mut State| s.submit_model_delete())
    } else {
        disabled_button(p, confirm_label, Variant::Danger).key("model-delete-confirm")
    };

    let cancel_btn = if s.model_delete_busy {
        disabled_button(p, "Cancel", Variant::Ghost).key("model-delete-cancel")
    } else {
        button(p, "Cancel", Variant::Ghost)
            .key("model-delete-cancel")
            .on_press(|s: &mut State| s.cancel_model_delete())
    };

    panel.child(row().gap(8.0).pt(4.0).child(confirm_btn).child(cancel_btn))
}

fn open_photo_picker(tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Upload model photos".to_owned(),
        ..Default::default()
    }
    .filter("Images", PHOTO_EXTENSIONS);
    tx.open_files(options, |s: &mut State, result, _tx| match result {
        Ok(Some(paths)) => s.upload_model_photos(paths),
        Ok(None) => {}
        Err(e) => {
            s.model_photo_error = Some(format!("Could not open the file picker: {e}"));
        }
    });
}

fn alias_summary(aliases: &[ModelImportRule]) -> String {
    match aliases {
        [] => "aliases".to_owned(),
        [only] => format!("\"{}\"", only.source_name),
        [first, second] => format!("\"{}\" & \"{}\"", first.source_name, second.source_name),
        many => format!("\"{}\" + {} more", many[0].source_name, many.len() - 1),
    }
}

fn checkbox_row(
    p: &Palette,
    key: &'static str,
    checked: bool,
    label: String,
    on_toggle: fn(&mut State),
) -> El {
    let box_fill = if checked { p.secondary } else { p.background };
    let box_border = if checked { p.secondary } else { p.border };
    let mark = if checked { "✓" } else { "" };
    row()
        .key(key)
        .w_full()
        .center_y()
        .gap(8.0)
        .py(2.0)
        .cursor(Cursor::Pointer)
        .on_press(on_toggle)
        .child(
            row()
                .w(16.0)
                .h(16.0)
                .center()
                .radius(4.0)
                .fill(box_fill)
                .border(1.0, box_border)
                .child(text(mark).font(p.font(CAPTION_BOLD)).color(p.secondary_foreground())),
        )
        .child(
            text(label)
                .font(p.font(CAPTION))
                .color(p.foreground)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}

// ---------------------------------------------------------------------------
// Root-mounted overlays (delete transfer target dropdown + photo lightbox)
// ---------------------------------------------------------------------------

/// Root-mounted dropdown overlay for choosing the flight-transfer target model inside
/// the Delete Model view (mounted above the settings drawer in `view.rs`).
pub fn model_delete_target_dropdown_overlay(s: &State, p: &Palette) -> Option<(El, El)> {
    if !matches!(s.route, Route::ModelDetail(_))
        || !s.model_settings_open
        || !s.model_delete_open
        || !s.model_delete_target_menu_open
    {
        return None;
    }
    let ModelDetailLoad::Ready(data) = &s.model_detail else {
        return None;
    };
    if data.other_models.is_empty() {
        return None;
    }

    let backdrop = el()
        .key("model-delete-target-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop(DELETE_TARGET_PICKER_KEY)
        .on_background_press(|s: &mut State| s.model_delete_target_menu_open = false);

    let mut list = col().w_full().shrink().min_h(0.0).scroll(ScrollSpec::default());
    for model in &data.other_models {
        let target_id = model.id;
        let selected = s.model_delete_target_id == Some(target_id);
        let check = if selected { "✓" } else { "" };
        list = list.child(
            row()
                .key(format!("model-delete-target-opt-{target_id}"))
                .w_full()
                .px(12.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .fill(Color::TRANSPARENT)
                .hover_fill(p.row_hover)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.set_model_delete_target(target_id))
                .child(text(check).font(p.font(CAPTION)).color(p.secondary).w(12.0))
                .child(
                    text(model.name.clone())
                        .font(p.font(if selected { BODY_MEDIUM } else { BODY }))
                        .color(if selected { p.secondary } else { p.foreground }),
                ),
        );
    }

    let menu = col()
        .key("model-delete-target-menu")
        .min_w(220.0)
        .max_w(320.0)
        .max_h(280.0)
        .py(4.0)
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .anchored_fit(DELETE_TARGET_PICKER_KEY, Side::Bottom, Align::Start, 4.0)
        .child(list);

    Some((backdrop, menu))
}

/// Full-viewport modal lightbox overlay for inspecting an uploaded model photo,
/// with Set-as-cover and two-step Delete controls.
pub fn model_photo_lightbox_overlay(s: &State, p: &Palette) -> Option<El> {
    if !matches!(s.route, Route::ModelDetail(_)) {
        return None;
    }
    let photo_id = s.model_photo_lightbox_id?;
    let ModelDetailLoad::Ready(data) = &s.model_detail else {
        return None;
    };
    let idx = data.photos.iter().position(|item| item.photo.id == photo_id)?;
    let item = &data.photos[idx];
    let total = data.photos.len();
    let is_cover = idx == 0;

    let image_view: El = if let Some(img) = s.model_photo_lightbox_image.as_ref().or(item.image.as_ref()) {
        el().key(format!("lightbox-img-{photo_id}"))
            .w(820.0)
            .h(520.0)
            .fill(p.background)
            .radius(theme::RADIUS_CONTROL)
            .clip_rounded(theme::RADIUS_CONTROL)
            .pixels_fit(img.pixels(), SurfaceFit::Fit)
    } else {
        row()
            .w(820.0)
            .h(520.0)
            .center()
            .fill(p.background)
            .child(text("Image unavailable").font(p.font(BODY)).color(p.muted_foreground))
    };

    let mut title_row = row()
        .center_y()
        .gap(10.0)
        .child(
            text(item.photo.original_name.clone())
                .font(p.font(BODY_MEDIUM))
                .color(p.foreground),
        );
    if is_cover {
        title_row = title_row.child(
            row()
                .key("lightbox-cover-badge")
                .px(6.0)
                .py(2.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(p.primary.alpha(0.16))
                .border(1.0, p.primary_text.alpha(0.45))
                .child(text("COVER").font(p.font(COVER_BADGE)).color(p.primary_text)),
        );
    }

    let mut controls = row().center_y().gap(8.0);
    if !is_cover {
        let cover_btn = if s.model_photo_busy {
            disabled_button(p, "Set as cover", Variant::Outline).key("lightbox-set-cover")
        } else {
            button(p, "Set as cover", Variant::Outline)
                .key("lightbox-set-cover")
                .on_press(move |s: &mut State| s.set_model_cover_photo(photo_id))
        };
        controls = controls.child(cover_btn);
    }

    if s.model_photo_pending_delete == Some(photo_id) {
        controls = controls
            .child(
                button(p, "Confirm delete", Variant::Danger)
                    .key("lightbox-confirm-delete")
                    .on_press(move |s: &mut State| s.delete_model_photo(photo_id)),
            )
            .child(
                button(p, "Cancel", Variant::Ghost)
                    .key("lightbox-cancel-delete")
                    .on_press(|s: &mut State| s.model_photo_pending_delete = None),
            );
    } else {
        let del_btn = if s.model_photo_busy {
            disabled_button(p, "Delete", Variant::OutlineDanger).key("lightbox-delete")
        } else {
            button(p, "Delete", Variant::OutlineDanger)
                .key("lightbox-delete")
                .on_press(move |s: &mut State| s.toggle_model_photo_delete_confirm(photo_id))
        };
        controls = controls.child(del_btn);
    }

    controls = controls.child(
        button(p, "Close", Variant::Ghost)
            .key("lightbox-close")
            .on_press(|s: &mut State| s.close_photo_lightbox()),
    );

    let mut modal = col()
        .key("model-photo-lightbox-modal")
        .w(860.0)
        .padding(20.0)
        .gap(14.0)
        .radius(theme::RADIUS_CARD)
        .fill(p.card)
        .border(1.0, p.border)
        .on_press(|_s: &mut State| {})
        .child(
            row()
                .w_full()
                .center_y()
                .gap(12.0)
                .child(title_row)
                .child(spacer())
                .child(controls),
        )
        .child(image_view);

    if total > 1 {
        modal = modal.child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(format!("{} / {}", idx + 1, total))
                        .font(p.font(PILL_TEXT))
                        .color(p.muted_foreground),
                )
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            button(p, "← Prev", Variant::Outline)
                                .key("lightbox-prev")
                                .on_press(|s: &mut State| s.step_photo_lightbox(-1)),
                        )
                        .child(
                            button(p, "Next →", Variant::Outline)
                                .key("lightbox-next")
                                .on_press(|s: &mut State| s.step_photo_lightbox(1)),
                        ),
                ),
        );
    }

    Some(
        row()
            .key("model-photo-lightbox-backdrop")
            .w_full()
            .h_full()
            .center()
            .fill(p.backdrop_scrim(true))
            .absolute(0.0, 0.0)
            .on_press(|s: &mut State| s.close_photo_lightbox())
            .child(modal),
    )
}
