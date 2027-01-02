//! GPUI presentation of the file picker and the CSV replacement prompt.
use super::{Action, Picker, cancel, files, submit, windows};
use crate::{
    i18n::tr,
    theme::{Glyph, Kind, button, glyph, hint, label, readable},
    ui::Desktop,
};
use appearance::Theme;
use gpui::{
    ClickEvent, Context, Div, ElementInputHandler, FontWeight, HighlightStyle, Role,
    UnderlineStyle, canvas, div, prelude::*, px, rgb, rgba, uniform_list,
};
use std::ops::Range;

fn row() -> Div {
    div().flex().items_center().gap(px(8.))
}

fn file_list(picker: &Picker, theme: Theme, cx: &mut Context<Desktop>) -> Div {
    let c = theme.colors();
    let area = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(c.edge))
        .bg(rgb(c.input));
    let count = picker.rows.as_ref().map_or(0, Vec::len);
    if count == 0 {
        let message = if picker.rows.is_none() {
            "Loading…"
        } else if picker.error.is_some() {
            "Choose another folder"
        } else {
            "No matching files"
        };
        let message = tr(message);
        let status = label(message, 14., FontWeight::NORMAL, c.secondary).id("file-status");
        return area
            .items_center()
            .justify_center()
            .child(readable(status, message));
    }
    area.child(
        uniform_list(
            "file-rows",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let Some(picker) = &this.model.picker else {
                    return Vec::new();
                };
                let Some(rows) = &picker.rows else {
                    return Vec::new();
                };
                range
                    .filter_map(|i| {
                        let entry = rows.get(i)?;
                        let selected = picker.selected == Some(i);
                        let fg = if selected { c.on_selected } else { c.text };
                        let icon = if entry.directory {
                            Glyph::Folder
                        } else if matches!(picker.action, Action::Export(_)) {
                            Glyph::Trace
                        } else {
                            Glyph::Game
                        };
                        Some(
                            row()
                                .id(("file", i))
                                .role(Role::Button)
                                .aria_label(entry.name.clone())
                                .when(selected, |el| el.aria_active_descendant())
                                .h(px(33.))
                                .px(px(12.))
                                .cursor_pointer()
                                .gap(px(11.))
                                .when(selected, |el| el.bg(rgb(c.selected)))
                                .when(!selected, |el| el.hover(move |s| s.bg(rgb(c.hover))))
                                .child(glyph(icon, fg, 16.))
                                .child(
                                    label(&entry.name, 14., FontWeight::MEDIUM, fg)
                                        .flex_1()
                                        .min_w_0()
                                        .truncate(),
                                )
                                .tooltip(hint(entry.path.display().to_string(), theme))
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    if let Some(picker) = &mut this.model.picker {
                                        picker.select(i);
                                        if event.click_count() >= 2 || event.is_keyboard() {
                                            submit(this, cx);
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&picker.scroll)
        .size_full(),
    )
}

fn name_field(picker: &mut Picker, theme: Theme, cx: &mut Context<Desktop>) -> Div {
    let c = theme.colors();
    let input = &picker.input;
    let range = input.selection();
    let mut layouts = Vec::new();
    let composing = HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut piece = |span: Range<usize>, color| {
        // Underline the part an input method is still composing.
        let marked = input.marked.iter().filter_map(|marked| {
            let (start, end) = (marked.start.max(span.start), marked.end.min(span.end));
            (start < end).then(|| (start - span.start..end - span.start, composing))
        });
        let text =
            gpui::StyledText::new(input.text[span.clone()].to_owned()).with_highlights(marked);
        if !span.is_empty() {
            layouts.push((span.start, text.layout().clone()));
        }
        div()
            .text_size(px(14.))
            .line_height(px(19.))
            .text_color(rgb(color))
            .whitespace_nowrap()
            .flex_none()
            .child(text)
    };
    let mut line = div()
        .flex()
        .items_center()
        .min_w(gpui::relative(1.))
        .flex_none()
        .child(piece(0..range.start, c.text));
    if !range.is_empty() {
        line = line.child(piece(range.clone(), c.on_selected).bg(rgb(c.selected)));
    } else {
        line = line.child(div().flex_none().w(px(1.)).h(px(18.)).bg(rgb(c.trace)));
    }
    if input.text.is_empty() {
        let placeholder = label(
            tr("File name or path"),
            14.,
            FontWeight::NORMAL,
            c.secondary,
        );
        line = line.child(placeholder.ml(px(4.)));
    } else {
        line = line.child(piece(range.end..input.text.len(), c.text));
    }
    picker.layouts = layouts;
    let input = &picker.input;
    let view = cx.entity();
    row()
        .flex_none()
        .h(px(36.))
        .px(px(10.))
        .rounded(px(5.))
        .bg(rgb(c.input))
        .border_1()
        .border_color(rgb(c.trace))
        .child(
            div()
                .id("file-input")
                .role(Role::TextInput)
                .aria_label(tr("File name or path"))
                .aria_value(input.text.clone())
                .flex()
                .items_center()
                .when(input.cursor > input.text.len() / 2, |el| el.justify_end())
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .cursor(gpui::CursorStyle::IBeam)
                .relative()
                .child(line)
                .child(
                    // While the picker is open, the overlay keeps the focus.
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            if let Some(focus) = window.focused(cx) {
                                let handler = ElementInputHandler::new(bounds, view);
                                window.handle_input(&focus, handler, cx);
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    if let Some(picker) = &mut this.model.picker {
                        let layouts = &picker.layouts;
                        let input = &mut picker.input;
                        if event.click_count() >= 2 {
                            input.select_all();
                        } else {
                            // Use the shaped glyphs, including fallback fonts and
                            // multibyte names, to place the insertion point.
                            let mut point = event.position();
                            let mut index = input.text.len();
                            if let Some((offset, layout)) = layouts
                                .iter()
                                .find(|(_, layout)| point.x <= layout.bounds().right())
                            {
                                point.y = layout.bounds().center().y;
                                index =
                                    offset + layout.index_for_position(point).unwrap_or_else(|i| i);
                            }
                            if input.text.is_char_boundary(index) {
                                input.move_to(index, event.modifiers().shift);
                            }
                        }
                        picker.edited();
                        cx.notify();
                    }
                })),
        )
        .child(label(
            format!("*.{}", picker.action.extension()),
            13.,
            FontWeight::MEDIUM,
            c.secondary,
        ))
}

fn browser(picker: &mut Picker, theme: Theme, cx: &mut Context<Desktop>) -> Div {
    let c = theme.colors();
    let address = picker
        .folder
        .as_ref()
        .map_or_else(|| tr("This PC").to_owned(), |f| f.display().to_string());
    let toolbar = row()
        .flex_none()
        .child(button(
            cx,
            theme,
            "drives",
            tr("This PC"),
            Kind::Secondary,
            true,
            |this, _, _| {
                if let Some(picker) = &mut this.model.picker {
                    picker.navigate(None);
                }
            },
        ))
        .child(
            button(
                cx,
                theme,
                "desktop",
                tr("Desktop"),
                Kind::Secondary,
                true,
                |this, _, _| {
                    if let Some(picker) = &mut this.model.picker {
                        picker.navigate(files::desktop());
                    }
                },
            )
            .tooltip(hint(format!("{}   Ctrl+D", tr("Desktop")), theme)),
        )
        .child(
            button(
                cx,
                theme,
                "up-dir",
                "",
                Kind::Bare,
                picker.folder.is_some(),
                |this, _, _| {
                    if let Some(picker) = &mut this.model.picker {
                        picker.up();
                    }
                },
            )
            .px(px(5.))
            .aria_label(tr("Parent folder"))
            .child(glyph(Glyph::Up, c.text, 17.))
            .tooltip(hint(format!("{}   Alt+↑", tr("Parent folder")), theme)),
        )
        .child(
            div()
                .id("address")
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .child(label(&address, 14., FontWeight::MEDIUM, c.text).truncate())
                .tooltip(hint(format!("{address}   Ctrl+L"), theme))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(picker) = &mut this.model.picker {
                        picker.address();
                    }
                    cx.notify();
                })),
        );
    let open = picker.selected().is_some_and(|e| e.directory);
    let action = if open {
        tr("Open")
    } else if picker.action.is_executable() {
        tr("Choose EXE")
    } else {
        tr("Save")
    };
    let status = picker.job.as_ref().map(|job| job.status);
    let enabled = status.is_none() && (open || !picker.input.text.trim().is_empty());
    let mut body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .px(px(22.))
        .py(px(16.))
        .gap(px(11.))
        .child(toolbar)
        .child(file_list(picker, theme, cx))
        .child(name_field(picker, theme, cx));
    if let Some(error) = &picker.error {
        body = body.child(
            readable(div().id("file-error"), error)
                .flex_none()
                .child(label(error, 13., FontWeight::MEDIUM, c.warning).truncate())
                .tooltip(hint(error, theme)),
        );
    }
    body.child(
        row()
            .flex_none()
            .child(
                button(
                    cx,
                    theme,
                    "system-picker",
                    tr("Windows…"),
                    Kind::Bare,
                    status.is_none(),
                    |this, _, cx| windows(this, cx),
                )
                .tooltip(hint(
                    format!("{}   Ctrl+O", tr("Use the Windows file dialog")),
                    theme,
                )),
            )
            .child(progress(status, c.secondary))
            .child(button(
                cx,
                theme,
                "cancel-picker",
                tr("Close"),
                Kind::Secondary,
                true,
                |this, _, _| cancel(&mut this.model),
            ))
            .child(button(
                cx,
                theme,
                "accept-file",
                action,
                Kind::Primary,
                enabled,
                |this, _, cx| submit(this, cx),
            )),
    )
}

