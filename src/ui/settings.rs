//! Settings screen (`Route::Settings`): Antigravity-style Appearance settings
//! (System / Light / Dark mode, per-mode Preset dropdown, UI Font family & size,
//! and per-mode full-seed color customization with interactive HSV picker +
//! hex inputs + Reset), plus read-only local storage paths.

use rune::{
    Align, Color, Cursor, Drag, El, Phase, Shape, Side, TextStyle, Tx, canvas_with, col, el, row,
    spacer, text, text_input,
};

use crate::state::{Route, State};
use crate::ui::button::{Variant, button, disabled_button};
use crate::ui::card;
use crate::ui::table::hairline;
use crate::ui::theme::{
    self, AppearanceMode, BODY, BODY_BOLD, BODY_MEDIUM, BUILTIN_PRESETS, CAPTION, FontFamily,
    FontSize, H1, Palette, Rgb, SECTION, SeedSlot, ThemeMode,
};

/// Anchor key for the Appearance Preset dropdown trigger.
const PRESET_PICKER_KEY: &str = "settings-preset-picker";
/// Anchor key for the Appearance Font family dropdown trigger.
const FONT_PICKER_KEY: &str = "settings-font-picker";

/// Monospace/tabular style for hex color fields and readouts.
const HEX_TEXT: TextStyle = TextStyle::new(13.0, 500.0).features("'tnum' 1");
const PICKER_READOUT: TextStyle = TextStyle::new(12.0, 500.0).features("'tnum' 1");
const CHECK_TEXT: TextStyle = TextStyle::new(11.0, 700.0);

/// Dimensions for the anchored HSV color picker canvas controls.
const SV_PAD_W: f32 = 224.0;
const SV_PAD_H: f32 = 136.0;
const HUE_BAR_H: f32 = 14.0;

fn swatch_key(slot: SeedSlot) -> &'static str {
    match slot {
        SeedSlot::Background => "settings-swatch-background",
        SeedSlot::Card => "settings-swatch-card",
        SeedSlot::Border => "settings-swatch-border",
        SeedSlot::Foreground => "settings-swatch-foreground",
        SeedSlot::Primary => "settings-swatch-primary",
        SeedSlot::Secondary => "settings-swatch-secondary",
    }
}

fn hex_input_key(slot: SeedSlot) -> &'static str {
    match slot {
        SeedSlot::Background => "settings-hex-background",
        SeedSlot::Card => "settings-hex-card",
        SeedSlot::Border => "settings-hex-border",
        SeedSlot::Foreground => "settings-hex-foreground",
        SeedSlot::Primary => "settings-hex-primary",
        SeedSlot::Secondary => "settings-hex-secondary",
    }
}

/// Top-level Settings screen.
pub fn settings_screen(s: &State, p: &Palette, system_dark: bool) -> El {
    let active_mode = s.resolved_mode(system_dark);

    let header = col()
        .key("settings-header")
        .w_full()
        .mb(24.0)
        .gap(4.0)
        .child(text("Settings").font(p.font(H1)).color(p.foreground))
        .child(
            text("Configure application appearance and inspect local desktop storage.")
                .font(p.font(BODY))
                .color(p.muted_foreground),
        );

    let mut page = col().w_full().gap(theme::GAP).child(header);

    if let Some(err) = &s.appearance_save_error {
        page = page.child(
            col()
                .key("settings-appearance-error")
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(4.0)
                .radius(theme::RADIUS_CARD)
                .fill(p.card)
                .border(1.0, p.danger)
                .child(
                    text("Could not save appearance settings")
                        .font(p.font(BODY_BOLD))
                        .color(p.danger),
                )
                .child(text(err.clone()).font(p.font(CAPTION)).color(p.danger).wrap()),
        );
    }

    page.child(appearance_card(s, p, active_mode))
        .child(storage_card(s, p))
}

fn appearance_card(s: &State, p: &Palette, active_mode: ThemeMode) -> El {
    let mode_cfg = s.config.appearance.for_mode(active_mode);
    let preset_name = theme::preset_display_name(&mode_cfg.preset);
    let summary_text = match s.config.appearance.mode {
        AppearanceMode::System => format!("System ({}) · {preset_name}", active_mode.label()),
        AppearanceMode::Light => format!("Light · {preset_name}"),
        AppearanceMode::Dark => format!("Dark · {preset_name}"),
    };

    let active_caption = text(summary_text)
        .key("settings-active-appearance")
        .font(p.font(CAPTION))
        .color(p.muted_foreground);

    card::card(p, false)
        .key("settings-appearance-card")
        .child(card::card_header(p, "Appearance", Some(active_caption)))
        .child(hairline(p))
        .child(mode_row(s, p, active_mode))
        .child(hairline(p))
        .child(preset_row(s, p, active_mode))
        .child(hairline(p))
        .child(font_family_row(s, p))
        .child(hairline(p))
        .child(font_size_row(s, p))
        .child(hairline(p))
        .child(colors_section(s, p, active_mode))
}

