//! Import screens: the source picker + history (chooser), manual entry form,
//! EdgeTX drop form, and VBar Cloud credentials form.
//!
//! The web's progress and result screens have **no counterpart** here — the
//! history table *is* the progress UI: a running row streams its message /
//! processed / total through the pushed progress events until it flips to counts
//! or an error, and every row carries its own actions (Stop / Resume /
//! Re-import / Delete).
//!
//! The screens are pure views over [`crate::state::State`]; every mutation goes
//! through a `State` method, and background work runs through the `Latest` slots
//! ([`crate::state::poll`] drains them). The web's `window.confirm` has no
//! counterpart here, so the history's delete uses a two-step inline confirm.

use std::path::Path;

use rune::{Color, Cursor, El, FileDialogOptions, TextStyle, Tx, col, row, text};

use crate::db::import_rules::ModelImportRule;
use crate::db::imports::{ImportRecord, ImportStatus};
use crate::format;
use crate::import::service;
use crate::import::types::parse_warnings;
use crate::state::{ImportStep, State};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
use crate::ui::input::TextInput;
use crate::ui::table::{hairline, head_cell};
use crate::ui::theme::{
    self, BODY, BODY_BOLD, BODY_MEDIUM, CAPTION, H2, NUMBER, Palette, SECTION,
};

/// `Badge`'s `text-xs font-semibold` (not uppercased, unlike [`SECTION`]).
const BADGE: TextStyle = TextStyle::new(12.0, 600.0);

/// The import screen: the web's `ImportFlight.tsx` layout — a shared header
/// ("← Back" + "Log flight" title) over the active step.
pub fn import_screen(s: &State, p: &Palette) -> El {
    let header = row()
        .w_full()
        .gap(16.0)
        .center_y()
        .mb(24.0)
        .child(
            button(p, "← Back", Variant::Ghost)
                .key("import-back")
                .on_press(|s: &mut State| s.import_back()),
        )
        .child(text("Log flight").font(p.font(theme::H1)).color(p.foreground));

    let body: El = match s.import_step {
        ImportStep::Chooser => chooser(s, p),
        ImportStep::Manual => manual_form(s, p),
        ImportStep::EdgeTx => edgetx_form(s, p),
        ImportStep::Vbar => vbar_form(s, p),
    };

    col().w_full().child(header).child(body)
}

// ---------------------------------------------------------------------------
// Chooser: source picker + import history
// ---------------------------------------------------------------------------

fn chooser(s: &State, p: &Palette) -> El {
    let picker = row()
        .w_full()
        .gap(theme::GAP)
        .child(
            source_card(
                p,
                "EdgeTX logs",
                "Drop CSV log files (or a whole logs folder) from your radio SD card.",
                Some(|s: &mut State| s.open_edgetx()),
            )
            .key("source-edgetx"),
        )
        .child(
            source_card(
                p,
                "VBar Cloud",
                "Pull your flights straight from vstabi.info with your account login.",
                Some(|s: &mut State| s.open_vbar()),
            )
            .key("source-vbar"),
        )
        .child(
            source_card(
                p,
                "Manual entry",
                "Type in a single flight — model, date and duration.",
                Some(|s: &mut State| s.open_manual()),
            )
            .key("source-manual"),
        );

    // Every child is keyed: the error banner and the history card come and go,
    // and unkeyed siblings whose count changes reassign identity on reconcile.
    let mut column = col().w_full().child(picker.key("picker"));

    // The web shows action errors (re-import/delete/history) inside the history
    // card; here the state carries one shared error, shown above the card.
    if let Some(err) = &s.import_error {
        column = column
            .child(rune::el().h(theme::GAP).key("error-gap"))
            .child(alert(p, None, err, true).key("error-alert"));
    }

    if let Some(history) = history_card(s, p) {
        column = column
            .child(rune::el().h(theme::GAP).key("history-gap"))
            .child(history.key("history-card"));
    }

    if let Some(rules) = import_rules_card(s, p) {
        column = column
            .child(rune::el().h(theme::GAP).key("rules-gap"))
            .child(rules.key("import-rules-card"));
    }

    column
}

/// One source-picker card (`grid-cols-3` cells). `None` renders the card dimmed
/// and inert (no source uses it today).
fn source_card(p: &Palette, title: &str, description: &str, on_select: Option<fn(&mut State)>) -> El {
    // `min_w(0.0)` lifts the min-content floor so `grow` can hand every card an
    // equal share of the row (the web's `grid-cols-3`); without it the
    // unwrappable one-line descriptions keep the cards at content width and
    // the row overflows the shared content column.
    // Deliberate deviation from the web: the desktop picker uses the accent
    // card (sky bar on top) like the dashboard's stat tiles.
    let mut card = card::card(p, true)
        .grow(1.0)
        .min_w(0.0)
        .hover_border(p.secondary)
        .child(
            col()
                .w_full()
                .px(16.0)
                .py(16.0)
                .gap(8.0)
                .child(text(title.to_owned()).font(p.font(BODY_BOLD)).color(p.foreground))
                .child(
                    text(description.to_owned())
                        .font(p.font(CAPTION))
                        .wrap()
                        .color(p.muted_foreground),
                ),
        );
    match on_select {
        Some(f) => {
            card = card.cursor(Cursor::Pointer).on_press(f);
        }
        None => {
            card = card.opacity(0.45).cursor(Cursor::Default);
        }
    }
    card
}

