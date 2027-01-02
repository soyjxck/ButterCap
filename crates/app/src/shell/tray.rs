//! Notification-area menu. Windows owns input, keyboard navigation and dismissal.
//! Only our own menu requests themed measure and draw callbacks.
use super::{Command, TRAY_MESSAGE, Window};
use crate::i18n::{language, native as tr};
use appearance::{Colors, Theme};
use std::{
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW, MSAA_MENU_SIG, MSAAMENUINFO},
        Controls::{
            DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_CHECKED, ODS_FOCUS, ODS_SELECTED, ODT_MENU,
        },
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI, SystemParametersInfoForDpi},
        Shell::*,
        WindowsAndMessaging::*,
    },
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
    // Windows also announces a new taskbar when the display scaling changes.
    // The old icon is still there then, and adding it twice fails.
    remove(hwnd);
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

pub(super) fn event(window: &Window, wp: WPARAM, message: u32) -> Option<Command> {
    const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
    let open = window.popup.borrow().strong_count() > 0;
    match message {
        NIN_SELECT | NIN_KEYSELECT => Some(Command::Show),
        WM_CONTEXTMENU if !open => menu(window, anchor(wp)),
        _ => None,
    }
}

const ROWS: [(Option<Command>, &str); 8] = [
    (Some(Command::Show), "Show ButterCap"),
    (None, ""),
    (Some(Command::ToggleLimit), "Toggle limit"),
    (Some(Command::Increase), "Increase FPS"),
    (Some(Command::Decrease), "Decrease FPS"),
    (Some(Command::TogglePin), "Always on top"),
    (None, ""),
    (Some(Command::Quit), "Quit ButterCap"),
];

// The shell sends the pointer position, or the icon's corner when the menu was
// opened from the keyboard. Displays left of or above the primary are negative.
fn anchor(wp: WPARAM) -> POINT {
    POINT {
        x: i32::from(wp as u16 as i16),
        y: i32::from((wp >> 16) as u16 as i16),
    }
}

fn menu(window: &Window, at: POINT) -> Option<Command> {
    let hwnd = window.hwnd;
    let options = window.options.get();
    let popup = Style::new(at, options.theme)
        .and_then(|style| Popup::new(options.topmost, Some(style)))
        .or_else(|| Popup::new(options.topmost, None))?;
    *window.popup.borrow_mut() = Rc::downgrade(&popup);
    // SAFETY: The popup owns its menu, strings, accessibility records and
    // GDI objects until TrackPopupMenu returns. Do not borrow across it.
    unsafe {
        SetForegroundWindow(hwnd);
        let index = TrackPopupMenu(
            popup.handle,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            at.x,
            at.y,
            0,
            hwnd,
            null(),
        );
        // Required by Windows to dismiss a notification-area popup.
        PostMessageW(hwnd, WM_NULL, 0, 0);
        if index == 0 {
            Shell_NotifyIconW(NIM_SETFOCUS, &icon(hwnd));
            return None;
        }
        ROWS.get(index as usize - 1)?.0
    }
}

pub(super) struct Popup {
    handle: HMENU,
    style: Option<Style>,
    labels: [Vec<u16>; ROWS.len()],
    names: [MSAAMENUINFO; ROWS.len()],
}

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: Destroy the HMENU before releasing any of its item data.
        unsafe {
            DestroyMenu(self.handle);
        }
    }
}

