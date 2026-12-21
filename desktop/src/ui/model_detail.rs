//! Model detail screen — port of `apps/frontend/src/components/ModelDetail.tsx`
//! plus inline model renaming, first-flight age & last-flown date, model deletion
//! (with transfer-flights or delete-flights choice), and model photo uploads.

use rune::{
    Align, Color, Cursor, El, FileDialogOptions, ScrollSpec, Side, SurfaceFit, TextStyle, Tx, col,
    el, row, spacer, text,
};

use crate::db::models::{PHOTO_EXTENSIONS, normalize_model_name};
use crate::format;
use crate::state::{
    ModelDeleteMode, ModelDetailData, ModelDetailLoad, ModelPhotoItem, Route, State,
};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
use crate::ui::flight_table::{FlightTableOptions, flight_table_with};
use crate::ui::input::TextInput;
use crate::ui::theme::{self, BODY, BODY_BOLD, BODY_MEDIUM, CAPTION, H1, PARAGRAPH, Palette};

/// `<dt>` label in the Model Details card (`text-xs uppercase tracking-widest`).
const DETAIL_LABEL: TextStyle = TextStyle::new(12.0, 400.0).tracking(1.2);

/// Emphasized caption for the live normalized-key readout and compact counters.
const CAPTION_BOLD: TextStyle = TextStyle::new(12.0, 600.0);

/// Key of the transfer-target model picker button inside the Delete Model banner.
const DELETE_TARGET_PICKER_KEY: &str = "model-delete-target-picker";

