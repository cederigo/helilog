//! HeliLog appearance & theme system: every theme is defined by a [`ThemeSpec`] —
//! surface polarity (`Dark` / `Light`) plus four color seeds (`background`,
//! `foreground`, `primary`, `secondary`). [`Palette`] exposes 12 core semantic
//! colors plus small helper methods for single-purpose derived tones (heatmap
//! ramp, streak tint, scrims).

use rune::{Color, ColorScheme};
use rune::tok::{Family, TextStyle};
use serde::{Deserialize, Serialize};

/// Paired built-in preset IDs (each preset defines both Dark and Light seeds).
pub const PRESET_LOGO_700: &str = "logo-700";
pub const PRESET_GOOSKY: &str = "goosky";
pub const PRESET_CUSTOM: &str = "custom";
pub const DEFAULT_PRESET_ID: &str = PRESET_LOGO_700;

/// User-selected appearance mode persisted in `config.toml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceMode {
    System,
    Light,
    #[default]
    Dark,
}

impl AppearanceMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Resolve this preference against the OS dark-mode flag.
    pub const fn resolve(self, system_dark: bool) -> ThemeMode {
        match self {
            Self::Dark => ThemeMode::Dark,
            Self::Light => ThemeMode::Light,
            Self::System => {
                if system_dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                }
            }
        }
    }

    /// Map to Rune's window/app [`ColorScheme`] for native window chrome.
    pub const fn to_color_scheme(self) -> ColorScheme {
        match self {
            Self::System => ColorScheme::System,
            Self::Light => ColorScheme::Light,
            Self::Dark => ColorScheme::Dark,
        }
    }
}

/// User-selected UI typeface family persisted in `config.toml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FontFamily {
    /// Bundled Inter sans-serif (default).
    #[default]
    Inter,
    /// Native OS sans-serif UI stack (falls back to Inter if unavailable).
    System,
    /// Bundled IBM Plex Mono monospace.
    Mono,
    /// Native OS monospaced UI font (`Family::SystemMono`).
    SystemMono,
    /// Cross-platform serif stack.
    Serif,
}

impl FontFamily {
    pub const ALL: [Self; 5] = [
        Self::Inter,
        Self::System,
        Self::Mono,
        Self::SystemMono,
        Self::Serif,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Inter => "inter",
            Self::System => "system",
            Self::Mono => "mono",
            Self::SystemMono => "system-mono",
            Self::Serif => "serif",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Inter => "Inter",
            Self::System => "System",
            Self::Mono => "IBM Plex Mono",
            Self::SystemMono => "System Mono",
            Self::Serif => "Serif",
        }
    }

    pub const fn to_rune_family(self) -> Family {
        match self {
            Self::Inter => Family::Sans,
            Self::System => Family::Named(
                "Segoe UI, -apple-system, BlinkMacSystemFont, Ubuntu, Noto Sans, Liberation Sans, DejaVu Sans",
            ),
            Self::Mono => Family::Mono,
            Self::SystemMono => Family::SystemMono,
            Self::Serif => Family::Named(
                "Georgia, Cambria, Times New Roman, Noto Serif, Liberation Serif, DejaVu Serif",
            ),
        }
    }
}

/// User-selected UI font size preset persisted in `config.toml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontSize {
    Small,
    #[default]
    Default,
    Large,
    Xl,
}

impl FontSize {
    pub const ALL: [Self; 4] = [Self::Small, Self::Default, Self::Large, Self::Xl];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Default => "default",
            Self::Large => "large",
            Self::Xl => "xl",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Default => "Default",
            Self::Large => "Large",
            Self::Xl => "XL",
        }
    }

    /// Scale multiplier applied to base [`TextStyle`] sizes, line heights, and tracking.
    pub const fn scale(self) -> f32 {
        match self {
            Self::Small => 0.90,
            Self::Default => 1.00,
            Self::Large => 1.12,
            Self::Xl => 1.22,
        }
    }
}

/// Active typography preferences attached to [`Palette`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Typography {
    pub family: FontFamily,
    pub size: FontSize,
}

impl Typography {
    pub const fn new(family: FontFamily, size: FontSize) -> Self {
        Self { family, size }
    }

