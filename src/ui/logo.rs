//! Square brand logo component and embedded app icon bytes.
//!
//! All brand logo usages route through this module so replacing the artwork later
//! only requires swapping the files under `assets/` (`logo.svg`,
//! `logo-inverted.svg`, `logo.png`, and `logo.ico`).

use rune::{El, Icon, icon, row};

use super::theme::Palette;

/// Master monochrome (`currentColor`) vector mark rendered in the sidebar brand
/// header; adapts automatically to every HeliLog theme.
pub static LOGO_MARK: Icon = Icon::svg("helilog-logo", include_str!("../../assets/logo.svg"));

/// Inverted solid `currentColor` variant used at small sizes (`<= 24px`, such as
/// Settings theme mini-previews) for crisp legibility.
pub static LOGO_MARK_SMALL: Icon =
    Icon::svg("helilog-logo-small", include_str!("../../assets/logo-inverted.svg"));

/// Embedded `256×256` RGBA PNG passed to [`rune::set_app_icon`] at startup so the
/// OS window switcher, taskbar, and Dock display the same square logo.
pub const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/logo.png");

/// Size threshold below which [`brand_logo`] switches to [`LOGO_MARK_SMALL`].
const SMALL_LOGO_MAX_SIZE: f32 = 24.0;

/// Render HeliLog's borderless square brand logo at `size × size` points.
pub fn brand_logo(p: &Palette, size: f32) -> El {
    let mark = if size <= SMALL_LOGO_MAX_SIZE {
        &LOGO_MARK_SMALL
    } else {
        &LOGO_MARK
    };
    row()
        .size(size, size)
        .center()
        .child(icon(mark, size).color(p.primary_text))
}
