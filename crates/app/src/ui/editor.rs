//! Decimal FPS entry, selection and clipboard commands.
use super::{Desktop, Layout};
use crate::{
    i18n::tr,
    theme::{at, label, measure},
};
use gpui::{prelude::*, *};

// The numeric field accepts ASCII decimal digits and either decimal separator.
// Both endpoints are byte offsets. Only validated text enters the field.
#[derive(Default)]
pub(super) struct Selection {
    anchor: usize,
    cursor: usize,
}
impl Selection {
    pub(super) fn all(&mut self, text: &str) {
        self.anchor = 0;
        self.cursor = text.len();
    }

    fn move_to(&mut self, cursor: usize, extend: bool) {
        self.cursor = cursor;
        if !extend {
            self.anchor = cursor;
        }
    }

    fn range(&self, text: &str) -> std::ops::Range<usize> {
        self.anchor.min(self.cursor).min(text.len())..self.anchor.max(self.cursor).min(text.len())
    }

    fn replace(&mut self, text: &mut String, input: &str) {
        let input = input.replace(',', ".");
        let r = self.range(text);
        let start = r.start;
        if !input.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            || text.len() - r.len() + input.len() > 8
        {
            return;
        }
        let mut next = text.clone();
        next.replace_range(r, &input);
        if next.matches('.').count() > 1 {
            return;
        }
        *text = next;

        self.move_to(start + input.len(), false);
    }

    fn delete(&mut self, text: &mut String, backwards: bool) {
        let range = self.range(text);
        if range.is_empty() {
            self.anchor = if backwards {
                range.start.saturating_sub(1)
            } else {
                (range.start + 1).min(text.len())
            };
        }
        self.replace(text, "");
    }
}

impl Desktop {
    pub(super) fn edit_key(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = stroke.key.as_str();
        let sel = &mut self.selection;
        let text = &mut self.model.edit;
        let range = sel.range(text);
        match key {
            "enter" => {
                self.model.commit_edit(true);
                window.focus(&self.focus, cx);
            }
            "up" | "down" => {
                self.model.step(if key == "up" { 1000 } else { -1000 });
                sel.all(&self.model.edit);
            }
            "a" if stroke.modifiers.control => sel.all(text),
            "c" | "x" if stroke.modifiers.control => {
                // An empty copy would clear what is on the clipboard.
                if !range.is_empty() {
                    cx.write_clipboard(
                        ClipboardKind::Standard,
                        ClipboardItem::new_string(text[range].to_owned()),
                    );
                    if key == "x" {
                        sel.replace(text, "");
                    }
                }
            }
            "v" if stroke.modifiers.control => {
                if let Some(s) = cx
                    .read_clipboard(ClipboardKind::Standard)
                    .and_then(|c| c.text())
                {
                    sel.replace(text, s.trim());
                }
            }
            "left" | "right" | "home" | "end" => {
                let cursor = match key {
                    "home" => 0,
                    "end" => text.len(),
                    "left" if !stroke.modifiers.shift && !range.is_empty() => range.start,
                    "right" if !stroke.modifiers.shift && !range.is_empty() => range.end,
                    "left" => sel.cursor.saturating_sub(1),
                    _ => (sel.cursor + 1).min(text.len()),
                };

                sel.move_to(cursor, stroke.modifiers.shift);
            }
            "delete" | "backspace" => sel.delete(text, key == "backspace"),
            _ if !stroke.modifiers.control && !stroke.modifiers.alt => {
                let ch = stroke.key_char.as_deref().unwrap_or(key);
                if ch.len() == 1 {
                    sel.replace(text, ch);
                }
            }
            _ => {}
        }
    }

