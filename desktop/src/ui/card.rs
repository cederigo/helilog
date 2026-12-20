//! Card primitives mirroring `apps/frontend/src/components/ui/card.tsx` and the
//! dashboard's card compositions (stat cards, titled list cards, ranked rows).

use rune::{Align, Color, El, TextStyle, col, el, row, spacer, text};

use super::theme::{
    self, BODY_MEDIUM, CAPTION, Palette, SECTION, STAT_VALUE,
};

/// Larger bold readout for the prominent Current Streak KPI card.
const STREAK_VALUE: TextStyle = TextStyle::new(24.0, 900.0).features("'tnum' 1");
/// Compact uppercase badge inside the streak card header (`BEST 8D`).
const STREAK_BADGE: TextStyle = TextStyle::new(11.0, 600.0).tracking(0.8).features("'tnum' 1");
/// Subtle neon-tinted dark charcoal card surface when a daily streak is active.
fn streak_active_bg() -> Color {
    Color::srgb_u8(0x1a, 0x1e, 0x11)
}

/// A web `Card`: `rounded-lg border bg-card overflow-hidden`, optionally with the
/// 3px `bg-secondary` accent bar on top (`<Card accent>`).
pub fn card(p: &Palette, accent: bool) -> El {
    let shell = col()
        .w_full()
        .fill(p.card)
        .border(1.0, p.border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD);
    if accent {
        shell.child(el().w_full().h(3.0).fill(p.sky))
    } else {
        shell
    }
}

/// One dashboard stat tile: `Card accent` + `CardContent p-4 pt-3` with an uppercase
/// `text-xs` label over a `text-xl font-bold` value.
pub fn stat_card(p: &Palette, label: &str, value: &str) -> El {
    card(p, true).child(
        col()
            .px(16.0)
            .pt(12.0)
            .pb(16.0)
            .gap(6.0)
            .child(
                row()
                    .w_full()
                    .h(20.0)
                    .center_y()
                    .child(text(label.to_uppercase()).font(SECTION).color(p.muted_foreground)),
            )
            .child(text(value.to_owned()).font(STAT_VALUE).color(p.foreground)),
    )
}

/// Prominent top-level KPI card for the daily flight streak: Brand Neon accent bar,
/// subtle tinted surface/border while active, inline `BEST <N>D` badge, and a larger
/// bold current-streak readout.
pub fn streak_stat_card(p: &Palette, current_days: i64, best_days: i64) -> El {
    let active = current_days > 0;
    let bg = if active { streak_active_bg() } else { p.card };
    let border = if active { p.neon.alpha(0.38) } else { p.border };
    let label_color = if active { p.neon } else { p.muted_foreground };
    let value_color = if active { p.neon } else { p.foreground };

    let best_badge = row()
        .h(20.0)
        .px(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.background.alpha(0.85))
        .border(1.0, p.border)
        .child(
            text(format!("BEST {best_days}D"))
                .font(STREAK_BADGE)
                .color(p.muted_foreground),
        );

    col()
        .w_full()
        .fill(bg)
        .border(1.0, border)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .child(el().w_full().h(3.0).fill(p.neon))
        .child(
            col()
                .w_full()
                .px(16.0)
                .pt(12.0)
                .pb(14.0)
                .gap(4.0)
                .child(
                    row()
                        .w_full()
                        .h(20.0)
                        .center_y()
                        .gap(8.0)
                        .child(text("CURRENT STREAK").font(SECTION).color(label_color))
                        .child(spacer())
                        .child(best_badge),
                )
                .child(
                    text(crate::format::streak_days(current_days))
                        .font(STREAK_VALUE)
                        .color(value_color),
                ),
        )
}

/// A card header row: `CardHeader` with the web's `pb-2 pt-4` overrides — uppercase
/// section title left, optional trailing action element right.
pub fn card_header(p: &Palette, title: &str, action: Option<El>) -> El {
    let mut header = row()
        .w_full()
        .px(24.0)
        .pt(16.0)
        .pb(8.0)
        .center_y()
        .child(text(title.to_uppercase()).font(SECTION).color(p.muted_foreground));
    if let Some(action) = action {
        header = header.child(spacer()).child(action);
    }
    header
}

/// A titled `Card` with an optional trailing action element in the header (the web's
/// "View All" link) and a vertical list body (`CardContent pb-4 gap-2`).
pub fn list_card(p: &Palette, title: &str, action: Option<El>, rows: Vec<El>) -> El {
    card(p, false)
        .child(card_header(p, title, action))
        .child(col().w_full().px(24.0).pb(16.0).gap(8.0).children(rows))
}

/// One ranked list row (Most Flown / Most-used Batteries): right-aligned index,
/// sky-colored name, trailing count in muted caption text.
pub fn rank_row(p: &Palette, rank: usize, name: El, count: &str) -> El {
    row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(
            text(rank.to_string())
                .font(CAPTION)
                .color(p.muted_foreground)
                .w(16.0)
                .align(Align::End),
        )
        .child(name)
        .child(spacer())
        .child(text(count.to_owned()).font(CAPTION).color(p.muted_foreground))
}

/// A sky-colored list-row name: `text-sm font-medium text-brand-sky`, clickable.
pub fn link_name(p: &Palette, label: &str) -> El {
    text(label.to_owned())
        .font(BODY_MEDIUM)
        .color(p.sky)
        .cursor(rune::Cursor::Pointer)
}

/// The "N flights" caption shared by ranked rows.
pub fn flights_caption(count: i64) -> String {
    format!("{count} flight{}", if count == 1 { "" } else { "s" })
}