impl Popup {
    fn new(pinned: bool, style: Option<Style>) -> Option<Rc<Self>> {
        // SAFETY: We own this menu until Drop.
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            return None;
        }
        let labels = ROWS.map(|(_, key)| tr(key).encode_utf16().chain([0]).collect::<Vec<_>>());
        let names = std::array::from_fn(|i| MSAAMENUINFO {
            dwMSAASignature: MSAA_MENU_SIG as u32,
            cchWText: (labels[i].len() - 1) as u32,
            pszWText: labels[i].as_ptr().cast_mut(),
        });
        let menu = Rc::new(Self {
            handle,
            style,
            labels,
            names,
        });
        // SAFETY: The Rc keeps MSAA name records at stable addresses. Windows
        // reads the strings but does not free them or the background brush.
        unsafe {
            if let Some(style) = &menu.style {
                let info = MENUINFO {
                    cbSize: size_of::<MENUINFO>() as u32,
                    fMask: MIM_STYLE | MIM_BACKGROUND,
                    dwStyle: MNS_NOCHECK,
                    hbrBack: style.background,
                    ..Default::default()
                };
                if SetMenuInfo(handle, &info) == 0 {
                    return None;
                }
            }
            for (i, (command, _)) in ROWS.into_iter().enumerate() {
                let mut row = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE,
                    fType: if command.is_none() {
                        MFT_SEPARATOR
                    } else {
                        MFT_STRING
                    },
                    wID: i as u32 + 1,
                    ..Default::default()
                };
                if pinned && command == Some(Command::TogglePin) {
                    row.fState = MFS_CHECKED;
                }
                if menu.style.is_some() {
                    row.fType |= MFT_OWNERDRAW;
                    row.fMask |= MIIM_DATA;
                    row.dwItemData = (&raw const menu.names[i]) as usize;
                }
                if command.is_some() {
                    row.fMask |= MIIM_STRING;
                    row.dwTypeData = menu.names[i].pszWText;
                }
                if InsertMenuItemW(handle, i as u32, 1, &row) == 0 {
                    return None;
                }
            }
        }
        Some(menu)
    }

    // Only match records that belong to this popup. No application pointer
    // received in a message is dereferenced to find a label.
    fn label(&self, data: usize) -> Option<&[u16]> {
        let i = self
            .names
            .iter()
            .position(|name| std::ptr::from_ref(name) as usize == data)?;
        Some(&self.labels[i])
    }

    pub(super) unsafe fn handle(&self, message: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let style = self.style.as_ref()?;
        match message {
            WM_MEASUREITEM if wp == 0 && lp != 0 => {
                // SAFETY: Win32 supplies writable storage for this synchronous message.
                let row = unsafe { &mut *(lp as *mut MEASUREITEMSTRUCT) };
                if row.CtlType != ODT_MENU {
                    return None;
                }
                let label = self.label(row.itemData)?;
                style.measure(row, label);
            }
            WM_DRAWITEM if wp == 0 && lp != 0 => {
                // SAFETY: Win32 supplies the row and its HDC for this call.
                let row = unsafe { &*(lp as *const DRAWITEMSTRUCT) };
                if row.CtlType != ODT_MENU || row.hwndItem != self.handle {
                    return None;
                }
                style.draw(row, self.label(row.itemData)?);
            }
            WM_MENUCHAR if lp as HMENU == self.handle => {
                // Retain first-letter navigation with localized owner-drawn labels.
                let ch = char::from_u32(wp as u16 as u32)?.to_lowercase().next()?;
                let mut matches = ROWS.iter().enumerate().filter_map(|(i, (_, name))| {
                    (tr(name).chars().next()?.to_lowercase().next()? == ch).then_some(i)
                });
                let first = matches.next()?;
                let (i, action) = if matches.clone().next().is_some() {
                    // SAFETY: Query only masked state from this live popup.
                    let selected = (0..ROWS.len()).find(|i| unsafe {
                        GetMenuState(self.handle, *i as u32, MF_BYPOSITION) & MF_HILITE != 0
                    });
                    let next = selected.and_then(|current| matches.find(|&i| i > current));
                    (next.unwrap_or(first), MNC_SELECT)
                } else {
                    (first, MNC_EXECUTE)
                };
                return Some(((action << 16) | i as u32) as LRESULT);
            }
            _ => return None,
        }
        Some(1)
    }
}

