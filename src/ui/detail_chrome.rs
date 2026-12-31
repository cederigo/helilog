//! Shared UI primitives for the Model Detail and Flight Detail screens:
//! top bar (`← BACK` + `⚙ SETTINGS`), 220px editorial cover hero banner with smooth
//! bottom scrim and 0-photo compact fallback, 4-card KPI tiles, translucent banner
//! pills, and right-hand slide-over Settings drawers.

use rune::{
    Color, Cursor, El, Image, ScrollSpec, Shape, SurfaceFit, TextStyle, canvas_with, col, el, row,
    spacer, text,
};

use crate::state::State;
use crate::ui::button::{Variant, button};
use crate::ui::theme::{
    self, BODY_BOLD, BUTTON, CAPTION, Palette, SECTION, STAT_VALUE,
};

/// Shared full-width cover-photo hero banner height across Model Detail & Flight Detail.
pub const HERO_BANNER_HEIGHT: f32 = 220.0;

/// Width of the right-hand slide-over Settings drawer.
pub const SETTINGS_DRAWER_WIDTH: f32 = 400.0;

/// Large hero title typography rendered over the cover banner (`28px black`).
pub const HERO_TITLE: TextStyle = TextStyle::new(28.0, 900.0).tracking(-0.7);

/// Emphasized 12px semibold caption for pills, badges, and compact drawer controls.
pub const PILL_TEXT: TextStyle = TextStyle::new(12.0, 500.0).features("'tnum' 1");

/// Tabular stat readout for detail KPI tiles.
const KPI_VALUE: TextStyle = STAT_VALUE.features("'tnum' 1");

/// Theme-invariant editorial dark overlay tones rendered directly over cover photographs.
pub fn photo_scrim() -> Color {
    Color::srgb_u8(0x0d, 0x0d, 0x0d)
}

pub fn photo_foreground() -> Color {
    Color::srgb_u8(0xf6, 0xf7, 0xf9)
}

pub fn photo_border() -> Color {
    Color::srgb_u8(0xff, 0xff, 0xff).alpha(0.22)
}

/// Top action bar positioned directly above the hero banner:
/// `← BACK` on the left, `⚙ SETTINGS` (with optional quiet sky indicator dot) on the right.
pub fn detail_top_bar(
    p: &Palette,
    back_key: &'static str,
    on_back: fn(&mut State),
    settings_key: &'static str,
    settings_badge: bool,
    on_settings: fn(&mut State),
) -> El {
    let mut settings_btn = row()
        .key(settings_key)
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.background)
        .hover_fill(p.button_hover)
        .border(1.0, p.border)
        .hover_border(p.secondary)
        .cursor(Cursor::Pointer)
        .on_press(on_settings)
        .child(text("⚙").font(p.font(CAPTION)).color(p.foreground))
        .child(text("SETTINGS").font(p.font(BUTTON)).color(p.foreground));

    if settings_badge {
        settings_btn = settings_btn.child(
            el().key("settings-badge-dot")
                .size(7.0, 7.0)
                .radius(4.0)
                .fill(p.secondary),
        );
    }

    row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(16.0)
        .child(
            button(p, "← Back", Variant::Ghost)
                .key(back_key)
                .on_press(on_back),
        )
        .child(settings_btn)
}

/// Editorial cover-photo hero banner (`HERO_BANNER_HEIGHT`) with a smooth GPU-painted
/// dark bottom gradient scrim. Collapses cleanly into a compact accent-bar header card
/// when `cover` is `None`.
pub fn cover_hero_banner(
    p: &Palette,
    key: &'static str,
    cover: Option<&Image>,
    fallback_accent: Color,
    bottom_left: El,
    bottom_right: Option<El>,
) -> El {
    if let Some(img) = cover {
        let bg_color = photo_scrim();
        let scrim = canvas_with(move |size, _| build_bottom_scrim(size, bg_color))
            .w_full()
            .h_full()
            .absolute(0.0, 0.0);

        let mut footer = row()
            .w_full()
            .px(24.0)
            .pb(18.0)
            .pt(16.0)
            .items_end()
            .justify_between()
            .gap(16.0)
            .child(bottom_left);
        if let Some(right) = bottom_right {
            footer = footer.child(right);
        }

        let overlay = col()
            .w_full()
            .h_full()
            .absolute(0.0, 0.0)
            .child(spacer())
            .child(footer);

        el().key(key)
            .w_full()
            .h(HERO_BANNER_HEIGHT)
            .radius(theme::RADIUS_CARD)
            .clip_rounded(theme::RADIUS_CARD)
            .fill(bg_color)
            .border(1.0, p.border)
            .child(
                el().w_full()
                    .h_full()
                    .fill(bg_color)
                    .pixels_fit(img.pixels(), SurfaceFit::Fill),
            )
            .child(scrim)
            .child(overlay)
    } else {
        let mut header_row = row()
            .w_full()
            .px(24.0)
            .py(18.0)
            .center_y()
            .justify_between()
            .gap(16.0)
            .child(bottom_left);
        if let Some(right) = bottom_right {
            header_row = header_row.child(right);
        }

        col()
            .key(key)
            .w_full()
            .fill(p.card)
            .border(1.0, p.border)
            .radius(theme::RADIUS_CARD)
            .clip_rounded(theme::RADIUS_CARD)
            .child(el().w_full().h(3.0).fill(fallback_accent))
            .child(header_row)
    }
}