/// Top-level Model Detail screen.
pub fn model_detail_screen(s: &State, p: &Palette) -> El {
    match &s.model_detail {
        ModelDetailLoad::Idle | ModelDetailLoad::Loading(_) => {
            centered_note("Loading…", p.muted_foreground)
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
            .child(centered_note(&format!("Error: {msg}"), p.punch)),
        ModelDetailLoad::Ready(data) => model_detail_ready(s, data, p),
    }
}

fn centered_note(message: &str, color: rune::Color) -> El {
    row()
        .w_full()
        .py(48.0)
        .center()
        .child(text(message.to_owned()).font(PARAGRAPH).color(color))
}

fn model_detail_ready(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let model = &data.model;

    let header = row()
        .key("model-detail-header")
        .w_full()
        .mb(24.0)
        .center_y()
        .gap(16.0)
        .child(
            button(p, "← Back", Variant::Ghost)
                .key("model-back")
                .on_press(|s: &mut State| s.model_detail_back()),
        )
        .child(text(&model.name).font(H1).color(p.foreground));

    let mut page = col().w_full().child(header);

    if s.model_delete_open {
        page = page.child(delete_confirm_panel(s, data, p).key("model-delete-panel").mb(16.0));
    }

    page.child(details_card(s, data, p).key("model-details-card").mb(16.0))
        .child(photos_card(s, data, p).key("model-photos-card").mb(16.0))
        .child(flights_card(data, p).key("model-flights-card"))
}

// ---------------------------------------------------------------------------
// Delete Model confirmation panel (transfer flights or delete flights)
// ---------------------------------------------------------------------------

fn delete_confirm_panel(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let flight_count = data.flights.len();
    let has_flights = flight_count > 0;
    let has_other_models = !data.other_models.is_empty();
    let flight_word = if flight_count == 1 { "flight" } else { "flights" };

    let mut panel = col()
        .w_full()
        .px(20.0)
        .py(18.0)
        .gap(14.0)
        .radius(theme::RADIUS_CARD)
        .fill(p.card)
        .border(1.0, p.punch.alpha(0.6))
        .child(
            text(format!("Delete \"{}\"?", data.model.name))
                .font(BODY_BOLD)
                .color(p.foreground),
        );

    if !has_flights {
        panel = panel.child(
            text("This model has no logged flights. Deleting it will permanently remove the model and its uploaded photos.")
                .font(BODY)
                .color(p.muted_foreground)
                .wrap(),
        );
    } else {
        panel = panel.child(
            text(format!(
                "This model has {flight_count} {flight_word}. Choose how to handle them before deleting:"
            ))
            .font(BODY)
            .color(p.muted_foreground)
            .wrap(),
        );

        // Option 1: Transfer flights to another model.
        let transfer_selected = has_other_models && s.model_delete_mode == ModelDeleteMode::Transfer;
        let transfer_border = if transfer_selected { p.sky } else { p.border };
        let transfer_dot = if transfer_selected { "●" } else { "○" };
        let mut transfer_body = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(6.0)
            .child(
                text("Transfer flights to another model")
                    .font(BODY_MEDIUM)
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
                .font(CAPTION)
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
                p.sky
            } else {
                p.border
            };
            let picker = row()
                .key(DELETE_TARGET_PICKER_KEY)
                .h(34.0)
                .min_w(220.0)
                .max_w(320.0)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .fill(p.background)
                .hover_fill(p.row_hover)
                .border(1.0, picker_border)
                .hover_border(p.sky)
                .radius(theme::RADIUS_CONTROL)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| {
                    s.model_delete_target_menu_open = !s.model_delete_target_menu_open;
                })
                .child(text(selected_name).font(BODY).color(p.foreground))
                .child(spacer())
                .child(text(chevron).font(CAPTION).color(p.muted_foreground));

            transfer_body = transfer_body.child(
                row()
                    .mt(4.0)
                    .center_y()
                    .gap(10.0)
                    .child(text("Target model:").font(CAPTION).color(p.muted_foreground))
                    .child(picker),
            );
        }

        let mut transfer_opt = row()
            .key("model-delete-opt-transfer")
            .w_full()
            .px(14.0)
            .py(12.0)
            .gap(10.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(p.background)
            .border(1.0, transfer_border)
            .child(
                text(transfer_dot)
                    .font(BODY)
                    .color(if transfer_selected { p.sky } else { p.muted_foreground }),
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
            p.punch.alpha(0.8)
        } else {
            p.border
        };
        let delete_flights_dot = if delete_flights_selected { "●" } else { "○" };
        let delete_flights_opt = row()
            .key("model-delete-opt-delete-flights")
            .w_full()
            .px(14.0)
            .py(12.0)
            .gap(10.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(p.background)
            .border(1.0, delete_flights_border)
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut State| s.set_model_delete_mode(ModelDeleteMode::DeleteFlights))
            .child(
                text(delete_flights_dot)
                    .font(BODY)
                    .color(if delete_flights_selected {
                        p.punch
                    } else {
                        p.muted_foreground
                    }),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(4.0)
                    .child(
                        text(format!("Delete all {flight_count} {flight_word}"))
                            .font(BODY_MEDIUM)
                            .color(p.foreground),
                    )
                    .child(
                        text("Permanently remove this model, all of its flights, telemetry, and photos. This cannot be undone.")
                            .font(CAPTION)
                            .color(p.muted_foreground)
                            .wrap(),
                    ),
            );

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
                .font(BODY)
                .color(p.punch)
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

    panel.child(row().gap(8.0).child(confirm_btn).child(cancel_btn))
}

// ---------------------------------------------------------------------------
// Model Details card (Name, Age, Last Flown, Maintenance)
// ---------------------------------------------------------------------------

fn details_card(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let model = &data.model;

    let header_action = (!s.model_rename_editing).then(|| {
        let delete_btn = if s.model_delete_busy {
            disabled_button(p, "Delete", Variant::OutlineDanger).key("model-delete-start")
        } else {
            button(p, "Delete", Variant::OutlineDanger)
                .key("model-delete-start")
                .on_press(|s: &mut State| s.toggle_model_delete_panel())
        };
        row()
            .gap(8.0)
            .child(
                button(p, "Rename", Variant::Outline)
                    .key("model-rename-start")
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        s.start_model_rename();
                        tx.focus("model-rename-input", true);
                    }),
            )
            .child(delete_btn)
    });

    let first_flown = data.flights.iter().map(|f| f.date).min();
    let last_flown = data.flights.iter().map(|f| f.date).max();

    let model_age = first_flown
        .map(|first| format!("{} (since {})", format::model_age(first), format::date(first)))
        .unwrap_or_else(|| "—".to_owned());
    let last_flown_str = last_flown
        .map(format::date)
        .unwrap_or_else(|| "—".to_owned());

    let maintenance_interval = format::maintenance_interval(model.maintenance_interval);
    let last_maintenance = model
        .last_maintenance
        .map(format::date)
        .unwrap_or_else(|| "—".to_owned());

    let mut content = col().w_full().px(24.0).pt(8.0).pb(20.0).gap(14.0);

    if s.model_rename_editing {
        content = content
            .child(rename_editor(s, p).key("model-rename-editor"))
            .child(
                detail_pair(
                    detail_item(p, "Age", value_text(p, &model_age)),
                    detail_item(p, "Last Flown", value_text(p, &last_flown_str)),
                )
                .key("model-dates-row"),
            )
            .child(
                detail_pair(
                    detail_item(p, "Maintenance Interval", value_text(p, &maintenance_interval)),
                    detail_item(p, "Last Maintenance", value_text(p, &last_maintenance)),
                )
                .key("model-meta-row"),
            );
    } else {
        content = content
            .child(
                detail_pair(
                    detail_item(p, "Name", value_text(p, &model.name)),
                    detail_item(p, "Maintenance Interval", value_text(p, &maintenance_interval)),
                )
                .key("model-primary-row"),
            )
            .child(
                detail_pair(
                    detail_item(p, "Age", value_text(p, &model_age)),
                    detail_item(p, "Last Flown", value_text(p, &last_flown_str)),
                )
                .key("model-dates-row"),
            )
            .child(
                detail_pair(
                    detail_item(p, "Last Maintenance", value_text(p, &last_maintenance)),
                    el().grow(1.0).min_w(0.0),
                )
                .key("model-secondary-row"),
            );
    }

    card::card(p, false)
        .child(card::card_header(p, "Model Details", header_action))
        .child(content)
}