/// Row 1: Theme mode (`System` | `Light` | `Dark`) segmented control.
fn mode_row(s: &State, p: &Palette, active_mode: ThemeMode) -> El {
    let current = s.config.appearance.mode;
    let subtitle = if current == AppearanceMode::System {
        format!(
            "Choose light, dark, or match your system appearance (currently {}).",
            active_mode.label()
        )
    } else {
        "Choose light, dark, or match your system appearance.".to_owned()
    };

    let mut segments = row()
        .key("settings-mode-control")
        .h(34.0)
        .px(3.0)
        .py(3.0)
        .gap(2.0)
        .center_y()
        .fill(p.background)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CONTROL);

    for mode in AppearanceMode::ALL {
        let selected = current == mode;
        let mut btn = row()
            .key(format!("settings-mode-{}", mode.key()))
            .h(26.0)
            .px(12.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| s.set_appearance_mode(mode, tx));

        if selected {
            btn = btn
                .fill(p.card)
                .border(1.0, p.secondary)
                .child(text(mode.label()).font(p.font(BODY_MEDIUM)).color(p.foreground));
        } else {
            btn = btn
                .fill(Color::TRANSPARENT)
                .hover_fill(p.row_hover)
                .child(text(mode.label()).font(p.font(BODY)).color(p.muted_foreground));
        }
        segments = segments.child(btn);
    }

    row()
        .key("settings-mode-row")
        .w_full()
        .px(24.0)
        .py(16.0)
        .gap(24.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("Theme").font(p.font(BODY_MEDIUM)).color(p.foreground))
                .child(
                    text(subtitle)
                        .font(p.font(CAPTION))
                        .color(p.muted_foreground)
                        .wrap(),
                ),
        )
        .child(segments)
}

/// Row 2: Preset dropdown selector scoped to the active polarity (`Dark` or `Light`).
fn preset_row(s: &State, p: &Palette, active_mode: ThemeMode) -> El {
    let mode_cfg = s.config.appearance.for_mode(active_mode);
    let seeds = s.config.appearance.resolved_seeds(active_mode);
    let label = theme::preset_display_name(&mode_cfg.preset);
    let border_color = if s.settings_preset_menu_open {
        p.secondary
    } else {
        p.border
    };
    let chevron = if s.settings_preset_menu_open { "▴" } else { "▾" };

    let trigger = row()
        .key(PRESET_PICKER_KEY)
        .h(36.0)
        .min_w(212.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .fill(p.background)
        .hover_fill(p.row_hover)
        .border(1.0, border_color)
        .hover_border(p.secondary)
        .radius(theme::RADIUS_CONTROL)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| {
            s.settings_font_menu_open = false;
            s.settings_color_picker = None;
            s.settings_preset_menu_open = !s.settings_preset_menu_open;
        })
        .child(preset_dots(p, seeds.primary, seeds.secondary))
        .child(text(label).font(p.font(BODY_MEDIUM)).color(p.foreground))
        .child(spacer())
        .child(text(chevron).font(p.font(CAPTION)).color(p.muted_foreground));

    row()
        .key("settings-preset-row")
        .w_full()
        .px(24.0)
        .py(16.0)
        .gap(24.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("Preset").font(p.font(BODY_MEDIUM)).color(p.foreground))
                .child(
                    text(format!(
                        "Color palette preset for {} mode.",
                        active_mode.label()
                    ))
                    .font(p.font(CAPTION))
                    .color(p.muted_foreground)
                    .wrap(),
                ),
        )
        .child(trigger)
}

/// Row 3: UI Font family dropdown selector (`Inter`, `System`, `IBM Plex Mono`,
/// `System Mono`, `Serif`).
fn font_family_row(s: &State, p: &Palette) -> El {
    let current = s.config.appearance.font;
    let border_color = if s.settings_font_menu_open {
        p.secondary
    } else {
        p.border
    };
    let chevron = if s.settings_font_menu_open { "▴" } else { "▾" };

    let trigger = row()
        .key(FONT_PICKER_KEY)
        .h(36.0)
        .min_w(212.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .fill(p.background)
        .hover_fill(p.row_hover)
        .border(1.0, border_color)
        .hover_border(p.secondary)
        .radius(theme::RADIUS_CONTROL)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| {
            s.settings_preset_menu_open = false;
            s.settings_color_picker = None;
            s.settings_font_menu_open = !s.settings_font_menu_open;
        })
        .child(
            text(current.label())
                .font(p.font_with_family(BODY_MEDIUM, current))
                .color(p.foreground),
        )
        .child(spacer())
        .child(text(chevron).font(p.font(CAPTION)).color(p.muted_foreground));

    row()
        .key("settings-font-row")
        .w_full()
        .px(24.0)
        .py(16.0)
        .gap(24.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("Font").font(p.font(BODY_MEDIUM)).color(p.foreground))
                .child(
                    text("Typeface used across navigation, tables, and headings.")
                        .font(p.font(CAPTION))
                        .color(p.muted_foreground)
                        .wrap(),
                ),
        )
        .child(trigger)
}