/// Multi-band vertical gradient scrim (`~0.06` top → `~0.94` bottom) using exact
/// non-overlapping 2px strips (no overlap seams) for crisp text contrast over photos.
fn build_bottom_scrim(size: [f32; 2], dark: Color) -> Shape {
    let [w, h] = size;
    if w <= 1.0 || h <= 1.0 {
        return Shape::new();
    }
    let total_px = h.ceil() as usize;
    let step = 2usize;
    let mut shape = Shape::new();
    let mut y = 0usize;
    while y < total_px {
        let next_y = (y + step).min(total_px);
        let t = (y as f32 + (next_y - y) as f32 * 0.5) / h;
        // Gentle transparency at the top so the helicopter shines, deepening smoothly
        // into near-solid dark charcoal behind the bottom headline and pills.
        let alpha = (0.06 + 0.88 * t * t).clamp(0.0, 0.94);
        shape = shape.rounded_rect([0.0, y as f32, w, (next_y - y) as f32], 0.0, dark.alpha(alpha));
        y = next_y;
    }
    shape
}

/// Translucent pill overlaid on the hero banner (or crisp bordered pill on a compact
/// no-photo header) for linked entities (`Logo 700`, battery) and metadata (`12S`, `3 photos`).
pub fn banner_pill(
    p: &Palette,
    label: String,
    fg: Color,
    over_photo: bool,
    clickable: bool,
) -> El {
    let (fill, border, hover_fill, hover_border) = if over_photo {
        (
            photo_scrim().alpha(0.76),
            photo_border(),
            photo_scrim().alpha(0.92),
            p.photo_secondary(),
        )
    } else {
        (p.background, p.border, p.row_hover, p.secondary)
    };
    let pill = row()
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .border(1.0, border)
        .child(text(label).font(p.font(PILL_TEXT)).color(fg));
    if clickable {
        pill.hover_border(hover_border)
            .hover_fill(hover_fill)
            .cursor(Cursor::Pointer)
    } else {
        pill
    }
}

/// One equal-width detail KPI tile matching the Dashboard's accent-bar stat cards,
/// with customizable top accent bar color and optional muted inline subtitle.
pub fn kpi_card(
    p: &Palette,
    key: &'static str,
    label: &str,
    value: String,
    subtitle: Option<String>,
    accent: Color,
) -> El {
    let mut readout = row()
        .w_full()
        .items_end()
        .gap(8.0)
        .child(text(value).font(p.font(KPI_VALUE)).color(p.foreground));
    if let Some(sub) = subtitle {
        readout = readout.child(
            text(sub)
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .pb(2.0),
        );
    }

    col()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .child(el().w_full().h(3.0).fill(accent))
        .child(
            col()
                .w_full()
                .px(16.0)
                .pt(12.0)
                .pb(14.0)
                .gap(6.0)
                .child(
                    text(label.to_uppercase())
                        .font(p.font(SECTION))
                        .color(p.muted_foreground),
                )
                .child(readout),
        )
}

/// Full-viewport dimmed backdrop + right-hand slide-over Settings drawer.
pub fn settings_drawer_overlay(
    p: &Palette,
    backdrop_key: &'static str,
    panel_key: &'static str,
    close_key: &'static str,
    title: &str,
    on_close: fn(&mut State),
    body: El,
) -> El {
    let header = row()
        .w_full()
        .px(20.0)
        .py(14.0)
        .center_y()
        .justify_between()
        .gap(12.0)
        .child(text(title.to_owned()).font(p.font(BODY_BOLD)).color(p.foreground))
        .child(
            button(p, "Close", Variant::Ghost)
                .key(close_key)
                .on_press(on_close),
        );

    let panel = col()
        .key(panel_key)
        .w(SETTINGS_DRAWER_WIDTH)
        .h_full()
        .fill(p.card)
        .border(1.0, p.border)
        .on_press(|_s: &mut State| {})
        .child(header)
        .child(el().w_full().h(1.0).fill(p.border))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .px(20.0)
                .py(16.0)
                .child(body),
        );

    row()
        .key(backdrop_key)
        .w_full()
        .h_full()
        .fill(p.backdrop_scrim(false))
        .absolute(0.0, 0.0)
        .on_press(on_close)
        .child(spacer())
        .child(panel)
}

/// Uppercase section heading inside a Settings slide-over drawer.
pub fn drawer_section_label(p: &Palette, label: &str, color: Color) -> El {
    text(label.to_uppercase()).font(p.font(SECTION)).color(color)
}

/// Hairline horizontal divider inside a Settings slide-over drawer.
pub fn drawer_divider(p: &Palette) -> El {
    el().w_full().h(1.0).fill(p.border)
}
