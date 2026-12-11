use std::mem::size_of;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, GetCursorPos, LoadIconW, LoadImageW, PostMessageW, RegisterClassW,
    RegisterWindowMessageW, SetForegroundWindow, ShowWindow, TrackPopupMenu, HICON, IDI_APPLICATION,
    IMAGE_ICON, LR_DEFAULTSIZE, LR_LOADFROMFILE, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, SC_RESTORE, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_TOPALIGN, WM_APP, WM_CLOSE, WM_SYSCOMMAND, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

use crate::config::{path_to_wide, to_wide};
use crate::hooks::WM_APP_TOGGLE;
use crate::i18n::{fmt_remove_exclude, fmt_tile_exclude, tr};

pub const WM_APP_TRAY: u32 = WM_APP + 0x60;

pub const CMD_PICK_IMAGE: usize = 1001;
pub const CMD_CLEAR_IMAGE: usize = 1002;
pub const CMD_ALPHA_120: usize = 1010;
pub const CMD_ALPHA_170: usize = 1011;
pub const CMD_ALPHA_220: usize = 1012;
pub const CMD_ALPHA_255: usize = 1013;
pub const CMD_OPEN_INI: usize = 1020;
pub const CMD_EXIT: usize = 1099;
pub const CMD_REMOVE_EXCLUDE_BASE: usize = 2000;
const CMD_TILE_EXCLUDE: usize = 3001;

const TRAY_UID: u32 = 1;

static TASKBAR_OWNER: AtomicIsize = AtomicIsize::new(0);
static ALLOW_TASKBAR_CLOSE: AtomicBool = AtomicBool::new(false);

pub struct TrayAndTaskbar {
    owner_hwnd: HWND,
    pub taskbar_hwnd: Option<HWND>,
    icon: HICON,
    owns_icon: bool,
    pub taskbar_created_msg: u32,
}