fn rename_editor(s: &State, p: &Palette) -> El {
    let input = TextInput::new("model-rename-input", &s.model_rename_input, |s: &mut State| {
        &mut s.model_rename_input
    })
    .placeholder("e.g. Logo 700")
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_model_rename())
    .build(p)
    .grow(1.0)
    .max_w(360.0);

    let save_btn = if s.model_rename_busy {
        disabled_button(p, "Saving…", Variant::Primary).key("model-rename-save")
    } else if s.model_rename_can_submit() {
        button(p, "Save", Variant::Primary)
            .key("model-rename-save")
            .on_press(|s: &mut State| s.submit_model_rename())
    } else {
        disabled_button(p, "Save", Variant::Primary).key("model-rename-save")
    };

    let cancel_btn = if s.model_rename_busy {
        disabled_button(p, "Cancel", Variant::Ghost).key("model-rename-cancel")
    } else {
        button(p, "Cancel", Variant::Ghost)
            .key("model-rename-cancel")
            .on_press(|s: &mut State| s.cancel_model_rename())
    };

    let preview_key = normalize_model_name(&s.model_rename_input.text);

    let mut editor = col()
        .w_full()
        .gap(8.0)
        .child(
            text("NAME")
                .font(DETAIL_LABEL)
                .color(p.muted_foreground)
                .key("rename-label"),
        )
        .child(
            row()
                .key("rename-controls")
                .w_full()
                .center_y()
                .gap(8.0)
                .child(input)
                .child(save_btn)
                .child(cancel_btn),
        )
        .child(normalization_hint(p, &preview_key).key("rename-norm-hint"));

    if let Some(err) = &s.model_rename_error {
        editor = editor.child(
            text(err.clone())
                .font(BODY)
                .color(p.punch)
                .wrap()
                .key("model-rename-error"),
        );
    }

    editor
}

/// Hint explaining how HeliLog normalizes model names (`normalize_model_name`:
/// lowercased, keeping only ASCII `a-z` and `0-9`, ignoring spaces & punctuation).
fn normalization_hint(p: &Palette, live_key: &str) -> El {
    let preview = if live_key.is_empty() {
        row()
            .gap(6.0)
            .center_y()
            .child(text("Normalized key:").font(CAPTION).color(p.muted_foreground))
            .child(
                text("none (include at least one letter or number)")
                    .font(CAPTION_BOLD)
                    .color(p.punch),
            )
    } else {
        row()
            .gap(6.0)
            .center_y()
            .child(text("Normalized key:").font(CAPTION).color(p.muted_foreground))
            .child(text(live_key.to_owned()).font(CAPTION_BOLD).color(p.sky))
    };

    col()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(4.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.background)
        .border(1.0, p.border)
        .child(
            text(
                "Model names are normalized for matching: lowercased with only letters and numbers (a-z, 0-9) kept — spaces and punctuation are ignored. For example, \"logo700\", \"Logo-700\", and \"Logo 700\" are treated as the same model.",
            )
            .font(CAPTION)
            .color(p.muted_foreground)
            .wrap(),
        )
        .child(preview)
}