    /// Apply the active typeface and scale multiplier to a base [`TextStyle`].
    pub const fn apply(self, base: TextStyle) -> TextStyle {
        let scale = self.size.scale();
        TextStyle {
            size: base.size * scale,
            line_height: if base.line_height > 0.0 {
                base.line_height * scale
            } else {
                0.0
            },
            tracking: base.tracking * scale,
            family: self.family.to_rune_family(),
            ..base
        }
    }
}

/// Resolved surface polarity of a rendered frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub const fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }
}

/// 8-bit sRGB color triplet used as the compact input to [`ThemeSeeds`].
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

    /// Parse `#rrggbb`, `rrggbb`, `#rgb`, or `rgb` (case-insensitive).
    pub fn from_hex(input: &str) -> Option<Self> {
        let s = input.trim();
        let hex = s.strip_prefix('#').unwrap_or(s);
        if !hex.is_ascii() {
            return None;
        }
        match hex.len() {
            3 => {
                let bytes = hex.as_bytes();
                let expand = |b: u8| -> Option<u8> {
                    let v = match b {
                        b'0'..=b'9' => b - b'0',
                        b'a'..=b'f' => 10 + (b - b'a'),
                        b'A'..=b'F' => 10 + (b - b'A'),
                        _ => return None,
                    };
                    Some(v * 17)
                };
                Some(Self::new(
                    expand(bytes[0])?,
                    expand(bytes[1])?,
                    expand(bytes[2])?,
                ))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self::new(r, g, b))
            }
            _ => None,
        }
    }

    /// Format as canonical lowercase `#rrggbb`.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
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
        Self::new(
            mix(self.r, other.r),
            mix(self.g, other.g),
            mix(self.b, other.b),
        )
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
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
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

    /// Convert to HSV `(h in 0..360, s in 0..=1, v in 0..=1)` for 2D color pickers.
    pub fn to_hsv(self) -> (f64, f64, f64) {
        let r = self.r as f64 / 255.0;
        let g = self.g as f64 / 255.0;
        let b = self.b as f64 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        let v = max;
        let s = if max < 1e-9 { 0.0 } else { d / max };
        let h = if d < 1e-9 {
            0.0
        } else if (max - r).abs() < 1e-9 {
            60.0 * (((g - b) / d).rem_euclid(6.0))
        } else if (max - g).abs() < 1e-9 {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        (h.rem_euclid(360.0), s.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
    }

    /// Convert from HSV `(h in degrees, s in 0..=1, v in 0..=1)`.
    pub fn from_hsv(h: f64, s: f64, v: f64) -> Self {
        let h = h.rem_euclid(360.0);
        let s = s.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        let c = v * s;
        let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
        let m = v - c;
        let (r1, g1, b1) = if h < 60.0 {
            (c, x, 0.0)
        } else if h < 120.0 {
            (x, c, 0.0)
        } else if h < 180.0 {
            (0.0, c, x)
        } else if h < 240.0 {
            (0.0, x, c)
        } else if h < 300.0 {
            (x, 0.0, c)
        } else {
            (c, 0.0, x)
        };
        let to_u8 = |val: f64| ((val + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Self::new(to_u8(r1), to_u8(g1), to_u8(b1))
    }
}

/// Identifies one of the six editable theme color seeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SeedSlot {
    Background,
    Card,
    Border,
    Foreground,
    Primary,
    Secondary,
}

impl SeedSlot {
    pub const ALL: [Self; 6] = [
        Self::Background,
        Self::Card,
        Self::Border,
        Self::Foreground,
        Self::Primary,
        Self::Secondary,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Background => 0,
            Self::Card => 1,
            Self::Border => 2,
            Self::Foreground => 3,
            Self::Primary => 4,
            Self::Secondary => 5,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Card => "card",
            Self::Border => "border",
            Self::Foreground => "foreground",
            Self::Primary => "primary",
            Self::Secondary => "secondary",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Background => "Background",
            Self::Card => "Card",
            Self::Border => "Border",
            Self::Foreground => "Foreground",
            Self::Primary => "Primary",
            Self::Secondary => "Secondary",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Background => "Window canvas and sidebar backdrop",
            Self::Card => "Elevated cards, drawers, and dropdown menus",
            Self::Border => "Card outlines, sidebar divider, hairlines, and control borders",
            Self::Foreground => "Primary text, headings, and window controls",
            Self::Primary => "Primary buttons, brand mark, streak, and heatmap",
            Self::Secondary => "Links, card stripes, active borders, and focus rings",
        }
    }
}

/// The core color seeds driving a complete HeliLog [`Palette`].
///
/// When `card` is `None`, card surfaces are derived automatically from
/// `background`; when `border` is `None`, borders and hairlines are derived
/// automatically from the active surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeSeeds {
    pub background: Rgb,
    /// Optional explicit card surface color (`None` = derive from `background`).
    pub card: Option<Rgb>,
    /// Optional explicit border/divider color (`None` = derive from surface).
    pub border: Option<Rgb>,
    pub foreground: Rgb,
    pub primary: Rgb,
    pub secondary: Rgb,
}

