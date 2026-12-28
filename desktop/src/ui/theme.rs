//! HeliLog theme system: every theme is defined by a minimal [`ThemeSpec`] —
//! surface polarity (`Dark` / `Light`) plus just **two** colors (`primary` and
//! `secondary`). Every remaining token in [`Palette`] (text-safe brand shades,
//! hover fills, active streak tint, 5-level Flight Activity heatmap ramp,
//! contrasting foregrounds, and photo overlays) is mathematically derived with
//! WCAG contrast guarantees.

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
///
/// Everything else in [`Palette`] — readable text shades, hover surfaces,
/// active streak card tint, 5-level Flight Activity heatmap ramp, button text
/// contrast, and photo overlays — is derived by [`ThemeSpec::to_palette`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeSpec {
    pub mode: ThemeMode,
    /// Primary brand color: primary CTA buttons, wordmark, active streak card,
    /// `COVER` badge, and the Flight Activity heatmap intensity ramp.
    pub primary: Rgb,
    /// Secondary structural accent: stat card top bars, clickable links, focus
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

        // 1. Neutral surface ramp from polarity.
        let (
            bg,
            card,
            border,
            fg,
            muted_fg,
            row_hover,
            pill_active_bg,
            pill_active_border,
            punch,
            drawer_scrim,
            lightbox_scrim,
        ) = match self.mode {
            ThemeMode::Dark => (
                Rgb::new(0x0d, 0x0d, 0x0d),
                Rgb::new(0x17, 0x17, 0x17),
                Rgb::new(0x29, 0x29, 0x29),
                Rgb::new(0xf6, 0xf7, 0xf9),
                Rgb::new(0x67, 0x71, 0x7e),
                Rgb::new(0x1b, 0x1b, 0x1b),
                Rgb::new(0x23, 0x26, 0x2b),
                Rgb::new(0x49, 0x52, 0x60),
                Rgb::new(0xe8, 0x00, 0x3a),
                Color::srgb_u8(0x0d, 0x0d, 0x0d).alpha(0.68),
                Color::srgb_u8(0x0d, 0x0d, 0x0d).alpha(0.86),
            ),
            ThemeMode::Light => (
                Rgb::new(0xf2, 0xf3, 0xf6),
                Rgb::new(0xff, 0xff, 0xff),
                Rgb::new(0xdc, 0xdf, 0xe6),
                Rgb::new(0x11, 0x13, 0x18),
                Rgb::new(0x5c, 0x65, 0x72),
                Rgb::new(0xf4, 0xf5, 0xf8),
                Rgb::new(0xe6, 0xeb, 0xf1),
                Rgb::new(0x9a, 0xa5, 0xb4),
                Rgb::new(0xd6, 0x00, 0x36),
                Color::srgb_u8(0x0b, 0x0d, 0x12).alpha(0.42),
                Color::srgb_u8(0x0b, 0x0d, 0x12).alpha(0.76),
            ),
        };

        // 2. Primary-derived tokens (buttons, wordmark, active streak, heatmap ramp).
        let primary_rgb = self.primary;
        let primary_fg = contrasting_foreground(primary_rgb);
        let primary_hover = primary_rgb.blend(Rgb::new(0x00, 0x00, 0x00), 0.10);
        let neon_rgb = primary_rgb;
        let neon_fg = contrasting_foreground(neon_rgb);
        let neon_text = derive_surface_accent(primary_rgb, card, is_light, 4.8);
        let streak_active_bg = card.blend(primary_rgb, if is_light { 0.08 } else { 0.07 });
        let heatmap_levels = derive_heatmap_levels(primary_rgb, neon_text, bg, card, is_light);

        // 3. Secondary-derived tokens (links, card stripes, focus rings, outline/ghost hover).
        let sky_rgb = derive_surface_accent(self.secondary, card, is_light, 4.6);
        let sky_fg = contrasting_foreground(sky_rgb);
        let accent_rgb = derive_hover_accent(sky_rgb, card, fg, is_light);

        // 4. Cover photo overlay tokens (editorial dark bottom vignette in both modes).
        let photo_scrim_rgb = Rgb::new(0x0d, 0x0d, 0x0d);
        let photo_sky_rgb = derive_surface_accent(self.secondary, photo_scrim_rgb, false, 4.6);

        Palette {
            is_light,
            background: bg.to_color(),
            card: card.to_color(),
            border: border.to_color(),
            foreground: fg.to_color(),
            muted_foreground: muted_fg.to_color(),
            primary: primary_rgb.to_color(),
            primary_foreground: primary_fg.to_color(),
            primary_hover: primary_hover.to_color(),
            sky: sky_rgb.to_color(),
            sky_foreground: sky_fg.to_color(),
            neon: neon_rgb.to_color(),
            neon_text: neon_text.to_color(),
            neon_foreground: neon_fg.to_color(),
            punch: punch.to_color(),
            danger_foreground: contrasting_foreground(punch).to_color(),
            row_hover: row_hover.to_color(),
            accent: accent_rgb.to_color(),
            streak_active_bg: streak_active_bg.to_color(),
            heatmap_levels,
            pill_active_bg: pill_active_bg.to_color(),
            pill_active_border: pill_active_border.to_color(),
            drawer_scrim,
            lightbox_scrim,
            photo_scrim: photo_scrim_rgb.to_color(),
            photo_foreground: Color::srgb_u8(0xf6, 0xf7, 0xf9),
            photo_border: Color::srgb_u8(0xff, 0xff, 0xff).alpha(0.22),
            photo_pill_bg: photo_scrim_rgb.to_color().alpha(0.76),
            photo_pill_hover_bg: photo_scrim_rgb.to_color().alpha(0.92),
            photo_sky: photo_sky_rgb.to_color(),
        }
    }
}