/// The "Import Rules" card, listing ignored models first and mapped aliases below.
/// Hidden when there are no rules yet.
fn import_rules_card(s: &State, p: &Palette) -> Option<El> {
    if s.import_rules.is_empty() {
        return None;
    }

    let mut ignored: Vec<&ModelImportRule> = Vec::new();
    let mut mapped: Vec<&ModelImportRule> = Vec::new();
    for rule in &s.import_rules {
        if rule.target_model_id.is_none() {
            ignored.push(rule);
        } else {
            mapped.push(rule);
        }
    }

    let mut summary_parts = Vec::new();
    if !ignored.is_empty() {
        summary_parts.push(format!("{} ignored", ignored.len()));
    }
    if !mapped.is_empty() {
        summary_parts.push(format!(
            "{} {}",
            mapped.len(),
            if mapped.len() == 1 { "alias" } else { "aliases" }
        ));
    }
    let summary = text(summary_parts.join(" · "))
        .font(p.font(CAPTION))
        .color(p.muted_foreground);

    const COL_INCOMING: f32 = 240.0;
    let mut table = col()
        .w_full()
        .child(row().w_full().children([
            head_cell(p, "Incoming name", Some(COL_INCOMING)),
            head_cell(p, "Maps to", None),
            head_cell(p, "", Some(120.0)),
        ]));

    let ordered = ignored.into_iter().chain(mapped.into_iter());
    for (i, rule) in ordered.enumerate() {
        if i > 0 {
            table = table.child(hairline(p).key(format!("rule-sep-{}", rule.id)));
        }
        table = table.child(import_rule_row(s, p, rule, COL_INCOMING));
    }

    Some(
        card::card(p, false)
            .child(card::card_header(p, "Import Rules", Some(summary)))
            .child(table),
    )
}

fn import_rule_row(
    s: &State,
    p: &Palette,
    rule: &ModelImportRule,
    col_incoming: f32,
) -> El {
    let rule_id = rule.id;
    let enabled = !s.import_rule_busy;

    let target_cell: El = match (rule.target_model_id, &rule.target_model_name) {
        (Some(model_id), Some(model_name)) => row()
            .center_y()
            .gap(6.0)
            .child(text("→").font(p.font(CAPTION)).color(p.muted_foreground))
            .child(
                text(model_name.clone())
                    .key(format!("rule-model-link-{rule_id}"))
                    .font(p.font(BODY_MEDIUM))
                    .color(p.secondary)
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| s.open_model_detail(model_id)),
            ),
        _ => badge(p, "Ignored", BadgeTone::Error),
    };

    let action_label = if rule.target_model_id.is_none() {
        "Un-ignore"
    } else {
        "Remove"
    };
    let action_color = if rule.target_model_id.is_none() {
        p.foreground
    } else {
        p.danger
    };

    row()
        .key(format!("rule-row-{rule_id}"))
        .w_full()
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .child(
            row()
                .w(col_incoming)
                .px(16.0)
                .py(12.0)
                .center_y()
                .child(text(rule.source_name.clone()).font(p.font(BODY)).color(p.foreground)),
        )
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .px(16.0)
                .py(12.0)
                .center_y()
                .child(target_cell),
        )
        .child(
            row()
                .w(120.0)
                .px(16.0)
                .py(12.0)
                .center_y()
                .justify_end()
                .child(
                    text_link(p, action_label, action_color, enabled, move |s: &mut State| {
                        s.remove_import_rule(rule_id)
                    })
                    .key(format!("rule-remove-{rule_id}")),
                ),
        )
}

/// The "Imports" card, hidden while the first fetch is in flight or
/// when there are no rows (the web's `isPending || length === 0 → null`).
fn history_card(s: &State, p: &Palette) -> Option<El> {
    if s.import_history_loading || s.import_history.is_empty() {
        return None;
    }
    Some(
        card::card(p, false)
            .child(card::card_header(p, "Imports", None))
            .child(history_table(s, p)),
    )
}

/// Fixed column widths in points; the action column absorbs the remaining width
/// on complete rows (and fits flush right on status rows).
const COL_SOURCE: f32 = 128.0;
const COL_DATE: f32 = 185.0;
const COL_COUNT: f32 = 95.0;

