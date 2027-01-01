//! Notification area icon and its native, keyboard-accessible context menu.
use super::{Command, TRAY_MESSAGE};
use crate::i18n::native as tr;
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::*, WindowsAndMessaging::*},
};

fn icon(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

pub(super) fn add(hwnd: HWND) -> bool {
    let mut data = icon(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = TRAY_MESSAGE;
    let mut tip = [0; 128];
    for (slot, unit) in tip.iter_mut().zip("ButterCap".encode_utf16()) {
        *slot = unit;
    }
    data.szTip = tip;
    // SAFETY: 101 is the app's shared icon resource. Windows owns the HICON.
    unsafe {
        data.hIcon = LoadIconW(GetModuleHandleW(null()), 101usize as _);
        if data.hIcon.is_null() || Shell_NotifyIconW(NIM_ADD, &data) == 0 {
            return false;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if Shell_NotifyIconW(NIM_SETVERSION, &data) == 0 {
            remove(hwnd);
            return false;
        }
    }
    true
}

pub(super) fn remove(hwnd: HWND) {
    // SAFETY: hwnd and ID match the pair registered in add().
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &icon(hwnd));
    }
}

pub(super) fn event(hwnd: HWND, message: u32, pinned: bool) -> Option<Command> {
    const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
    match message {
        NIN_SELECT | NIN_KEYSELECT => Some(Command::Show),
        WM_CONTEXTMENU => menu(hwnd, pinned),
        _ => None,
    }
}

fn menu(hwnd: HWND, pinned: bool) -> Option<Command> {
    use Command::*;
    let items = [
        (Show, tr("Show ButterCap")),
        (ToggleLimit, tr("Toggle limit")),
        (Increase, tr("Increase FPS")),
        (Decrease, tr("Decrease FPS")),
        (TogglePin, tr("Always on top")),
        (Quit, tr("Quit ButterCap")),
    ];
    let mut at = POINT::default();
    // SAFETY: The menu is owned here, text is copied by AppendMenuW, and
    // TrackPopupMenu returns the selected ID synchronously. The odd-looking
    // WM_NULL is required by Windows to dismiss a notification-area popup.
    unsafe {
        if GetCursorPos(&mut at) == 0 {
            return None;
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for (i, (command, name)) in items.iter().enumerate() {
            if matches!(command, ToggleLimit | Quit) {
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
            }
            let label: Vec<_> = name.encode_utf16().chain([0]).collect();
            let flags = if pinned && *command == TogglePin {
                MF_CHECKED
            } else {
                MF_STRING
            };
            AppendMenuW(menu, flags, i + 1, label.as_ptr());
        }
        SetForegroundWindow(hwnd);
        let index = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            at.x,
            at.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        if index == 0 {
            Shell_NotifyIconW(NIM_SETFOCUS, &icon(hwnd));
            return None;
        }
        items.get(index as usize - 1).map(|(command, _)| *command)
    }
}