// Win32 COLORREF uses 0x00BBGGRR.
fn color(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

struct Style {
    dpi: u32,
    colors: Colors,
    font: HFONT,
    background: HBRUSH,
}

impl Drop for Style {
    fn drop(&mut self) {
        // SAFETY: Both handles are ours. No HDC retains the selected font.
        unsafe {
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            if !self.background.is_null() {
                DeleteObject(self.background);
            }
        }
    }
}

impl Style {
    fn new(at: POINT, theme: Theme) -> Option<Self> {
        let mut contrast = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: Each Win32 query receives a matching initialized structure.
        // Use the stock menu in high contrast, or if GDI setup fails.
        unsafe {
            if SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                (&raw mut contrast).cast(),
                0,
            ) == 0
                || contrast.dwFlags & HCF_HIGHCONTRASTON != 0
            {
                return None;
            }
            let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
            let (mut dpi, mut y) = (0, 0);
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y) < 0
                || dpi == 0
                || SystemParametersInfoForDpi(
                    SPI_GETNONCLIENTMETRICS,
                    metrics.cbSize,
                    (&raw mut metrics).cast(),
                    0,
                    dpi,
                ) == 0
            {
                return None;
            }
            let colors = theme.colors();
            let style = Self {
                dpi,
                colors,
                font: CreateFontIndirectW(&metrics.lfMenuFont),
                background: CreateSolidBrush(color(colors.surface)),
            };
            (!style.font.is_null() && !style.background.is_null()).then_some(style)
        }
    }

    fn px(&self, amount: i32) -> i32 {
        (amount * self.dpi as i32 + 48 * amount.signum()) / 96
    }

    fn measure(&self, row: &mut MEASUREITEMSTRUCT, label: &[u16]) {
        if label.len() == 1 {
            row.itemHeight = self.px(9) as u32;
            return;
        }
        // SAFETY: Use the same font and shaping as draw(). Release the DC
        // immediately and keep only dimensions across messages.
        let mut bounds = RECT::default();
        unsafe {
            let dc = GetDC(null_mut());
            if !dc.is_null() {
                let old = SelectObject(dc, self.font);
                DrawTextW(
                    dc,
                    label.as_ptr(),
                    -1,
                    &mut bounds,
                    DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT,
                );
                SelectObject(dc, old);
                ReleaseDC(null_mut(), dc);
            }
        }
        row.itemWidth = (bounds.right + self.px(50)).max(self.px(184)) as u32;
        row.itemHeight = (bounds.bottom + self.px(12)).max(self.px(32)) as u32;
    }

    fn draw(&self, row: &DRAWITEMSTRUCT, label: &[u16]) {
        let dc = row.hDC;
        let c = self.colors;
        let mut bounds = row.rcItem;
        let center = (bounds.top + bounds.bottom) / 2;
        let selected = row.itemState & (ODS_SELECTED | ODS_FOCUS) != 0;
        let (back, ink) = if selected {
            (c.selected, c.on_selected)
        } else {
            (c.surface, c.text)
        };
        // SAFETY: The borrowed draw DC is restored before returning. The
        // stock DC brush is owned by GDI. All strings are UTF-16 with NUL.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            let brush = GetStockObject(DC_BRUSH);
            SetDCBrushColor(dc, color(back));
            FillRect(dc, &bounds, brush);
            if label.len() == 1 {
                bounds.top = center;
                bounds.bottom = center + self.px(1);
                bounds.left += self.px(10);
                bounds.right -= self.px(10);
                SetDCBrushColor(dc, color(c.edge));
                FillRect(dc, &bounds, brush);
            } else {
                SelectObject(dc, self.font);
                SetTextColor(dc, color(ink));
                SetBkMode(dc, TRANSPARENT as i32);
                let rtl = language() == "ar";
                let mut flags = DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
                let check = if rtl {
                    flags |= DT_RTLREADING | DT_RIGHT;
                    bounds.right - self.px(16)
                } else {
                    bounds.left + self.px(16)
                };
                if row.itemState & ODS_CHECKED != 0 {
                    let point = |x, y| POINT {
                        x: check + self.px(x),
                        y: center + self.px(y),
                    };
                    let points = [point(-5, 0), point(-1, 4), point(6, -4)];
                    let pen = CreatePen(PS_SOLID, self.px(2), color(ink));
                    if !pen.is_null() {
                        let old = SelectObject(dc, pen);
                        Polyline(dc, points.as_ptr(), points.len() as i32);
                        SelectObject(dc, old);
                        DeleteObject(pen);
                    }
                }
                bounds.left += self.px(if rtl { 12 } else { 32 });
                bounds.right -= self.px(if rtl { 32 } else { 12 });
                DrawTextW(dc, label.as_ptr(), -1, &mut bounds, flags);
            }
            RestoreDC(dc, saved);
        }
    }
}