fn history_table(s: &State, p: &Palette) -> El {
    let head = |label: &str, width: Option<f32>| head_cell(p, label, width);
    let mut table = col()
        .w_full()
        .child(row().w_full().children([
            head("Source", Some(COL_SOURCE)),
            head("Date", Some(COL_DATE)),
            head("Flights", Some(COL_COUNT)),
            head("Batteries", Some(COL_COUNT)),
            head("Models", Some(COL_COUNT)),
            head("", None),
        ]));

    for (i, record) in s.import_history.iter().enumerate() {
        if i > 0 {
            // Keyed by the row below it: prepending an import shifts every
            // separator down, and unkeyed siblings would reassign identity.
            table = table.child(hairline(p).key(format!("sep-{}", record.id)));
        }
        table = table.child(history_row(s, p, record));
        if s.expanded_warnings == Some(record.id) {
            let warnings = parse_warnings(record.warnings.as_deref());
            if !warnings.is_empty() {
                table = table.child(warnings_panel(p, record.id, &warnings));
            }
        }
    }
    table
}

fn history_row(s: &State, p: &Palette, record: &ImportRecord) -> El {
    // Cells are keyed per slot: which cells a row carries depends on its
    // status (live status vs. counts), and unkeyed siblings whose count
    // changes reassign identity on reconcile — Rune flags those as an
    // "unkeyed sibling shift" and reuses the wrong subtrees.
    let cell = |key: &'static str, width: Option<f32>, content: El| {
        let mut c = row().key(key).px(16.0).py(16.0).center_y().child(content);
        c = match width {
            Some(w) => c.w(w),
            None => c.grow(1.0),
        };
        c
    };

    let mut line = row()
        .w_full()
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .child(cell(
            "source",
            Some(COL_SOURCE),
            badge(p, service::source_format_label(&record.format), BadgeTone::Outline),
        ))
        .child(cell(
            "date",
            Some(COL_DATE),
            text(format::timestamp(record.created_at))
                .font(p.font(NUMBER))
                .color(p.foreground),
        ));

    // The parser's non-fatal issues, as a compact badge (the web shows the full
    // list on its progress/result screens; the table keeps the count visible).
    let warning_count = parse_warnings(record.warnings.as_deref()).len();

    let is_complete = record.status == ImportStatus::Complete;
    match record.status {
        ImportStatus::Running => {
            let message = record.message.clone().unwrap_or_else(|| "Working…".to_owned());
            line = line.child(cell(
                "status",
                None,
                status_content(p, "Running", BadgeTone::Running, &message, record.processed, record.total),
            ));
        }
        ImportStatus::Error => {
            let message = record
                .error_message
                .clone()
                .unwrap_or_else(|| "Something went wrong during import.".to_owned());
            line = line.child(cell(
                "status",
                None,
                status_content(p, "Error", BadgeTone::Error, &message, None, None),
            ));
        }
        ImportStatus::Stopped => {
            // `cancel` keeps the last progress fields, so the row shows where
            // the run stopped.
            let message = record
                .message
                .clone()
                .unwrap_or_else(|| "Import stopped.".to_owned());
            line = line.child(cell(
                "status",
                None,
                status_content(p, "Stopped", BadgeTone::Stopped, &message, record.processed, record.total),
            ));
        }
        ImportStatus::Complete => {
            line = line
                .child(cell("flights", Some(COL_COUNT), count_cell(p, record.counts.flights)))
                .child(cell("batteries", Some(COL_COUNT), count_cell(p, record.counts.batteries)))
                .child(cell("models", Some(COL_COUNT), count_cell(p, record.counts.models)));
        }
    }

    // Complete rows give remaining width to `actions` (aligning counts under the
    // header). Status rows give remaining width to `status` and keep `actions`
    // natural-width flush right so long messages have full breathing room.
    let actions_cell = {
        let mut c = row()
            .key("actions")
            .px(16.0)
            .py(16.0)
            .center_y()
            .justify_end()
            .child(history_actions(s, p, record, warning_count));
        c = if is_complete { c.grow(1.0) } else { c.w_fit() };
        c
    };
    line = line.child(actions_cell);
    // Rows are siblings too: a new import prepends, so key them by id (the
    // index would shift every other row's identity).
    line.key(format!("history-row-{}", record.id))
}

fn status_content(
    p: &Palette,
    label: &str,
    tone: BadgeTone,
    message: &str,
    processed: Option<i64>,
    total: Option<i64>,
) -> El {
    let progress = match total {
        Some(total) if total > 0 => {
            let done = processed.unwrap_or(0);
            // Avoid redundant "Downloading flight 250 of 569… 250/569".
            let already_in_message = message.contains(&format!("{done} of {total}"));
            (!already_in_message).then(|| format!("{done}/{total}"))
        }
        _ => None,
    };

    let mut status = row().w_full().min_w(0.0).gap(8.0).center_y();
    status = status.child(badge(p, label, tone).key("status-badge"));
    status = status.child(
        text(message.to_owned())
            .font(p.font(BODY))
            .color(p.muted_foreground)
            .min_w(0.0)
            .wrap()
            .key("status-message"),
    );
    if let Some(progress) = progress {
        status = status
            .child(text(progress).font(p.font(NUMBER)).color(p.muted_foreground).key("status-progress"));
    }
    status
}

fn count_cell(p: &Palette, count: i64) -> El {
    text(count.to_string()).font(p.font(NUMBER)).color(p.foreground)
}

