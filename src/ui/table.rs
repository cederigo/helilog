//! Shared table primitives reused by [`crate::ui::flight_table`] and
//! [`crate::ui::import`].

use rune::{El, el, row, text};

use super::theme::{Palette, TABLE_HEAD};

/// One header cell: `h-12 px-4`, vertically centered, uppercase muted caption.
pub fn head_cell(p: &Palette, label: &str, width: Option<f32>) -> El {
    let mut cell = row()
        .h(48.0)
        .px(16.0)
        .center_y()
        .child(text(label.to_uppercase()).font(p.font(TABLE_HEAD)).color(p.muted_foreground));
    cell = match width {
        Some(w) => cell.w(w),
        None => cell.grow(1.0),
    };
    cell
}

/// 1 px horizontal border separator between table rows.
pub fn hairline(p: &Palette) -> El {
    el().w_full().h(1.0).fill(p.border)
}
