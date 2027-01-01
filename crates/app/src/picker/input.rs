//! Filename editing and the file picker's keyboard commands.
use super::{cancel, submit};
use crate::ui::Desktop;
use gpui::{ClipboardItem, ClipboardKind, Context, KeyDownEvent, Window};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Input {
    pub(super) text: String,
    pub(super) cursor: usize,
    anchor: usize,
}

impl Input {
    pub(super) fn select(&mut self, text: String) {
        self.text = text;
        self.select_all();
    }

    pub(super) fn select_all(&mut self) {
        self.cursor = self.text.len();
        self.anchor = 0;
    }

    pub(super) fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    fn replace(&mut self, value: &str) {
        let selection = self.selection();
        self.cursor = selection.start + value.len();
        self.anchor = self.cursor;
        self.text.replace_range(selection, value);
    }

    pub(super) fn move_to(&mut self, pos: usize, extend: bool) {
        self.cursor = pos;
        if !extend {
            self.anchor = pos;
        }
    }

    fn adjacent(&self, back: bool) -> usize {
        if back {
            self.text[..self.cursor]
                .char_indices()
                .next_back()
                .map_or(0, |(index, _)| index)
        } else {
            self.cursor
                + self.text[self.cursor..]
                    .chars()
                    .next()
                    .map_or(0, char::len_utf8)
        }
    }
}

pub fn keyboard(
    this: &mut Desktop,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) {
    let model = &mut this.model;
    let Some(picker) = &mut model.picker else {
        return;
    };
    let stroke = &event.keystroke;
    let key = stroke.key.as_str();
    let modifiers = stroke.modifiers;
    cx.stop_propagation();
    window.prevent_default();
    cx.notify();
    if key == "escape" {
        cancel(model);
        return;
    }
    if key == "enter" && !event.is_held {
        submit(model, None);
        return;
    }
    if picker.replace.is_some() {
        return;
    }
    if modifiers.control && !event.prefer_character_input {
        match key {
            "l" => picker.address(),
            "a" => picker.input.select_all(),
            "c" | "x" => {
                let range = picker.input.selection();
                if !range.is_empty() {
                    cx.write_clipboard(
                        ClipboardKind::Standard,
                        ClipboardItem::new_string(picker.input.text[range].to_owned()),
                    );
                    if key == "x" {
                        picker.input.replace("");
                        picker.selected = None;
                    }
                }
            }
            "v" => {
                if let Some(text) = cx
                    .read_clipboard(ClipboardKind::Standard)
                    .and_then(|clip| clip.text())
                {
                    let text = text.trim().trim_matches('"');
                    if text.chars().any(char::is_control) || text.encode_utf16().count() > 32_767 {
                        picker.error = Some("Paste a single file name or path.".into());
                        return;
                    }
                    picker.input.replace(text);
                    picker.selected = None;
                    picker.error = None;
                }
            }
            _ => {}
        }
        return;
    }
    if (modifiers.alt && key == "up") || (key == "backspace" && picker.input.text.is_empty()) {
        picker.up();
        return;
    }
    if key == "f5" {
        picker.navigate(picker.folder.clone());
        return;
    }
    if matches!(key, "up" | "down" | "pageup" | "pagedown" | "tab") {
        let count = picker.rows.as_ref().map_or(0, Vec::len);
        if count != 0 {
            let up = matches!(key, "up" | "pageup") || (key == "tab" && modifiers.shift);
            let step = if key.starts_with("page") { 8 } else { 1 };
            let index = match picker.selected {
                None if up => count - 1,
                None => 0,
                Some(i) if up => i.saturating_sub(step),
                Some(i) => (i + step).min(count - 1),
            };
            picker.select(index);
        }
        return;
    }
    let input = &mut picker.input;
    match key {
        "home" => input.move_to(0, modifiers.shift),
        "end" => input.move_to(input.text.len(), modifiers.shift),
        "left" | "right" => {
            let back = key == "left";
            let selection = input.selection();
            let pos = if modifiers.shift || selection.is_empty() {
                input.adjacent(back)
            } else if back {
                selection.start
            } else {
                selection.end
            };
            input.move_to(pos, modifiers.shift);
        }
        "backspace" | "delete" => {
            if input.selection().is_empty() {
                input.anchor = input.adjacent(key == "backspace");
            }
            input.replace("");
        }
        _ => {
            let Some(text) = &stroke.key_char else { return };
            if text.chars().any(char::is_control) {
                return;
            }
            input.replace(text);
        }
    }
    picker.error = None;
    picker.selected = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_edits_unicode_without_splitting_characters() {
        let mut input = Input::default();
        input.select("新作🌐.exe".into());
        input.replace("Δ🌐é");
        input.move_to(input.adjacent(true), false);
        input.anchor = input.adjacent(true);
        input.replace("game");
        assert_eq!(input.text, "Δgameé");
    }
}