#[test]
fn menu_opens_at_the_position_from_the_shell_on_every_display() {
    for (x, y) in [(1900, 1060), (-1280, -20), (0, 0)] {
        let wp = usize::from(x as i16 as u16) | usize::from(y as i16 as u16) << 16;
        let at = anchor(wp);
        assert_eq!((at.x, at.y), (x, y));
    }
}

#[test]
#[ignore = "Adds the real tray icon for a moment"]
fn adding_the_icon_again_keeps_it_working() {
    // SAFETY: A message-only window on this thread owns the icon. Both are
    // removed before the test ends.
    unsafe {
        if FindWindowW(windows_sys::w!("Shell_TrayWnd"), null()).is_null() {
            return; // No taskbar on this machine, such as a build server.
        }
        let hwnd = CreateWindowExW(
            0,
            windows_sys::w!("STATIC"),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!hwnd.is_null());
        // Explorer announces the taskbar again without having lost the icon.
        let added = [add(hwnd), add(hwnd), add(hwnd)];
        remove(hwnd);
        DestroyWindow(hwnd);
        assert_eq!(added, [true; 3]);
    }
}

#[test]
fn tray_rows_paint_theme_backgrounds_and_legible_text_offscreen() {
    let label: Vec<u16> = "Show ButterCap".encode_utf16().chain([0]).collect();
    for theme in Theme::ALL {
        let c = theme.colors();
        // SAFETY: No menu or window is created. Measurement uses DT_CALCRECT,
        // and every painted pixel goes to the private 32-bit memory bitmap.
        unsafe {
            let style = Style {
                dpi: 96,
                colors: c,
                font: CreateFontIndirectW(&LOGFONTW {
                    lfHeight: -16,
                    lfQuality: NONANTIALIASED_QUALITY,
                    ..Default::default()
                }),
                background: null_mut(),
            };
            assert!(!style.font.is_null());
            let mut size = MEASUREITEMSTRUCT::default();
            style.measure(&mut size, &label);
            let (w, h) = (size.itemWidth as i32, size.itemHeight as i32);
            assert!(w >= 184 && h >= 32);
            let dc = CreateCompatibleDC(null_mut());
            let bitmap = CreateBitmap(w, h, 1, 32, null());
            assert!(!dc.is_null() && !bitmap.is_null());
            let old = SelectObject(dc, bitmap);
            assert!(!old.is_null());
            let mut row = DRAWITEMSTRUCT {
                hDC: dc,
                rcItem: RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
                ..Default::default()
            };
            for (state, background, ink) in [
                (0, c.surface, c.text),
                (ODS_SELECTED, c.selected, c.on_selected),
            ] {
                row.itemState = state;
                style.draw(&row, &label);
                assert_eq!(GetPixel(dc, 1, 1), color(background), "{theme:?}");
                let columns = (12..w - 12)
                    .filter(|&x| (0..h).any(|y| GetPixel(dc, x, y) == color(ink)))
                    .count();
                assert!(columns > 40, "{theme:?} has too few visible label pixels");
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
        }
    }
}