/// Row 4: UI Font size segmented control (`Small` | `Default` | `Large` | `XL`).
fn font_size_row(s: &State, p: &Palette) -> El {
    let current = s.config.appearance.font_size;

    let mut segments = row()
        .key("settings-font-size-control")
        .h(34.0)
        .px(3.0)
        .py(3.0)
        .gap(2.0)
        .center_y()
        .fill(p.background)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CONTROL);

    for size in FontSize::ALL {
        let selected = current == size;
        let mut btn = row()
            .key(format!("settings-font-size-{}", size.key()))
            .h(26.0)
            .px(12.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.set_appearance_font_size(size));

        if selected {
            btn = btn
                .fill(p.card)
                .border(1.0, p.secondary)
                .child(text(size.label()).font(p.font(BODY_MEDIUM)).color(p.foreground));
        } else {
            btn = btn
                .fill(Color::TRANSPARENT)
                .hover_fill(p.row_hover)
                .child(text(size.label()).font(p.font(BODY)).color(p.muted_foreground));
        }
        segments = segments.child(btn);
    }

    row()
        .key("settings-font-size-row")
        .w_full()
        .px(24.0)
        .py(16.0)
        .gap(24.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("Font size").font(p.font(BODY_MEDIUM)).color(p.foreground))
                .child(
                    text("Scale interface typography across all screens.")
                        .font(p.font(CAPTION))
                        .color(p.muted_foreground)
                        .wrap(),
                ),
        )
        .child(segments)
}

/// Section 5: Full-seed color customization (`Background`, `Card`, `Foreground`,
/// `Primary`, `Secondary`) for the active polarity, with swatch pickers, live
/// hex inputs, and Reset.
fn colors_section(s: &State, p: &Palette, active_mode: ThemeMode) -> El {
    let mode_cfg = s.config.appearance.for_mode(active_mode);
    let seeds = s.config.appearance.resolved_seeds(active_mode);

    let reset_btn = if mode_cfg.is_default() {
        disabled_button(p, "Reset", Variant::Outline).key("settings-reset-colors")
    } else {
        button(p, "Reset", Variant::Outline)
            .key("settings-reset-colors")
            .on_press(move |s: &mut State| s.reset_appearance_mode(active_mode))
    };

    let section_header = row()
        .key("settings-colors-header")
        .w_full()
        .px(24.0)
        .pt(16.0)
        .pb(12.0)
        .gap(24.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("Colors").font(p.font(BODY_MEDIUM)).color(p.foreground))
                .child(
                    text(format!(
                        "Customize {} mode seed colors. Editing any color switches Preset to Custom.",
                        active_mode.label()
                    ))
                    .font(p.font(CAPTION))
                    .color(p.muted_foreground)
                    .wrap(),
                ),
        )
        .child(reset_btn);

    let mut rows = col().key("settings-seed-list").w_full().pb(8.0);

    for (idx, slot) in SeedSlot::ALL.iter().copied().enumerate() {
        if idx > 0 {
            rows = rows.child(
                el().w_full()
                    .px(24.0)
                    .child(el().w_full().h(1.0).fill(p.border.alpha(0.55))),
            );
        }
        let derived = match slot {
            SeedSlot::Card => seeds.card.is_none(),
            SeedSlot::Border => seeds.border.is_none(),
            _ => false,
        };
        rows = rows.child(seed_color_row(
            s,
            p,
            active_mode,
            slot,
            seeds.get(slot),
            derived,
        ));
    }

    col()
        .key("settings-colors-section")
        .w_full()
        .child(section_header)
        .child(rows)
}