/// Inline expandable list of non-fatal parser warnings rendered beneath an import row.
fn warnings_panel(p: &Palette, import_id: i64, warnings: &[String]) -> El {
    let mut items = col().w_full().gap(4.0);
    for (i, warning) in warnings.iter().enumerate() {
        items = items.child(
            row()
                .key(format!("warning-{import_id}-{i}"))
                .w_full()
                .gap(8.0)
                .child(text("•").font(p.font(CAPTION)).color(p.primary_text))
                .child(
                    text(warning.clone())
                        .font(p.font(CAPTION))
                        .color(p.muted_foreground)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    col()
        .key(format!("history-warnings-{import_id}"))
        .w_full()
        .px(16.0)
        .pb(12.0)
        .child(
            col()
                .w_full()
                .px(12.0)
                .py(10.0)
                .gap(6.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(p.background)
                .border(1.0, p.primary_text.alpha(0.35))
                .child(text("WARNINGS").font(p.font(SECTION)).color(p.primary_text))
                .child(items),
        )
}

/// The row's action links, per status (the table *is* the progress UI, so the
/// actions live right on the row):
///
/// - **running** → **Stop** (cooperative cancellation; the row flips to
///   `stopped` optimistically and the pipeline unwinds at its next checkpoint).
/// - **stopped / error** → **Resume** (re-runs the pipeline; VBar rows
///   re-prompt for credentials) + **Delete**.
/// - **complete** → **Re-import** + **Delete**.
///
/// Delete is a two-step inline confirm (the web's `window.confirm` has no
/// native counterpart). Actions are disabled while the work they trigger is in
/// flight; a running row offers Stop only.
fn history_actions(
    s: &State,
    p: &Palette,
    record: &ImportRecord,
    warning_count: usize,
) -> El {
    let id = record.id;
    let is_vbar = service::is_vbar_format(&record.format);

    // Multiple imports may run in parallel; only guard this specific row.
    let can_restart = !s.is_import_running(id);
    // Deleting occupies the delete slot (its own slot: a delete never
    // supersedes other landings).
    let can_delete =
        !s.delete_busy && record.status != ImportStatus::Running && !s.is_import_running(id);

    if s.pending_delete == Some(id) {
        // The web uses `window.confirm('Delete this import and all flights it
        // created?')`; the inline confirm replaces it.
        return row()
            .w_full()
            .justify_end()
            .center_y()
            .gap(12.0)
            .child(
                text_link(
                    p,
                    "Confirm delete",
                    p.danger,
                    true,
                    move |s: &mut State| s.delete_import(id),
                )
                .key(format!("history-confirm-delete-{id}")),
            )
            .child(
                text_link(p, "Cancel", p.muted_foreground, true, |s: &mut State| {
                    s.pending_delete = None;
                })
                .key(format!("history-cancel-delete-{id}")),
            );
    }

    let mut actions = row().justify_end().center_y().gap(12.0);
    if warning_count > 0 {
        let expanded = s.expanded_warnings == Some(id);
        let arrow = if expanded { "▴" } else { "▾" };
        let label = format!("{} {arrow}", warnings_label(warning_count));
        actions = actions.child(
            badge(p, &label, BadgeTone::Warning)
                .hover_border(p.primary_text)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.toggle_warnings(id))
                .key(format!("actions-warnings-{id}")),
        );
    }

    match record.status {
        ImportStatus::Running => {
            actions = actions.child(
                text_link(p, "Stop", p.danger, true, move |s: &mut State| s.stop_import(id))
                    .key(format!("history-stop-{id}")),
            );
        }
        ImportStatus::Stopped | ImportStatus::Error => {
            actions = actions.child(
                text_link(
                    p,
                    "Resume",
                    p.foreground,
                    can_restart,
                    move |s: &mut State| {
                        // VBar rows re-prompt for credentials (they were never
                        // stored); every other format re-runs from its saved files.
                        if is_vbar {
                            s.reimport_vbar(id);
                        } else {
                            s.reimport_import(id);
                        }
                    },
                )
                .key(format!("history-start-again-{id}")),
            );
            actions = actions.child(
                text_link(
                    p,
                    "Delete",
                    p.danger,
                    can_delete,
                    move |s: &mut State| s.toggle_delete_confirm(id),
                )
                .key(format!("history-delete-{id}")),
            );
        }
        ImportStatus::Complete => {
            actions = actions.child(
                text_link(
                    p,
                    "Re-import",
                    p.foreground,
                    can_restart,
                    move |s: &mut State| {
                        if is_vbar {
                            s.reimport_vbar(id);
                        } else {
                            s.reimport_import(id);
                        }
                    },
                )
                .key(format!("history-reimport-{id}")),
            );
            actions = actions.child(
                text_link(
                    p,
                    "Delete",
                    p.danger,
                    can_delete,
                    move |s: &mut State| s.toggle_delete_confirm(id),
                )
                .key(format!("history-delete-{id}")),
            );
        }
    }
    actions
}

/// A small caption-sized pressable text link; disabled links dim and drop the
/// pointer cursor without keeping a handler.
fn text_link(
    p: &Palette,
    label: &str,
    color: Color,
    enabled: bool,
    f: impl Fn(&mut State) + 'static,
) -> El {
    let mut link = text(label.to_owned())
        .font(p.font(CAPTION))
        .color(if enabled { color } else { color.alpha(0.4) })
        .cursor(if enabled { Cursor::Pointer } else { Cursor::Default });
    if enabled {
        link = link.on_press(f);
    }
    link
}

// ---------------------------------------------------------------------------
// Badges + alerts (the web's Badge / Alert primitives)
// ---------------------------------------------------------------------------

/// The warnings pill's label, singular for one.
fn warnings_label(count: usize) -> String {
    format!("{count} warning{}", if count == 1 { "" } else { "s" })
}

/// Badge tones used by the import history table.
enum BadgeTone {
    /// `variant="outline"` — the source cell.
    Outline,
    /// The running pill.
    Running,
    /// `variant="destructive"` — the error pill.
    Error,
    /// The stopped pill (a user stop, not a failure): muted like the table's
    /// secondary text — desktop-only, the web backend has no stop.
    Stopped,
    /// The warnings count pill: the parser's non-fatal issues.
    Warning,
}

fn badge(p: &Palette, label: &str, tone: BadgeTone) -> El {
    let (border, fg) = match tone {
        BadgeTone::Outline => (p.border, p.foreground),
        BadgeTone::Running => (p.secondary, p.secondary),
        BadgeTone::Error => (p.danger.alpha(0.5), p.danger),
        BadgeTone::Stopped => (p.border, p.muted_foreground),
        BadgeTone::Warning => (p.primary_text.alpha(0.5), p.primary_text),
    };
    row()
        .w_fit()
        .px(10.0)
        .py(2.0)
        .radius(theme::RADIUS_CONTROL)
        .border(1.0, border)
        .child(text(label.to_owned()).font(p.font(BADGE)).color(fg))
}

/// The web's `Alert`: a rounded bordered box with an optional bold title over
/// a description. Destructive alerts tint everything `brand-punch`.
fn alert(p: &Palette, title: Option<&str>, body: &str, destructive: bool) -> El {
    let mut box_ = col()
        .w_full()
        .radius(theme::RADIUS_CARD)
        .border(1.0, if destructive { p.danger } else { p.border })
        .px(16.0)
        .py(16.0)
        .gap(4.0);
    if let Some(title) = title {
        box_ = box_.child(
            text(title.to_owned())
                .font(p.font(BODY_BOLD))
                .color(if destructive { p.danger } else { p.foreground }),
        );
    }
    box_ = box_.child(
        text(body.to_owned())
            .font(p.font(BODY))
            .color(if destructive { p.danger } else { p.muted_foreground }),
    );
    box_
}

// ---------------------------------------------------------------------------
// Manual entry (the web's `ManualFlightForm.tsx`)
// ---------------------------------------------------------------------------

fn manual_form(s: &State, p: &Palette) -> El {
    let model = TextInput::new("manual-model", &s.manual_model, |s: &mut State| {
        &mut s.manual_model
    })
    .placeholder("e.g. Logo 700")
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_manual())
    .build(p)
    .w_full();

    let date = TextInput::new("manual-date", &s.manual_date, |s: &mut State| {
        &mut s.manual_date
    })
    .placeholder("YYYY-MM-DD or YYYY-MM-DD HH:MM")
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_manual())
    .build(p)
    .w_full();

    let minutes = TextInput::new("manual-minutes", &s.manual_minutes, |s: &mut State| {
        &mut s.manual_minutes
    })
    .placeholder("min")
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_manual())
    .build(p)
    .w(96.0);
    let seconds = TextInput::new("manual-seconds", &s.manual_seconds, |s: &mut State| {
        &mut s.manual_seconds
    })
    .placeholder("sec")
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_manual())
    .build(p)
    .w(96.0);

    let duration = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(minutes)
        .child(text("min").font(p.font(BODY)).color(p.muted_foreground))
        .child(seconds)
        .child(text("sec").font(p.font(BODY)).color(p.muted_foreground));

    let mut form = col()
        .w_full()
        .gap(theme::GAP)
        .child(
            text("Log a flight manually")
                .font(p.font(H2))
                .color(p.foreground)
                .key("form-title"),
        );

    // Keyed siblings: the error banner appears and disappears.
    if let Some(err) = &s.import_error {
        form = form.child(alert(p, None, err, true).key("error-alert"));
    }

    form = form
        .child(
            card::card(p, false)
                .child(
                    col()
                        .w_full()
                        .px(16.0)
                        .py(16.0)
                        .gap(theme::GAP)
                        .child(field(
                            p,
                            "Model",
                            model,
                            Some("Pick an existing model or type a new name to create it."),
                        ))
                        .child(field(p, "Date & time", date, None))
                        .child(field(p, "Duration", duration, None)),
                )
                .key("form-card"),
        )
        .child(
            row()
                .gap(8.0)
                .key("form-actions")
                .child(if s.manual_saving {
                    disabled_button(p, "Saving…", Variant::Primary)
                } else {
                    button(p, "Log flight", Variant::Primary)
                        .key("submit-manual")
                        .on_press(|s: &mut State| s.submit_manual())
                })
                .child(
                    button(p, "Cancel", Variant::Ghost)
                        .on_press(|s: &mut State| s.import_back()),
                ),
        );

    form
}

