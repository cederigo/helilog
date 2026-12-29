//! Settings screen (`Route::Settings`): Appearance theme gallery with live
//! mini-previews for all built-in helicopter themes, plus read-only local data
//! storage paths.

use rune::{Cursor, El, TextStyle, col, el, row, spacer, text};

use crate::state::State;
use crate::ui::card;
use crate::ui::logo::brand_logo;
use crate::ui::table::hairline;
use crate::ui::theme::{
    self, BODY, BODY_BOLD, BODY_MEDIUM, BUILTIN_THEMES, CAPTION, H1, Palette, SECTION, ThemePreset,
};

const BADGE_TEXT: TextStyle = TextStyle::new(10.0, 700.0).tracking(0.9);
const PREVIEW_LOGO: TextStyle = TextStyle::new(9.0, 900.0).tracking(1.2);
const PREVIEW_BTN: TextStyle = TextStyle::new(8.0, 700.0).tracking(0.8);
const PREVIEW_LABEL: TextStyle = TextStyle::new(8.0, 600.0).tracking(0.6);
const PREVIEW_VALUE: TextStyle = TextStyle::new(12.0, 800.0).features("'tnum' 1");

/// Top-level Settings screen.
pub fn settings_screen(s: &State, p: &Palette) -> El {
    let header = col()
        .key("settings-header")
        .w_full()
        .mb(24.0)
        .gap(4.0)
        .child(text("Settings").font(H1).color(p.foreground))
        .child(
            text("Choose your helicopter livery and inspect local desktop storage.")
                .font(BODY)
                .color(p.muted_foreground),
        );

    let mut page = col().w_full().gap(theme::GAP).child(header);

    if let Some(err) = &s.theme_save_error {
        page = page.child(
            col()
                .key("settings-theme-error")
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(4.0)
                .radius(theme::RADIUS_CARD)
                .fill(p.card)
                .border(1.0, p.danger)
                .child(text("Could not save theme preference").font(BODY_BOLD).color(p.danger))
                .child(text(err.clone()).font(CAPTION).color(p.danger).wrap()),
        );
    }

    page.child(appearance_card(s, p))
        .child(storage_card(s, p))
}

fn appearance_card(s: &State, p: &Palette) -> El {
    let active_id = s.active_theme_id();
    let active_name = BUILTIN_THEMES
        .iter()
        .find(|t| t.id == active_id)
        .map(|t| t.name)
        .unwrap_or("Logo 700 Dark");

    let active_caption = text(format!("Active: {active_name}"))
        .key("settings-active-theme")
        .font(CAPTION)
        .color(p.muted_foreground);

    let mut grid = col().key("settings-theme-grid").w_full().gap(theme::GAP);
    for (row_idx, chunk) in BUILTIN_THEMES.chunks(2).enumerate() {
        let mut r = row()
            .key(format!("theme-row-{row_idx}"))
            .w_full()
            .gap(theme::GAP);
        for preset in chunk {
            r = r.child(theme_card(p, *preset, preset.id == active_id));
        }
        if chunk.len() == 1 {
            r = r.child(el().key("theme-row-spacer").grow(1.0).min_w(0.0));
        }
        grid = grid.child(r);
    }

    card::card(p, false)
        .key("settings-appearance-card")
        .child(card::card_header(p, "Appearance", Some(active_caption)))
        .child(
            col()
                .w_full()
                .px(24.0)
                .pb(20.0)
                .gap(12.0)
                .child(
                    text("Select a built-in theme. Switching updates the entire app immediately.")
                        .font(CAPTION)
                        .color(p.muted_foreground),
                )
                .child(grid),
        )
}

