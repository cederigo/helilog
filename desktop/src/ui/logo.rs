//! Square brand logo component and embedded app icon bytes.
//!
//! All brand logo usages route through this module so replacing the artwork later
//! only requires swapping the files under `desktop/assets/` (`logo.svg`, `logo.png`,
//! and `logo.ico`).

use rune::{Color, El, Icon, icon, row};

use super::theme::Palette;

/// Master square vector mark rendered inside the sidebar brand badge.
///
/// Monochrome SVGs using `currentColor` automatically adapt to every HeliLog theme;
/// multi-color SVGs with explicit `fill="#..."` colors render in their own palette.
pub static LOGO_MARK: Icon = Icon::svg("helilog-logo", include_str!("../../assets/logo.svg"));

/// Embedded `256×256` RGBA PNG passed to [`rune::set_app_icon`] at startup so the
/// OS window switcher, taskbar, and Dock display the same square logo.
pub const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/logo.png");

/// Render HeliLog's outlined square logo badge at `size × size` points.
pub fn brand_logo(p: &Palette, size: f32) -> El {
    let radius = if size >= 60.0 { 5.0 } else { 3.0 };
    row()
        .size(size, size)
        .center()
        .radius(radius)
        .fill(Color::TRANSPARENT)
        .border(1.5, p.primary_text)
        .child(icon(&LOGO_MARK, size).color(p.primary_text))
}
