//! The icon in the taskbar, and the window behind it. Nobody sees that one, but Windows and a second vm-gui.exe find it.

use std::cell::{Cell, RefCell};
use std::ptr;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NINF_KEY,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, FindWindowW, GWLP_USERDATA, GetWindowLongPtrW, GetWindowThreadProcessId, IMAGE_ICON,
    LR_DEFAULTCOLOR, LoadImageW, MF_GRAYED, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassW,
    RegisterWindowMessageW, SM_CXSMICON, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetForegroundWindow,
    SetMenuDefaultItem, SetWindowLongPtrW, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_NULL, WNDCLASSW, WS_POPUP,
};
use windows_sys::core::{PCWSTR, w};

use crate::app::{Choice, Item};

const CLASS: PCWSTR = w!("vm-gui");
/// Asks for the window that people see. The answer is its handle, or 0 while it is being opened.
const OPEN: u32 = WM_APP;
/// Something happened to the icon.
const ICON: u32 = WM_APP + 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

pub struct Tray {
    window: HWND,
    state: Rc<State>,
}

struct State {
    tell: Box<dyn Fn(Choice)>,
    /// None without an icon.
    menu: RefCell<Option<Vec<Item>>>,
    /// The window that people see.
    view: Cell<HWND>,
    /// The message that says that there is a new taskbar, or that its scale changed.
    new_taskbar: u32,
}

impl Tray {
    pub fn new(tell: impl Fn(Choice) + 'static) -> Self {
        let new_taskbar = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let (menu, view) = (RefCell::new(None), Cell::new(ptr::null_mut()));
        let state = Rc::new(State { tell: Box::new(tell), menu, view, new_taskbar });
        let window = unsafe {
            let program = GetModuleHandleW(ptr::null());
            let class =
                WNDCLASSW { lpfnWndProc: Some(hear), hInstance: program, lpszClassName: CLASS, ..Default::default() };
            RegisterClassW(&class);
            let nobody = ptr::null_mut();
            CreateWindowExW(0, CLASS, ptr::null(), WS_POPUP, 0, 0, 0, 0, nobody, nobody, program, ptr::null())
        };
        assert!(!window.is_null(), "Windows opens a window");
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(&state) as isize) };
        Self { window, state }
    }

    /// Tells it about the window that people see, and what the menu of the icon has. Without a menu there is no icon.
    pub fn follow(&self, view: Option<HWND>, menu: Option<Vec<Item>>) {
        self.state.view.set(view.unwrap_or(ptr::null_mut()));
        let shown = menu.is_some();
        if self.state.menu.replace(menu).is_some() != shown {
            if shown { show(self.window) } else { hide(self.window) }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if self.state.menu.take().is_some() {
            hide(self.window);
        }
        unsafe { DestroyWindow(self.window) };
    }
}

/// Has the vm-gui.exe that is already there show its window. Returns false if there is none, or none that answers.
pub fn show_other() -> bool {
    unsafe {
        let other = FindWindowW(CLASS, ptr::null());
        if other.is_null() {
            return false;
        }
        let mut process = 0;
        GetWindowThreadProcessId(other, &mut process);
        AllowSetForegroundWindow(process);
        loop {
            let mut view = 0;
            if SendMessageTimeoutW(other, OPEN, 0, 0, SMTO_ABORTIFHUNG, 10_000, &mut view) == 0 {
                return false;
            }
            if view != 0 {
                SetForegroundWindow(view as HWND);
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

unsafe extern "system" fn hear(window: HWND, message: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    // SAFETY: the window ends before its state, and has none until it is made.
    let state = unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() };
    let Some(state) = state else { return unsafe { DefWindowProcW(window, message, a, b) } };
    match message {
        OPEN => {
            (state.tell)(Choice::Open);
            return state.view.get() as LRESULT;
        }
        ICON => match b as u32 & 0xffff {
            NIN_SELECT | NIN_KEYSELECT => (state.tell)(Choice::Open),
            WM_CONTEXTMENU => {
                let menu = state.menu.borrow().clone().unwrap_or_default();
                if let Some(choice) = ask(window, menu, a as i16, (a >> 16) as i16) {
                    (state.tell)(choice);
                }
            }
            _ => {}
        },
        WM_CLOSE => (state.tell)(Choice::Quit),
        _ if message == state.new_taskbar && state.menu.borrow().is_some() => show(window),
        _ => return unsafe { DefWindowProcW(window, message, a, b) },
    }
    0
}

fn icon_of(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, ..Default::default() }
}

fn show(window: HWND) {
    let mut icon = icon_of(window);
    icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    icon.uCallbackMessage = ICON;
    icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    for (to, from) in icon.szTip.iter_mut().zip("vm".encode_utf16()) {
        *to = from;
    }
    unsafe {
        let scale = GetDpiForWindow(FindWindowW(w!("Shell_TrayWnd"), ptr::null()));
        let size = GetSystemMetricsForDpi(SM_CXSMICON, scale);
        let (program, number) = (GetModuleHandleW(ptr::null()), ptr::without_provenance(1));
        icon.hIcon = LoadImageW(program, number, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
        // It is still there if only the scale changed.
        if Shell_NotifyIconW(NIM_ADD, &icon) == 0 {
            Shell_NotifyIconW(NIM_MODIFY, &icon);
        }
        Shell_NotifyIconW(NIM_SETVERSION, &icon);
        DestroyIcon(icon.hIcon);
    }
}

fn hide(window: HWND) {
    unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_of(window)) };
}

/// Shows the menu at this place of the screen until the user has chosen, or wants nothing.
fn ask(window: HWND, menu: Vec<Item>, x: i16, y: i16) -> Option<Choice> {
    let chosen = unsafe {
        let shown = CreatePopupMenu();
        for (number, item) in (1..).zip(&menu) {
            let kind = match item.choice {
                _ if item.text.is_empty() => MF_SEPARATOR,
                None => MF_GRAYED,
                Some(_) => MF_STRING,
            };
            let text: Vec<u16> = item.text.encode_utf16().chain([0]).collect();
            AppendMenuW(shown, kind, number, text.as_ptr());
            if item.choice == Some(Choice::Open) {
                SetMenuDefaultItem(shown, number as u32, 0);
            }
        }
        SetForegroundWindow(window);
        let how = TPM_RETURNCMD | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenuEx(shown, how, x.into(), y.into(), window, ptr::null());
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(shown);
        chosen
    };
    menu.into_iter().nth(usize::try_from(chosen).ok()?.checked_sub(1)?)?.choice
}