fn seed_color_row(
    s: &State,
    p: &Palette,
    active_mode: ThemeMode,
    slot: SeedSlot,
    seed_rgb: Rgb,
    derived: bool,
) -> El {
    let picker_open = s.settings_color_picker == Some((active_mode, slot));
    let swatch_border = if picker_open { p.secondary } else { p.border };

    let swatch_btn = row()
        .key(swatch_key(slot))
        .size(32.0, 32.0)
        .px(3.0)
        .py(3.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.background)
        .border(1.0, swatch_border)
        .hover_border(p.secondary)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.toggle_settings_color_picker(active_mode, slot))
        .child(
            el().w_full()
                .h_full()
                .radius(1.5)
                .fill(seed_rgb.to_color())
                .border(1.0, p.border),
        );

    let edit = s.settings_hex_edit(active_mode, slot);
    let is_valid_hex = Rgb::from_hex(&edit.text).is_some();
    let input_key = hex_input_key(slot);
    let input_border = if is_valid_hex { p.border } else { p.danger };
    let input_fg = if derived && !edit.focused {
        p.muted_foreground
    } else {
        p.foreground
    };

    let inner = text_input(edit, p.font(HEX_TEXT.lh(18.0)))
        .key(input_key)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .no_focus_ring()
        .color(input_fg)
        .placeholder("#rrggbb", p.muted_foreground)
        .on_edit(move |s: &mut State| s.settings_hex_edit_mut(active_mode, slot))
        .on_submit(move |s: &mut State, _tx: &mut Tx| {
            s.commit_settings_hex_slot(active_mode, slot);
        });

    let hex_box = row()
        .key(format!("{input_key}-box"))
        .w(112.0)
        .h(32.0)
        .px(10.0)
        .center_y()
        .fill(p.background)
        .border(1.0, input_border)
        .radius(theme::RADIUS_CONTROL)
        .focus_within_ring(1.0, -1.0, p.secondary)
        .cursor(Cursor::Text)
        .on_background_press(move |_s: &mut State, tx: &mut Tx| tx.focus(input_key, true))
        .child(inner);

    let mut controls = row().center_y().gap(8.0);
    match slot {
        SeedSlot::Card => {
            controls = controls.child(derive_seed_toggle(
                p,
                "settings-card-derive-toggle",
                "Derive from background",
                derived,
                move |s: &mut State| s.set_card_derive_from_background(active_mode, !derived),
            ));
        }
        SeedSlot::Border => {
            controls = controls.child(derive_seed_toggle(
                p,
                "settings-border-derive-toggle",
                "Derive from surface",
                derived,
                move |s: &mut State| s.set_border_derive(active_mode, !derived),
            ));
        }
        _ => {}
    }
    controls = controls.child(swatch_btn).child(hex_box);

    row()
        .key(format!("settings-seed-row-{}", slot.key()))
        .w_full()
        .px(24.0)
        .py(11.0)
        .gap(20.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(slot.label()).font(p.font(BODY_MEDIUM)).color(p.foreground))
                .child(
                    text(slot.description())
                        .font(p.font(CAPTION))
                        .color(p.muted_foreground)
                        .wrap(),
                ),
        )
        .child(controls)
}

/// Inline checkbox toggle on optional derived seed rows (`Card`, `Border`)
/// switching between automatic derivation and an explicit custom color.
fn derive_seed_toggle(
    p: &Palette,
    key: &'static str,
    label: &'static str,
    derived: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let box_fill = if derived { p.secondary } else { p.background };
    let box_border = if derived { p.secondary } else { p.border };
    let mark = if derived { "✓" } else { "" };

    row()
        .key(key)
        .h(32.0)
        .px(10.0)
        .mr(4.0)
        .gap(7.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            row()
                .size(15.0, 15.0)
                .center()
                .radius(3.0)
                .fill(box_fill)
                .border(1.0, box_border)
                .child(text(mark).font(p.font(CHECK_TEXT)).color(p.secondary_foreground())),
        )
        .child(
            text(label)
                .font(p.font(CAPTION))
                .color(if derived { p.foreground } else { p.muted_foreground }),
        )
}

fn preset_dots(p: &Palette, primary: Rgb, secondary: Rgb) -> El {
    row()
        .center_y()
        .gap(4.0)
        .child(
            el().size(10.0, 10.0)
                .radius(5.0)
                .fill(primary.to_color())
                .border(1.0, p.border),
        )
        .child(
            el().size(10.0, 10.0)
                .radius(5.0)
                .fill(secondary.to_color())
                .border(1.0, p.border),
        )
}

// ---------------------------------------------------------------------------
// Root-mounted overlays (Preset dropdown + Font dropdown + HSV Color Picker)
// ---------------------------------------------------------------------------

