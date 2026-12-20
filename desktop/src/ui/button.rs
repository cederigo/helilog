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
}

/// A `size="sm"` button: `h-9 rounded-md px-3 text-xs font-medium tracking-widest uppercase`.
///
/// Callers attach behavior with [`El::on_press`](rune::El::on_press); the cursor is
/// already a pointer. Labels are uppercased here (Rune has no `text-transform`).
pub fn button(p: &Palette, label: &str, variant: Variant) -> El {
    let (fill, fg, hover) = match variant {
        Variant::Primary => (p.primary, p.primary_foreground, p.primary_hover),
        Variant::Outline => (p.background, p.foreground, p.accent),
        Variant::Ghost => (rune::Color::TRANSPARENT, p.foreground, p.accent),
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
    if matches!(variant, Variant::Outline) {
        btn = btn.border(1.0, p.border);
    }
    btn
}

/// The disabled look of [`button`]: the same shape at half opacity (`disabled:opacity-50`)
/// with no pointer affordance and no hover — callers simply attach no [`El::on_press`].
pub fn disabled_button(p: &Palette, label: &str, variant: Variant) -> El {
    let (fill, fg) = match variant {
        Variant::Primary => (p.primary.alpha(0.5), p.primary_foreground.alpha(0.5)),
        Variant::Outline => (p.background, p.foreground.alpha(0.5)),
        Variant::Ghost => (rune::Color::TRANSPARENT, p.foreground.alpha(0.5)),
    };
    let mut btn = row()
        .h(36.0)
        .px(12.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .child(text(label.to_uppercase()).font(BUTTON).color(fg));
    if matches!(variant, Variant::Outline) {
        btn = btn.border(1.0, p.border);
    }
    btn
}
