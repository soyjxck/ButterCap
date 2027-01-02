//! Keyboard position in the scrolling list of a panel or menu.
use gpui::{App, FocusHandle, ScrollHandle, Window};

/// The buttons of a row keep their focus while it is listed, even if the order
/// or a caption changes. Only one list is open at a time.
#[derive(Default)]
pub(crate) struct List {
    scroll: ScrollHandle,
    rows: Vec<(String, [FocusHandle; 2])>,
}

impl List {
    /// Name the rows in their current order. Each row has to be a direct child
    /// of the scrolling element, and has room for two buttons.
    pub(crate) fn track(&mut self, keys: impl IntoIterator<Item = String>, cx: &App) {
        let mut known = std::mem::take(&mut self.rows);
        for key in keys {
            let index = known.iter().position(|(old, _)| *old == key);
            self.rows.push(match index {
                Some(index) => known.swap_remove(index),
                None => (key, [(); 2].map(|()| cx.focus_handle().tab_stop(true))),
            });
        }
    }

    pub(crate) fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    pub(crate) fn rows(&self) -> impl Iterator<Item = &[FocusHandle; 2]> {
        self.rows.iter().map(|(_, buttons)| buttons)
    }

    /// GPUI doesn't scroll to the control that Tab moves to.
    pub(super) fn reveal(&self, window: &Window) {
        let focused = |button: &FocusHandle| button.is_focused(window);
        if let Some(index) = self.rows().position(|row| row.iter().any(focused)) {
            self.scroll.scroll_to_item(index);
        }
    }
}
