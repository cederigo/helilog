//! Single-line text input mirroring `apps/frontend/src/components/ui/input.tsx`:
//! a 36pt bordered dark box with horizontal padding, vertically centered text,
//! a Brand Sky (`--ring`) focus outline, and click-anywhere focus forwarding.

use rune::{Cursor, El, TextEdit, Tx, row, text_input};

use crate::state::State;
use crate::ui::theme::{self, BODY, Palette};

/// Builder for a single-line styled text input.
///
/// Wraps Rune's [`rune::text_input`] inside a 36pt [`rune::row`] with `.center_y()`
/// so the 18pt single-line editor, placeholder, and caret sit vertically centered
/// rather than flush against the top border. Input-specific modifiers
/// ([`Self::placeholder`], [`Self::secure`], [`Self::on_submit`]) attach to the
/// inner editor; call [`Self::build`] to get the outer box [`El`] for sizing
/// (`.w_full()`, `.w(...)`, `.grow(1.0)`).
pub struct TextInput {
    key: &'static str,
    inner: El,
    placeholder: Option<String>,
}

impl TextInput {
    pub fn new(
        key: &'static str,
        edit: &TextEdit,
        getter: impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + Copy + 'static,
    ) -> Self {
        let inner = text_input(edit, BODY.lh(18.0))
            .key(key)
            .single_line()
            .grow(1.0)
            .min_w(0.0)
            .no_focus_ring()
            .on_edit(getter);
        Self {
            key,
            inner,
            placeholder: None,
        }
    }

    /// Muted placeholder text shown when the input is empty.
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = Some(text.into());
        self
    }

    /// Mask characters and disable copy/undo (for passwords).
    pub fn secure(mut self) -> Self {
        self.inner = self.inner.secure();
        self
    }

    /// Run `f` when the user presses Enter inside this input.
    pub fn on_submit(mut self, f: impl Fn(&mut State, &mut Tx) + 'static) -> Self {
        self.inner = self.inner.on_submit(f);
        self
    }

    /// Finish building the styled 36pt input box. Apply width/flex modifiers
    /// (`.w_full()`, `.w(96.0)`, etc.) to the returned [`El`].
    pub fn build(self, p: &Palette) -> El {
        let key = self.key;
        let mut inner = self.inner.color(p.foreground);
        if let Some(placeholder) = self.placeholder {
            inner = inner.placeholder(placeholder, p.muted_foreground);
        }

        row()
            .key(format!("{key}-box"))
            .h(36.0)
            .px(12.0)
            .center_y()
            .fill(p.background)
            .border(1.0, p.border)
            .radius(theme::RADIUS_CONTROL)
            .focus_within_ring(1.0, -1.0, p.secondary)
            .cursor(Cursor::Text)
            .on_background_press(move |_s: &mut State, tx: &mut Tx| tx.focus(key, true))
            .child(inner)
    }
}
