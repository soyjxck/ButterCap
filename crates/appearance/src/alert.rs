//! GPU-independent error reporting for startup, Orbit and the updater.
use crate::{Colors, Theme};
use std::{
    path::Path,
    ptr::{null, null_mut},
    thread,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{
                DRAWITEMSTRUCT, EM_SETSEL, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, ODT_BUTTON,
            },
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::*,
        },
    },
    w,
};

const DETAILS: i32 = 101;
const COPY: i32 = 102;

pub fn alert(title: &str, message: &str) {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let title = wide(title);
    let message = wide(&message.replace("\r\n", "\n").replace('\n', "\r\n"));

    // Orbit's old window may already have posted WM_QUIT. Give the dialog its
    // own message queue, without re-entering the caller's UI during teardown.
    let shown = thread::scope(|scope| {
        thread::Builder::new()
            .spawn_scoped(scope, || show(&title, &message))
            .is_ok_and(|thread| thread.join().unwrap_or(false))
    });
    if !shown {
        // SAFETY: Both buffers are NUL-terminated and live for the call.
        unsafe {
            MessageBoxW(
                null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
}

// The Win32 template contains variable-length WORD fields followed by
// DWORD-aligned items. The native dialog manager scales dialog units with
// the font, manages Tab/Enter/Esc, and exposes standard controls to UIA.
#[repr(C, align(4))]
struct Template {
    dialog: DLGTEMPLATE,
    menu_class_title: [u16; 3],
    points: u16,
    face: [u16; 9],
    items: [Item; 3],
}

#[repr(C, align(4))]
struct Item {
    control: DLGITEMTEMPLATE,
    class: [u16; 2],
    title: u16,
    extra: u16,
}

// The dialog manager derives these offsets from the variable-length fields.
const _: () = {
    assert!(std::mem::offset_of!(Template, items) == 44);
    assert!(size_of::<Item>() == 28);
};

impl Item {
    fn new(id: i32, class: u16, style: u32, [x, y, cx, cy]: [i16; 4]) -> Self {
        Self {
            control: DLGITEMTEMPLATE {
                style: WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
                dwExtendedStyle: 0,
                x,
                y,
                cx,
                cy,
                id: id as u16,
            },
            class: [0xffff, class],
            title: 0,
            extra: 0,
        }
    }
}

struct Alert<'a> {
    title: &'a [u16],
    message: &'a [u16],
    theme: Theme,
    surface: HBRUSH,
}

fn show(title: &[u16], message: &[u16]) -> bool {
    let theme = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::parent)
        .map(Theme::load)
        .unwrap_or_default();
    // Short errors stay compact. The read-only edit scrolls longer diagnostics.
    let lines: usize = message
        .split(|&ch| ch == 10)
        .map(|line| line.len().div_ceil(55).max(1))
        .sum();
    let height = 10 * lines.clamp(3, 8) as i16;
    let template = Template {
        dialog: DLGTEMPLATE {
            style: WS_POPUP
                | WS_CAPTION
                | WS_SYSMENU
                | (DS_MODALFRAME | DS_CENTER | DS_SETFONT | DS_SETFOREGROUND) as u32,
            cdit: 3,
            cx: 264,
            cy: height + 51,
            ..Default::default()
        },
        menu_class_title: [0; 3],
        points: 10,
        face: (*b"Segoe UI\0").map(u16::from),
        items: [
            Item::new(IDOK, 0x80, BS_OWNERDRAW as u32, [196, height + 22, 56, 18]),
            Item::new(COPY, 0x80, BS_OWNERDRAW as u32, [135, height + 22, 56, 18]),
            Item::new(
                DETAILS,
                0x81,
                (if lines > 8 { WS_VSCROLL } else { 0 })
                    | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
                [12, 12, 240, height],
            ),
        ],
    };
    // SAFETY: The template and immutable state remain live until the modal
    // call returns and all its controls have been destroyed.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let surface = CreateSolidBrush(bgr(theme.colors().surface));
        if surface.is_null() {
            return false;
        }
        let alert = Alert {
            title,
            message,
            theme,
            surface,
        };
        let result = DialogBoxIndirectParamW(
            GetModuleHandleW(null()),
            (&raw const template).cast(),
            null_mut(),
            Some(dispatch),
            (&raw const alert) as LPARAM,
        );
        DeleteObject(surface);
        result == IDOK as isize
    }
}

