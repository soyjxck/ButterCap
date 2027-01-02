//! The controller's Win32 message adapter. The subclass and GPUI share the UI
//! thread. Callbacks enqueue model changes instead of borrowing the app in a
//! potentially reentrant call such as ShowWindow or TrackPopupMenu.
mod gamepad;
mod startup;
mod tray;

pub use startup::{set_startup, startup_enabled};

use appearance::Theme;
use std::{
    cell::{Cell, RefCell},
    env,
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::Path,
    ptr::null_mut,
    rc::{Rc, Weak},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM},
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
        UI::{
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

#[derive(Default, Clone, Copy)]
pub struct Options {
    pub theme: Theme,
    pub hotkeys: bool,
    pub tray: bool,
    pub topmost: bool,
    pub gamepad: bool,
    pub pad_target: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    ToggleLimit,
    Step(i32),
    TogglePin,
    NextTarget(i32),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    ToggleWindow,
    Show,
    Quit,
    ToggleLimit,
    Increase,
    Decrease,
    TogglePin,
    Previous,
    Next,
}

const TRAY_MESSAGE: u32 = WM_APP + 0x152;
const START_MINIMIZED: u32 = WM_APP + 0x153;
const HIDE_MINIMIZED: u32 = WM_APP + 0x154;
const PAD_TIMER: usize = 0xbc01;
const TRAY_TIMER: usize = 0xbc02;
const DESKTOP: PCWSTR = w!("ButterCap.Desktop.v1");
const HOTKEY_BASE: usize = 0x4200;
const KEYS: [(u16, Command, &str); 4] = [
    (VK_L, Command::ToggleLimit, "L"),
    (VK_UP, Command::Increase, "Up"),
    (VK_DOWN, Command::Decrease, "Down"),
    (VK_B, Command::ToggleWindow, "B"),
];

#[derive(Default)]
pub struct Shell {
    window: Option<Rc<Window>>,
}

struct Window {
    hwnd: HWND,
    taskbar_created: u32,
    listening: Cell<bool>,
    tray_added: Cell<bool>,
    popup: RefCell<Weak<tray::Popup>>,
    keys: Cell<[bool; KEYS.len()]>,
    options: Cell<Options>,
    pad: RefCell<gamepad::Gamepad>,
    pending: RefCell<Vec<Action>>,
}

// A single controller window per UI thread. Upgrade a weak reference for
// each callback, so no Rust pointers outlive their owners in Win32 userdata.
thread_local! {
    static DESKTOP_WINDOW: RefCell<Weak<Window>> = const { RefCell::new(Weak::new()) };
}

impl Shell {
    pub fn update(&mut self, owner: HWND, options: Options) -> Vec<Action> {
        if owner.is_null() || cfg!(test) {
            return vec![];
        }
        if self.window.is_none() {
            if cfg!(feature = "verification")
                && env::args_os().nth(1).as_deref() == Some("--verify".as_ref())
            {
                return vec![];
            }
            self.window = Some(Window::attach(owner));
        }
        let window = self.window.as_ref().unwrap();
        let previous = window.options.replace(options);
        if previous.topmost != options.topmost {
            let level = if options.topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            // SAFETY: Change only the controller's z-order. Applying a saved
            // preference must not activate a window launched to the tray.
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            if unsafe { SetWindowPos(window.hwnd, level, 0, 0, 0, 0, flags) } == 0 {
                window.queue(Action::Error("Couldn't change Always on top.".into()));
            }
        }
        if window.listening.get() {
            window.configure(previous, options);
        }
        window.pending.take()
    }
}

impl Window {
    fn attach(hwnd: HWND) -> Rc<Self> {
        // SAFETY: This is the owner thread of the root window.
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let window = Rc::new(Self {
            hwnd,
            taskbar_created,
            listening: Cell::new(false),
            tray_added: Cell::new(false),
            popup: RefCell::default(),
            keys: Cell::default(),
            options: Cell::default(),
            pad: RefCell::default(),
            pending: RefCell::default(),
        });
        DESKTOP_WINDOW.with(|slot| slot.replace(Rc::downgrade(&window)));
        // SAFETY: All messages use the UI thread. The marker is removed on
        // detach and callbacks hold no application pointer.
        unsafe {
            if SetWindowSubclass(hwnd, Some(dispatch), 1, 0) == 0 {
                window.queue(Action::Error(
                    "Windows desktop controls are unavailable.".into(),
                ));
                return window;
            }
            window.listening.set(true);
            SetPropW(hwnd, DESKTOP, hwnd);
            if env::args_os().nth(1).as_deref() == Some("--tray".as_ref()) {
                // Defer minimizing until the shell has installed its tray icon.
                PostMessageW(hwnd, START_MINIMIZED, 0, 0);
            }
        }
        window
    }

    fn configure(&self, previous: Options, next: Options) {
        if previous.hotkeys != next.hotkeys {
            self.register_keys(next.hotkeys);
        }
        if previous.tray != next.tray {
            if next.tray {
                self.add_icon();
            } else if self.tray_added.replace(false) {
                tray::remove(self.hwnd);
                // SAFETY: Never leave a hidden window without its icon.
                if unsafe { IsWindowVisible(self.hwnd) } == 0 {
                    self.show();
                }
            }
        }
        if previous.pad_target != next.pad_target {
            self.pad.borrow_mut().suspend();
        }
        if previous.gamepad != next.gamepad {
            // SAFETY: The timer belongs to this window, with no callback pointer.
            unsafe {
                if next.gamepad {
                    if SetTimer(self.hwnd, PAD_TIMER, 40, None) == 0 {
                        self.queue(Action::Error("Gamepad controls are unavailable.".into()));
                    }
                } else {
                    KillTimer(self.hwnd, PAD_TIMER);
                    self.pad.take();
                }
            }
        }
    }

    fn register_keys(&self, enabled: bool) {
        let mut keys = self.keys.get();
        let mut unavailable = vec![];
        for (index, (key, _, label)) in KEYS.iter().enumerate() {
            let id = (HOTKEY_BASE + index) as i32;
            // SAFETY: Each ID is local to this window. Only unregister keys
            // we acquired, so another app's hotkey is left untouched.
            unsafe {
                if enabled {
                    keys[index] = RegisterHotKey(
                        self.hwnd,
                        id,
                        MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                        u32::from(*key),
                    ) != 0;
                    if !keys[index] {
                        unavailable.push(*label);
                    }
                } else if keys[index] {
                    UnregisterHotKey(self.hwnd, id);
                    keys[index] = false;
                }
            }
        }
        self.keys.set(keys);
        if !unavailable.is_empty() {
            self.queue(Action::Error(format!(
                "Unavailable shortcuts: Alt+Shift+{}",
                unavailable.join(", Alt+Shift+")
            )));
        }
    }

    fn add_icon(&self) {
        self.tray_added.set(tray::add(self.hwnd));
        if !self.tray_added.get() {
            // SAFETY: If Explorer restarted while hidden, restore the window.
            if unsafe { IsWindowVisible(self.hwnd) } == 0 {
                self.show();
            }
            self.queue(Action::Error(
                "Tray icon unavailable. Minimize uses the taskbar.".into(),
            ));
        }
    }

    fn queue(&self, action: Action) {
        let mut pending = self.pending.borrow_mut();
        if pending.len() < 64 {
            pending.push(action);
        }
        // SAFETY: Wake the event loop even if the window is in the tray.
        // PostMessage is asynchronous and never carries Rust data.
        if pending.len() == 1 {
            unsafe {
                PostMessageW(self.hwnd, WM_PAINT, 0, 0);
            }
        }
    }

    fn show(&self) {
        // SAFETY: Only operate on this controller's own window.
        unsafe {
            ShowWindow(
                self.hwnd,
                if IsIconic(self.hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            // A Windows file dialog takes the input while it is open.
            SetForegroundWindow(GetLastActivePopup(self.hwnd));
        }
    }

    /// The controller shortcut is no keyboard or mouse input, so Windows can
    /// refuse to bring ButterCap in front of the game. It does allow that for a
    /// window being restored. This leaves the z-order and Always on top alone.
    fn summon(&self) {
        self.show();
        // SAFETY: Only operate on this controller's own window.
        unsafe {
            if GetForegroundWindow() != GetLastActivePopup(self.hwnd) {
                ShowWindow(self.hwnd, SW_SHOWMINNOACTIVE);
                self.show();
            }
        }
    }

    fn in_front(&self) -> bool {
        // SAFETY: Query this controller's own window.
        unsafe {
            IsIconic(self.hwnd) == 0
                && IsWindowVisible(self.hwnd) != 0
                && GetForegroundWindow() == self.hwnd
        }
    }

    fn run(&self, command: Command) {
        match command {
            Command::Show => self.show(),
            Command::ToggleWindow if !self.in_front() => self.show(),
            // SAFETY: Minimize or close through our normal window procedure.
            Command::ToggleWindow => unsafe {
                ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            Command::Quit => unsafe {
                PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
            },
            Command::ToggleLimit => self.queue(Action::ToggleLimit),
            Command::Increase => self.queue(Action::Step(1000)),
            Command::Decrease => self.queue(Action::Step(-1000)),
            Command::TogglePin => self.queue(Action::TogglePin),
            Command::Previous => self.queue(Action::NextTarget(-1)),
            Command::Next => self.queue(Action::NextTarget(1)),
        }
    }

    fn detach(&self) {
        if !self.listening.replace(false) {
            return;
        }
        // SAFETY: Called before releasing this owner or during WM_NCDESTROY.
        unsafe {
            RemoveWindowSubclass(self.hwnd, Some(dispatch), 1);
            RemovePropW(self.hwnd, DESKTOP);
            KillTimer(self.hwnd, TRAY_TIMER);
            if self.options.get().gamepad {
                KillTimer(self.hwnd, PAD_TIMER);
            }
        }
        self.register_keys(false);
        if self.tray_added.replace(false) {
            tray::remove(self.hwnd);
        }
    }

    fn handle(&self, message: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let options = self.options.get();
        let command = match message {
            WM_NCDESTROY => {
                self.detach();
                return false;
            }
            WM_HOTKEY => {
                let index = wp.wrapping_sub(HOTKEY_BASE);
                if !self.keys.get().get(index).copied().unwrap_or(false) {
                    return false;
                }
                Some(KEYS[index].1)
            }
            WM_KILLFOCUS if options.gamepad => {
                // A switch away and back can happen between timer ticks.
                self.pad.borrow_mut().suspend();
                return false;
            }
            WM_TIMER if wp == PAD_TIMER && options.gamepad => {
                let command = self.pad.borrow_mut().poll(|| {
                    // SAFETY: Query our own UI thread and window. Only the
                    // explicit window chord is allowed off the active dashboard.
                    options.pad_target.is_some()
                        && unsafe {
                            GetForegroundWindow() == self.hwnd
                                && GetFocus() == self.hwnd
                                && IsWindowVisible(self.hwnd) != 0
                                && IsIconic(self.hwnd) == 0
                                && IsWindowEnabled(self.hwnd) != 0
                        }
                });
                if command == Some(Command::ToggleWindow) && !self.in_front() {
                    self.summon();
                    None
                } else {
                    command
                }
            }
            WM_TIMER if wp == TRAY_TIMER => {
                // Keep the event loop awake for deferred saves, game discovery
                // and session changes while the window is hidden.
                unsafe {
                    if IsWindowVisible(self.hwnd) == 0 {
                        PostMessageW(self.hwnd, WM_PAINT, 0, 0);
                    } else {
                        KillTimer(self.hwnd, TRAY_TIMER);
                    }
                }
                None
            }
            WM_SIZE if wp == SIZE_MINIMIZED as usize && self.tray_added.get() => {
                // SAFETY: Let GPUI process the size change before hiding.
                unsafe {
                    PostMessageW(self.hwnd, HIDE_MINIMIZED, 0, 0);
                }
                return false;
            }
            START_MINIMIZED => {
                unsafe {
                    ShowWindow(self.hwnd, SW_MINIMIZE);
                }
                None
            }
            HIDE_MINIMIZED => {
                // SAFETY: Only hide if both the restore path and the
                // background update timer are available.
                unsafe {
                    if self.tray_added.get()
                        && IsIconic(self.hwnd) != 0
                        && SetTimer(self.hwnd, TRAY_TIMER, 1000, None) != 0
                    {
                        ShowWindow(self.hwnd, SW_HIDE);
                    }
                }
                None
            }
            TRAY_MESSAGE if self.tray_added.get() => tray::event(self, wp, lp as u32 & 0xffff),
            _ if message != 0 && message == self.taskbar_created && options.tray => {
                self.add_icon();
                None
            }
            _ => return false,
        };
        if let Some(command) = command
            && self.listening.get()
        {
            self.run(command);
        }
        true
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.detach();
    }
}

unsafe extern "system" fn dispatch(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let window = DESKTOP_WINDOW.with(|slot| slot.borrow().upgrade());
    if let Some(window) = window.filter(|window| window.hwnd == hwnd) {
        if matches!(message, WM_MEASUREITEM | WM_DRAWITEM | WM_MENUCHAR) {
            let popup = window.popup.borrow().upgrade();
            if let Some(popup) = popup {
                // SAFETY: Forward synchronous owner-draw messages for our popup.
                if let Some(result) = unsafe { popup.handle(message, wp, lp) } {
                    return result;
                }
            }
        }
        if window.handle(message, wp, lp) {
            return 0;
        }
    }
    // SAFETY: Pass the original parameters to the rest of the subclass chain.
    unsafe { DefSubclassProc(hwnd, message, wp, lp) }
}

/// A second launch restores a minimized copy from this same portable folder.
pub fn restore_existing() -> bool {
    unsafe extern "system" fn find(hwnd: HWND, output: LPARAM) -> i32 {
        // SAFETY: The property is only a filter. Verify executable identity
        // before interacting with a window belonging to another process.
        unsafe {
            if GetPropW(hwnd, DESKTOP) != hwnd {
                return 1;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return 1;
            }
            let mut image = [0u16; 32768];
            let mut size = image.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut size);
            CloseHandle(process);
            if ok == 0 {
                return 1;
            }
            let path = OsString::from_wide(&image[..size as usize]);
            if !env::current_exe().is_ok_and(|exe| buttercap_ipc::same_path(&exe, Path::new(&path)))
            {
                return 1;
            }
            *(output as *mut HWND) = hwnd;
            0
        }
    }
    let mut found: HWND = null_mut();
    // SAFETY: EnumWindows calls find synchronously while found remains valid.
    unsafe {
        EnumWindows(Some(find), (&mut found as *mut HWND) as LPARAM);
        if found.is_null() {
            return false;
        }
        if env::args_os().nth(1).as_deref() != Some("--tray".as_ref()) {
            ShowWindowAsync(
                found,
                if IsIconic(found) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            SetForegroundWindow(GetLastActivePopup(found));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_controller_shortcut_restores_the_window_without_changing_its_level() {
        // A private desktop never gets the foreground, so every attempt here is
        // refused, and nothing appears on the desktop in use.
        crate::platform::tests::on_private_desktop(|| unsafe {
            // SAFETY: The window lives and dies on this thread.
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                w!("STATIC"),
                w!("ButterCap test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                200,
                100,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            let window = Window::attach(hwnd);
            // Minimizing hides the window in the tray, as in the app.
            window.tray_added.set(true);
            let pump = || {
                let mut event = MSG::default();
                while PeekMessageW(&mut event, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&event);
                }
            };
            for hidden in [false, true] {
                ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
                if hidden {
                    pump();
                    assert_eq!(IsWindowVisible(hwnd), 0);
                } else {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                window.summon();
                pump();
                assert_ne!(IsWindowVisible(hwnd), 0, "hidden {hidden}");
                assert_eq!(IsIconic(hwnd), 0, "hidden {hidden}");
                let level = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                assert_ne!(level & WS_EX_TOPMOST, 0, "hidden {hidden}");
            }
            window.tray_added.set(false);
            DestroyWindow(hwnd);
        });
    }

    #[test]
    fn desktop_messages_only_route_owned_shortcuts_and_detach_on_destroy() {
        // SAFETY: Create and destroy a hidden window on this thread. Emulate
        // successful registrations locally, without reserving any shortcuts,
        // posting user input or writing a startup entry on the test machine.
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("ButterCap test"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            let window = Window::attach(hwnd);
            assert_eq!(GetPropW(hwnd, DESKTOP), hwnd);
            window.keys.set([true, true, false, false]);
            for id in HOTKEY_BASE..HOTKEY_BASE + KEYS.len() {
                SendMessageW(hwnd, WM_HOTKEY, id, 0);
            }
            window.keys.set([false; KEYS.len()]);
            assert_eq!(
                window.pending.take(),
                [Action::ToggleLimit, Action::Step(1000)]
            );
            assert_eq!(IsWindowVisible(hwnd), 0);
            // Hidden windows still receive explicit wakes. GPUI handles
            // close requests through the normal subclass chain.
            let take_paint = || {
                let mut event = MSG::default();
                PeekMessageW(&mut event, hwnd, WM_PAINT, WM_PAINT, PM_REMOVE) != 0
            };
            assert!(take_paint());
            SendMessageW(hwnd, WM_TIMER, TRAY_TIMER, 0);
            assert!(take_paint());
            assert!(!window.handle(WM_CLOSE, 0, 0));
            assert!(!take_paint());
            assert_ne!(DestroyWindow(hwnd), 0);
            assert!(!window.listening.get());
        }
    }
}
