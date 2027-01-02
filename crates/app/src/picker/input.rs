//! Filename editing and the file picker's keyboard commands.
use super::{Picker, cancel, files, submit, windows};
use crate::ui::Desktop;
use gpui::{
    Bounds, ClipboardItem, ClipboardKind, Context, EntityInputHandler, KeyDownEvent, Pixels, Point,
    UTF16Selection, Window, point, px, size,
};
use std::ops::Range;

const MAX_PATH: usize = 32_767;

#[derive(Default)]
pub(super) struct Input {
    pub(super) text: String,
    pub(super) cursor: usize,
    anchor: usize,
    /// Text an input method is still composing.
    pub(super) marked: Option<Range<usize>>,
}

// Windows counts UTF-16 units. An offset past the end or inside a pair lands on
// the next character, so a stale request can never split one.
fn utf8_offset(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    text.char_indices()
        .find(|(_, c)| {
            let found = units >= utf16;
            units += c.len_utf16();
            found
        })
        .map_or(text.len(), |(index, _)| index)
}

impl Input {
    pub(super) fn select(&mut self, text: String) {
        self.text = text;
        self.marked = None;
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
        self.replace_range(self.selection(), value);
    }

    fn replace_range(&mut self, range: Range<usize>, value: &str) {
        self.cursor = range.start + value.len();
        self.anchor = self.cursor;
        self.marked = None;
        self.text.replace_range(range, value);
    }

    fn utf8(&self, range: Range<usize>) -> Range<usize> {
        let start = utf8_offset(&self.text, range.start);
        start..utf8_offset(&self.text, range.end).max(start)
    }

    fn utf16(&self, range: Range<usize>) -> Range<usize> {
        let units = |index: usize| self.text[..index].encode_utf16().count();
        units(range.start)..units(range.end)
    }

    /// Windows replaces the text being composed, or else the selection.
    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|range| self.utf8(range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection())
    }

    fn accepts(&self, text: &str) -> bool {
        !text.chars().any(char::is_control)
            && self.text.encode_utf16().count() + text.encode_utf16().count() <= MAX_PATH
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

impl Picker {
    fn paste(&mut self, text: &str) {
        let text = text.trim().trim_matches('"');
        if self.input.accepts(text) {
            self.input.replace(text);
            self.edited();
        } else {
            self.error = Some("Paste a single file name or path.".into());
        }
    }
}

/// Receives the characters Windows composes: plain typing, dead-key accents,
/// AltGr and input methods. Only the file picker registers a text field for it.
impl EntityInputHandler for Desktop {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let input = &self.model.picker.as_ref()?.input;
        let range = input.utf8(range);
        *adjusted = Some(input.utf16(range.clone()));
        Some(input.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let input = &self.model.picker.as_ref()?.input;
        Some(UTF16Selection {
            range: input.utf16(input.selection()),
            reversed: input.cursor < input.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let input = &self.model.picker.as_ref()?.input;
        input.marked.clone().map(|range| input.utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.model.picker {
            picker.input.marked = None;
            cx.notify();
        }
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.model.picker
            && let Some(text) = item.text()
        {
            picker.paste(&text);
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = &mut self.model.picker else {
            return;
        };
        let input = &mut picker.input;
        // A cancelled composition ends with an empty result. It must not delete
        // text that was never part of it.
        let empty = text.is_empty() && range.is_none() && input.marked.is_none();
        if empty || !input.accepts(text) {
            return;
        }
        input.replace_range(input.target(range), text);
        picker.edited();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        caret: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = &mut self.model.picker else {
            return;
        };
        let input = &mut picker.input;
        let empty = text.is_empty() && range.is_none() && input.marked.is_none();
        if empty || !input.accepts(text) {
            return;
        }
        let range = input.target(range);
        let start = range.start;
        input.replace_range(range, text);
        if !text.is_empty() {
            input.marked = Some(start..start + text.len());
        }
        if let Some(caret) = caret {
            input.move_to(start + utf8_offset(text, caret.end), false);
        }
        picker.edited();
        cx.notify();
    }

    // Places the input method's candidate list beside the insertion point.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        field: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let picker = self.model.picker.as_ref()?;
        let index = picker.input.utf8(range).start;
        let x = picker
            .layouts
            .iter()
            .rfind(|(start, _)| *start <= index)
            .and_then(|(start, layout)| layout.position_for_index(index - start))
            .map_or(field.left(), |at| at.x);
        Some(Bounds::new(
            point(x.clamp(field.left(), field.right()), field.top()),
            size(px(1.), field.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.model
            .picker
            .as_ref()
            .is_some_and(|picker| picker.replace.is_none())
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
    // Alt+F4, Alt+Space and Alt codes belong to Windows. Characters do too: it
    // combines accents and input methods, then sends the text to the name field.
    let system = modifiers.alt && !modifiers.control && !matches!(key, "up" | "enter" | "escape");
    let shortcut = modifiers.control && !event.prefer_character_input;
    let typed = stroke
        .key_char
        .as_ref()
        .is_some_and(|text| !text.chars().any(char::is_control));
    if system || (typed && !shortcut && !modifiers.platform) {
        return;
    }
    cx.stop_propagation();
    window.prevent_default();
    cx.notify();
    if key == "escape" {
        // The first press only stops a check that is waiting for a drive.
        if picker.job.take().is_none() {
            cancel(model);
        }
        return;
    }
    if picker.replace.is_some() {
        match key {
            _ if picker.job.is_some() => {}
            "tab" | "left" | "right" => picker.confirm = !picker.confirm,
            "enter" if !event.is_held && picker.confirm => submit(this, cx),
            "enter" if !event.is_held => cancel(model),
            _ => {}
        }
        return;
    }
    if key == "enter" && !event.is_held {
        submit(this, cx);
        return;
    }
    if shortcut {
        match key {
            "o" if !event.is_held => windows(this, cx),
            "d" => picker.navigate(files::desktop()),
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
                        picker.edited();
                    }
                }
            }
            "v" => {
                if let Some(text) = cx
                    .read_clipboard(ClipboardKind::Standard)
                    .and_then(|clip| clip.text())
                {
                    picker.paste(&text);
                }
            }
            _ => {}
        }
        return;
    }
    // Holding Backspace clears the name without also leaving the folder.
    if (modifiers.alt && key == "up")
        || (key == "backspace" && picker.input.text.is_empty() && !event.is_held)
    {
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
        _ => return,
    }
    picker.edited();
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