impl ThemeSeeds {
    pub const fn new(background: Rgb, foreground: Rgb, primary: Rgb, secondary: Rgb) -> Self {
        Self {
            background,
            card: None,
            border: None,
            foreground,
            primary,
            secondary,
        }
    }

    pub const fn with_card(mut self, card: Option<Rgb>) -> Self {
        self.card = card;
        self
    }

    pub const fn with_border(mut self, border: Option<Rgb>) -> Self {
        self.border = border;
        self
    }

    /// Resolve the effective card surface RGB (explicit override or derived from `background`).
    pub fn effective_card(self) -> Rgb {
        self.card
            .unwrap_or_else(|| derive_card_surface(self.background, self.foreground))
    }

    /// Resolve the effective border/divider RGB (explicit override or derived from surface).
    pub fn effective_border(self) -> Rgb {
        self.border
            .unwrap_or_else(|| derive_border_color(self.background, self.card, self.foreground))
    }

    pub fn get(self, slot: SeedSlot) -> Rgb {
        match slot {
            SeedSlot::Background => self.background,
            SeedSlot::Card => self.effective_card(),
            SeedSlot::Border => self.effective_border(),
            SeedSlot::Foreground => self.foreground,
            SeedSlot::Primary => self.primary,
            SeedSlot::Secondary => self.secondary,
        }
    }

    pub const fn with(mut self, slot: SeedSlot, rgb: Rgb) -> Self {
        match slot {
            SeedSlot::Background => self.background = rgb,
            SeedSlot::Card => self.card = Some(rgb),
            SeedSlot::Border => self.border = Some(rgb),
            SeedSlot::Foreground => self.foreground = rgb,
            SeedSlot::Primary => self.primary = rgb,
            SeedSlot::Secondary => self.secondary = rgb,
        }
        self
    }
}

/// Complete theme definition: resolved polarity plus four color seeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeSpec {
    pub mode: ThemeMode,
    pub seeds: ThemeSeeds,
}

/// Derived neutral surface tokens computed from `(mode, background, foreground)`.
#[derive(Clone, Copy, Debug)]
struct DerivedSurfaces {
    is_light_surface: bool,
    bg: Rgb,
    card: Rgb,
    border: Rgb,
    fg: Rgb,
    muted_fg: Rgb,
    row_hover: Rgb,
    danger: Rgb,
}

/// Derive the default card surface color from `background` (preserving HeliLog's
/// tuned Dark & Light card neutrals for the default background/foreground pairs).
pub fn derive_card_surface(bg: Rgb, fg: Rgb) -> Rgb {
    let is_light_bg = bg.relative_luminance() > 0.35;
    if !is_light_bg && bg == DEFAULT_DARK_BG && fg == DEFAULT_DARK_FG {
        Rgb::new(0x17, 0x17, 0x17)
    } else if is_light_bg && bg == DEFAULT_LIGHT_BG && fg == DEFAULT_LIGHT_FG {
        Rgb::new(0xf4, 0xf6, 0xf8)
    } else {
        let step_target = if is_light_bg {
            Rgb::new(0x0b, 0x10, 0x1a)
        } else {
            Rgb::new(0xff, 0xff, 0xff)
        };
        bg.blend(step_target, 0.045)
    }
}