/// A labelled form field: `text-sm font-medium` label over the control, with
/// an optional muted caption below (the web's `<Label>` + hint `<p>`).
fn field(p: &Palette, label: &str, control: El, hint: Option<&str>) -> El {
    let mut column = col()
        .w_full()
        .gap(6.0)
        .child(text(label.to_owned()).font(p.font(BODY_MEDIUM)).color(p.foreground))
        .child(control);
    if let Some(hint) = hint {
        column = column.child(
            text(hint.to_owned())
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .mt(4.0),
        );
    }
    column
}

// ---------------------------------------------------------------------------
// EdgeTX drop form (the web's `EdgetxDropForm.tsx`)
// ---------------------------------------------------------------------------

fn edgetx_form(s: &State, p: &Palette) -> El {
    let zone_border = if s.edgetx_hover { p.secondary } else { p.border };
    let zone_fill = if s.edgetx_hover {
        p.secondary.alpha(0.1)
    } else {
        Color::TRANSPARENT
    };

    let drop_zone = col()
        .w_full()
        .items_center()
        .gap(8.0)
        .padding(32.0)
        .radius(theme::RADIUS_CARD)
        .border(2.0, zone_border)
        .border_dash(6.0, 4.0)
        .fill(zone_fill)
        .on_drop_files(|s: &mut State, paths, _tx| s.add_edgetx_paths(paths))
        .on_drop_hover(|s: &mut State, over, _tx| s.edgetx_hover = over)
        .child(
            text("Drop CSV files or a logs folder here")
                .font(p.font(BODY))
                .color(p.muted_foreground),
        )
        .child(
            row()
                .gap(8.0)
                .mt(8.0)
                .child(
                    button(p, "Choose files", Variant::Outline)
                        .key("choose-files")
                        .on_press(|_s: &mut State, tx: &mut Tx| {
                            let options = FileDialogOptions {
                                title: "Import EdgeTX logs".to_owned(),
                                ..Default::default()
                            }
                            .filter("CSV logs", &["csv"]);
                            tx.open_files(options, |s: &mut State, result, _tx| match result {
                                Ok(Some(paths)) => s.add_edgetx_paths(&paths),
                                // Cancel is silent; a failed picker (no native dialog support,
                                // no XDG portal on Linux, …) must surface — swallowing it left
                                // the button looking dead.
                                Ok(None) => {}
                                Err(e) => s.import_error = Some(format!("Could not open the file picker: {e}")),
                            });
                        }),
                )
                .child(
                    button(p, "Choose folder", Variant::Outline)
                        .key("choose-folder")
                        .on_press(|_s: &mut State, tx: &mut Tx| {
                            let options = FileDialogOptions {
                                title: "Choose the logs folder".to_owned(),
                                ..Default::default()
                            };
                            tx.open_folder(options, |s: &mut State, result, _tx| match result {
                                Ok(Some(path)) => s.add_edgetx_paths(&[path]),
                                Ok(None) => {}
                                Err(e) => s.import_error = Some(format!("Could not open the folder picker: {e}")),
                            });
                        }),
                ),
        );

    let mut form = col()
        .w_full()
        .gap(theme::GAP)
        .child(
            text("Import EdgeTX logs")
                .font(p.font(H2))
                .color(p.foreground)
                .key("form-title"),
        );

    // Keyed siblings: the error banner, the file list and the name-pattern
    // warning all appear and disappear.
    if let Some(err) = &s.import_error {
        form = form.child(alert(p, None, err, true).key("error-alert"));
    }

    form = form.child(drop_zone.key("drop-zone"));

    if !s.edgetx_files.is_empty() {
        form = form.child(edgetx_selection_section(s, p).key("file-list"));
    }

    let invalid_count = s.edgetx_scan.invalid_names.len();
    if !s.edgetx_files.is_empty() && !s.edgetx_scanning && invalid_count > 0 {
        form = form.child(
            alert(
                p,
                None,
                &format!(
                    "{} file{} don't match the EdgeTX name pattern <model>-YYYY-MM-DD-HHMMSS.csv and will be skipped by the parser.",
                    invalid_count,
                    if invalid_count == 1 { "" } else { "s" }
                ),
                false,
            )
            .key("skip-warning"),
        );
    }

    let target_count = s.edgetx_selected_import_count();
    let has_already_imported = !s.edgetx_scan.already_imported.is_empty();
    form = form
        .child(
            row()
                .gap(8.0)
                .key("form-actions")
                .child(if s.edgetx_files.is_empty() {
                    disabled_button(p, "Import", Variant::Primary).key("submit-edgetx-empty")
                } else if s.edgetx_scanning {
                    disabled_button(p, "Checking…", Variant::Primary).key("submit-edgetx-checking")
                } else if s.edgetx_saving {
                    disabled_button(p, "Starting…", Variant::Primary).key("submit-edgetx-starting")
                } else if target_count == 0 {
                    disabled_button(p, "Import", Variant::Primary).key("submit-edgetx-none")
                } else {
                    let label = if !s.edgetx_include_already_imported && has_already_imported {
                        format!(
                            "Import {target_count} new file{}",
                            if target_count == 1 { "" } else { "s" }
                        )
                    } else {
                        format!(
                            "Import {target_count} file{}",
                            if target_count == 1 { "" } else { "s" }
                        )
                    };
                    button(p, &label, Variant::Primary)
                        .key("submit-edgetx")
                        .on_press(|s: &mut State| s.submit_edgetx())
                })
                .child(
                    button(p, "Cancel", Variant::Ghost)
                        .on_press(|s: &mut State| s.import_back()),
                ),
        );

    form
}