/// Root-mounted overlay for the Appearance Preset dropdown so it escapes the
/// content scroll container's clip.
pub fn settings_preset_dropdown_overlay(
    s: &State,
    p: &Palette,
    system_dark: bool,
) -> Option<(El, El)> {
    if s.route != Route::Settings || !s.settings_preset_menu_open {
        return None;
    }

    let active_mode = s.resolved_mode(system_dark);
    let active_preset = theme::normalize_preset_id(&s.config.appearance.for_mode(active_mode).preset);
    let current_seeds = s.config.appearance.resolved_seeds(active_mode);

    let backdrop = el()
        .key("settings-preset-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop(PRESET_PICKER_KEY)
        .on_background_press(|s: &mut State| s.settings_preset_menu_open = false);

    let mut list = col().w_full();
    for preset in BUILTIN_PRESETS {
        let seeds = preset.seeds_for(active_mode);
        list = list.child(preset_option_row(
            p,
            active_mode,
            preset.id,
            preset.name,
            seeds.primary,
            seeds.secondary,
            active_preset == preset.id,
        ));
    }

    list = list.child(hairline(p)).child(preset_option_row(
        p,
        active_mode,
        theme::PRESET_CUSTOM,
        "Custom",
        current_seeds.primary,
        current_seeds.secondary,
        active_preset == theme::PRESET_CUSTOM,
    ));

    let menu = col()
        .key("settings-preset-menu")
        .min_w(212.0)
        .max_w(280.0)
        .py(4.0)
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .anchored_fit(PRESET_PICKER_KEY, Side::Bottom, Align::End, 4.0)
        .child(list);

    Some((backdrop, menu))
}

fn preset_option_row(
    p: &Palette,
    active_mode: ThemeMode,
    preset_id: &'static str,
    label: &'static str,
    primary: Rgb,
    secondary: Rgb,
    selected: bool,
) -> El {
    let check = if selected { "✓" } else { "" };
    row()
        .key(format!("settings-preset-opt-{preset_id}"))
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .fill(Color::TRANSPARENT)
        .hover_fill(p.row_hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.set_appearance_preset(active_mode, preset_id))
        .child(text(check).font(p.font(CAPTION)).color(p.secondary).w(12.0))
        .child(preset_dots(p, primary, secondary))
        .child(
            text(label)
                .font(p.font(if selected { BODY_MEDIUM } else { BODY }))
                .color(if selected { p.secondary } else { p.foreground }),
        )
}

/// Root-mounted overlay for the Appearance Font dropdown, previewing each font
/// option in its own typeface.
pub fn settings_font_dropdown_overlay(s: &State, p: &Palette) -> Option<(El, El)> {
    if s.route != Route::Settings || !s.settings_font_menu_open {
        return None;
    }

    let current = s.config.appearance.font;

    let backdrop = el()
        .key("settings-font-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop(FONT_PICKER_KEY)
        .on_background_press(|s: &mut State| s.settings_font_menu_open = false);

    let mut list = col().w_full();
    for family in FontFamily::ALL {
        let selected = current == family;
        let check = if selected { "✓" } else { "" };
        list = list.child(
            row()
                .key(format!("settings-font-opt-{}", family.key()))
                .w_full()
                .px(12.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .fill(Color::TRANSPARENT)
                .hover_fill(p.row_hover)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.set_appearance_font(family))
                .child(text(check).font(p.font(CAPTION)).color(p.secondary).w(12.0))
                .child(
                    text(family.label())
                        .font(p.font_with_family(
                            if selected { BODY_MEDIUM } else { BODY },
                            family,
                        ))
                        .color(if selected { p.secondary } else { p.foreground }),
                ),
        );
    }

    let menu = col()
        .key("settings-font-menu")
        .min_w(212.0)
        .max_w(280.0)
        .py(4.0)
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .anchored_fit(FONT_PICKER_KEY, Side::Bottom, Align::End, 4.0)
        .child(list);

    Some((backdrop, menu))
}

/// Root-mounted anchored HSV color picker popover for a seed swatch button.
pub fn settings_color_picker_overlay(
    s: &State,
    p: &Palette,
    system_dark: bool,
) -> Option<(El, El)> {
    if s.route != Route::Settings {
        return None;
    }
    let active_mode = s.resolved_mode(system_dark);
    let (picker_mode, slot) = s.settings_color_picker?;
    if picker_mode != active_mode {
        return None;
    }

    let current_rgb = s.config.appearance.resolved_seeds(active_mode).get(slot);
    let (_, cur_s, cur_v) = current_rgb.to_hsv();
    let hue = s.settings_picker_hue;
    let anchor_key = swatch_key(slot);

    let backdrop = el()
        .key("settings-color-picker-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop(anchor_key)
        .on_background_press(|s: &mut State| s.settings_color_picker = None);

    let header = row()
        .w_full()
        .center_y()
        .justify_between()
        .child(text(slot.label()).font(p.font(BODY_MEDIUM)).color(p.foreground))
        .child(
            text(current_rgb.to_hex())
                .font(p.font(PICKER_READOUT))
                .color(p.muted_foreground),
        );

    // 2D Saturation × Value pad
    let sv_pad = canvas_with(move |size, _| build_sv_pad(size, hue, cur_s, cur_v))
        .key("settings-picker-sv-pad")
        .w(SV_PAD_W)
        .h(SV_PAD_H)
        .radius(theme::RADIUS_CONTROL)
        .clip_rounded(theme::RADIUS_CONTROL)
        .border(1.0, p.border)
        .cursor(Cursor::Crosshair)
        .on_drag(move |s: &mut State, d: &mut Drag, _tx: &mut Tx| {
            if d.w <= 1.0 || d.h <= 1.0 {
                return;
            }
            if d.phase == Phase::Up && d.cancelled() {
                return;
            }
            let sat = (d.x / d.w).clamp(0.0, 1.0) as f64;
            let val = (1.0 - d.y / d.h).clamp(0.0, 1.0) as f64;
            let persist = d.phase == Phase::Up;
            let h = s.settings_picker_hue;
            s.set_appearance_seed_hsv(active_mode, slot, h, sat, val, persist);
        });

    // Horizontal Hue rainbow bar
    let hue_bar = canvas_with(move |size, _| build_hue_bar(size, hue))
        .key("settings-picker-hue-bar")
        .w(SV_PAD_W)
        .h(HUE_BAR_H)
        .radius(theme::RADIUS_CONTROL)
        .clip_rounded(theme::RADIUS_CONTROL)
        .border(1.0, p.border)
        .cursor(Cursor::Pointer)
        .on_drag(move |s: &mut State, d: &mut Drag, _tx: &mut Tx| {
            if d.w <= 1.0 {
                return;
            }
            if d.phase == Phase::Up && d.cancelled() {
                return;
            }
            let new_hue = ((d.x / d.w).clamp(0.0, 1.0) as f64) * 359.5;
            let current = s.config.appearance.resolved_seeds(active_mode).get(slot);
            let (_, sat, val) = current.to_hsv();
            let persist = d.phase == Phase::Up;
            s.set_appearance_seed_hsv(active_mode, slot, new_hue, sat, val, persist);
        });

    // Curated quick swatches for this `(mode, slot)`
    let mut swatches = row().w(SV_PAD_W).justify_between().center_y();
    for (idx, swatch_rgb) in quick_swatches(active_mode, slot).iter().copied().enumerate() {
        let active = swatch_rgb == current_rgb;
        swatches = swatches.child(
            el().key(format!("settings-picker-swatch-{idx}"))
                .size(23.0, 23.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(swatch_rgb.to_color())
                .border(
                    if active { 2.0 } else { 1.0 },
                    if active { p.secondary } else { p.border },
                )
                .hover_border(p.secondary)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    let (h, _, _) = swatch_rgb.to_hsv();
                    s.settings_picker_hue = h;
                    s.set_appearance_seed(active_mode, slot, swatch_rgb, true);
                }),
        );
    }

    let popover = col()
        .key("settings-color-picker-popover")
        .w(SV_PAD_W + 24.0)
        .px(12.0)
        .py(12.0)
        .gap(10.0)
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .anchored_fit(anchor_key, Side::Bottom, Align::End, 6.0)
        .child(header)
        .child(sv_pad)
        .child(hue_bar)
        .child(swatches);

    Some((backdrop, popover))
}

fn build_sv_pad(size: [f32; 2], hue: f64, cur_s: f64, cur_v: f64) -> Shape {
    let [w, h] = size;
    if w <= 1.0 || h <= 1.0 {
        return Shape::new();
    }
    let cols = 40usize;
    let rows = 24usize;
    let cw = w / cols as f32;
    let ch = h / rows as f32;
    let mut shape = Shape::new();
    for r in 0..rows {
        let v = 1.0 - (r as f64 + 0.5) / rows as f64;
        let y0 = r as f32 * ch;
        let y1 = if r + 1 == rows {
            h
        } else {
            (r + 1) as f32 * ch + 0.5
        };
        for c in 0..cols {
            let s = (c as f64 + 0.5) / cols as f64;
            let x0 = c as f32 * cw;
            let x1 = if c + 1 == cols {
                w
            } else {
                (c + 1) as f32 * cw + 0.5
            };
            let color = Rgb::from_hsv(hue, s, v).to_color();
            shape = shape.rounded_rect([x0, y0, x1 - x0, y1 - y0], 0.0, color);
        }
    }

    // Crisp dual-ring crosshair marker for the current `(s, v)` pick.
    let cx = (cur_s as f32 * w).clamp(4.0, (w - 4.0).max(4.0));
    let cy = ((1.0 - cur_v as f32) * h).clamp(4.0, (h - 4.0).max(4.0));
    shape = shape
        .rounded_rect(
            [cx - 6.0, cy - 6.0, 12.0, 12.0],
            6.0,
            Color::srgb_u8(0x0b, 0x0d, 0x12).alpha(0.85),
        )
        .rounded_rect(
            [cx - 4.5, cy - 4.5, 9.0, 9.0],
            4.5,
            Color::srgb_u8(0xff, 0xff, 0xff),
        )
        .rounded_rect(
            [cx - 3.0, cy - 3.0, 6.0, 6.0],
            3.0,
            Rgb::from_hsv(hue, cur_s, cur_v).to_color(),
        );
    shape
}

fn build_hue_bar(size: [f32; 2], hue: f64) -> Shape {
    let [w, h] = size;
    if w <= 1.0 || h <= 1.0 {
        return Shape::new();
    }
    let steps = 48usize;
    let sw = w / steps as f32;
    let mut shape = Shape::new();
    for i in 0..steps {
        let deg = (i as f64 + 0.5) / steps as f64 * 360.0;
        let x0 = i as f32 * sw;
        let x1 = if i + 1 == steps {
            w
        } else {
            (i + 1) as f32 * sw + 0.5
        };
        shape = shape.rounded_rect(
            [x0, 0.0, x1 - x0, h],
            0.0,
            Rgb::from_hsv(deg, 1.0, 1.0).to_color(),
        );
    }
    let tx = ((hue.rem_euclid(360.0) / 360.0) as f32 * w).clamp(3.0, (w - 3.0).max(3.0));
    shape = shape
        .rounded_rect([tx - 3.0, 0.0, 6.0, h], 2.0, Color::srgb_u8(0x0b, 0x0d, 0x12))
        .rounded_rect(
            [tx - 2.0, 1.0, 4.0, (h - 2.0).max(1.0)],
            1.5,
            Color::srgb_u8(0xff, 0xff, 0xff),
        );
    shape
}

fn quick_swatches(mode: ThemeMode, slot: SeedSlot) -> [Rgb; 8] {
    match (mode, slot) {
        (ThemeMode::Dark, SeedSlot::Background) => [
            Rgb::new(0x0d, 0x0d, 0x0d), // Carbon Black (default)
            Rgb::new(0x11, 0x13, 0x18), // Slate Obsidian
            Rgb::new(0x13, 0x16, 0x1f), // Midnight Navy
            Rgb::new(0x1a, 0x1b, 0x26), // Tokyo Night
            Rgb::new(0x1e, 0x1e, 0x2e), // Catppuccin Mocha
            Rgb::new(0x1d, 0x20, 0x21), // Gruvbox Dark
            Rgb::new(0x18, 0x1c, 0x1a), // Everforest Dark
            Rgb::new(0x0f, 0x17, 0x2a), // Deep Slate
        ],
        (ThemeMode::Light, SeedSlot::Background) => [
            Rgb::new(0xff, 0xff, 0xff), // Pure White (default)
            Rgb::new(0xf8, 0xfa, 0xfc), // Cool Snow
            Rgb::new(0xf5, 0xf5, 0xf4), // Warm Stone
            Rgb::new(0xfb, 0xf7, 0xee), // Soft Paper
            Rgb::new(0xef, 0xf1, 0xf5), // Catppuccin Latte
            Rgb::new(0xfb, 0xf1, 0xc7), // Gruvbox Light
            Rgb::new(0xf3, 0xf6, 0xf4), // Sage Mist
            Rgb::new(0xf1, 0xf5, 0xf9), // Ice Gray
        ],
        (ThemeMode::Dark, SeedSlot::Card) => [
            Rgb::new(0x17, 0x17, 0x17), // Carbon Card (default)
            Rgb::new(0x1c, 0x1e, 0x26), // Slate Card
            Rgb::new(0x1e, 0x23, 0x33), // Midnight Card
            Rgb::new(0x24, 0x28, 0x3b), // Tokyo Night Surface
            Rgb::new(0x27, 0x27, 0x3a), // Catppuccin Surface
            Rgb::new(0x28, 0x28, 0x28), // Gruvbox Card
            Rgb::new(0x23, 0x2a, 0x27), // Everforest Card
            Rgb::new(0x1e, 0x29, 0x3b), // Deep Slate Card
        ],
        (ThemeMode::Light, SeedSlot::Card) => [
            Rgb::new(0xf4, 0xf6, 0xf8), // Matte Light Gray (default)
            Rgb::new(0xff, 0xff, 0xff), // Crisp White Card
            Rgb::new(0xf1, 0xf5, 0xf9), // Cool Slate Surface
            Rgb::new(0xee, 0xf2, 0xf6), // Soft Steel
            Rgb::new(0xf5, 0xf5, 0xf4), // Warm Stone
            Rgb::new(0xef, 0xf1, 0xf5), // Catppuccin Latte Surface
            Rgb::new(0xf3, 0xf4, 0xf6), // Neutral Gray
            Rgb::new(0xf8, 0xf4, 0xea), // Warm Paper
        ],
        (ThemeMode::Dark, SeedSlot::Border) => [
            Rgb::new(0x29, 0x29, 0x29), // Carbon Border (default)
            Rgb::new(0x1f, 0x1f, 0x23), // Subtle Hairline
            Rgb::new(0x33, 0x38, 0x45), // Slate Border
            Rgb::new(0x3b, 0x42, 0x61), // Tokyo Night Border
            Rgb::new(0x45, 0x47, 0x5a), // Catppuccin Surface1
            Rgb::new(0x50, 0x49, 0x45), // Gruvbox Border
            Rgb::new(0x3c, 0x48, 0x41), // Everforest Border
            Rgb::new(0x52, 0x52, 0x5b), // High-Contrast Zinc
        ],
        (ThemeMode::Light, SeedSlot::Border) => [
            Rgb::new(0xe1, 0xe5, 0xec), // Soft Slate (default)
            Rgb::new(0xeb, 0xee, 0xf2), // Subtle Mist
            Rgb::new(0xd1, 0xd5, 0xdb), // Neutral Gray
            Rgb::new(0xcb, 0xd5, 0xe1), // Cool Steel
            Rgb::new(0xd6, 0xd3, 0xd1), // Warm Stone
            Rgb::new(0xcc, 0xd0, 0xda), // Catppuccin Latte
            Rgb::new(0xb8, 0xc0, 0xcc), // Crisp Contrast
            Rgb::new(0x94, 0xa3, 0xb8), // Strong Border
        ],
        (ThemeMode::Dark, SeedSlot::Foreground) => [
            Rgb::new(0xf6, 0xf7, 0xf9), // Crisp White (default)
            Rgb::new(0xff, 0xff, 0xff), // Pure White
            Rgb::new(0xe2, 0xe8, 0xf0), // Cool Slate
            Rgb::new(0xd9, 0xe0, 0xee), // Soft Periwinkle
            Rgb::new(0xeb, 0xdb, 0xb2), // Warm Cream
            Rgb::new(0xd3, 0xc6, 0xaa), // Sand
            Rgb::new(0xc8, 0xd3, 0xf5), // Ice Tint
            Rgb::new(0xd4, 0xd4, 0xd8), // Zinc
        ],
        (ThemeMode::Light, SeedSlot::Foreground) => [
            Rgb::new(0x11, 0x13, 0x18), // Carbon Ink (default)
            Rgb::new(0x09, 0x09, 0x0b), // Deep Black
            Rgb::new(0x1e, 0x29, 0x3b), // Slate Ink
            Rgb::new(0x27, 0x27, 0x2a), // Charcoal
            Rgb::new(0x2e, 0x34, 0x40), // Nord Polar
            Rgb::new(0x3c, 0x38, 0x36), // Espresso
            Rgb::new(0x1f, 0x29, 0x37), // Graphite
            Rgb::new(0x2b, 0x33, 0x39), // Forest Ink
        ],
        (_, SeedSlot::Primary | SeedSlot::Secondary) => [
            Rgb::new(0xc4, 0xfa, 0x00), // Mikado Neon Yellow
            Rgb::new(0x29, 0xa8, 0xe0), // Mikado Sky Blue
            Rgb::new(0xeb, 0x52, 0x05), // Goosky Orange
            Rgb::new(0xef, 0x44, 0x44), // Racing Red
            Rgb::new(0x10, 0xb9, 0x81), // Emerald
            Rgb::new(0x38, 0xbd, 0xf8), // Electric Cyan
            Rgb::new(0x8b, 0x5c, 0xf6), // Violet
            Rgb::new(0xf5, 0x9e, 0x0b), // Amber Gold
        ],
    }
}

// ---------------------------------------------------------------------------
// Local Storage card (read-only)
// ---------------------------------------------------------------------------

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
                .font(p.font(SECTION))
                .color(p.muted_foreground)
                .w(150.0),
        )
        .child(
            text(value)
                .font(p.font(BODY_MEDIUM))
                .color(p.foreground)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}