/// A check that waits for a drive. Takes the free space beside the buttons.
fn progress(status: Option<&str>, color: u32) -> Div {
    label(
        tr(status.unwrap_or_default()),
        13.,
        FontWeight::MEDIUM,
        color,
    )
    .flex_1()
    .min_w_0()
    .truncate()
}

pub fn show(this: &mut Desktop, cx: &mut Context<Desktop>) -> Div {
    let theme = this.model.theme;
    let c = theme.colors();
    let focus = this.overlay_focus.clone();
    let Some(picker) = &mut this.model.picker else {
        return div();
    };
    picker.load(cx);
    let title = picker.action.title();
    let header = row()
        .flex_none()
        .h(px(56.))
        .rounded_t(px(8.))
        .pl(px(22.))
        .pr(px(14.))
        .border_b_1()
        .border_color(rgb(c.edge))
        .bg(rgb(c.bar))
        .child(glyph(Glyph::Folder, c.text, 22.))
        .child(
            label(title, 22., FontWeight::BOLD, c.text)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(
            button(
                cx,
                theme,
                "dismiss-file",
                "",
                Kind::Bare,
                true,
                |this, _, _| cancel(&mut this.model),
            )
            .w(px(36.))
            .px(px(0.))
            .aria_label(tr("Close"))
            .child(glyph(Glyph::Close, c.text, 18.)),
        );
    let mut panel = div()
        .id("file-picker")
        .role(Role::Dialog)
        .aria_label(title.to_owned())
        .track_focus(&focus)
        .occlude()
        .flex()
        .flex_col()
        .w(px(622.))
        .overflow_hidden()
        .rounded(px(9.))
        .shadow_lg()
        .bg(rgb(c.surface))
        .border_1()
        .border_color(rgb(c.outline))
        .child(header);
    if let Some(path) = &picker.replace {
        let path = path.display().to_string();
        let status = picker.job.as_ref().map(|job| job.status);
        // Enter chooses the highlighted answer.
        let (keep, replace) = if picker.confirm {
            (Kind::Secondary, Kind::Primary)
        } else {
            (Kind::Primary, Kind::Secondary)
        };
        let question = tr("Replace the existing CSV?");
        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .p(px(22.))
                .child(readable(
                    label(question, 17., FontWeight::SEMIBOLD, c.text).id("replace-question"),
                    question,
                ))
                .child(
                    readable(div().id("replace-path"), &path)
                        .child(label(&path, 14., FontWeight::NORMAL, c.secondary).truncate())
                        .tooltip(hint(path, theme)),
                )
                .child(
                    row()
                        .child(progress(status, c.secondary))
                        .child(button(
                            cx,
                            theme,
                            "keep-file",
                            tr("Back"),
                            keep,
                            true,
                            |this, _, _| cancel(&mut this.model),
                        ))
                        .child(button(
                            cx,
                            theme,
                            "replace-file",
                            tr("Replace"),
                            replace,
                            status.is_none(),
                            |this, _, cx| submit(this, cx),
                        )),
                ),
        );
    } else {
        panel = panel.h(px(548.)).child(browser(picker, theme, cx));
    }
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000070))
        .occlude()
        .child(panel)
}