impl TrayAndTaskbar {
    pub fn create(
        hinstance: HINSTANCE,
        owner_hwnd: HWND,
        ico_path: Option<&Path>,
        show_taskbar_button: bool,
    ) -> windows::core::Result<Self> {
        unsafe {
            TASKBAR_OWNER.store(owner_hwnd.0 as isize, Ordering::SeqCst);
            ALLOW_TASKBAR_CLOSE.store(false, Ordering::SeqCst);

            let (icon, owns_icon) = load_app_icon(hinstance, ico_path);

            let taskbar_hwnd = if show_taskbar_button {
                let class_name = to_wide("WinPose_Taskbar");
                let title = to_wide("WinPose");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(taskbar_wnd_proc),
                    hInstance: hinstance,
                    hIcon: icon,
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                    ..Default::default()
                };
                RegisterClassW(&wc);

                let hwnd = CreateWindowExW(
                    Default::default(),
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    200,
                    100,
                    None,
                    None,
                    hinstance,
                    None,
                )?;
                let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
                Some(hwnd)
            } else {
                None
            };

            let msg_name = to_wide("TaskbarCreated");
            let taskbar_created_msg = RegisterWindowMessageW(PCWSTR(msg_name.as_ptr()));

            let this = Self {
                owner_hwnd,
                taskbar_hwnd,
                icon,
                owns_icon,
                taskbar_created_msg,
            };
            this.add_tray_icon();
            Ok(this)
        }
    }

    pub fn add_tray_icon(&self) {
        unsafe {
            let mut nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.owner_hwnd,
                uID: TRAY_UID,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: WM_APP_TRAY,
                hIcon: self.icon,
                ..Default::default()
            };
            let tip: Vec<u16> = "WinPose".encode_utf16().collect();
            for (dst, &src) in nid.szTip.iter_mut().zip(tip.iter()) {
                *dst = src;
            }
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    pub fn show_context_menu(
        owner_hwnd: HWND,
        current_alpha: u8,
        excluded_processes: &[String],
    ) -> usize {
        let s = tr();
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return 0 };
            let Ok(alpha_menu) = CreatePopupMenu() else {
                let _ = DestroyMenu(menu);
                return 0;
            };
            let Ok(exclude_menu) = CreatePopupMenu() else {
                let _ = DestroyMenu(alpha_menu);
                let _ = DestroyMenu(menu);
                return 0;
            };

            let items = [
                (s.opacity_light, 120u8, CMD_ALPHA_120),
                (s.opacity_medium, 170u8, CMD_ALPHA_170),
                (s.opacity_dark, 220u8, CMD_ALPHA_220),
                (s.opacity_opaque, 255u8, CMD_ALPHA_255),
            ];
            for (label, val, cmd) in items {
                let flags = if current_alpha == val {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                let w = to_wide(label);
                let _ = AppendMenuW(alpha_menu, flags, cmd, PCWSTR(w.as_ptr()));
            }

            if excluded_processes.is_empty() {
                let empty_w = to_wide(s.none);
                let _ = AppendMenuW(
                    exclude_menu,
                    MF_STRING | MF_GRAYED,
                    0,
                    PCWSTR(empty_w.as_ptr()),
                );
            } else {
                for (i, proc_name) in excluded_processes.iter().enumerate() {
                    let label = to_wide(&fmt_remove_exclude(proc_name));
                    let _ = AppendMenuW(
                        exclude_menu,
                        MF_STRING,
                        CMD_REMOVE_EXCLUDE_BASE + i,
                        PCWSTR(label.as_ptr()),
                    );
                }
            }

            let pick_w = to_wide(s.pick_backdrop);
            let clear_w = to_wide(s.clear_backdrop);
            let alpha_w = to_wide(s.backdrop_opacity);
            let excl_w = to_wide(s.excluded_apps);
            let ini_w = to_wide(s.open_ini);
            let exit_w = to_wide(s.exit);

            let _ = AppendMenuW(menu, MF_STRING, CMD_PICK_IMAGE, PCWSTR(pick_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, CMD_CLEAR_IMAGE, PCWSTR(clear_w.as_ptr()));
            let _ = AppendMenuW(
                menu,
                MF_POPUP,
                alpha_menu.0 as usize,
                PCWSTR(alpha_w.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_POPUP,
                exclude_menu.0 as usize,
                PCWSTR(excl_w.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_INI, PCWSTR(ini_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit_w.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(owner_hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                owner_hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            cmd.0 as usize
        }
    }

    pub fn show_tile_context_menu(owner_hwnd: HWND, exe_name: &str) -> bool {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return false;
            };
            let label = to_wide(&fmt_tile_exclude(exe_name));
            let _ = AppendMenuW(menu, MF_STRING, CMD_TILE_EXCLUDE, PCWSTR(label.as_ptr()));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(owner_hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                owner_hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            cmd.0 as usize == CMD_TILE_EXCLUDE
        }
    }
}

impl Drop for TrayAndTaskbar {
    fn drop(&mut self) {
        unsafe {
            let nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.owner_hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            ALLOW_TASKBAR_CLOSE.store(true, Ordering::SeqCst);
            if let Some(hwnd) = self.taskbar_hwnd {
                if !hwnd.0.is_null() {
                    let _ = DestroyWindow(hwnd);
                }
            }
            if self.owns_icon && !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

pub fn open_ini_file(ini_path: &Path) {
    let verb = to_wide("open");
    let file = path_to_wide(ini_path);
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn pick_backdrop_image(owner: HWND, current_image: &str) -> Option<String> {
    let s = tr();
    let mut file_buf = vec![0u16; 1024];
    let filter_str = format!(
        "{}\0*.jpg;*.jpeg;*.png;*.bmp;*.gif;*.webp\0{}\0*.*\0\0",
        s.dialog_filter_images, s.dialog_filter_all
    );
    let filter: Vec<u16> = filter_str.encode_utf16().collect();
    let title = to_wide(s.dialog_title);

    let initial_dir_str = if !current_image.is_empty() {
        Path::new(current_image)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        std::env::var("USERPROFILE").ok().map(|h| format!("{h}\\Pictures"))
    };
    let initial_dir = initial_dir_str.as_deref().map(to_wide);

    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: initial_dir
            .as_ref()
            .map(|w| PCWSTR(w.as_ptr()))
            .unwrap_or(PCWSTR::null()),
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    let ok = unsafe { GetOpenFileNameW(&mut ofn).as_bool() };
    if !ok {
        return None;
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    Some(String::from_utf16_lossy(&file_buf[..len]))
}

unsafe fn load_app_icon(hinstance: HINSTANCE, ico_path: Option<&Path>) -> (HICON, bool) {
    if let Some(p) = ico_path {
        let w = path_to_wide(p);
        if let Ok(h) = LoadImageW(
            None,
            PCWSTR(w.as_ptr()),
            IMAGE_ICON,
            0,
            0,
            LR_LOADFROMFILE | LR_DEFAULTSIZE,
        ) {
            if !h.is_invalid() {
                return (HICON(h.0), true);
            }
        }
    }
    // MAKEINTRESOURCEW(1): Win32 integer resource ID, not a pointer to memory
    #[allow(clippy::manual_dangling_ptr)]
    if let Ok(h) = LoadIconW(hinstance, PCWSTR(1usize as *const u16)) {
        if !h.is_invalid() {
            return (h, false);
        }
    }
    let default_icon = LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
    (default_icon, false)
}

unsafe extern "system" fn taskbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SYSCOMMAND => {
            if (wparam.0 & 0xFFF0) == SC_RESTORE as usize {
                let owner = HWND(TASKBAR_OWNER.load(Ordering::Relaxed) as *mut core::ffi::c_void);
                if !owner.0.is_null() {
                    let _ = PostMessageW(owner, WM_APP_TOGGLE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }
        }
        WM_CLOSE if !ALLOW_TASKBAR_CLOSE.load(Ordering::Relaxed) => {
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