fn bgr(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

unsafe extern "system" fn dispatch(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    // SAFETY: WM_INITDIALOG supplies our stack-owned Alert from show(). It
    // contains no mutable references, including across synchronous messages.
    unsafe {
        if msg == WM_INITDIALOG {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp as _);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Alert<'_>;
        let Some(alert) = ptr.as_ref() else { return 0 };
        let c = alert.theme.colors();
        match msg {
            WM_INITDIALOG => {
                if SetWindowTextW(hwnd, alert.title.as_ptr()) == 0
                    || SetDlgItemTextW(hwnd, DETAILS, alert.message.as_ptr()) == 0
                    || SetDlgItemTextW(hwnd, IDOK, w!("Close")) == 0
                    || SetDlgItemTextW(hwnd, COPY, w!("Copy")) == 0
                {
                    EndDialog(hwnd, -1);
                    return 1;
                }
                // Older Windows versions ignore unsupported DWM attributes.
                for (key, value) in [
                    (
                        DWMWA_USE_IMMERSIVE_DARK_MODE,
                        u32::from(alert.theme == Theme::Dark),
                    ),
                    (DWMWA_CAPTION_COLOR, bgr(c.bar)),
                    (DWMWA_TEXT_COLOR, bgr(c.text)),
                    (DWMWA_BORDER_COLOR, bgr(c.edge)),
                ] {
                    DwmSetWindowAttribute(
                        hwnd,
                        key as u32,
                        (&raw const value).cast(),
                        size_of::<u32>() as u32,
                    );
                }
            }
            WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
                SetTextColor(wp as HDC, bgr(c.text));
                SetBkColor(wp as HDC, bgr(c.surface));
                return alert.surface as isize;
            }
            WM_DRAWITEM if lp != 0 => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                if item.CtlType != ODT_BUTTON {
                    return 0;
                }
                draw_button(item, c, alert.surface);
            }
            WM_COMMAND if wp == COPY as usize => {
                SendDlgItemMessageW(hwnd, DETAILS, EM_SETSEL, 0, -1);
                SendDlgItemMessageW(hwnd, DETAILS, WM_COPY, 0, 0);
                SendDlgItemMessageW(hwnd, DETAILS, EM_SETSEL, 0, 0);
            }
            WM_CLOSE | WM_COMMAND
                if msg == WM_CLOSE || wp == IDOK as usize || wp == IDCANCEL as usize =>
            {
                EndDialog(hwnd, IDOK as isize);
            }
            _ => return 0,
        }
        1
    }
}

unsafe fn draw_button(item: &DRAWITEMSTRUCT, c: Colors, surface: HBRUSH) {
    let dc = item.hDC;
    let mut r = item.rcItem;
    let (text, bg, fg) = if item.CtlID == IDOK as u32 {
        (w!("Close"), c.accent, c.on_accent)
    } else {
        (w!("Copy"), c.well, c.text)
    };
    let (bg, fg) = if item.itemState & ODS_SELECTED != 0 {
        (fg, bg)
    } else {
        (bg, fg)
    };
    // SAFETY: The dialog manager owns the drawing context and font. Borrow
    // stock objects only, then restore the context before returning it.
    unsafe {
        let saved = SaveDC(dc);
        FillRect(dc, &r, surface);
        SelectObject(dc, GetStockObject(NULL_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetDCBrushColor(dc, bgr(bg));
        let radius = (r.bottom - r.top) / 4;
        RoundRect(dc, r.left, r.top, r.right, r.bottom, radius, radius);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, bgr(fg));
        DrawTextW(dc, text, -1, &mut r, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
        if item.itemState & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS {
            InflateRect(&mut r, -3, -3);
            DrawFocusRect(dc, &r);
        }
        RestoreDC(dc, saved);
    }
}
