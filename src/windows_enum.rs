use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use windows::core::PWSTR;
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindow, IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindow, ShowWindowAsync,
    GWL_EXSTYLE, GW_OWNER, SC_MINIMIZE, SW_MINIMIZE, SW_RESTORE, WM_CLOSE, WM_SYSCOMMAND,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

use crate::config::{matches_exe_list, ExcludeConfig};

#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub hwnd: HWND,
    pub title: String,
    pub is_minimized: bool,
    pub bounds: [i32; 4], // [left, top, right, bottom]
}

struct EnumContext<'a> {
    exclude: &'a [HWND],
    exclude_cfg: &'a ExcludeConfig,
    pid_names: HashMap<u32, Option<String>>,
    main: Vec<WindowInfo>,
    mins: Vec<WindowInfo>,
}

/// Enumerates visible Alt+Tab windows split into active (`main`) and minimized (`mins`) in Z-order.
pub fn enumerate_windows(
    exclude: &[HWND],
    exclude_cfg: &ExcludeConfig,
) -> (Vec<WindowInfo>, Vec<WindowInfo>) {
    let mut ctx = EnumContext {
        exclude,
        exclude_cfg,
        pid_names: HashMap::with_capacity(24),
        main: Vec::with_capacity(24),
        mins: Vec::with_capacity(12),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut EnumContext as isize));
    }
    (ctx.main, ctx.mins)
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumContext);
    if ctx.exclude.contains(&hwnd) {
        return BOOL(1);
    }
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }

    // GetWindowTextLengthW reads window text without cross-process blocking messages
    let text_len = GetWindowTextLengthW(hwnd);
    if text_len <= 0 {
        return BOOL(1);
    }

    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }

    if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
        if !owner.0.is_null() && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            return BOOL(1);
        }
    }

    // Skip cloaked windows (other virtual desktops, suspended UWP apps)
    let mut cloaked: u32 = 0;
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut c_void,
        size_of::<u32>() as u32,
    );
    if hr.is_ok() && cloaked != 0 {
        return BOOL(1);
    }

    let mut class_buf = [0u16; 128];
    let class_len = GetClassNameW(hwnd, &mut class_buf);
    if class_len > 0 {
        let cls = String::from_utf16_lossy(&class_buf[..class_len as usize]);
        if cls == "Progman"
            || cls == "WorkerW"
            || cls == "Shell_TrayWnd"
            || ctx.exclude_cfg.matches_class(&cls)
        {
            return BOOL(1);
        }
    }

    let mut title_buf = vec![0u16; (text_len as usize) + 2];
    let copied = GetWindowTextW(hwnd, &mut title_buf);
    if copied <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&title_buf[..copied as usize]);
    if ctx.exclude_cfg.matches_title(&title) {
        return BOOL(1);
    }

    if !ctx.exclude_cfg.processes.is_empty() {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 {
            let name_opt = ctx
                .pid_names
                .entry(pid)
                .or_insert_with(|| get_process_name_by_pid(pid));
            if let Some(ref exe_name) = name_opt {
                if ctx.exclude_cfg.matches_process(exe_name) {
                    return BOOL(1);
                }
            }
        }
    }

    let is_minimized = IsIconic(hwnd).as_bool();
    let bounds = if is_minimized {
        [0, 0, 0, 0]
    } else {
        frame_bounds(hwnd)
    };

    let info = WindowInfo {
        hwnd,
        title,
        is_minimized,
        bounds,
    };
    if is_minimized {
        ctx.mins.push(info);
    } else {
        ctx.main.push(info);
    }

    BOOL(1)
}

/// Returns visual frame bounds (excluding invisible drop shadows) via DWM.
pub fn frame_bounds(hwnd: HWND) -> [i32; 4] {
    unsafe {
        let mut rc = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            return [rc.left, rc.top, rc.right, rc.bottom];
        }
        if GetWindowRect(hwnd, &mut rc).is_ok() {
            return [rc.left, rc.top, rc.right, rc.bottom];
        }
    }
    [0, 0, 100, 100]
}

pub fn get_window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 2];
        let n = GetWindowTextW(hwnd, &mut buf);
        if n <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

pub fn get_process_path(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        get_process_path_by_pid(pid)
    }
}

pub fn get_process_name(hwnd: HWND) -> Option<String> {
    let path = get_process_path(hwnd)?;
    path.rsplit(['\\', '/']).next().map(|s| s.to_string())
}

fn get_process_name_by_pid(pid: u32) -> Option<String> {
    let path = get_process_path_by_pid(pid)?;
    path.rsplit(['\\', '/']).next().map(|s| s.to_string())
}

fn get_process_path_by_pid(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && size > 0 {
            Some(String::from_utf16_lossy(&buf[..size as usize]))
        } else {
            None
        }
    }
}

pub fn is_foreground_in_exe_list(list: &[String]) -> bool {
    if list.is_empty() {
        return false;
    }
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return false;
    }
    get_process_name(fg)
        .map(|name| matches_exe_list(list, &name))
        .unwrap_or(false)
}

pub fn is_window_alive_and_visible(hwnd: HWND) -> bool {
    unsafe { IsWindow(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() }
}

pub fn is_window_alive(hwnd: HWND) -> bool {
    unsafe { IsWindow(hwnd).as_bool() }
}

pub fn is_window_minimized(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd).as_bool() }
}

pub fn is_window_enabled(hwnd: HWND) -> bool {
    unsafe { IsWindowEnabled(hwnd).as_bool() }
}

pub fn get_owner_window(hwnd: HWND) -> HWND {
    unsafe { GetWindow(hwnd, GW_OWNER).unwrap_or_default() }
}

pub fn activate_window(hwnd: HWND, restore_if_minimized: bool) {
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if restore_if_minimized || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd).as_bool() {
            return;
        }
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let target_tid = GetWindowThreadProcessId(hwnd, None);
        if fg_tid != 0 && fg_tid != cur_tid {
            let _ = AttachThreadInput(cur_tid, fg_tid, true);
        }
        if target_tid != 0 && target_tid != cur_tid && target_tid != fg_tid {
            let _ = AttachThreadInput(cur_tid, target_tid, true);
        }
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if fg_tid != 0 && fg_tid != cur_tid {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
        if target_tid != 0 && target_tid != cur_tid && target_tid != fg_tid {
            let _ = AttachThreadInput(cur_tid, target_tid, false);
        }
    }
}

pub fn minimize_window(hwnd: HWND) {
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if !ShowWindowAsync(hwnd, SW_MINIMIZE).as_bool() {
            let _ = PostMessageW(hwnd, WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
        }
    }
}

pub fn close_window(hwnd: HWND) {
    unsafe {
        if IsWindow(hwnd).as_bool() {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}