    pub(super) fn rate_field(
        &self,
        layout: &Layout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let model = &self.model;
        let c = model.theme.colors();
        let scale = layout.scale;
        let left = layout.x;
        let editing = self.edit_focus.is_focused(window);
        let value = &model.edit;
        let space = layout.w - 190. * scale;
        let unit_size = 43. * scale;
        let unit_width = measure(window, "FPS", unit_size, FontWeight::BOLD);
        let available = space - unit_width - 23. * scale;
        let numeric = 168. * scale;
        let size = numeric
            * (available / measure(window, value, numeric, FontWeight::BLACK).max(1.)).min(1.);
        let width = measure(window, value, size, FontWeight::BLACK);
        let mut field = div()
            .id("fps-edit")
            .role(Role::TextInput)
            .aria_label(tr("Frame rate").to_owned())
            .aria_value(value.clone())
            .track_focus(&self.edit_focus)
            .cursor_text()
            .relative()
            .flex()
            .items_center()
            .w(px(space))
            .h_full()
            .flex_none()
            .whitespace_nowrap()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if !this.edit_focus.is_focused(window) || ev.click_count > 1 {
                        window.focus(&this.edit_focus, cx);
                        this.selection.all(&this.model.edit);
                    } else {
                        let x = f32::from(ev.position.x) - left;
                        let line = &this.model.edit;
                        let pos = (0..=line.len())
                            .min_by_key(|&i| {
                                (x - measure(window, &line[..i], size, FontWeight::BLACK)).abs()
                                    as u32
                            })
                            .unwrap_or(0);

                        this.selection.move_to(pos, ev.modifiers.shift);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if this.edit_focus.is_focused(window) {
                    window.focus(&this.focus, cx);
                }
            }));
        if editing {
            let r = self.selection.range(value);
            let offset = |i| measure(window, &value[..i], size, FontWeight::BLACK);
            let x = offset(r.start);
            let highlight = (offset(r.end) - x).max(2.);
            field = field.child(
                at(x, (180. * scale - size) / 2., highlight, size)
                    .bg(rgb(if r.is_empty() { c.text } else { c.sun }))
                    .when(!r.is_empty(), |el| el.opacity(0.36)),
            );
        }

        field
            .child(label(value, size, FontWeight::BLACK, c.text).line_height(px(177. * scale)))
            .child(
                label("FPS", unit_size, FontWeight::BOLD, c.text)
                    .absolute()
                    .left(px(width + 14. * scale))
                    .top(px(82. * scale)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Selection;

    #[test]
    fn replace_backward_selection_and_normalize_decimal_comma() {
        let mut text = "117".to_string();
        let mut selection = Selection {
            anchor: text.len(),
            cursor: 0,
        };
        selection.replace(&mut text, "59,94");
        assert_eq!(text, "59.94");
        assert_eq!(selection.range(&text), 5..5);
        selection.move_to(3, true);
        selection.replace(&mut text, "5");
        assert_eq!(text, "59.5");
        assert_eq!(selection.range(&text), 4..4);
    }

    #[test]
    fn invalid_paste_preserves_text_and_selection() {
        let mut text = "59.94".to_string();
        let mut selection = Selection {
            anchor: 3,
            cursor: 5,
        };
        for input in ["9.1", "1,2", "3 FPS", "五", "123456"] {
            selection.replace(&mut text, input);
            assert_eq!(text, "59.94");
            assert_eq!(selection.range(&text), 3..5);
        }
    }

    #[test]
    fn backspace_and_delete_respect_edges_and_selected_ranges() {
        let mut text = "117".to_string();
        let mut selection = Selection::default();
        selection.delete(&mut text, true);
        assert_eq!(text, "117");
        selection.move_to(text.len(), false);
        selection.delete(&mut text, false);
        assert_eq!(text, "117");
        selection.delete(&mut text, true);
        assert_eq!(text, "11");
        selection.move_to(0, false);
        selection.delete(&mut text, false);
        assert_eq!(text, "1");
        selection.all(&text);
        selection.delete(&mut text, false);
        assert!(text.is_empty());
        assert_eq!(selection.range(&text), 0..0);
    }
}