fn theme_card(p: &Palette, preset: ThemePreset, active: bool) -> El {
    let preview_palette = theme::palette_for_id(preset.id);
    let mode_label = if preset.is_light() { "LIGHT" } else { "DARK" };
    let border_width = if active { 2.0 } else { 1.0 };
    let border_color = if active { p.secondary } else { p.border };

    // Show the 2 seed colors that drive the entire derived palette.
    let seed_dots = row()
        .center_y()
        .gap(4.0)
        .child(
            el().size(10.0, 10.0)
                .radius(5.0)
                .fill(preset.spec.primary.to_color())
                .border(1.0, p.border),
        )
        .child(
            el().size(10.0, 10.0)
                .radius(5.0)
                .fill(preset.spec.secondary.to_color())
                .border(1.0, p.border),
        );

    let mode_badge = row()
        .px(6.0)
        .py(2.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.background)
        .border(1.0, p.border)
        .child(text(mode_label).font(BADGE_TEXT).color(p.muted_foreground));

    let mut title_row = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(text(preset.name).font(BODY_BOLD).color(p.foreground))
        .child(seed_dots)
        .child(spacer())
        .child(mode_badge);

    if active {
        title_row = title_row.child(
            row()
                .key(format!("theme-active-badge-{}", preset.id))
                .px(6.0)
                .py(2.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(p.secondary.alpha(0.14))
                .border(1.0, p.secondary.alpha(0.55))
                .child(text("ACTIVE").font(BADGE_TEXT).color(p.secondary)),
        );
    }

    let id = preset.id;
    col()
        .key(format!("theme-card-{id}"))
        .grow(1.0)
        .min_w(0.0)
        .fill(p.background)
        .hover_fill(p.row_hover)
        .border(border_width, border_color)
        .hover_border(p.secondary)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.set_theme(id))
        .child(
            col()
                .w_full()
                .px(14.0)
                .pt(14.0)
                .pb(14.0)
                .gap(12.0)
                .child(theme_mini_preview(&preview_palette, id))
                .child(
                    col()
                        .w_full()
                        .gap(4.0)
                        .child(title_row)
                        .child(
                            text(preset.subtitle)
                                .font(CAPTION)
                                .color(p.muted_foreground)
                                .wrap(),
                        ),
                ),
        )
}

