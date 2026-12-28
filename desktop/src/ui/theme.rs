//! HeliLog theme system: every theme is defined by a minimal [`ThemeSpec`] —
//! surface polarity (`Dark` / `Light`) plus two brand colors (`primary` and
//! `secondary`). [`Palette`] exposes 12 core semantic colors plus small helper
//! methods for single-purpose derived tones (heatmap ramp, streak tint, scrims).

use rune::Color;
use rune::tok::TextStyle;

/// Default built-in theme ID (Mikado Logo 700 neon-yellow / sky blue / carbon black).
pub const DEFAULT_THEME_ID: &str = "logo-700-dark";
pub const THEME_LOGO_700_LIGHT_ID: &str = "logo-700-light";
pub const THEME_GOOSKY_DARK_ID: &str = "goosky-dark";
pub const THEME_GOOSKY_LIGHT_ID: &str = "goosky-light";

/// Surface polarity of a theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// 8-bit sRGB color triplet used as the compact input to [`ThemeSpec`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn to_color(self) -> Color {
        Color::srgb_u8(self.r, self.g, self.b)
    }

    /// Relative luminance per WCAG 2.1 (`0.0` = black, `1.0` = white).
    pub fn relative_luminance(self) -> f64 {
        fn lin(ch: u8) -> f64 {
            let v = ch as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    /// WCAG 2.1 contrast ratio between `self` and `other` (`1.0..=21.0`).
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let la = self.relative_luminance();
        let lb = other.relative_luminance();
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Linearly blend `self` toward `other` in sRGB (`t = 0.0` → `self`, `1.0` → `other`).
    pub fn blend(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| -> u8 {
            ((a as f64) * (1.0 - t) + (b as f64) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self::new(mix(self.r, other.r), mix(self.g, other.g), mix(self.b, other.b))
    }

    /// Convert to HSL `(h in 0..360, s in 0..=1, l in 0..=1)`.
    pub fn to_hsl(self) -> (f64, f64, f64) {
        let r = self.r as f64 / 255.0;
        let g = self.g as f64 / 255.0;
        let b = self.b as f64 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) * 0.5;
        let d = max - min;
        if d < 1e-9 {
            return (0.0, 0.0, l);
        }
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let mut h = if (max - r).abs() < 1e-9 {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if (max - g).abs() < 1e-9 {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        h *= 60.0;
        (h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
    }

    /// Convert from HSL `(h in degrees, s in 0..=1, l in 0..=1)`.
    pub fn from_hsl(h: f64, s: f64, l: f64) -> Self {
        let h = h.rem_euclid(360.0) / 360.0;
        let s = s.clamp(0.0, 1.0);
        let l = l.clamp(0.0, 1.0);
        if s < 1e-9 {
            let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
            return Self::new(v, v, v);
        }
        let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
        let p = 2.0 * l - q;
        let hue_to_rgb = |mut t: f64| -> f64 {
            if t < 0.0 {
                t += 1.0;
            }
            if t > 1.0 {
                t -= 1.0;
            }
            if t < 1.0 / 6.0 {
                p + (q - p) * 6.0 * t
            } else if t < 0.5 {
                q
            } else if t < 2.0 / 3.0 {
                p + (q - p) * (2.0 / 3.0 - t) * 6.0
            } else {
                p
            }
        };
        let to_u8 = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        Self::new(
            to_u8(hue_to_rgb(h + 1.0 / 3.0)),
            to_u8(hue_to_rgb(h)),
            to_u8(hue_to_rgb(h - 1.0 / 3.0)),
        )
    }
}

/// Minimal theme definition: surface polarity plus two main brand colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeSpec {
    pub mode: ThemeMode,
    /// Primary brand color: primary buttons, wordmark, active streak, `COVER` badge,
    /// and the Flight Activity heatmap ramp.
    pub primary: Rgb,
    /// Secondary structural accent: stat card top stripes, clickable links, focus
    /// rings, active borders, checkboxes, and the telemetry zoom slider.
    pub secondary: Rgb,
}

impl ThemeSpec {
    pub const fn new(mode: ThemeMode, primary: Rgb, secondary: Rgb) -> Self {
        Self { mode, primary, secondary }
    }

    /// Derive the complete, contrast-safe [`Palette`] from this minimal spec.
    pub fn to_palette(self) -> Palette {
        let is_light = self.mode == ThemeMode::Light;
        let (bg, card, border, fg, muted_fg, row_hover, danger) = neutral_tokens(self.mode);

        let primary_fg = contrasting_foreground(self.primary);
        let text_seed = light_text_accent_seed(self.primary, self.secondary, is_light);
        let primary_text = derive_surface_accent(text_seed, card, is_light, 4.8);
        let secondary = derive_surface_accent(self.secondary, card, is_light, 4.6);
        let button_hover = derive_hover_accent(secondary, card, fg, is_light);

        Palette {
            spec: self,
            background: bg.to_color(),
            card: card.to_color(),
            border: border.to_color(),
            foreground: fg.to_color(),
            muted_foreground: muted_fg.to_color(),
            row_hover: row_hover.to_color(),
            primary: self.primary.to_color(),
            primary_foreground: primary_fg.to_color(),
            primary_text: primary_text.to_color(),
            secondary: secondary.to_color(),
            button_hover: button_hover.to_color(),
            danger: danger.to_color(),
        }
    }
}

/// Core neutral & error RGB tokens determined solely by surface polarity.
const fn neutral_tokens(mode: ThemeMode) -> (Rgb, Rgb, Rgb, Rgb, Rgb, Rgb, Rgb) {
    match mode {
        ThemeMode::Dark => (
            Rgb::new(0x0d, 0x0d, 0x0d), // background
            Rgb::new(0x17, 0x17, 0x17), // card
            Rgb::new(0x29, 0x29, 0x29), // border
            Rgb::new(0xf6, 0xf7, 0xf9), // foreground
            Rgb::new(0x67, 0x71, 0x7e), // muted_foreground
            Rgb::new(0x1b, 0x1b, 0x1b), // row_hover
            Rgb::new(0xe8, 0x00, 0x3a), // danger
        ),
        ThemeMode::Light => (
            Rgb::new(0xff, 0xff, 0xff), // background (crisp pure white, lighter than cards)
            Rgb::new(0xf4, 0xf6, 0xf8), // card (soft matte light gray surface)
            Rgb::new(0xe1, 0xe5, 0xec), // border
            Rgb::new(0x11, 0x13, 0x18), // foreground
            Rgb::new(0x5a, 0x63, 0x70), // muted_foreground
            Rgb::new(0xea, 0xee, 0xf3), // row_hover
            Rgb::new(0xd6, 0x00, 0x36), // danger
        ),
    }
}

/// Core semantic color tokens consumed across `src/ui/`.
///
/// Single-purpose derived tones (`primary_hover`, `streak_active_bg`, `heatmap_levels`,
/// `backdrop_scrim`, `photo_secondary`) are computed via methods from [`Palette::spec`]
/// rather than stored as extra struct fields.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Minimal `(mode, primary, secondary)` seed this palette was derived from.
    pub spec: ThemeSpec,
    /// Window canvas and input fills.
    pub background: Color,
    /// Elevated cards, top nav bar, slide-over drawers, and menus.
    pub card: Color,
    /// 1px hairlines and control outlines.
    pub border: Color,
    /// Primary text and headings.
    pub foreground: Color,
    /// Captions, section headers, and muted cells.
    pub muted_foreground: Color,
    /// Subtle hover fill for table rows and list items.
    pub row_hover: Color,
    /// Primary brand fill (primary CTA buttons, 3px streak bar, `COVER` badge).
    pub primary: Color,
    /// Contrasting label color rendered on `primary` fills.
    pub primary_foreground: Color,
    /// Card-legible brand text color (wordmark, active streak readout, warning badges).
    pub primary_text: Color,
    /// Secondary structural accent (links, card top accent stripes, focus rings, active borders).
    pub secondary: Color,
    /// Hover fill for `Outline` and `Ghost` buttons (contrast-safe with `foreground`).
    pub button_hover: Color,
    /// Destructive actions and error messages (paired with crisp white on solid danger buttons).
    pub danger: Color,
}

impl Palette {
    pub fn is_light(&self) -> bool {
        self.spec.mode == ThemeMode::Light
    }

    /// Hover fill for primary buttons.
    pub fn primary_hover(&self) -> Color {
        self.spec.primary.blend(Rgb::new(0x00, 0x00, 0x00), 0.10).to_color()
    }

    /// Contrasting icon/checkmark color rendered on solid `secondary` fills.
    pub fn secondary_foreground(&self) -> Color {
        let (_, card, ..) = neutral_tokens(self.spec.mode);
        let secondary = derive_surface_accent(self.spec.secondary, card, self.is_light(), 4.6);
        contrasting_foreground(secondary).to_color()
    }

    /// Tinted card surface for the Dashboard's active daily streak KPI card.
    pub fn streak_active_bg(&self) -> Color {
        let (_, card, ..) = neutral_tokens(self.spec.mode);
        let tint_seed = light_text_accent_seed(self.spec.primary, self.spec.secondary, self.is_light());
        card.blend(tint_seed, if self.is_light() { 0.10 } else { 0.07 })
            .to_color()
    }

    /// 5-level GitHub-style Flight Activity heatmap ramp (`0` = empty, `1..=4` = quartiles).
    pub fn heatmap_levels(&self) -> [Color; 5] {
        let (bg, card, ..) = neutral_tokens(self.spec.mode);
        let is_light = self.is_light();
        let ramp_seed = light_text_accent_seed(self.spec.primary, self.spec.secondary, is_light);
        let ramp_deep = derive_surface_accent(ramp_seed, card, is_light, 4.8);
        if is_light {
            let empty = Rgb::new(0xe2, 0xe6, 0xed);
            let peak = if ramp_seed.contrast_ratio(ramp_deep) < 1.35 {
                ramp_deep.blend(Rgb::new(0x00, 0x00, 0x00), 0.24)
            } else {
                ramp_deep
            };
            [
                empty.to_color(),
                card.blend(ramp_seed, 0.28).to_color(),
                card.blend(ramp_seed, 0.64).to_color(),
                ramp_seed.blend(peak, 0.20).to_color(),
                peak.to_color(),
            ]
        } else {
            [
                Rgb::new(0x20, 0x22, 0x26).to_color(),
                bg.blend(self.spec.primary, 0.24).to_color(),
                bg.blend(self.spec.primary, 0.46).to_color(),
                bg.blend(self.spec.primary, 0.72).to_color(),
                self.spec.primary.to_color(),
            ]
        }
    }

    /// Full-viewport backdrop scrim for drawers (`strong = false`) or lightbox (`strong = true`).
    pub fn backdrop_scrim(&self, strong: bool) -> Color {
        let alpha = match (self.is_light(), strong) {
            (false, false) => 0.68,
            (false, true) => 0.86,
            (true, false) => 0.42,
            (true, true) => 0.76,
        };
        Color::srgb_u8(0x0b, 0x0d, 0x12).alpha(alpha)
    }

    /// High-contrast secondary link color inside dark translucent pills over cover photos.
    pub fn photo_secondary(&self) -> Color {
        derive_surface_accent(self.spec.secondary, Rgb::new(0x0d, 0x0d, 0x0d), false, 4.6)
            .to_color()
    }
}

/// Choose which seed drives light-surface text, streak tint, and heatmap intensity.
/// When a light theme has an ultra-bright neon `primary` (like Logo 700 `#c4fa00`) that
/// would muddy if darkened for white cards, promote a chromatic `secondary` (like Mikado
/// sky blue `#29a8e0`) for readable text & heatmap while keeping `primary` for punchy
/// filled buttons and accent bars.
fn light_text_accent_seed(primary: Rgb, secondary: Rgb, is_light: bool) -> Rgb {
    if is_light && primary.relative_luminance() > 0.55 {
        let (_, sec_s, _) = secondary.to_hsl();
        if sec_s > 0.25 && secondary.relative_luminance() < primary.relative_luminance() {
            return secondary;
        }
    }
    primary
}

/// Pick crisp carbon ink or pure white for maximum legibility on `fill`.
fn contrasting_foreground(fill: Rgb) -> Rgb {
    let dark = Rgb::new(0x10, 0x11, 0x14);
    let light = Rgb::new(0xff, 0xff, 0xff);
    if fill.contrast_ratio(light) >= 3.5 {
        light
    } else if fill.contrast_ratio(dark) >= fill.contrast_ratio(light) {
        dark
    } else {
        light
    }
}

/// Adjust `seed` lightness only as far as needed to meet `min_ratio` against `surface`,
/// preserving hue & saturation. Achromatic colors matching the surface polarity (e.g. white
/// on a white card) invert cleanly to opposite-polarity ink.
fn derive_surface_accent(seed: Rgb, surface: Rgb, is_light: bool, min_ratio: f64) -> Rgb {
    if seed.contrast_ratio(surface) >= min_ratio {
        return seed;
    }
    let (mut h, s, l) = seed.to_hsl();

    if s < 0.08 {
        return if is_light {
            Rgb::new(0x22, 0x26, 0x2e)
        } else {
            Rgb::new(0xf0, 0xf2, 0xf6)
        };
    }

    // Darkening bright yellow-chartreuse (`60°..90°`) straight down in HSL turns muddy olive;
    // nudging hue slightly toward crisp racing lime keeps it fresh and vibrant on light cards.
    if is_light && (60.0..=90.0).contains(&h) && s > 0.6 {
        h += 14.0;
    }

    let (mut lo, mut hi) = if is_light { (0.04, l) } else { (l, 0.96) };
    let mut best = if is_light {
        Rgb::from_hsl(h, s, lo)
    } else {
        Rgb::from_hsl(h, s, hi)
    };
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        let candidate = Rgb::from_hsl(h, s, mid);
        if candidate.contrast_ratio(surface) >= min_ratio {
            best = candidate;
            if is_light {
                lo = mid;
            } else {
                hi = mid;
            }
        } else if is_light {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    best
}

/// Derive a hover fill for `Outline` and `Ghost` buttons that hints at `secondary`
/// while guaranteeing `foreground` text remains legible on hover.
fn derive_hover_accent(secondary: Rgb, card: Rgb, fg: Rgb, is_light: bool) -> Rgb {
    if is_light {
        let candidate = card.blend(secondary, 0.10);
        if candidate.contrast_ratio(fg) >= 7.0 {
            candidate
        } else {
            card.blend(Rgb::new(0x00, 0x00, 0x00), 0.06)
        }
    } else {
        let (_, s, _) = secondary.to_hsl();
        let tint_strength = if s < 0.08 { 0.13 } else { 0.30 };
        let candidate = card.blend(secondary, tint_strength);
        if candidate.contrast_ratio(fg) >= 6.0 {
            candidate
        } else {
            derive_surface_accent(candidate, fg, true, 6.0)
        }
    }
}

/// Metadata + minimal [`ThemeSpec`] for a built-in theme shown in Settings → Appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePreset {
    pub id: &'static str,
    pub name: &'static str,
    pub brand: &'static str,
    pub subtitle: &'static str,
    pub spec: ThemeSpec,
}

impl ThemePreset {
    pub fn is_light(self) -> bool {
        self.spec.mode == ThemeMode::Light
    }
}

const LOGO_700_PRIMARY: Rgb = Rgb::new(0xc4, 0xfa, 0x00);
const LOGO_700_SECONDARY: Rgb = Rgb::new(0x29, 0xa8, 0xe0);

const GOOSKY_PRIMARY: Rgb = Rgb::new(0xeb, 0x52, 0x05);
const GOOSKY_SECONDARY: Rgb = Rgb::new(0xff, 0xff, 0xff);

/// Ordered catalog of built-in helicopter themes.
pub const BUILTIN_THEMES: [ThemePreset; 4] = [
    ThemePreset {
        id: DEFAULT_THEME_ID,
        name: "Logo 700 Dark",
        brand: "Mikado",
        subtitle: "Neon yellow & Mikado sky blue on carbon black",
        spec: ThemeSpec::new(ThemeMode::Dark, LOGO_700_PRIMARY, LOGO_700_SECONDARY),
    },
    ThemePreset {
        id: THEME_LOGO_700_LIGHT_ID,
        name: "Logo 700 Light",
        brand: "Mikado",
        subtitle: "Neon yellow & Mikado sky blue on crisp white",
        spec: ThemeSpec::new(ThemeMode::Light, LOGO_700_PRIMARY, LOGO_700_SECONDARY),
    },
    ThemePreset {
        id: THEME_GOOSKY_DARK_ID,
        name: "Goosky Dark",
        brand: "Goosky",
        subtitle: "Goosky orange & crisp white on carbon black",
        spec: ThemeSpec::new(ThemeMode::Dark, GOOSKY_PRIMARY, GOOSKY_SECONDARY),
    },
    ThemePreset {
        id: THEME_GOOSKY_LIGHT_ID,
        name: "Goosky Light",
        brand: "Goosky",
        subtitle: "Goosky orange & carbon ink on crisp white",
        spec: ThemeSpec::new(ThemeMode::Light, GOOSKY_PRIMARY, GOOSKY_SECONDARY),
    },
];

/// Canonicalize a persisted theme ID (handling legacy aliases and unknown IDs).
pub fn normalize_theme_id(id: &str) -> &'static str {
    match id.trim() {
        DEFAULT_THEME_ID | "logo-700" => DEFAULT_THEME_ID,
        THEME_LOGO_700_LIGHT_ID => THEME_LOGO_700_LIGHT_ID,
        THEME_GOOSKY_DARK_ID => THEME_GOOSKY_DARK_ID,
        THEME_GOOSKY_LIGHT_ID | "goosky" => THEME_GOOSKY_LIGHT_ID,
        _ => DEFAULT_THEME_ID,
    }
}

/// Resolve a theme ID into its derived [`Palette`], falling back to Logo 700 Dark if unknown.
pub fn palette_for_id(id: &str) -> Palette {
    let canonical = normalize_theme_id(id);
    BUILTIN_THEMES
        .iter()
        .find(|preset| preset.id == canonical)
        .unwrap_or(&BUILTIN_THEMES[0])
        .spec
        .to_palette()
}

/// Default palette (Logo 700 Dark).
pub fn palette() -> Palette {
    BUILTIN_THEMES[0].spec.to_palette()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(c: Color) -> f64 {
        0.2126 * (c.r as f64) + 0.7152 * (c.g as f64) + 0.0722 * (c.b as f64)
    }

    fn contrast_ratio(a: Color, b: Color) -> f64 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn rgb_hsl_roundtrips_cleanly() {
        for rgb in [
            LOGO_700_PRIMARY,
            LOGO_700_SECONDARY,
            GOOSKY_PRIMARY,
            GOOSKY_SECONDARY,
            Rgb::new(0x10, 0x11, 0x14),
            Rgb::new(0x7a, 0x3b, 0xc9),
        ] {
            let (h, s, l) = rgb.to_hsl();
            let back = Rgb::from_hsl(h, s, l);
            assert!((rgb.r as i16 - back.r as i16).abs() <= 1);
            assert!((rgb.g as i16 - back.g as i16).abs() <= 1);
            assert!((rgb.b as i16 - back.b as i16).abs() <= 1);
        }
    }

    #[test]
    fn normalize_theme_id_handles_aliases_and_unknown() {
        assert_eq!(normalize_theme_id("logo-700-dark"), DEFAULT_THEME_ID);
        assert_eq!(normalize_theme_id("logo-700"), DEFAULT_THEME_ID);
        assert_eq!(normalize_theme_id("logo-700-light"), THEME_LOGO_700_LIGHT_ID);
        assert_eq!(normalize_theme_id("goosky-dark"), THEME_GOOSKY_DARK_ID);
        assert_eq!(normalize_theme_id("goosky-light"), THEME_GOOSKY_LIGHT_ID);
        assert_eq!(normalize_theme_id("goosky"), THEME_GOOSKY_LIGHT_ID);
        assert_eq!(normalize_theme_id("nonexistent"), DEFAULT_THEME_ID);
        assert_eq!(normalize_theme_id(""), DEFAULT_THEME_ID);
    }

    #[test]
    fn builtin_themes_derive_legible_palettes_and_monotonic_heatmaps() {
        let white = Color::srgb_u8(0xff, 0xff, 0xff);
        let dark_photo = Color::srgb_u8(0x0d, 0x0d, 0x0d);
        for preset in BUILTIN_THEMES {
            let p = palette_for_id(preset.id);
            assert_eq!(p.is_light(), preset.is_light(), "is_light mismatch for {}", preset.id);
            assert!(contrast_ratio(p.foreground, p.card) >= 10.0);
            assert!(contrast_ratio(p.primary_text, p.card) >= 4.5);
            assert!(contrast_ratio(p.secondary, p.card) >= 4.5);
            assert!(contrast_ratio(white, p.danger) >= 4.0);
            assert!(contrast_ratio(p.foreground, p.button_hover) >= 5.5);
            assert!(contrast_ratio(p.primary_foreground, p.primary) >= 3.5);
            assert!(contrast_ratio(p.secondary_foreground(), p.secondary) >= 3.5);
            assert!(contrast_ratio(p.photo_secondary(), dark_photo) >= 4.5);

            let levels = p.heatmap_levels();
            let empty_lum = relative_luminance(levels[0]);
            let peak_lum = relative_luminance(levels[4]);
            assert!((peak_lum - empty_lum).abs() > 0.12);
        }
    }

    #[test]
    fn arbitrary_two_color_specs_always_derive_readable_palettes() {
        let specs = [
            ThemeSpec::new(ThemeMode::Light, Rgb::new(0xff, 0xf0, 0x00), Rgb::new(0x00, 0xf0, 0xff)),
            ThemeSpec::new(ThemeMode::Dark, Rgb::new(0x20, 0x10, 0x80), Rgb::new(0x10, 0x10, 0x10)),
            ThemeSpec::new(ThemeMode::Light, Rgb::new(0xff, 0xff, 0xff), Rgb::new(0xff, 0xff, 0xff)),
            ThemeSpec::new(ThemeMode::Dark, Rgb::new(0x00, 0xd4, 0xaa), Rgb::new(0xff, 0x40, 0x81)),
        ];
        for spec in specs {
            let p = spec.to_palette();
            assert!(contrast_ratio(p.primary_text, p.card) >= 4.5);
            assert!(contrast_ratio(p.secondary, p.card) >= 4.5);
            assert!(contrast_ratio(p.foreground, p.button_hover) >= 5.5);
        }
    }
}
