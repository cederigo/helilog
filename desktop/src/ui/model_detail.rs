//! Model detail screen — port of `apps/frontend/src/components/ModelDetail.tsx`
//! plus inline model renaming and a normalization hint explaining how model names
//! are matched (lowercase ASCII letters & digits `a-z0-9` only).

use rune::{Cursor, El, TextStyle, Tx, col, el, row, text, text_input};

use crate::db::models::{Model, normalize_model_name};
use crate::format;
use crate::state::{ModelDetailData, ModelDetailLoad, State};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
use crate::ui::flight_table::{FlightTableOptions, flight_table_with};
use crate::ui::theme::{self, BODY, BODY_MEDIUM, CAPTION, H1, PARAGRAPH, Palette};

/// `<dt>` label in the Model Details card (`text-xs uppercase tracking-widest`).
const DETAIL_LABEL: TextStyle = TextStyle::new(12.0, 400.0).tracking(1.2);

/// Emphasized caption for the live normalized-key readout.
const CAPTION_BOLD: TextStyle = TextStyle::new(12.0, 600.0);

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

    let details = details_card(s, model, p).key("model-details-card").mb(16.0);
    let flights = flights_card(data, p).key("model-flights-card");

    col()
        .w_full()
        .child(header)
        .child(details)
        .child(flights)
}

fn details_card(s: &State, model: &Model, p: &Palette) -> El {
    let header_action = (!s.model_rename_editing).then(|| {
        button(p, "Rename", Variant::Outline)
            .key("model-rename-start")
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.start_model_rename();
                tx.focus("model-rename-input", true);
            })
    });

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
    let input = row()
        .key("model-rename-input-box")
        .grow(1.0)
        .max_w(360.0)
        .h(36.0)
        .px(12.0)
        .center_y()
        .fill(p.background)
        .border(1.0, p.sky)
        .radius(theme::RADIUS_CONTROL)
        .cursor(Cursor::Text)
        .on_background_press(|_s: &mut State, tx: &mut Tx| tx.focus("model-rename-input", true))
        .child(
            text_input(&s.model_rename_input, BODY.lh(18.0))
                .key("model-rename-input")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(p.foreground)
                .placeholder("e.g. Logo 700", p.muted_foreground)
                .on_edit(|s: &mut State| &mut s.model_rename_input)
                .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_model_rename()),
        );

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