/// Miniature HeliLog UI wireframe rendered using the candidate theme's own [`Palette`].
fn theme_mini_preview(tp: &Palette, id: &str) -> El {
    let mini_sidebar = col()
        .w(88.0)
        .h_full()
        .fill(tp.background)
        .child(
            row()
                .w_full()
                .px(8.0)
                .py(7.0)
                .center_y()
                .gap(5.0)
                .child(brand_logo(tp, 15.0))
                .child(text("HELILOG").font(PREVIEW_LOGO).color(tp.primary_text)),
        )
        .child(el().w_full().h(1.0).fill(tp.border))
        .child(
            col()
                .w_full()
                .px(8.0)
                .py(7.0)
                .gap(6.0)
                .child(
                    row()
                        .center_y()
                        .gap(5.0)
                        .child(el().size(5.0, 5.0).radius(1.0).fill(tp.primary_text))
                        .child(el().w(34.0).h(4.0).radius(2.0).fill(tp.foreground.alpha(0.85))),
                )
                .child(
                    row()
                        .center_y()
                        .gap(5.0)
                        .child(el().size(5.0, 5.0).radius(1.0).fill(tp.muted_foreground.alpha(0.5)))
                        .child(el().w(28.0).h(4.0).radius(2.0).fill(tp.muted_foreground.alpha(0.45))),
                )
                .child(
                    row()
                        .center_y()
                        .gap(5.0)
                        .child(el().size(5.0, 5.0).radius(1.0).fill(tp.muted_foreground.alpha(0.5)))
                        .child(el().w(24.0).h(4.0).radius(2.0).fill(tp.muted_foreground.alpha(0.45))),
                ),
        )
        .child(spacer())
        .child(
            col()
                .w_full()
                .px(8.0)
                .pb(7.0)
                .child(
                    row()
                        .w_full()
                        .h(16.0)
                        .center()
                        .radius(theme::RADIUS_CONTROL)
                        .fill(tp.primary)
                        .child(text("LOG").font(PREVIEW_BTN).color(tp.primary_foreground)),
                ),
        );

    let stat_tile = col()
        .grow(1.0)
        .min_w(0.0)
        .fill(tp.card)
        .border(1.0, tp.border)
        .radius(theme::RADIUS_CONTROL)
        .clip_rounded(theme::RADIUS_CONTROL)
        .child(el().w_full().h(2.0).fill(tp.secondary))
        .child(
            col()
                .px(8.0)
                .py(6.0)
                .gap(2.0)
                .child(text("FLIGHTS").font(PREVIEW_LABEL).color(tp.muted_foreground))
                .child(text("148").font(PREVIEW_VALUE).color(tp.foreground)),
        );

    let streak_tile = col()
        .grow(1.0)
        .min_w(0.0)
        .fill(tp.streak_active_bg())
        .border(1.0, tp.primary_text.alpha(0.38))
        .radius(theme::RADIUS_CONTROL)
        .clip_rounded(theme::RADIUS_CONTROL)
        .child(el().w_full().h(2.0).fill(tp.primary))
        .child(
            col()
                .px(8.0)
                .py(6.0)
                .gap(2.0)
                .child(text("STREAK").font(PREVIEW_LABEL).color(tp.primary_text))
                .child(text("6d").font(PREVIEW_VALUE).color(tp.primary_text)),
        );

    let mut heatmap_strip = row().center_y().gap(3.0);
    for (idx, &level_color) in tp.heatmap_levels().iter().enumerate() {
        heatmap_strip = heatmap_strip.child(
            el().key(format!("preview-{id}-hm-{idx}"))
                .size(10.0, 10.0)
                .radius(2.0)
                .fill(level_color),
        );
    }

    let swatches = row()
        .center_y()
        .gap(6.0)
        .child(el().size(10.0, 10.0).radius(5.0).fill(tp.secondary))
        .child(el().size(10.0, 10.0).radius(5.0).fill(tp.danger));

    let mini_footer = row()
        .w_full()
        .center_y()
        .justify_between()
        .px(8.0)
        .py(6.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(tp.card)
        .border(1.0, tp.border)
        .child(heatmap_strip)
        .child(swatches);

    row()
        .key(format!("theme-preview-{id}"))
        .w_full()
        .h(106.0)
        .fill(tp.background)
        .border(1.0, tp.border)
        .radius(theme::RADIUS_CONTROL)
        .clip_rounded(theme::RADIUS_CONTROL)
        .child(mini_sidebar)
        .child(el().w(1.0).h_full().fill(tp.border))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .px(10.0)
                .py(10.0)
                .gap(8.0)
                .child(row().w_full().gap(8.0).child(stat_tile).child(streak_tile))
                .child(mini_footer),
        )
}

fn storage_card(s: &State, p: &Palette) -> El {
    let data_dir = s.config.data_dir.display().to_string();
    let db_path = s.config.db_path.display().to_string();
    let config_path = s.config.config_path().display().to_string();

    card::card(p, false)
        .key("settings-storage-card")
        .child(card::card_header(p, "Local Storage", None))
        .child(
            col()
                .w_full()
                .child(storage_row(p, "storage-data-dir", "Data directory", data_dir))
                .child(hairline(p))
                .child(storage_row(p, "storage-db-path", "Database", db_path))
                .child(hairline(p))
                .child(storage_row(p, "storage-config-path", "Config file", config_path)),
        )
}

fn storage_row(p: &Palette, key: &'static str, label: &'static str, value: String) -> El {
    row()
        .key(key)
        .w_full()
        .px(24.0)
        .py(12.0)
        .gap(16.0)
        .center_y()
        .child(
            text(label.to_uppercase())
                .font(SECTION)
                .color(p.muted_foreground)
                .w(150.0),
        )
        .child(
            text(value)
                .font(BODY_MEDIUM)
                .color(p.foreground)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}
