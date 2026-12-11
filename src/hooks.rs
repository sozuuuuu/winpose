use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::RwLock;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_LWIN, VK_MENU, VK_NONAME, VK_RETURN,
    VK_RIGHT, VK_RWIN, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_ALTDOWN, LLKHF_INJECTED, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN,
    WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::windows_enum::is_foreground_in_exe_list;

pub const WM_APP_TOGGLE: u32 = WM_APP + 0x55;
pub const WM_APP_KEY: u32 = WM_APP + 0x56;
pub const WM_APP_QUIT: u32 = WM_APP + 0x57;

#[repr(usize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    CycleNext = 1,
    CyclePrev = 2,
    Left = 3,
    Right = 4,
    Up = 5,
    Down = 6,
    Enter = 7,
    Esc = 8,
    Minimize = 9,
    ToggleLayout = 10,
}

impl KeyAction {
    pub fn from_usize(v: usize) -> Option<Self> {
        match v {
            1 => Some(Self::CycleNext),
            2 => Some(Self::CyclePrev),
            3 => Some(Self::Left),
            4 => Some(Self::Right),
            5 => Some(Self::Up),
            6 => Some(Self::Down),
            7 => Some(Self::Enter),
            8 => Some(Self::Esc),
            9 => Some(Self::Minimize),
            10 => Some(Self::ToggleLayout),
            _ => None,
        }
    }
}

static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static OVERLAY_OPEN: AtomicBool = AtomicBool::new(false);
static ALT_TAB_HELD: AtomicBool = AtomicBool::new(false);
static XBTN1_SWALLOWED: AtomicBool = AtomicBool::new(false);
static MOUSE_BACK_ENABLED: AtomicBool = AtomicBool::new(true);
static MOUSE_BACK_EXCLUDE: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub struct Hooks {
    kb: HHOOK,
    mouse: HHOOK,
}

impl Hooks {
    pub fn install(hinstance: HINSTANCE, target_hwnd: HWND) -> windows::core::Result<Self> {
        TARGET_HWND.store(target_hwnd.0 as isize, Ordering::SeqCst);
        OVERLAY_OPEN.store(false, Ordering::SeqCst);
        unsafe {
            let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), hinstance, 0)?;
            let mouse = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinstance, 0) {
                Ok(h) => h,
                Err(e) => {
                    let _ = UnhookWindowsHookEx(kb);
                    return Err(e);
                }
            };
            Ok(Self { kb, mouse })
        }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        unsafe {
            if !self.kb.is_invalid() {
                let _ = UnhookWindowsHookEx(self.kb);
            }
            if !self.mouse.is_invalid() {
                let _ = UnhookWindowsHookEx(self.mouse);
            }
        }
    }
}

pub fn set_overlay_open(open: bool) {
    OVERLAY_OPEN.store(open, Ordering::SeqCst);
}

pub fn update_mouse_back_config(enabled: bool, exclude: Vec<String>) {
    MOUSE_BACK_ENABLED.store(enabled, Ordering::SeqCst);
    if let Ok(mut guard) = MOUSE_BACK_EXCLUDE.write() {
        *guard = exclude;
    }
}

fn is_key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

/// Injects an unassigned key so releasing Alt does not activate the background window's menu bar.
pub fn send_menu_mask_key() {
    unsafe {
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(VK_NONAME.0),
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(VK_NONAME.0),
                        dwFlags: KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            },
        ];
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
    if (kb.flags.0 & LLKHF_INJECTED.0) != 0 && kb.vkCode == VK_NONAME.0 as u32 {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    let msg = wparam.0 as u32;
    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    let vk = kb.vkCode as u16;
    let target = HWND(TARGET_HWND.load(Ordering::Relaxed) as *mut core::ffi::c_void);

    let alt_down = (kb.flags.0 & LLKHF_ALTDOWN.0) != 0 || is_key_down(VK_MENU.0);
    let ctrl_down = is_key_down(VK_CONTROL.0);
    let win_down = is_key_down(VK_LWIN.0) || is_key_down(VK_RWIN.0);

    // 1. Alt+Tab / Alt+Shift+Tab always toggles the switcher
    if vk == VK_TAB.0 && alt_down && !ctrl_down && !win_down {
        if is_down {
            if !ALT_TAB_HELD.swap(true, Ordering::Relaxed) {
                let _ = PostMessageW(target, WM_APP_TOGGLE, WPARAM(1), LPARAM(0));
            }
            return LRESULT(1);
        } else if is_up && ALT_TAB_HELD.swap(false, Ordering::Relaxed) {
            return LRESULT(1);
        }
    }
    if is_up && vk == VK_TAB.0 && ALT_TAB_HELD.swap(false, Ordering::Relaxed) {
        return LRESULT(1);
    }

    // 2. Navigation & action keys while the overlay is open
    if OVERLAY_OPEN.load(Ordering::Relaxed) {
        let action = match vk {
            x if x == VK_TAB.0 && !alt_down && !ctrl_down && !win_down => {
                if is_key_down(VK_SHIFT.0) {
                    Some(KeyAction::CyclePrev)
                } else {
                    Some(KeyAction::CycleNext)
                }
            }
            x if x == VK_LEFT.0 => Some(KeyAction::Left),
            x if x == VK_RIGHT.0 => Some(KeyAction::Right),
            x if x == VK_UP.0 => Some(KeyAction::Up),
            x if x == VK_DOWN.0 => Some(KeyAction::Down),
            x if x == VK_RETURN.0 => Some(KeyAction::Enter),
            x if x == VK_ESCAPE.0 => Some(KeyAction::Esc),
            0x4D if !ctrl_down && !win_down => Some(KeyAction::Minimize),
            0x47 if !ctrl_down && !win_down => Some(KeyAction::ToggleLayout),
            _ => None,
        };
        if let Some(act) = action {
            if is_down {
                let _ = PostMessageW(target, WM_APP_KEY, WPARAM(act as usize), LPARAM(0));
            }
            return LRESULT(1);
        }
    }

    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 || !MOUSE_BACK_ENABLED.load(Ordering::Relaxed) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let msg = wparam.0 as u32;
    if msg == WM_XBUTTONDOWN || msg == WM_XBUTTONUP {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let xbutton = ((ms.mouseData >> 16) & 0xFFFF) as u16;
        if xbutton == 1 {
            if msg == WM_XBUTTONDOWN {
                let excluded = MOUSE_BACK_EXCLUDE
                    .try_read()
                    .map(|g| is_foreground_in_exe_list(&g))
                    .unwrap_or(false);
                if !excluded {
                    XBTN1_SWALLOWED.store(true, Ordering::Relaxed);
                    let target =
                        HWND(TARGET_HWND.load(Ordering::Relaxed) as *mut core::ffi::c_void);
                    let _ = PostMessageW(target, WM_APP_TOGGLE, WPARAM(0), LPARAM(0));
                    return LRESULT(1);
                }
            } else if XBTN1_SWALLOWED.swap(false, Ordering::Relaxed) {
                return LRESULT(1);
            }
        }
    }

    CallNextHookEx(None, code, wparam, lparam)
}