/// Summary breakdown, optional "Up to date, no new flights" notice, "Include
/// already-imported files" toggle, and the scrollable file list for EdgeTX imports.
fn edgetx_selection_section(s: &State, p: &Palette) -> El {
    let total = s.edgetx_files.len();
    let new_count = s.edgetx_scan.new_files.len();
    let imported_count = s.edgetx_scan.already_imported.len();
    let ignored_count = s.edgetx_scan.ignored_models.len();
    let invalid_count = s.edgetx_scan.invalid_names.len();

    let summary_text = if s.edgetx_scanning {
        format!(
            "Checking {total} file{}…",
            if total == 1 { "" } else { "s" }
        )
    } else {
        let mut parts = Vec::new();
        if new_count > 0 {
            parts.push(format!("{new_count} new"));
        }
        if imported_count > 0 {
            parts.push(format!("{imported_count} already imported"));
        }
        if ignored_count > 0 {
            parts.push(format!("{ignored_count} ignored"));
        }
        if invalid_count > 0 {
            parts.push(format!("{invalid_count} invalid"));
        }
        if parts.is_empty() {
            format!("{total} file{}", if total == 1 { "" } else { "s" })
        } else {
            parts.join(" · ")
        }
    };

    let header = row()
        .key("edgetx-summary-header")
        .w_full()
        .justify_between()
        .center_y()
        .gap(8.0)
        .child(
            text(summary_text)
                .font(p.font(SECTION))
                .color(p.muted_foreground),
        )
        .child(
            text("Clear all")
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .cursor(Cursor::Pointer)
                .hover_fill(p.row_hover)
                .on_press(|s: &mut State| s.clear_edgetx_files()),
        );

    let mut section = col().w_full().gap(8.0).child(header);

    if !s.edgetx_scanning && new_count == 0 && !s.edgetx_include_already_imported {
        let mut detail_parts = Vec::new();
        if imported_count > 0 {
            detail_parts.push(format!(
                "{imported_count} log file{} already imported",
                if imported_count == 1 { "" } else { "s" }
            ));
        }
        if ignored_count > 0 {
            detail_parts.push(format!("{ignored_count} from ignored models"));
        }
        if invalid_count > 0 {
            detail_parts.push(format!("{invalid_count} non-EdgeTX"));
        }
        let body = if detail_parts.is_empty() {
            "No new EdgeTX log files found in the selection.".to_owned()
        } else {
            format!("{}.", detail_parts.join(", "))
        };
        section = section.child(
            alert(p, Some("Up to date, no new flights"), &body, false)
                .key("edgetx-up-to-date"),
        );
    }

    if !s.edgetx_scanning && imported_count > 0 {
        let checked = s.edgetx_include_already_imported;
        let box_fill = if checked { p.secondary } else { p.background };
        let box_border = if checked { p.secondary } else { p.border };
        let mark = if checked { "✓" } else { "" };
        section = section.child(
            row()
                .key("edgetx-include-already-imported")
                .w_fit()
                .center_y()
                .gap(8.0)
                .py(2.0)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| s.toggle_edgetx_include_already_imported())
                .child(
                    row()
                        .w(16.0)
                        .h(16.0)
                        .center()
                        .radius(4.0)
                        .fill(box_fill)
                        .border(1.0, box_border)
                        .child(text(mark).font(p.font(BADGE)).color(p.background)),
                )
                .child(
                    text(format!(
                        "Include already-imported files ({imported_count})"
                    ))
                    .font(p.font(CAPTION))
                    .color(p.foreground),
                ),
        );
    }

    // Build displayed rows: new files first, then already-imported (only when
    // the toggle is enabled), then ignored / invalid files. When everything is
    // already imported and the toggle is off, skip the empty scroll box so the
    // "Up to date, no new flights" notice stays clean.
    if !s.edgetx_scanning {
        let mut rows: Vec<(&Path, Option<(&'static str, BadgeTone)>, bool)> = Vec::new();
        for path in &s.edgetx_scan.new_files {
            rows.push((path.as_path(), None, true));
        }
        if s.edgetx_include_already_imported {
            for (path, _) in &s.edgetx_scan.already_imported {
                rows.push((path.as_path(), Some(("Imported", BadgeTone::Stopped)), false));
            }
        }
        for (path, _) in &s.edgetx_scan.ignored_models {
            rows.push((path.as_path(), Some(("Ignored", BadgeTone::Warning)), false));
        }
        for path in &s.edgetx_scan.invalid_names {
            rows.push((path.as_path(), Some(("Invalid", BadgeTone::Stopped)), false));
        }

        if !rows.is_empty() {
            let mut list = col()
                .key("edgetx-rows-scroll")
                .w_full()
                .max_h(224.0)
                .scroll(rune::ScrollSpec::default())
                .radius(theme::RADIUS_CONTROL)
                .border(1.0, p.border)
                .px(8.0)
                .py(8.0)
                .gap(4.0);

            for (path, tag, primary) in rows {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let path_to_remove = path.to_path_buf();
                let mut row_el = row()
                    .key(name.clone())
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(
                        text(name)
                            .font(p.font(BODY))
                            .color(if primary { p.foreground } else { p.muted_foreground })
                            .grow(1.0)
                            .min_w(0.0),
                    );
                if let Some((tag_label, tone)) = tag {
                    row_el = row_el.child(badge(p, tag_label, tone));
                }
                row_el = row_el.child(
                    text("×")
                        .font(p.font(BODY))
                        .color(p.muted_foreground)
                        .cursor(Cursor::Pointer)
                        .hover_fill(p.row_hover)
                        .on_press(move |s: &mut State| s.remove_edgetx_file(&path_to_remove)),
                );
                list = list.child(row_el);
            }
            section = section.child(list);
        }
    }

    section
}

// ---------------------------------------------------------------------------
// VBar Cloud credentials (the web's `VbarCredentialsForm.tsx`)
// ---------------------------------------------------------------------------

/// The VBar credentials form, shared by fresh imports and VBar re-imports (the
/// web renders the same component for both; re-import just hides the optional
/// description). The credentials are held in memory for one request and never
/// written anywhere — the caption states exactly that promise.
fn vbar_form(s: &State, p: &Palette) -> El {
    let reimport = s.vbar_reimport_id.is_some();

    let username = TextInput::new("vbar-username", &s.vbar_username, |s: &mut State| {
        &mut s.vbar_username
    })
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_vbar())
    .build(p)
    .w_full();

    // Secure input: masked, no copy/undo, redacted in the a11y tree.
    let password = TextInput::new("vbar-password", &s.vbar_password, |s: &mut State| {
        &mut s.vbar_password
    })
    .secure()
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_vbar())
    .build(p)
    .w_full();

    let mut card_body = col()
        .w_full()
        .px(16.0)
        .py(16.0)
        .gap(theme::GAP)
        .child(field(p, "vstabi.info username", username, None))
        .child(field(p, "Password", password, None));
    if !reimport {
        let description =
            TextInput::new("vbar-description", &s.vbar_description, |s: &mut State| {
                &mut s.vbar_description
            })
            .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_vbar())
            .build(p)
            .w_full();
        card_body = card_body.child(field(p, "Description (optional)", description, None));
    }
    card_body = card_body.child(
        text(
            "Your credentials are sent once to vstabi.info to download your flights and are not stored."
                .to_owned(),
        )
        .font(p.font(CAPTION))
        .color(p.muted_foreground),
    );

    let mut form = col()
        .w_full()
        .gap(theme::GAP)
        .child(
            text(if reimport {
                "Re-import from VBar Cloud"
            } else {
                "Import from VBar Cloud"
            })
            .font(p.font(H2))
            .color(p.foreground)
            .key("form-title"),
        );

    // Keyed siblings: the error banner appears and disappears.
    if let Some(err) = &s.import_error {
        form = form.child(alert(p, None, err, true).key("error-alert"));
    }

    form = form
        .child(card::card(p, false).child(card_body).key("form-card"))
        .child(
            row()
                .gap(8.0)
                .key("form-actions")
                .child({
                    // The label stays the action name; the ellipsis only appears
                    // while the request is in flight (the web shows a separate
                    // busy view for that state).
                    let base = if reimport { "Re-import" } else { "Import" };
                    if s.vbar_saving {
                        disabled_button(p, &format!("{base}…"), Variant::Primary)
                    } else if !s.vbar_can_submit() {
                        disabled_button(p, base, Variant::Primary)
                    } else {
                        button(p, base, Variant::Primary)
                            .key("submit-vbar")
                            .on_press(|s: &mut State| s.submit_vbar())
                    }
                })
                .child(
                    button(p, "Cancel", Variant::Ghost)
                        .on_press(|s: &mut State| s.import_back()),
                ),
        );

    form
}