// ---------------------------------------------------------------------------
// Model Photos card (upload, drag-and-drop, thumbnail grid, delete, lightbox)
// ---------------------------------------------------------------------------

fn photos_card(s: &State, data: &ModelDetailData, p: &Palette) -> El {
    let count = data.photos.len();
    let count_label = if count == 0 {
        None
    } else {
        Some(format!(
            "{count} {}",
            if count == 1 { "photo" } else { "photos" }
        ))
    };

    let upload_btn = if s.model_photo_busy {
        disabled_button(p, "Uploading…", Variant::Outline).key("model-photo-upload")
    } else {
        button(p, "Upload photos", Variant::Outline)
            .key("model-photo-upload")
            .on_press(|_s: &mut State, tx: &mut Tx| {
                let options = FileDialogOptions {
                    title: "Upload model photos".to_owned(),
                    ..Default::default()
                }
                .filter("Images", PHOTO_EXTENSIONS);
                tx.open_files(options, |s: &mut State, result, _tx| match result {
                    Ok(Some(paths)) => s.upload_model_photos(paths),
                    Ok(None) => {}
                    Err(e) => {
                        s.model_photo_error =
                            Some(format!("Could not open the file picker: {e}"));
                    }
                });
            })
    };

    let mut header_trailing = row().center_y().gap(12.0);
    if let Some(label) = count_label {
        header_trailing = header_trailing.child(
            text(label)
                .font(CAPTION)
                .color(p.muted_foreground)
                .key("model-photo-count"),
        );
    }
    header_trailing = header_trailing.child(upload_btn);

    let mut body = col()
        .w_full()
        .px(24.0)
        .pt(8.0)
        .pb(20.0)
        .gap(12.0)
        .on_drop_files(|s: &mut State, paths, _tx| s.upload_model_photos(paths.to_vec()))
        .on_drop_hover(|s: &mut State, over, _tx| s.model_photo_hover = over);

    if let Some(err) = &s.model_photo_error {
        body = body.child(
            text(err.clone())
                .font(BODY)
                .color(p.punch)
                .wrap()
                .key("model-photo-error"),
        );
    }

    if data.photos.is_empty() {
        let zone_border = if s.model_photo_hover { p.sky } else { p.border };
        let zone_fill = if s.model_photo_hover {
            p.accent.alpha(0.1)
        } else {
            p.background
        };
        body = body.child(
            col()
                .key("model-photo-empty-dropzone")
                .w_full()
                .py(24.0)
                .px(16.0)
                .items_center()
                .gap(4.0)
                .radius(theme::RADIUS_CARD)
                .border(1.5, zone_border)
                .border_dash(6.0, 4.0)
                .fill(zone_fill)
                .child(
                    text("No photos yet")
                        .font(BODY_MEDIUM)
                        .color(p.foreground),
                )
                .child(
                    text("Drop PNG, JPG, or WebP images here or click Upload photos.")
                        .font(CAPTION)
                        .color(p.muted_foreground),
                ),
        );
    } else {
        let mut grid = col().key("model-photo-grid").w_full().gap(12.0);
        const COLS: usize = 4;
        for (row_idx, chunk) in data.photos.chunks(COLS).enumerate() {
            let mut r = row()
                .key(format!("model-photo-row-{row_idx}"))
                .w_full()
                .gap(12.0);
            for item in chunk {
                r = r.child(photo_tile(s, item, p));
            }
            for pad in chunk.len()..COLS {
                r = r.child(el().key(format!("photo-pad-{row_idx}-{pad}")).grow(1.0).min_w(0.0));
            }
            grid = grid.child(r);
        }
        body = body.child(grid);
    }

    card::card(p, false)
        .child(card::card_header(p, "Photos", Some(header_trailing)))
        .child(body)
}

