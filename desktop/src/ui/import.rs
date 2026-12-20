//! The import screens — a port of `apps/frontend/src/components/import/*`:
//! the source picker + history (chooser), the manual entry form, the EdgeTX
//! drop form, the progress screen and the result screen.
//!
//! The screens are pure views over [`crate::state::State`]; every mutation goes
//! through a `State` method, and background work runs through the `Latest` slots
//! ([`crate::state::poll`] drains them). The web's `window.confirm` has no
//! counterpart here, so the history's delete uses a two-step inline confirm.

use rune::{Color, Cursor, El, FileDialogOptions, TextStyle, Tx, col, el, row, text, text_input};

use crate::db::imports::{ImportRecord, ImportStatus};
use crate::format;
use crate::import::types::parse_warnings;
use crate::state::{ImportStep, State, is_edgetx_name};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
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
        .child(text("Log flight").font(theme::H1).color(p.foreground));

    let body: El = match s.import_step {
        ImportStep::Chooser => chooser(s, p),
        ImportStep::Manual => manual_form(s, p),
        ImportStep::EdgeTx => edgetx_form(s, p),
        ImportStep::Progress => progress_screen(s, p),
        ImportStep::Result => result_screen(s, p),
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
        // TODO(vbar): the credentials screen lands with `crate::import::vbar`'s
        // parser; until then the card is shown dimmed and inert (see the module
        // docs for the missing dependencies).
        .child(
            source_card(
                p,
                "VBar Cloud",
                "Pull your flights straight from vstabi.info with your account login.",
                None,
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

    let mut column = col().w_full().child(picker);

    // The web shows action errors (re-import/delete/history) inside the history
    // card; here the state carries one shared error, shown above the card.
    if let Some(err) = &s.import_error {
        column = column
            .child(el().h(theme::GAP))
            .child(alert(p, None, err, true));
    }

    if let Some(history) = history_card(s, p) {
        column = column.child(el().h(theme::GAP)).child(history);
    }

    column
}

/// One source-picker card (`grid-cols-3` cells). `None` renders the card dimmed
/// and inert — the web's VBar card is the desktop's "not implemented yet" stub.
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
        .hover_border(p.sky)
        .child(
            col()
                .w_full()
                .px(16.0)
                .py(16.0)
                .gap(8.0)
                .child(text(title.to_owned()).font(BODY_BOLD).color(p.foreground))
                .child(
                    text(description.to_owned())
                        .font(CAPTION)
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

/// The "Previous imports" card, hidden while the first fetch is in flight or
/// when there are no rows (the web's `isPending || length === 0 → null`).
fn history_card(s: &State, p: &Palette) -> Option<El> {
    if s.import_history_loading || s.import_history.is_empty() {
        return None;
    }
    Some(
        card::card(p, false)
            .child(card::card_header(p, "Previous imports", None))
            .child(history_table(s, p)),
    )
}

/// Fixed column widths in points; the action column absorbs the remaining width.
const COL_SOURCE: f32 = 110.0;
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
            table = table.child(el().w_full().h(1.0).fill(p.border));
        }
        table = table.child(history_row(s, p, i, record));
    }
    table
}

fn head_cell(p: &Palette, label: &str, width: Option<f32>) -> El {
    let mut cell = row()
        .h(48.0)
        .px(16.0)
        .center_y()
        .child(text(label.to_uppercase()).font(theme::TABLE_HEAD).color(p.muted_foreground));
    cell = match width {
        Some(w) => cell.w(w),
        None => cell.grow(1.0),
    };
    cell
}

fn history_row(s: &State, p: &Palette, index: usize, record: &ImportRecord) -> El {
    let cell = |width: Option<f32>, content: El| {
        let mut c = row().px(16.0).py(16.0).center_y().child(content);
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
        .child(cell(Some(COL_SOURCE), badge(p, &record.format, BadgeTone::Outline)))
        .child(cell(
            Some(COL_DATE),
            text(format::timestamp(record.created_at))
                .font(NUMBER)
                .color(p.foreground),
        ));

    match record.status {
        ImportStatus::Running => {
            let message = record.message.clone().unwrap_or_else(|| match record.total {
                Some(total) => format!("{}/{}", record.processed.unwrap_or(0), total),
                None => "Working…".to_owned(),
            });
            line = line.child(
                cell(None, {
                    let message = text(message).font(BODY).color(p.muted_foreground);
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(badge(p, "Running", BadgeTone::Running))
                        .child(message)
                }),
            );
        }
        ImportStatus::Error => {
            let message = record
                .error_message
                .clone()
                .unwrap_or_else(|| "Something went wrong during import.".to_owned());
            line = line.child(
                cell(None, {
                    let message = text(message).font(BODY).color(p.muted_foreground);
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(badge(p, "Error", BadgeTone::Error))
                        .child(message)
                }),
            );
        }
        ImportStatus::Complete => {
            line = line
                .child(cell(Some(COL_COUNT), count_cell(p, record.counts.flights)))
                .child(cell(Some(COL_COUNT), count_cell(p, record.counts.batteries)))
                .child(cell(Some(COL_COUNT), count_cell(p, record.counts.models)));
        }
    }

    line = line.child(cell(None, history_actions(s, p, index, record)));
    line
}

fn count_cell(p: &Palette, count: i64) -> El {
    text(count.to_string()).font(NUMBER).color(p.foreground)
}

/// The row's action links: re-import + delete (two-step confirm), disabled
/// while an action is in flight or the row is still running (the web's
/// `isPending` / `status === 'running'` guards).
fn history_actions(s: &State, p: &Palette, index: usize, record: &ImportRecord) -> El {
    let armed = s.pending_delete == Some(record.id);
    let enabled = !s.import_busy && record.status != ImportStatus::Running;
    // Hoisted out of the closures: they must be `'static`, so they capture the
    // id by value, not the `record` reference.
    let id = record.id;

    if armed {
        // The web uses `window.confirm('Delete this import and all flights it
        // created?')`; the inline confirm replaces it.
        return row()
            .w_full()
            .justify_end()
            .center_y()
            .gap(12.0)
            .child(
                text_link(
                    "Confirm delete",
                    p.punch,
                    true,
                    move |s: &mut State| s.delete_import(id),
                )
                .key(format!("history-confirm-delete-{index}")),
            )
            .child(
                text_link("Cancel", p.muted_foreground, true, |s: &mut State| {
                    s.pending_delete = None;
                })
                .key(format!("history-cancel-delete-{index}")),
            );
    }

    row()
        .w_full()
        .justify_end()
        .center_y()
        .gap(12.0)
        .child(
            text_link(
                "Re-import",
                p.foreground,
                enabled,
                move |s: &mut State| s.reimport_import(id),
            )
            .key(format!("history-reimport-{index}")),
        )
        .child(
            text_link(
                "Delete",
                p.punch,
                enabled,
                move |s: &mut State| s.toggle_delete_confirm(id),
            )
            .key(format!("history-delete-{index}")),
        )
}

/// A small caption-sized pressable text link; disabled links dim and drop the
/// pointer cursor without keeping a handler.
fn text_link(
    label: &str,
    color: Color,
    enabled: bool,
    f: impl Fn(&mut State) + 'static,
) -> El {
    let mut link = text(label.to_owned())
        .font(CAPTION)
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

/// [`Badge`](apps/frontend/src/components/ui/badge.tsx) tones used by the history.
enum BadgeTone {
    /// `variant="outline"` — the source cell.
    Outline,
    /// The running pill.
    Running,
    /// `variant="destructive"` — the error pill.
    Error,
}

fn badge(p: &Palette, label: &str, tone: BadgeTone) -> El {
    let (border, fg) = match tone {
        BadgeTone::Outline => (p.border, p.foreground),
        BadgeTone::Running => (p.sky, p.sky),
        BadgeTone::Error => (p.punch.alpha(0.5), p.punch),
    };
    row()
        .w_fit()
        .px(10.0)
        .py(2.0)
        .radius(theme::RADIUS_CONTROL)
        .border(1.0, border)
        .child(text(label.to_owned()).font(BADGE).color(fg))
}

/// The web's `Alert`: a rounded bordered box with an optional bold title over
/// a description. Destructive alerts tint everything `brand-punch`.
fn alert(p: &Palette, title: Option<&str>, body: &str, destructive: bool) -> El {
    let mut box_ = col()
        .w_full()
        .radius(theme::RADIUS_CARD)
        .border(1.0, if destructive { p.punch } else { p.border })
        .px(16.0)
        .py(16.0)
        .gap(4.0);
    if let Some(title) = title {
        box_ = box_.child(
            text(title.to_owned())
                .font(BODY_BOLD)
                .color(if destructive { p.punch } else { p.foreground }),
        );
    }
    box_ = box_.child(
        text(body.to_owned())
            .font(BODY)
            .color(if destructive { p.punch } else { p.muted_foreground }),
    );
    box_
}

/// The web's `WarningList`: an alert titled "N warnings" with one bullet per line.
fn warning_alert(p: &Palette, warnings: &[String]) -> El {
    let title = format!(
        "{} warning{}",
        warnings.len(),
        if warnings.len() == 1 { "" } else { "s" }
    );
    let body = warnings
        .iter()
        .map(|w| format!("• {w}"))
        .collect::<Vec<_>>()
        .join("\n");
    alert(p, Some(&title), &body, false)
}

// ---------------------------------------------------------------------------
// Manual entry (the web's `ManualFlightForm.tsx`)
// ---------------------------------------------------------------------------

fn manual_form(s: &State, p: &Palette) -> El {
    let model = text_input(&s.manual_model, theme::BODY.lh(18.0))
        .key("manual-model")
        .single_line()
        .w_full()
        .h(36.0)
        .px(12.0)
        .fill(p.background)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CONTROL)
        .color(p.foreground)
        .placeholder("e.g. Logo 700", p.muted_foreground)
        .on_edit(|s: &mut State| &mut s.manual_model)
        .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_manual());

    let date = text_input(&s.manual_date, theme::BODY.lh(18.0))
        .key("manual-date")
        .single_line()
        .w_full()
        .h(36.0)
        .px(12.0)
        .fill(p.background)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CONTROL)
        .color(p.foreground)
        .placeholder("YYYY-MM-DD or YYYY-MM-DD HH:MM", p.muted_foreground)
        .on_edit(|s: &mut State| &mut s.manual_date)
        .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_manual());

    let minutes = number_input(p, "manual-minutes", &s.manual_minutes, "min", |s: &mut State| {
        &mut s.manual_minutes
    })
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_manual());
    let seconds = number_input(p, "manual-seconds", &s.manual_seconds, "sec", |s: &mut State| {
        &mut s.manual_seconds
    })
    .on_submit(|s: &mut State, _tx: &mut Tx| s.submit_manual());

    let duration = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(minutes.w(96.0))
        .child(text("min").font(BODY).color(p.muted_foreground))
        .child(seconds.w(96.0))
        .child(text("sec").font(BODY).color(p.muted_foreground));

    let mut form = col()
        .w_full()
        .gap(theme::GAP)
        .child(text("Log a flight manually").font(H2).color(p.foreground));

    if let Some(err) = &s.import_error {
        form = form.child(alert(p, None, err, true));
    }

    form = form
        .child(
            card::card(p, false).child(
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
            ),
        )
        .child(
            row()
                .gap(8.0)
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
        .child(text(label.to_owned()).font(BODY_MEDIUM).color(p.foreground))
        .child(control);
    if let Some(hint) = hint {
        column = column.child(
            text(hint.to_owned())
                .font(CAPTION)
                .color(p.muted_foreground)
                .mt(4.0),
        );
    }
    column
}

