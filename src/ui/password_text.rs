use std::any::TypeId;
use std::fmt;
use std::ops::Range;

use eframe::egui;
use eframe::egui::text::CharIndex;
use eframe::egui::TextBuffer;
use zeroize::{Zeroize, Zeroizing};

pub fn clear_edit_undoer(ctx: &egui::Context, id: egui::Id) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        state.clear_undoer();
        state.store(ctx, id);
    }
}

const PASSWORD_CHAR: char = '●';

#[derive(Clone, Default, PartialEq, Eq)]
pub struct PasswordText {
    clear: String,
    hidden: String,
}

impl fmt::Debug for PasswordText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PasswordText { .. }")
    }
}

impl Drop for PasswordText {
    fn drop(&mut self) {
        self.clear.zeroize();
    }
}

impl PasswordText {
    pub fn new() -> Self {
        PasswordText {
            clear: String::new(),
            hidden: String::new(),
        }
    }

    #[cfg(test)]
    pub fn from_str(s: &str) -> Self {
        let mut text = PasswordText {
            clear: s.to_owned(),
            hidden: String::new(),
        };
        text.sync_hidden();
        text
    }

    pub fn value(&self) -> &str {
        &self.clear
    }

    pub fn clear(&mut self) {
        self.clear.zeroize();
        self.hidden.clear();
    }

    fn sync_hidden(&mut self) {
        let target_len = self.clear.chars().count();
        let mut actual_len = self.hidden.chars().count();
        while actual_len < target_len {
            self.hidden.push(PASSWORD_CHAR);
            actual_len += 1;
        }
        while actual_len > target_len {
            self.hidden.pop();
            actual_len -= 1;
        }
    }

    fn clear_byte_index(&self, char_index: CharIndex) -> usize {
        self.clear
            .char_indices()
            .nth(char_index.0)
            .map_or(self.clear.len(), |(byte_idx, _)| byte_idx)
    }

    fn replace_range_bytes(&mut self, range: Range<usize>, replacement: &str) {
        let replacement = Zeroizing::new(replacement.to_owned());
        let replaced_len = range.end - range.start;
        let mut updated =
            String::with_capacity(self.clear.len() - replaced_len + replacement.len());
        updated.push_str(&self.clear[..range.start]);
        updated.push_str(&replacement);
        updated.push_str(&self.clear[range.end..]);
        self.clear.zeroize();
        self.clear = updated;
        self.sync_hidden();
    }
}

impl TextBuffer for PasswordText {
    fn is_mutable(&self) -> bool {
        true
    }

    /// Expose only the masked representation to egui so plaintext never enters
    /// egui's layout cache, `prev_text`, or `TextEditState` undo history.
    fn as_str(&self) -> &str {
        &self.hidden
    }

    fn insert_text(&mut self, text: &str, char_index: CharIndex) -> usize {
        let byte_idx = self.clear_byte_index(char_index);
        self.replace_range_bytes(byte_idx..byte_idx, text);
        text.chars().count()
    }

    fn delete_char_range(&mut self, char_range: Range<CharIndex>) {
        let start = self.clear_byte_index(char_range.start);
        let end = self.clear_byte_index(char_range.end);
        if start < end {
            self.replace_range_bytes(start..end, "");
        }
    }

    fn clear(&mut self) {
        PasswordText::clear(self);
    }

    fn type_id(&self) -> TypeId {
        TypeId::of::<Self>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_keeps_the_clear_value_and_mask_in_sync() {
        let mut password = PasswordText::from_str("é📝z");
        assert_eq!(password.as_str(), "●●●");

        password.delete_char_range(CharIndex(1)..CharIndex(2));
        password.insert_text("→b", CharIndex(1));
        assert_eq!(password.value(), "é→bz");
        assert_eq!(password.as_str(), "●●●●");
        assert_eq!(format!("{password:?}"), "PasswordText { .. }");

        password.delete_char_range(CharIndex(0)..CharIndex(2));
        assert_eq!(password.value(), "bz");
        assert_eq!(password.as_str(), "●●");

        password.clear();
        assert_eq!(password.value(), "");
        assert_eq!(password.as_str(), "");
    }
}
