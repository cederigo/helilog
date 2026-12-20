//! HeliLog brand theme: the web app's dark tokens (`apps/frontend/src/index.css` `.dark`
//! variables + brand utilities) and its Tailwind type scale, as Rune colors and text styles.
//! Dark only — the web app is dark-only too (`<html class="dark">`).

use rune::tok::TextStyle;
use rune::Color;

/// Semantic colors of the dark theme, mirroring the web CSS variables 1:1.
pub struct Palette {
    /// `--background`
    pub background: Color,
    /// `--card`
    pub card: Color,
    /// `--border` / `--input`
    pub border: Color,
    /// `--foreground`
    pub foreground: Color,
    /// `--muted-foreground`
    pub muted_foreground: Color,
    /// `--primary` (buttons, logo-adjacent accents)
    pub primary: Color,
    /// `--primary-foreground`
    pub primary_foreground: Color,
    /// `--secondary`, and the `.text-brand-sky` utility used for links
    pub sky: Color,
    /// `.text-brand-neon` (logo)
    pub neon: Color,
    /// `.text-brand-punch` (errors)
    pub punch: Color,
    /// `hover:bg-muted/50` on table rows (pre-blended in sRGB, like CSS).
    pub row_hover: Color,
    /// `hover:bg-primary/90` on primary buttons (pre-blended in sRGB, like CSS).
    pub primary_hover: Color,
    /// `--accent`, the outline button's hover fill.
    pub accent: Color,
}

pub fn palette() -> Palette {
    Palette {
        background: Color::srgb_u8(0x0d, 0x0d, 0x0d),
        card: Color::srgb_u8(0x17, 0x17, 0x17),
        border: Color::srgb_u8(0x29, 0x29, 0x29),
        foreground: Color::srgb_u8(0xf6, 0xf7, 0xf9),
        muted_foreground: Color::srgb_u8(0x67, 0x71, 0x7e),
        primary: Color::srgb_u8(0xc4, 0xfa, 0x00),
        primary_foreground: Color::srgb_u8(0x10, 0x11, 0x14),
        sky: Color::srgb_u8(0x29, 0xa8, 0xe0),
        neon: Color::srgb_u8(0xc8, 0xf4, 0x00),
        punch: Color::srgb_u8(0xe8, 0x00, 0x3a),
        row_hover: Color::srgb_u8(0x1b, 0x1b, 0x1b),
        primary_hover: Color::srgb_u8(0xb3, 0xe3, 0x02),
        accent: Color::srgb_u8(0x1a, 0x5a, 0xa8),
    }
}

// ---------------------------------------------------------------------------
// Type scale: Tailwind sizes mapped to Inter (Rune's built-in family).
// Tracking values are `em` factors converted to points at the style's size.
// ---------------------------------------------------------------------------

/// `text-2xl font-black tracking-tight` — page titles.
pub const H1: TextStyle = TextStyle::new(24.0, 900.0).tracking(-0.6);

/// `text-lg font-black tracking-tight` — in-screen section headings ("Log a flight
/// manually", "Import complete", …).
pub const H2: TextStyle = TextStyle::new(18.0, 900.0).tracking(-0.45);
/// `text-xl font-black tracking-widest uppercase` — the nav logo.
pub const LOGO: TextStyle = TextStyle::new(20.0, 900.0).tracking(2.0);
/// `text-xl font-bold` — stat-card values.
pub const STAT_VALUE: TextStyle = TextStyle::new(20.0, 700.0);
/// Default paragraph size (16px regular).
pub const PARAGRAPH: TextStyle = TextStyle::new(16.0, 400.0);
/// `text-sm` — table cells and body text.
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0);
/// `text-sm font-medium` — nav links, list-row names.
pub const BODY_MEDIUM: TextStyle = TextStyle::new(14.0, 500.0);
/// `text-sm font-bold` — source-card titles, alert titles.
pub const BODY_BOLD: TextStyle = TextStyle::new(14.0, 700.0);
/// `text-xs` regular — captions, counts, rank numbers, small links.
pub const CAPTION: TextStyle = TextStyle::new(12.0, 400.0);
/// `text-xs font-semibold uppercase tracking-widest` — stat labels, card titles.
pub const SECTION: TextStyle = TextStyle::new(12.0, 600.0).tracking(1.2);
/// `text-xs uppercase tracking-widest font-medium` — table header cells.
pub const TABLE_HEAD: TextStyle = TextStyle::new(12.0, 500.0).tracking(1.2);
/// Small button label: `text-xs tracking-widest uppercase font-medium`.
pub const BUTTON: TextStyle = TextStyle::new(12.0, 500.0).tracking(1.2);
/// `tabular-nums` for numeric table cells.
pub const NUMBER: TextStyle = BODY.features("'tnum' 1");

// ---------------------------------------------------------------------------
// Geometry: Tailwind radii and the common 4px grid step.
// ---------------------------------------------------------------------------

/// `rounded-lg` — cards (`--radius: 0.25rem`).
pub const RADIUS_CARD: f32 = 4.0;
/// `rounded-md` — buttons and inputs.
pub const RADIUS_CONTROL: f32 = 2.0;
/// `gap-4` / `mb-4` grid step.
pub const GAP: f32 = 16.0;
/// `max-w-5xl` content column.
pub const CONTENT_MAX_W: f32 = 1024.0;