/// Derive the default border/hairline color from the active surface (preserving
/// HeliLog's tuned Dark & Light borders for the default neutral pairs).
pub fn derive_border_color(bg: Rgb, card_opt: Option<Rgb>, fg: Rgb) -> Rgb {
    if card_opt.is_none() && bg == DEFAULT_DARK_BG && fg == DEFAULT_DARK_FG {
        return Rgb::new(0x29, 0x29, 0x29);
    }
    if card_opt.is_none() && bg == DEFAULT_LIGHT_BG && fg == DEFAULT_LIGHT_FG {
        return Rgb::new(0xe1, 0xe5, 0xec);
    }
    let card = card_opt.unwrap_or_else(|| derive_card_surface(bg, fg));
    let is_light_surface = card.relative_luminance() > 0.35;
    let step_target = if is_light_surface {
        Rgb::new(0x0b, 0x10, 0x1a)
    } else {
        Rgb::new(0xff, 0xff, 0xff)
    };
    card.blend(step_target, if is_light_surface { 0.13 } else { 0.11 })
}

fn derive_surfaces(spec: ThemeSpec) -> DerivedSurfaces {
    let bg = spec.seeds.background;
    let card = spec.seeds.effective_card();
    let border = spec.seeds.effective_border();
    let is_light_surface = card.relative_luminance() > 0.35;
    let default_dark_neutrals = spec.seeds.card.is_none()
        && bg == DEFAULT_DARK_BG
        && spec.seeds.foreground == DEFAULT_DARK_FG;
    let default_light_neutrals = spec.seeds.card.is_none()
        && bg == DEFAULT_LIGHT_BG
        && spec.seeds.foreground == DEFAULT_LIGHT_FG;

    // Preserve HeliLog's exact tuned neutrals for the default Dark & Light seeds,
    // and smoothly derive hover/danger tokens around `card` for custom seeds.
    let (row_hover, base_danger) = if default_dark_neutrals {
        (Rgb::new(0x1b, 0x1b, 0x1b), Rgb::new(0xe8, 0x00, 0x3a))
    } else if default_light_neutrals {
        (Rgb::new(0xea, 0xee, 0xf3), Rgb::new(0xd6, 0x00, 0x36))
    } else {
        let step_target = if is_light_surface {
            Rgb::new(0x0b, 0x10, 0x1a)
        } else {
            Rgb::new(0xff, 0xff, 0xff)
        };
        let row_hover = card.blend(step_target, if is_light_surface { 0.06 } else { 0.05 });
        let danger = if is_light_surface {
            Rgb::new(0xd6, 0x00, 0x36)
        } else {
            Rgb::new(0xe8, 0x00, 0x3a)
        };
        (row_hover, danger)
    };

    // Honor the user's chosen foreground unless contrast against `card` drops below AA,
    // in which case adjust just enough to keep the UI legible (never locking the user out).
    let fg = if spec.seeds.foreground.contrast_ratio(card) >= 4.5 {
        spec.seeds.foreground
    } else {
        derive_surface_accent(spec.seeds.foreground, card, is_light_surface, 7.0)
    };

    let muted_fg = if default_dark_neutrals {
        Rgb::new(0x67, 0x71, 0x7e)
    } else if default_light_neutrals {
        Rgb::new(0x5a, 0x63, 0x70)
    } else {
        let raw_muted = if is_light_surface {
            fg.blend(card, 0.36)
        } else {
            card.blend(fg, 0.52)
        };
        derive_surface_accent(raw_muted, card, is_light_surface, 4.0)
    };

    let danger = derive_surface_accent(base_danger, card, is_light_surface, 4.0);

    DerivedSurfaces {
        is_light_surface,
        bg,
        card,
        border,
        fg,
        muted_fg,
        row_hover,
        danger,
    }
}

impl ThemeSpec {
    pub const fn new(mode: ThemeMode, seeds: ThemeSeeds) -> Self {
        Self { mode, seeds }
    }

    /// Derive the complete, contrast-safe [`Palette`] from this spec.
    pub fn to_palette(self) -> Palette {
        let s = derive_surfaces(self);
        let is_light = s.is_light_surface;

        let primary_fg = contrasting_foreground(self.seeds.primary);
        let text_seed =
            light_text_accent_seed(self.seeds.primary, self.seeds.secondary, is_light);
        let primary_text = derive_surface_accent(text_seed, s.card, is_light, 4.8);
        let secondary = derive_surface_accent(self.seeds.secondary, s.card, is_light, 4.6);
        let button_hover = derive_hover_accent(secondary, s.card, s.fg, is_light);

        Palette {
            spec: self,
            typography: Typography::default(),
            background: s.bg.to_color(),
            card: s.card.to_color(),
            border: s.border.to_color(),
            foreground: s.fg.to_color(),
            muted_foreground: s.muted_fg.to_color(),
            row_hover: s.row_hover.to_color(),
            primary: self.seeds.primary.to_color(),
            primary_foreground: primary_fg.to_color(),
            primary_text: primary_text.to_color(),
            secondary: secondary.to_color(),
            button_hover: button_hover.to_color(),
            danger: s.danger.to_color(),
        }
    }
}

