//! Button mirroring `apps/frontend/src/components/ui/button.tsx` (the variants and
//! sizes the HeliLog screens use), dark-theme colors from [`crate::ui::theme`].

use rune::{Cursor, El, row, text};

use super::theme::{self, BUTTON, Palette};

/// `buttonVariants` variants used by the app.
pub enum Variant {
    /// `bg-primary text-primary-foreground hover:bg-primary/90`
    Primary,
    /// `border border-input bg-background hover:bg-accent hover:text-accent-foreground`
    Outline,
    /// `hover:bg-accent hover:text-accent-foreground` (transparent by default)
    Ghost,
    /// Solid destructive action (`bg-brand-punch`).
    Danger,
    /// Outlined destructive trigger (`text-brand-punch border-brand-punch/50`).
    OutlineDanger,
}

/// A `size="sm"` button: `h-9 rounded-md px-3 text-xs font-medium tracking-widest uppercase`.
///
/// Callers attach behavior with [`El::on_press`](rune::El::on_press); the cursor is
/// already a pointer. Labels are uppercased here (Rune has no `text-transform`).
pub fn button(p: &Palette, label: &str, variant: Variant) -> El {
    let white = rune::Color::srgb_u8(0xff, 0xff, 0xff);
    let (fill, fg, hover, border) = match variant {
        Variant::Primary => (p.primary, p.primary_foreground, p.primary_hover(), None),
        Variant::Outline => (p.background, p.foreground, p.button_hover, Some(p.border)),
        Variant::Ghost => (rune::Color::TRANSPARENT, p.foreground, p.button_hover, None),
        Variant::Danger => (p.danger, white, p.danger.alpha(0.85), None),
        Variant::OutlineDanger => (
            p.background,
            p.danger,
            p.danger.alpha(0.14),
            Some(p.danger.alpha(0.45)),
        ),
    };
    let mut btn = row()
        .h(36.0)
        .px(12.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .hover_fill(hover)
        .cursor(Cursor::Pointer)
        .child(text(label.to_uppercase()).font(BUTTON).color(fg));
    if let Some(border_color) = border {
        btn = btn.border(1.0, border_color);
    }
    btn
}

/// The disabled look of [`button`]: the same shape at half opacity (`disabled:opacity-50`)
/// with no pointer affordance and no hover — callers simply attach no [`El::on_press`].
pub fn disabled_button(p: &Palette, label: &str, variant: Variant) -> El {
    let white = rune::Color::srgb_u8(0xff, 0xff, 0xff);
    let (fill, fg, border) = match variant {
        Variant::Primary => (p.primary.alpha(0.5), p.primary_foreground.alpha(0.5), None),
        Variant::Outline => (p.background, p.foreground.alpha(0.5), Some(p.border)),
        Variant::Ghost => (rune::Color::TRANSPARENT, p.foreground.alpha(0.5), None),
        Variant::Danger => (p.danger.alpha(0.45), white.alpha(0.65), None),
        Variant::OutlineDanger => (
            p.background,
            p.danger.alpha(0.45),
            Some(p.danger.alpha(0.25)),
        ),
    };
    let mut btn = row()
        .h(36.0)
        .px(12.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .child(text(label.to_uppercase()).font(BUTTON).color(fg));
    if let Some(border_color) = border {
        btn = btn.border(1.0, border_color);
    }
    btn
}