/// Pick crisp carbon ink or pure white for maximum legibility on `fill`.
/// Uses white when `fill` is dark or saturated mid-dark (like Goosky orange `#eb5205`),
/// and carbon ink when `fill` is bright (like Logo 700 neon `#c4fa00` or white `#ffffff`).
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

/// Derive a card-legible accent color from `seed` against `surface`, preserving
/// hue & saturation while adjusting HSL lightness only as far as needed to meet
/// `min_ratio`. Achromatic colors that match the surface polarity (e.g. `#ffffff`
/// on a white light card) invert cleanly to crisp opposite-polarity ink.
fn derive_surface_accent(seed: Rgb, surface: Rgb, is_light: bool, min_ratio: f64) -> Rgb {
    if seed.contrast_ratio(surface) >= min_ratio {
        return seed;
    }
    let (h, s, l) = seed.to_hsl();

    // Achromatic white on white (or black on black): flip to crisp opposite neutral ink
    // rather than stopping at washed-out mid-gray.
    if s < 0.08 {
        return if is_light {
            Rgb::new(0x22, 0x26, 0x2e)
        } else {
            Rgb::new(0xf0, 0xf2, 0xf6)
        };
    }

    // Binary search HSL lightness downward (for light surfaces) or upward (for dark surfaces).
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
/// while guaranteeing `foreground` text remains highly legible on hover.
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

/// Derive the 5-level GitHub-style Flight Activity heatmap ramp (`0` = empty, `1..=4` = quartiles)
/// purely from `primary`, its card-legible shade `primary_text`, and surface polarity.
fn derive_heatmap_levels(
    primary: Rgb,
    primary_text: Rgb,
    bg: Rgb,
    card: Rgb,
    is_light: bool,
) -> [Color; 5] {
    if is_light {
        let empty = Rgb::new(0xe7, 0xeb, 0xef);
        let l1 = card.blend(primary, 0.28);
        let l2 = card.blend(primary, 0.58);
        let l3 = primary.blend(primary_text, 0.45);
        let l4 = primary_text;
        [
            empty.to_color(),
            l1.to_color(),
            l2.to_color(),
            l3.to_color(),
            l4.to_color(),
        ]
    } else {
        let empty = Rgb::new(0x20, 0x22, 0x26);
        let l1 = bg.blend(primary, 0.24);
        let l2 = bg.blend(primary, 0.46);
        let l3 = bg.blend(primary, 0.72);
        let l4 = primary;
        [
            empty.to_color(),
            l1.to_color(),
            l2.to_color(),
            l3.to_color(),
            l4.to_color(),
        ]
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

/// Shared 2-color seeds for the built-in helicopter liveries.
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

/// Semantic color tokens consumed by every screen and primitive in `src/ui/`.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// True for light-mode themes (used by data visualizations like telemetry traces).
    pub is_light: bool,
    /// `--background` — window canvas & input fills.
    pub background: Color,
    /// `--card` — elevated cards, top nav bar, slide-over drawers, menus.
    pub card: Color,
    /// `--border` / `--input` — 1px hairlines and control borders.
    pub border: Color,
    /// `--foreground` — primary text and headings.
    pub foreground: Color,
    /// `--muted-foreground` — captions, section headers, secondary cells.
    pub muted_foreground: Color,
    /// `--primary` — primary action button fill.
    pub primary: Color,
    /// `--primary-foreground` — label color on `primary` fills.
    pub primary_foreground: Color,
    /// `hover:bg-primary/90` — primary button hover fill.
    pub primary_hover: Color,
    /// `--secondary` / `.text-brand-sky` — links, focus rings, card top accent stripes.
    pub sky: Color,
    /// Contrasting icon/checkmark color on solid `sky` fills (e.g. checked checkboxes).
    pub sky_foreground: Color,
    /// Brand highlight fill (3px streak bar, `COVER` badge fill, heatmap peak).
    pub neon: Color,
    /// High-contrast brand text color on `card` / `background` (wordmark, streak readout,
    /// warning badge labels, tooltip counts). Automatically adjusted for WCAG contrast.
    pub neon_text: Color,
    /// Contrasting label color on solid `neon` fills (e.g. photo thumbnail `COVER` badge).
    pub neon_foreground: Color,
    /// `.text-brand-punch` — destructive actions and error messages.
    pub punch: Color,
    /// Contrasting label color on solid `punch` fills (`Variant::Danger` buttons).
    pub danger_foreground: Color,
    /// Subtle row hover fill in tables and dropdown menus.
    pub row_hover: Color,
    /// Hover fill for `Outline` and `Ghost` buttons (contrast-safe with `foreground`).
    pub accent: Color,
    /// Tinted card surface for the Dashboard's active daily streak KPI card.
    pub streak_active_bg: Color,
    /// 5-level GitHub-style Flight Activity heatmap ramp (`0` = empty, `1..=4` = quartiles).
    pub heatmap_levels: [Color; 5],
    /// Selected year pill fill in the Flight Activity header.
    pub pill_active_bg: Color,
    /// Selected year pill border in the Flight Activity header.
    pub pill_active_border: Color,
    /// Full-viewport backdrop scrim behind slide-over Settings drawers.
    pub drawer_scrim: Color,
    /// Full-viewport backdrop scrim behind the photo lightbox modal.
    pub lightbox_scrim: Color,
    /// Base color for the bottom gradient vignette over model/flight cover photos.
    pub photo_scrim: Color,
    /// Primary text color rendered over a cover photo's bottom vignette.
    pub photo_foreground: Color,
    /// Subtle border color for pills and non-cover thumbnails overlaid on a cover photo.
    pub photo_border: Color,
    /// Translucent background fill for pills overlaid on a cover photo.
    pub photo_pill_bg: Color,
    /// Hover background fill for clickable pills overlaid on a cover photo.
    pub photo_pill_hover_bg: Color,
    /// High-contrast link color rendered inside dark translucent pills over a cover photo.
    pub photo_sky: Color,
}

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
        // `rune::Color::srgb_u8` stores linear RGBA floats (`c.r`, `c.g`, `c.b`).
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
        for preset in BUILTIN_THEMES {
            let p = palette_for_id(preset.id);
            assert_eq!(p.is_light, preset.is_light(), "is_light mismatch for {}", preset.id);

            assert!(
                contrast_ratio(p.foreground, p.card) >= 10.0,
                "foreground/card contrast too low for {}",
                preset.id
            );
            assert!(
                contrast_ratio(p.neon_text, p.card) >= 4.5,
                "neon_text/card contrast too low for {}",
                preset.id
            );
            assert!(
                contrast_ratio(p.sky, p.card) >= 4.5,
                "sky/card contrast too low for {}",
                preset.id
            );
            assert!(
                contrast_ratio(p.danger_foreground, p.punch) >= 4.0,
                "danger_foreground/punch contrast too low for {}",
                preset.id
            );
            assert!(
                contrast_ratio(p.foreground, p.accent) >= 5.5,
                "foreground/accent hover contrast too low for {}",
                preset.id
            );
            assert!(
                contrast_ratio(p.primary_foreground, p.primary) >= 3.5,
                "primary_foreground/primary contrast too low for {}",
                preset.id
            );
            assert!(
                contrast_ratio(p.sky_foreground, p.sky) >= 3.5,
                "sky_foreground/sky contrast too low for {}",
                preset.id
            );
            assert!(
                contrast_ratio(p.photo_sky, p.photo_scrim) >= 4.5,
                "photo_sky/photo_scrim contrast too low for {}",
                preset.id
            );

            // Heatmap intensity ramp must progress distinctly from empty cell to peak.
            let empty_lum = relative_luminance(p.heatmap_levels[0]);
            let peak_lum = relative_luminance(p.heatmap_levels[4]);
            assert!(
                (peak_lum - empty_lum).abs() > 0.12,
                "heatmap empty vs peak contrast too subtle for {}",
                preset.id
            );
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
        for (i, spec) in specs.into_iter().enumerate() {
            let p = spec.to_palette();
            assert!(
                contrast_ratio(p.neon_text, p.card) >= 4.5,
                "spec {i} neon_text unreadable"
            );
            assert!(
                contrast_ratio(p.sky, p.card) >= 4.5,
                "spec {i} sky unreadable"
            );
            assert!(
                contrast_ratio(p.foreground, p.accent) >= 5.5,
                "spec {i} outline hover unreadable"
            );
        }
    }
}