fn photo_tile(s: &State, item: &ModelPhotoItem, p: &Palette) -> El {
    let photo_id = item.photo.id;
    let preview: El = if let Some(img) = &item.image {
        el().key(format!("model-photo-img-{photo_id}"))
            .w_full()
            .h(148.0)
            .fill(p.background)
            .pixels_fit(img.pixels(), SurfaceFit::Fill)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.open_photo_lightbox(photo_id))
    } else {
        row()
            .key(format!("model-photo-missing-{photo_id}"))
            .w_full()
            .h(148.0)
            .center()
            .fill(p.background)
            .child(
                text("Image unavailable")
                    .font(CAPTION)
                    .color(p.muted_foreground),
            )
    };

    let footer: El = if s.model_photo_pending_delete == Some(photo_id) {
        row()
            .w_full()
            .px(10.0)
            .py(8.0)
            .center_y()
            .justify_between()
            .gap(8.0)
            .child(
                text("Confirm")
                    .key(format!("model-photo-confirm-del-{photo_id}"))
                    .font(CAPTION_BOLD)
                    .color(p.punch)
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| s.delete_model_photo(photo_id)),
            )
            .child(
                text("Cancel")
                    .key(format!("model-photo-cancel-del-{photo_id}"))
                    .font(CAPTION)
                    .color(p.muted_foreground)
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut State| s.model_photo_pending_delete = None),
            )
    } else {
        let short_name = truncate_label(&item.photo.original_name, 18);
        row()
            .w_full()
            .px(10.0)
            .py(8.0)
            .center_y()
            .gap(8.0)
            .child(
                text(short_name)
                    .font(CAPTION)
                    .color(p.muted_foreground)
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                text("Remove")
                    .key(format!("model-photo-del-{photo_id}"))
                    .font(CAPTION)
                    .color(p.punch)
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| s.toggle_model_photo_delete_confirm(photo_id)),
            )
    };

    col()
        .key(format!("model-photo-tile-{photo_id}"))
        .grow(1.0)
        .min_w(0.0)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .fill(p.background)
        .border(1.0, p.border)
        .hover_border(p.sky)
        .child(preview)
        .child(el().w_full().h(1.0).fill(p.border))
        .child(footer)
}

fn truncate_label(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

// ---------------------------------------------------------------------------
// Flights card
// ---------------------------------------------------------------------------

fn flights_card(data: &ModelDetailData, p: &Palette) -> El {
    let count = data.flights.len() as i64;
    let count_caption = text(card::flights_caption(count))
        .font(CAPTION)
        .color(p.muted_foreground);

    let body: El = if data.flights.is_empty() {
        row()
            .w_full()
            .py(32.0)
            .center()
            .child(
                text("No flights logged")
                    .font(BODY)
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

// ---------------------------------------------------------------------------
// Root-mounted overlays (delete transfer target dropdown + photo lightbox)
// ---------------------------------------------------------------------------

/// Root-mounted dropdown overlay for choosing the flight-transfer target model inside
/// the Delete Model panel.
pub fn model_delete_target_dropdown_overlay(s: &State, p: &Palette) -> Option<(El, El)> {
    if !matches!(s.route, Route::ModelDetail(_))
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
                .child(text(check).font(CAPTION).color(p.sky).w(12.0))
                .child(
                    text(model.name.clone())
                        .font(if selected { BODY_MEDIUM } else { BODY })
                        .color(if selected { p.sky } else { p.foreground }),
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

/// Full-viewport modal lightbox overlay for inspecting an uploaded model photo.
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
            .child(text("Image unavailable").font(BODY).color(p.muted_foreground))
    };

    let mut controls = row().center_y().gap(8.0);
    if total > 1 {
        controls = controls
            .child(
                text(format!("{} / {}", idx + 1, total))
                    .font(CAPTION)
                    .color(p.muted_foreground),
            )
            .child(
                button(p, "← Prev", Variant::Outline)
                    .key("lightbox-prev")
                    .on_press(|s: &mut State| s.step_photo_lightbox(-1)),
            )
            .child(
                button(p, "Next →", Variant::Outline)
                    .key("lightbox-next")
                    .on_press(|s: &mut State| s.step_photo_lightbox(1)),
            );
    }
    controls = controls.child(
        button(p, "Close", Variant::Ghost)
            .key("lightbox-close")
            .on_press(|s: &mut State| s.close_photo_lightbox()),
    );

    let modal = col()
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
                .child(
                    text(item.photo.original_name.clone())
                        .font(BODY_MEDIUM)
                        .color(p.foreground),
                )
                .child(spacer())
                .child(controls),
        )
        .child(image_view);

    Some(
        row()
            .key("model-photo-lightbox-backdrop")
            .w_full()
            .h_full()
            .center()
            .fill(p.background.alpha(0.86))
            .absolute(0.0, 0.0)
            .on_press(|s: &mut State| s.close_photo_lightbox())
            .child(modal),
    )
}
