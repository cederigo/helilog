//! Top navigation bar mirroring the web app's `<nav>` (`apps/frontend/src/App.tsx`):
//! `border-b bg-card px-8 py-3` with the neon wordmark left and links right.

use rune::{Cursor, El, row, text};

use crate::state::Route;

use super::theme::{BODY_MEDIUM, LOGO, Palette};

/// The nav bar without its bottom border; callers stack a hairline under it.
pub fn top_nav(p: &Palette, active: Route) -> El {
    row()
        .w_full()
        .h(50.0)
        .px(32.0)
        .center_y()
        .justify_between()
        .fill(p.card)
        .child(
            text("HeliLog")
                .key("nav-logo")
                .font(LOGO)
                .color(p.primary_text)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut crate::state::State| {
                    s.navigate_top_level(Route::Dashboard)
                }),
        )
        .child(
            row()
                .gap(24.0)
                .children([Route::Batteries, Route::Settings].into_iter().map(|target| {
                    nav_link(p, target, active == target)
                })),
        )
}

/// A right-side nav link: `text-sm font-medium text-muted-foreground` (highlighted
/// in `foreground` when active).
fn nav_link(p: &Palette, target: Route, active: bool) -> El {
    text(target.title())
        .key(format!("nav-{}", target.title().to_lowercase()))
        .font(BODY_MEDIUM)
        .color(if active { p.foreground } else { p.muted_foreground })
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut crate::state::State| s.navigate_top_level(target))
}