/// One numeric form input (`type="number"` on the web), sharing the manual
/// form's input styling.
fn number_input(
    p: &Palette,
    key: &'static str,
    edit: &rune::TextEdit,
    placeholder: &str,
    getter: impl for<'a> Fn(&'a mut State) -> &'a mut rune::TextEdit + Copy + 'static,
) -> El {
    text_input(edit, theme::BODY.lh(18.0))
        .key(key)
        .single_line()
        .h(36.0)
        .px(12.0)
        .fill(p.background)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CONTROL)
        .color(p.foreground)
        .placeholder(placeholder, p.muted_foreground)
        .on_edit(getter)
}

// ---------------------------------------------------------------------------
// EdgeTX drop form (the web's `EdgetxDropForm.tsx`)
// ---------------------------------------------------------------------------

fn edgetx_form(s: &State, p: &Palette) -> El {
    let zone_border = if s.edgetx_hover { p.sky } else { p.border };
    let zone_fill = if s.edgetx_hover {
        p.accent.alpha(0.1)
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
                .font(BODY)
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
        .child(text("Import EdgeTX logs").font(H2).color(p.foreground));

    if let Some(err) = &s.import_error {
        form = form.child(alert(p, None, err, true));
    }

    form = form.child(drop_zone);

    if !s.edgetx_files.is_empty() {
        form = form.child(edgetx_file_list(s, p));
    }

    // Files that do not match `<model>-YYYY-MM-DD-HHMMSS.csv` are skipped by
    // the parser — warn up front, like the web.
    let skipped = s
        .edgetx_files
        .iter()
        .filter(|path| {
            !is_edgetx_name(
                &path
                    .file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default(),
            )
        })
        .count();
    if skipped > 0 {
        form = form.child(alert(
            p,
            None,
            &format!(
                "{} file{} don't match the EdgeTX name pattern <model>-YYYY-MM-DD-HHMMSS.csv and will be skipped by the parser.",
                skipped,
                if skipped == 1 { "" } else { "s" }
            ),
            false,
        ));
    }

    let count = s.edgetx_files.len();
    form = form
        .child(
            row()
                .gap(8.0)
                .child(if count == 0 {
                    disabled_button(p, "Import", Variant::Primary)
                } else {
                    button(
                        p,
                        &format!("Import {count} file{}", if count == 1 { "" } else { "s" }),
                        Variant::Primary,
                    )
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

/// The chosen-files list: a count header with "Clear all", then a scrollable
/// bordered box of file rows with remove buttons.
fn edgetx_file_list(s: &State, p: &Palette) -> El {
    let count = s.edgetx_files.len();
    let header = row()
        .w_full()
        .justify_between()
        .center_y()
        .gap(8.0)
        .child(
            text(format!(
                "{} file{}",
                count,
                if count == 1 { "" } else { "s" }
            ))
            .font(SECTION)
            .color(p.muted_foreground),
        )
        .child(
            text("Clear all")
                .font(CAPTION)
                .color(p.muted_foreground)
                .cursor(Cursor::Pointer)
                .hover_fill(p.row_hover)
                .on_press(|s: &mut State| s.clear_edgetx_files()),
        );

    let mut list = col()
        .w_full()
        .max_h(224.0)
        .scroll(rune::ScrollSpec::default())
        .radius(theme::RADIUS_CONTROL)
        .border(1.0, p.border)
        .px(8.0)
        .py(8.0)
        .gap(4.0);

    for (index, path) in s.edgetx_files.iter().enumerate() {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let matches = is_edgetx_name(&name);
        list = list.child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    text(name)
                        .font(BODY)
                        .color(if matches { p.foreground } else { p.muted_foreground })
                        .grow(1.0),
                )
                .child(
                    text("×")
                        .font(BODY)
                        .color(p.muted_foreground)
                        .cursor(Cursor::Pointer)
                        .hover_fill(p.row_hover)
                        .on_press(move |s: &mut State| s.remove_edgetx_file(index)),
                ),
        );
    }

    col().w_full().gap(4.0).child(header).child(list)
}

// ---------------------------------------------------------------------------
// Progress (the web's `ImportProgress.tsx`)
// ---------------------------------------------------------------------------

fn progress_screen(s: &State, p: &Palette) -> El {
    let Some(record) = &s.import_record else {
        // The first poll has not landed yet — the web shows a spinner over
        // "Finishing up…"; Rune has no spinner primitive, so the text stands alone.
        return centered_note("Finishing up…", p.muted_foreground);
    };

    match record.status {
        ImportStatus::Error => {
            let message = record
                .error_message
                .clone()
                .or_else(|| s.active_pipeline_err.clone())
                .unwrap_or_else(|| "Something went wrong during import.".to_owned());
            let mut column = col()
                .w_full()
                .gap(theme::GAP)
                .child(alert(p, Some("Import failed"), &message, true));
            let warnings = parse_warnings(record.warnings.as_deref());
            if !warnings.is_empty() {
                column = column.child(warning_alert(p, &warnings));
            }
            column = column
                .child(
                    button(p, "Try again", Variant::Primary)
                        .on_press(|s: &mut State| s.retry_import()),
                );
            column
        }
        _ => {
            // Running (and the transient Complete hand-off, which flips the step
            // to Result on the next poll).
            let phase = phase_label(record.phase.as_deref());
            let message = record
                .message
                .clone()
                .unwrap_or_else(|| "Please keep this page open…".to_owned());

            let mut column = col()
                .w_full()
                .py(32.0)
                .gap(theme::GAP)
                .child(
                    row()
                        .gap(12.0)
                        .center_y()
                        .child(
                            text("●")
                                .font(BODY)
                                .color(p.sky),
                        )
                        .child(
                            col()
                                .gap(2.0)
                                .child(text(phase).font(BODY_BOLD).color(p.foreground))
                                .child(text(message).font(BODY).color(p.muted_foreground)),
                        ),
                );

            if let Some(total) = record.total.filter(|total| *total > 0) {
                let processed = record.processed.unwrap_or(0);
                let fraction = (processed as f32 / total as f32).clamp(0.0, 1.0);
                // Rune has no progress primitive: a rounded track row whose sky
                // fill takes `fraction` of the free width via weighted `grow()`.
                column = column.child(
                    col()
                        .w_full()
                        .gap(4.0)
                        .child(
                            row()
                                .w_full()
                                .h(8.0)
                                .radius(999.0)
                                .fill(p.border)
                                .child(el().grow(fraction).radius(999.0).fill(p.sky))
                                .child(el().grow(1.0 - fraction)),
                        )
                        .child(
                            text(format!("{processed} / {total}"))
                                .font(NUMBER)
                                .color(p.muted_foreground),
                        ),
                );
            }

            let warnings = parse_warnings(record.warnings.as_deref());
            if !warnings.is_empty() {
                column = column.child(warning_alert(p, &warnings));
            }
            column
        }
    }
}

/// The web's `PHASE_LABELS` map; unknown phases pass through, absent phase is
/// "Working".
fn phase_label(phase: Option<&str>) -> String {
    match phase {
        Some("login") => "Connecting".to_owned(),
        Some("flights") => "Downloading flights".to_owned(),
        Some("batteries") => "Downloading batteries".to_owned(),
        Some("parse") => "Reading logs".to_owned(),
        Some("persist") => "Saving".to_owned(),
        Some(other) => other.to_owned(),
        None => "Working".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Result (the web's `ImportResult.tsx`)
// ---------------------------------------------------------------------------

fn result_screen(s: &State, p: &Palette) -> El {
    let Some(record) = &s.import_record else {
        // Unreachable in practice: the step flips to Result only with a record.
        return centered_note("Finishing up…", p.muted_foreground);
    };
    let counts = record.counts;

    let mut column = col()
        .w_full()
        .gap(theme::GAP)
        .child(text("Import complete").font(H2).color(p.foreground))
        .child(
            row()
                .w_full()
                .gap(theme::GAP)
                .child(card::stat_card(p, "Flights", &counts.flights.to_string()).grow(1.0))
                .child(card::stat_card(p, "Models", &counts.models.to_string()).grow(1.0))
                .child(card::stat_card(p, "Batteries", &counts.batteries.to_string()).grow(1.0)),
        );

    if counts.flights == 0 {
        column = column.child(alert(
            p,
            Some("No new flights were added"),
            "These logs may already have been imported — flights are matched by model and start time.",
            false,
        ));
    }

    let warnings = parse_warnings(record.warnings.as_deref());
    if !warnings.is_empty() {
        column = column.child(warning_alert(p, &warnings));
    }

    column = column
        .child(
            row()
                .gap(8.0)
                .child(
                    button(p, "View flights", Variant::Primary)
                        .on_press(|s: &mut State| s.view_flights()),
                )
                .child(
                    button(p, "Import more", Variant::Outline)
                        .on_press(|s: &mut State| s.import_more()),
                ),
        );

    column
}

/// `py-12 text-center` paragraph used by the web's loading states.
fn centered_note(message: &str, color: Color) -> El {
    row()
        .w_full()
        .py(48.0)
        .center()
        .child(text(message.to_owned()).font(theme::PARAGRAPH).color(color))
}