/// Core semantic color tokens consumed across `src/ui/`.
///
/// Single-purpose derived tones (`primary_hover`, `streak_active_bg`, `heatmap_levels`,
/// `backdrop_scrim`, `photo_secondary`) are computed via methods from [`Palette::spec`]
/// rather than stored as extra struct fields.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// `(mode, seeds)` this palette was derived from.
    pub spec: ThemeSpec,
    /// Active UI font family and size scale applied via [`Palette::font`].
    pub typography: Typography,
    /// Window canvas and input fills.
    pub background: Color,
    /// Elevated cards, slide-over drawers, and menus.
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
    /// Attach active [`Typography`] settings (font family + size scale) to this palette.
    pub const fn with_typography(mut self, typography: Typography) -> Self {
        self.typography = typography;
        self
    }

    /// Resolve a base [`TextStyle`] with the active font family and font size scale.
    pub const fn font(&self, style: TextStyle) -> TextStyle {
        self.typography.apply(style)
    }

    /// Resolve a base [`TextStyle`] using a specific [`FontFamily`] preview while keeping
    /// the active font size scale (used inside the Settings Font dropdown).
    pub const fn font_with_family(&self, style: TextStyle, family: FontFamily) -> TextStyle {
        Typography::new(family, self.typography.size).apply(style)
    }

    /// True when the active card surface is light (drives chart strokes,
    /// scrims, and heatmap ramp direction).
    pub fn is_light(&self) -> bool {
        self.spec.seeds.effective_card().relative_luminance() > 0.35
    }

    /// Hover fill for primary buttons.
    pub fn primary_hover(&self) -> Color {
        self.spec
            .seeds
            .primary
            .blend(Rgb::new(0x00, 0x00, 0x00), 0.10)
            .to_color()
    }

    /// Contrasting icon/checkmark color rendered on solid `secondary` fills.
    pub fn secondary_foreground(&self) -> Color {
        let s = derive_surfaces(self.spec);
        let secondary =
            derive_surface_accent(self.spec.seeds.secondary, s.card, s.is_light_surface, 4.6);
        contrasting_foreground(secondary).to_color()
    }

    /// Tinted card surface for the Dashboard's active daily streak KPI card.
    pub fn streak_active_bg(&self) -> Color {
        let s = derive_surfaces(self.spec);
        let tint_seed = light_text_accent_seed(
            self.spec.seeds.primary,
            self.spec.seeds.secondary,
            s.is_light_surface,
        );
        s.card
            .blend(tint_seed, if s.is_light_surface { 0.10 } else { 0.07 })
            .to_color()
    }

    /// 5-level GitHub-style Flight Activity heatmap ramp (`0` = empty, `1..=4` = quartiles).
    pub fn heatmap_levels(&self) -> [Color; 5] {
        let s = derive_surfaces(self.spec);
        let is_light = s.is_light_surface;
        let ramp_seed = light_text_accent_seed(
            self.spec.seeds.primary,
            self.spec.seeds.secondary,
            is_light,
        );
        let ramp_deep = derive_surface_accent(ramp_seed, s.card, is_light, 4.8);
        if is_light {
            let empty = s.card.blend(Rgb::new(0x0b, 0x10, 0x1a), 0.08);
            let peak = if ramp_seed.contrast_ratio(ramp_deep) < 1.35 {
                ramp_deep.blend(Rgb::new(0x00, 0x00, 0x00), 0.24)
            } else {
                ramp_deep
            };
            [
                empty.to_color(),
                s.card.blend(ramp_seed, 0.28).to_color(),
                s.card.blend(ramp_seed, 0.64).to_color(),
                ramp_seed.blend(peak, 0.20).to_color(),
                peak.to_color(),
            ]
        } else {
            let empty = s.bg.blend(Rgb::new(0xff, 0xff, 0xff), 0.09);
            [
                empty.to_color(),
                s.bg.blend(self.spec.seeds.primary, 0.24).to_color(),
                s.bg.blend(self.spec.seeds.primary, 0.46).to_color(),
                s.bg.blend(self.spec.seeds.primary, 0.72).to_color(),
                self.spec.seeds.primary.to_color(),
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
        derive_surface_accent(
            self.spec.seeds.secondary,
            Rgb::new(0x0d, 0x0d, 0x0d),
            false,
            4.6,
        )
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

/// Metadata + paired Dark/Light seeds for a built-in preset shown in Settings → Appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePreset {
    pub id: &'static str,
    pub name: &'static str,
    pub brand: &'static str,
    pub dark_seeds: ThemeSeeds,
    pub light_seeds: ThemeSeeds,
}

impl ThemePreset {
    pub const fn seeds_for(self, mode: ThemeMode) -> ThemeSeeds {
        match mode {
            ThemeMode::Dark => self.dark_seeds,
            ThemeMode::Light => self.light_seeds,
        }
    }
}

const DEFAULT_DARK_BG: Rgb = Rgb::new(0x0d, 0x0d, 0x0d);
const DEFAULT_DARK_FG: Rgb = Rgb::new(0xf6, 0xf7, 0xf9);
const DEFAULT_LIGHT_BG: Rgb = Rgb::new(0xff, 0xff, 0xff);
const DEFAULT_LIGHT_FG: Rgb = Rgb::new(0x11, 0x13, 0x18);

const LOGO_700_PRIMARY: Rgb = Rgb::new(0xc4, 0xfa, 0x00);
const LOGO_700_SECONDARY: Rgb = Rgb::new(0x29, 0xa8, 0xe0);

const GOOSKY_PRIMARY: Rgb = Rgb::new(0xeb, 0x52, 0x05);
const GOOSKY_DARK_SECONDARY: Rgb = Rgb::new(0xff, 0xff, 0xff);
const GOOSKY_LIGHT_SECONDARY: Rgb = Rgb::new(0x11, 0x13, 0x18);

/// Ordered catalog of built-in paired helicopter livery presets.
pub const BUILTIN_PRESETS: [ThemePreset; 2] = [
    ThemePreset {
        id: PRESET_LOGO_700,
        name: "Logo 700",
        brand: "Mikado",
        dark_seeds: ThemeSeeds::new(
            DEFAULT_DARK_BG,
            DEFAULT_DARK_FG,
            LOGO_700_PRIMARY,
            LOGO_700_SECONDARY,
        ),
        light_seeds: ThemeSeeds::new(
            DEFAULT_LIGHT_BG,
            DEFAULT_LIGHT_FG,
            LOGO_700_PRIMARY,
            LOGO_700_SECONDARY,
        ),
    },
    ThemePreset {
        id: PRESET_GOOSKY,
        name: "Goosky",
        brand: "Goosky",
        dark_seeds: ThemeSeeds::new(
            DEFAULT_DARK_BG,
            DEFAULT_DARK_FG,
            GOOSKY_PRIMARY,
            GOOSKY_DARK_SECONDARY,
        ),
        light_seeds: ThemeSeeds::new(
            DEFAULT_LIGHT_BG,
            DEFAULT_LIGHT_FG,
            GOOSKY_PRIMARY,
            GOOSKY_LIGHT_SECONDARY,
        ),
    },
];

/// Canonicalize a preset ID (`"logo-700"`, `"goosky"`, or `"custom"`).
pub fn normalize_preset_id(id: &str) -> &'static str {
    match id.trim().to_ascii_lowercase().as_str() {
        PRESET_LOGO_700 | "logo-700-dark" | "logo-700-light" => PRESET_LOGO_700,
        PRESET_GOOSKY | "goosky-dark" | "goosky-light" => PRESET_GOOSKY,
        PRESET_CUSTOM => PRESET_CUSTOM,
        _ => DEFAULT_PRESET_ID,
    }
}

/// Parse a legacy top-level `theme = "..."` config value into `(mode, preset_id)`.
pub fn parse_legacy_theme_id(id: &str) -> (ThemeMode, &'static str) {
    match id.trim() {
        "logo-700-light" => (ThemeMode::Light, PRESET_LOGO_700),
        "goosky-dark" => (ThemeMode::Dark, PRESET_GOOSKY),
        "goosky-light" | "goosky" => (ThemeMode::Light, PRESET_GOOSKY),
        _ => (ThemeMode::Dark, PRESET_LOGO_700),
    }
}

/// Display name for a preset ID (including `"custom"`).
pub fn preset_display_name(id: &str) -> &'static str {
    match normalize_preset_id(id) {
        PRESET_LOGO_700 => "Logo 700",
        PRESET_GOOSKY => "Goosky",
        PRESET_CUSTOM => "Custom",
        _ => "Logo 700",
    }
}

