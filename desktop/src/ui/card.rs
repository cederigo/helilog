//! Card primitives mirroring `apps/frontend/src/components/ui/card.tsx` and the
//! dashboard's card compositions (stat cards, titled list cards, ranked rows).

use rune::{Align, El, col, el, row, spacer, text};

use super::theme::{
    self, BODY_MEDIUM, CAPTION, Palette, SECTION, STAT_VALUE,
};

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
            .gap(4.0)
            .child(text(label.to_uppercase()).font(SECTION).color(p.muted_foreground))
            .child(text(value.to_owned()).font(STAT_VALUE).color(p.foreground)),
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

