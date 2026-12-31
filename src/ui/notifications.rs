//! Top-of-app notification banner rail rendered pinned beneath the top nav bar.
//!
//! Purely presentational: consumes [`NotificationBanner`] view structs projected
//! by [`crate::state::State::active_banners`] and dispatches every click via
//! [`crate::state::State::handle_notification_action`].

use rune::{Color, Cursor, El, TextStyle, col, el, row, text};

use crate::notifications::{BannerAction, BannerActionStyle, BannerTone, NotificationBanner};
use crate::state::State;

use super::theme::{self, BODY_MEDIUM, BUTTON, CAPTION, Palette};

/// Badge typography inside banners (`text-xs font-semibold tracking-wider`).
const BANNER_BADGE: TextStyle = TextStyle::new(11.0, 700.0).tracking(0.8);

/// Compact tabular progress numbers (`12px` tabular numerals).
const PROGRESS_NUM: TextStyle = CAPTION.features("'tnum' 1");

/// Width of the inline progress bar track in points.
const PROGRESS_BAR_W: f32 = 88.0;

/// Render the pinned notification rail beneath `top_nav`, or `None` when there
/// are no active banners so the layout takes zero vertical space.
pub fn notification_rail(s: &State, p: &Palette) -> Option<El> {
    let banners = s.active_banners();
    if banners.is_empty() {
        return None;
    }

    let mut rail = col().w_full().key("notification-rail");
    for banner in banners {
        rail = rail.child(banner_strip(p, banner));
    }
    Some(rail)
}

fn banner_strip(p: &Palette, banner: NotificationBanner) -> El {
    let (accent, strip_tint) = tone_colors(p, banner.tone);

    let badge = row()
        .key("badge")
        .w_fit()
        .px(8.0)
        .py(2.0)
        .radius(theme::RADIUS_CONTROL)
        .border(1.0, accent.alpha(0.6))
        .fill(accent.alpha(0.12))
        .child(text(banner.badge).font(p.font(BANNER_BADGE)).color(accent));

    let mut message_col = col().key("message").grow(1.0).min_w(0.0).gap(2.0);
    let mut headline = row().w_full().min_w(0.0).center_y().gap(10.0).child(
        text(banner.title)
            .font(p.font(BODY_MEDIUM))
            .color(p.foreground)
            .min_w(0.0)
            .wrap()
            .key("title"),
    );

    if let Some((done, total)) = banner.progress {
        headline = headline.child(progress_indicator(p, accent, done, total).key("progress"));
    }

    message_col = message_col.child(headline);

    if let Some(detail) = banner.detail {
        message_col = message_col.child(
            text(detail)
                .font(p.font(CAPTION))
                .color(p.muted_foreground)
                .min_w(0.0)
                .wrap()
                .key("detail"),
        );
    }

    let mut actions_row = row().key("actions").w_fit().center_y().gap(8.0);
    for (i, action) in banner.actions.into_iter().enumerate() {
        actions_row = actions_row.child(banner_action_button(p, action, i));
    }
    if let Some(dismiss_action) = banner.dismiss_action {
        actions_row = actions_row.child(
            row()
                .key("dismiss")
                .w(28.0)
                .h(28.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(Color::TRANSPARENT)
                .hover_fill(p.row_hover)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    s.handle_notification_action(dismiss_action.clone());
                })
                .child(text("×").font(p.font(BODY_MEDIUM)).color(p.muted_foreground)),
        );
    }

    // Full-width tinted strip with centered `CONTENT_MAX_W` body so text and
    // controls align with the main page column beneath it.
    col()
        .key(banner.key)
        .w_full()
        .fill(p.card)
        .child(
            row()
                .w_full()
                .fill(strip_tint)
                .child(el().w(3.0).h_full().fill(accent))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .items_center()
                        .child(
                            row()
                                .w_full()
                                .max_w(theme::CONTENT_MAX_W)
                                .px(24.0)
                                .py(10.0)
                                .center_y()
                                .gap(12.0)
                                .child(badge)
                                .child(message_col)
                                .child(actions_row),
                        ),
                ),
        )
        .child(el().w_full().h(1.0).fill(p.border))
}

fn progress_indicator(p: &Palette, accent: Color, done: i64, total: i64) -> El {
    let ratio = if total > 0 {
        (done.clamp(0, total) as f32) / (total as f32)
    } else {
        0.0
    };
    let fill_w = (ratio * PROGRESS_BAR_W).clamp(0.0, PROGRESS_BAR_W);

    let track = row()
        .w(PROGRESS_BAR_W)
        .h(5.0)
        .radius(2.5)
        .fill(accent.alpha(0.22))
        .child(el().w(fill_w).h(5.0).radius(2.5).fill(accent));

    row()
        .w_fit()
        .center_y()
        .gap(8.0)
        .child(track)
        .child(
            text(format!("{done}/{total}"))
                .font(p.font(PROGRESS_NUM))
                .color(p.muted_foreground),
        )
}

fn banner_action_button(p: &Palette, item: BannerAction, idx: usize) -> El {
    let label = item.label.to_uppercase();
    let key = format!("action-{idx}-{}", item.label);

    if item.disabled {
        let (fill, fg, border) = match item.style {
            BannerActionStyle::Primary => (
                p.primary.alpha(0.45),
                p.primary_foreground.alpha(0.6),
                None,
            ),
            BannerActionStyle::Secondary => (
                p.background,
                p.foreground.alpha(0.45),
                Some(p.border),
            ),
            BannerActionStyle::Danger => (
                Color::TRANSPARENT,
                p.danger.alpha(0.45),
                Some(p.danger.alpha(0.3)),
            ),
        };
        let mut btn = row()
            .key(key)
            .h(28.0)
            .px(10.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .fill(fill)
            .child(text(label).font(p.font(BUTTON)).color(fg));
        if let Some(border_color) = border {
            btn = btn.border(1.0, border_color);
        }
        return btn;
    }

    let (fill, fg, hover, border) = match item.style {
        BannerActionStyle::Primary => (p.primary, p.primary_foreground, p.primary_hover(), None),
        BannerActionStyle::Secondary => {
            (p.background, p.foreground, p.button_hover, Some(p.border))
        }
        BannerActionStyle::Danger => (
            Color::TRANSPARENT,
            p.danger,
            p.danger.alpha(0.15),
            Some(p.danger.alpha(0.5)),
        ),
    };

    let action = item.action;
    let mut btn = row()
        .key(key)
        .h(28.0)
        .px(10.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .hover_fill(hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.handle_notification_action(action.clone()))
        .child(text(label).font(p.font(BUTTON)).color(fg));
    if let Some(border_color) = border {
        btn = btn.border(1.0, border_color);
    }
    btn
}

fn tone_colors(p: &Palette, tone: BannerTone) -> (Color, Color) {
    match tone {
        BannerTone::Progress => (p.secondary, p.secondary.alpha(0.08)),
        BannerTone::Action => (p.primary_text, p.primary.alpha(0.08)),
        BannerTone::Success => (p.primary_text, p.primary.alpha(0.07)),
        BannerTone::Warning => (p.primary_text, p.primary.alpha(0.09)),
        BannerTone::Error => (p.danger, p.danger.alpha(0.10)),
    }
}