/// Built-in [`ThemeSeeds`] for `preset_id` and `mode` (falls back to Logo 700).
pub fn preset_seeds(preset_id: &str, mode: ThemeMode) -> ThemeSeeds {
    let canonical = normalize_preset_id(preset_id);
    BUILTIN_PRESETS
        .iter()
        .find(|preset| preset.id == canonical)
        .unwrap_or(&BUILTIN_PRESETS[0])
        .seeds_for(mode)
}

/// Default palette (Logo 700 Dark).
pub fn palette() -> Palette {
    ThemeSpec::new(ThemeMode::Dark, BUILTIN_PRESETS[0].dark_seeds).to_palette()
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
    fn typography_scales_text_style_and_applies_family() {
        let base = BODY.lh(18.0).tracking(1.0);
        let default_ty = Typography::default().apply(base);
        assert_eq!(default_ty.size, base.size);
        assert_eq!(default_ty.line_height, 18.0);
        assert_eq!(default_ty.tracking, 1.0);
        assert_eq!(default_ty.family, Family::Sans);

        let large_mono = Typography::new(FontFamily::Mono, FontSize::Large).apply(base);
        assert!((large_mono.size - base.size * 1.12).abs() < 1e-4);
        assert!((large_mono.line_height - 18.0 * 1.12).abs() < 1e-4);
        assert!((large_mono.tracking - 1.12).abs() < 1e-4);
        assert_eq!(large_mono.family, Family::Mono);

        // Zero line_height stays 0.0 (auto 1.25× size in Rune).
        let auto_lh = Typography::new(FontFamily::Serif, FontSize::Small).apply(BODY);
        assert_eq!(auto_lh.line_height, 0.0);
        assert!((auto_lh.size - BODY.size * 0.90).abs() < 1e-4);
    }

    #[test]
    fn rgb_hex_parse_and_format_roundtrip() {
        assert_eq!(Rgb::from_hex("#c4fa00"), Some(LOGO_700_PRIMARY));
        assert_eq!(Rgb::from_hex("29A8E0"), Some(LOGO_700_SECONDARY));
        assert_eq!(Rgb::from_hex(" #fff "), Some(Rgb::new(0xff, 0xff, 0xff)));
        assert_eq!(Rgb::from_hex("#0aF"), Some(Rgb::new(0x00, 0xaa, 0xff)));
        assert_eq!(Rgb::from_hex(""), None);
        assert_eq!(Rgb::from_hex("#12345"), None);
        assert_eq!(Rgb::from_hex("#zzzzzz"), None);
        assert_eq!(LOGO_700_PRIMARY.to_hex(), "#c4fa00");
        assert_eq!(DEFAULT_DARK_BG.to_hex(), "#0d0d0d");
    }

    #[test]
    fn rgb_hsl_and_hsv_roundtrip_cleanly() {
        for rgb in [
            LOGO_700_PRIMARY,
            LOGO_700_SECONDARY,
            GOOSKY_PRIMARY,
            GOOSKY_DARK_SECONDARY,
            Rgb::new(0x10, 0x11, 0x14),
            Rgb::new(0x7a, 0x3b, 0xc9),
        ] {
            let (h, s, l) = rgb.to_hsl();
            let back_hsl = Rgb::from_hsl(h, s, l);
            assert!((rgb.r as i16 - back_hsl.r as i16).abs() <= 1);
            assert!((rgb.g as i16 - back_hsl.g as i16).abs() <= 1);
            assert!((rgb.b as i16 - back_hsl.b as i16).abs() <= 1);

            let (vh, vs, vv) = rgb.to_hsv();
            let back_hsv = Rgb::from_hsv(vh, vs, vv);
            assert!((rgb.r as i16 - back_hsv.r as i16).abs() <= 1);
            assert!((rgb.g as i16 - back_hsv.g as i16).abs() <= 1);
            assert!((rgb.b as i16 - back_hsv.b as i16).abs() <= 1);
        }
    }

    #[test]
    fn normalize_preset_and_legacy_theme_ids() {
        assert_eq!(normalize_preset_id("logo-700"), PRESET_LOGO_700);
        assert_eq!(normalize_preset_id("goosky"), PRESET_GOOSKY);
        assert_eq!(normalize_preset_id("custom"), PRESET_CUSTOM);
        assert_eq!(normalize_preset_id("unknown"), DEFAULT_PRESET_ID);

        assert_eq!(
            parse_legacy_theme_id("logo-700-dark"),
            (ThemeMode::Dark, PRESET_LOGO_700)
        );
        assert_eq!(
            parse_legacy_theme_id("logo-700-light"),
            (ThemeMode::Light, PRESET_LOGO_700)
        );
        assert_eq!(
            parse_legacy_theme_id("goosky-dark"),
            (ThemeMode::Dark, PRESET_GOOSKY)
        );
        assert_eq!(
            parse_legacy_theme_id("goosky-light"),
            (ThemeMode::Light, PRESET_GOOSKY)
        );
        assert_eq!(
            parse_legacy_theme_id("goosky"),
            (ThemeMode::Light, PRESET_GOOSKY)
        );
    }

    #[test]
    fn builtin_presets_derive_legible_palettes_in_dark_and_light() {
        let white = Color::srgb_u8(0xff, 0xff, 0xff);
        let dark_photo = Color::srgb_u8(0x0d, 0x0d, 0x0d);
        for preset in BUILTIN_PRESETS {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let p = ThemeSpec::new(mode, preset.seeds_for(mode)).to_palette();
                assert_eq!(
                    p.is_light(),
                    mode.is_light(),
                    "is_light mismatch for {} ({:?})",
                    preset.id,
                    mode
                );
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
    }

    #[test]
    fn arbitrary_four_seed_specs_always_derive_readable_palettes() {
        let specs = [
            ThemeSpec::new(
                ThemeMode::Dark,
                ThemeSeeds::new(
                    Rgb::new(0x16, 0x18, 0x24),
                    Rgb::new(0xe6, 0xec, 0xff),
                    Rgb::new(0x7a, 0xa2, 0xf7),
                    Rgb::new(0xbb, 0x9a, 0xf7),
                ),
            ),
            ThemeSpec::new(
                ThemeMode::Dark,
                ThemeSeeds::new(
                    Rgb::new(0x10, 0x12, 0x18),
                    Rgb::new(0xe6, 0xec, 0xff),
                    Rgb::new(0xc4, 0xfa, 0x00),
                    Rgb::new(0x29, 0xa8, 0xe0),
                )
                .with_card(Some(Rgb::new(0x1c, 0x22, 0x33)))
                .with_border(Some(Rgb::new(0x3a, 0x45, 0x62))),
            ),
            ThemeSpec::new(
                ThemeMode::Light,
                ThemeSeeds::new(
                    Rgb::new(0xfb, 0xf7, 0xee),
                    Rgb::new(0x28, 0x24, 0x1f),
                    Rgb::new(0xff, 0xf0, 0x00),
                    Rgb::new(0x00, 0xf0, 0xff),
                )
                .with_card(Some(Rgb::new(0xff, 0xff, 0xff))),
            ),
            // Hostile low-contrast user seeds must still guard readability.
            ThemeSpec::new(
                ThemeMode::Dark,
                ThemeSeeds::new(
                    Rgb::new(0x12, 0x12, 0x16),
                    Rgb::new(0x16, 0x16, 0x1a),
                    Rgb::new(0x20, 0x10, 0x80),
                    Rgb::new(0x10, 0x10, 0x10),
                ),
            ),
            ThemeSpec::new(
                ThemeMode::Light,
                ThemeSeeds::new(
                    Rgb::new(0xff, 0xff, 0xff),
                    Rgb::new(0xf8, 0xf8, 0xf8),
                    Rgb::new(0xff, 0xff, 0xff),
                    Rgb::new(0xff, 0xff, 0xff),
                ),
            ),
        ];
        for spec in specs {
            let p = spec.to_palette();
            assert!(contrast_ratio(p.foreground, p.card) >= 4.5);
            assert!(contrast_ratio(p.primary_text, p.card) >= 4.5);
            assert!(contrast_ratio(p.secondary, p.card) >= 4.5);
            assert!(contrast_ratio(p.foreground, p.button_hover) >= 5.5);
        }
    }
}
