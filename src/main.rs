#![windows_subsystem = "windows"]

mod config;
mod hooks;
mod i18n;
mod icons;
mod layout;
mod renderer;
mod tray;
mod windows_enum;

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    PAINTSTRUCT,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GetForegroundWindow, GetMessageW, GetSystemMetrics, KillTimer, LoadCursorW, PeekMessageW,
    PostMessageW, PostQuitMessage, RegisterClassW, SetTimer, SetWindowPos, ShowWindow,
    TranslateMessage, HWND_TOPMOST, IDC_ARROW, MSG, PM_REMOVE, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_HIDE, WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_QUIT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use config::{to_wide, Config};
use hooks::{
    send_menu_mask_key, set_overlay_open, update_mouse_back_config, Hooks, KeyAction, WM_APP_KEY,
    WM_APP_QUIT, WM_APP_TOGGLE,
};
use layout::{compute_layout, move_dir, LayoutMode, LayoutResult, ScreenMetrics};
use renderer::{FrameVisual, HoverTarget, Renderer, TilePose};
use tray::{
    open_ini_file, pick_backdrop_image, TrayAndTaskbar, CMD_ALPHA_120, CMD_ALPHA_170,
    CMD_ALPHA_220, CMD_ALPHA_255, CMD_CLEAR_IMAGE, CMD_EXIT, CMD_OPEN_INI, CMD_PICK_IMAGE,
    CMD_REMOVE_EXCLUDE_BASE, WM_APP_TRAY,
};
use windows_enum::{
    activate_window, close_window, enumerate_windows, get_owner_window, get_process_name,
    get_window_title, is_window_alive, is_window_alive_and_visible, is_window_enabled,
    is_window_minimized, minimize_window, WindowInfo,
};

const OVERLAY_CLASS: &str = "WinPose_Overlay";

const TIMER_STICKY: usize = 1;
const TIMER_CHECK_CLOSED: usize = 2;
const TIMER_PREWARM: usize = 3;

struct ClosingEntry {
    started: Instant,
    deadline: Instant,
}

struct AnimState {
    started: Instant,
    duration_ms: f32,
    backdrop_from: f32,
    backdrop_to: f32,
    backdrop_zoom_from: f32,
    fade_ui: bool,
    from_poses: HashMap<isize, TilePose>,
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn ease_out_quart(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv * inv
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

struct AppState {
    hwnd: HWND,
    config: Config,
    renderer: Renderer,
    tray: Option<TrayAndTaskbar>,
    mode: LayoutMode,
    is_open: bool,
    was_active: bool,
    prev_active: HWND,
    wins: Vec<WindowInfo>,
    main_count: usize,
    selected_idx: usize,
    layout: Option<LayoutResult>,
    last_poses: HashMap<isize, TilePose>,
    anim: Option<AnimState>,
    metrics: ScreenMetrics,
    hover: HoverTarget,
    swallow_up: bool,
    closing: HashMap<isize, ClosingEntry>,
    busy: bool,
    menu_active: bool,
    debug_timing: bool,
}

static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn with_app<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut AppState) -> R,
{
    APP.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        borrow.as_mut().map(f)
    })
}

fn get_screen_metrics() -> ScreenMetrics {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: vw,
                bottom: vh,
            }
        };
        let dpi = GetDpiForSystem();
        let dpi_scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
        ScreenMetrics {
            vx,
            vy,
            vw,
            vh,
            work_l: work.left,
            work_t: work.top,
            work_r: work.right,
            work_b: work.bottom,
            dpi_scale,
        }
    }
}

impl AppState {
    fn exclude_hwnds(&self) -> Vec<HWND> {
        let mut v = vec![self.hwnd];
        if let Some(ref t) = self.tray {
            if let Some(tb) = t.taskbar_hwnd {
                v.push(tb);
            }
        }
        v
    }

    fn apply_config_to_runtime(&mut self) {
        let p = self.config.backdrop_image.clone();
        self.renderer.set_backdrop_image(&p);
        update_mouse_back_config(
            self.config.mouse_back_button,
            self.config.mouse_back_exclude.clone(),
        );
    }

    fn prewarm(&mut self) {
        if self.is_open {
            return;
        }
        let t0 = Instant::now();
        self.apply_config_to_runtime();
        let ex = self.exclude_hwnds();
        let (main, mins) = enumerate_windows(&ex, &self.config.exclude);
        let main_count = main.len();
        let mut wins = main;
        wins.extend(mins);
        self.renderer.prewarm_icons(&wins, self.metrics.dpi_scale);
        if !wins.is_empty() {
            let lay = compute_layout(
                self.mode,
                &wins,
                main_count,
                &self.metrics,
                self.config.tile_width,
            );
            self.renderer.render(
                &wins,
                &lay,
                0,
                HoverTarget::None,
                self.config.backdrop_alpha,
                self.metrics.dpi_scale,
            );
        }
        if self.debug_timing {
            eprintln!(
                "[WinPose] prewarm: {:.2} ms ({} wins)",
                t0.elapsed().as_secs_f64() * 1000.0,
                wins.len()
            );
        }
    }

    fn on_display_change(&mut self) {
        let metrics = get_screen_metrics();
        self.metrics = metrics;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                metrics.vx,
                metrics.vy,
                metrics.vw,
                metrics.vh,
                SWP_NOACTIVATE,
            );
        }
        self.renderer.resize(metrics.vw as u32, metrics.vh as u32);
        if self.is_open {
            self.rebuild();
        }
    }

    fn toggle(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        if self.is_open {
            self.cancel(true);
        } else {
            self.open();
        }
        self.busy = false;
    }

    fn open(&mut self) {
        let t_total = Instant::now();

        let metrics = get_screen_metrics();
        if metrics.vx != self.metrics.vx
            || metrics.vy != self.metrics.vy
            || metrics.vw != self.metrics.vw
            || metrics.vh != self.metrics.vh
        {
            self.metrics = metrics;
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    metrics.vx,
                    metrics.vy,
                    metrics.vw,
                    metrics.vh,
                    SWP_NOACTIVATE,
                );
            }
            self.renderer.resize(metrics.vw as u32, metrics.vh as u32);
        } else {
            self.metrics = metrics;
        }

        if self.config.reload_if_modified() {
            self.apply_config_to_runtime();
        }

        let t_enum = Instant::now();
        let ex = self.exclude_hwnds();
        let (main, mins) = enumerate_windows(&ex, &self.config.exclude);
        let enum_ms = t_enum.elapsed().as_secs_f64() * 1000.0;

        let main_count = main.len();
        let mut wins = main;
        wins.extend(mins);
        if wins.is_empty() {
            return;
        }

        let fg = unsafe { GetForegroundWindow() };
        self.prev_active = fg;
        self.was_active = false;
        self.hover = HoverTarget::None;
        self.swallow_up = false;

        let selected_idx = if wins[0].hwnd == fg && wins.len() >= 2 {
            1
        } else {
            0
        };

        self.wins = wins;
        self.main_count = main_count;
        self.selected_idx = selected_idx;

        let t_layout = Instant::now();
        let layout = compute_layout(
            self.mode,
            &self.wins,
            self.main_count,
            &self.metrics,
            self.config.tile_width,
        );
        let layout_ms = t_layout.elapsed().as_secs_f64() * 1000.0;

        self.renderer.prune_icons(&self.wins);

        if self.config.animation_enabled && self.config.open_anim_ms > 0.0 {
            let mut from_poses = HashMap::with_capacity(self.wins.len());
            let s = self.metrics.dpi_scale;
            for (w, t) in self.wins.iter().zip(layout.tiles.iter()) {
                let key = w.hwnd.0 as isize;
                let start = if !t.is_minimized && self.mode == LayoutMode::Expose {
                    let [l, top, r, b] = w.bounds;
                    let bw = ((r - l) as f32).max(1.0);
                    let bh = ((b - top) as f32).max(1.0);
                    TilePose {
                        x: (l - self.metrics.vx) as f32,
                        y0: (top - self.metrics.vy) as f32 - layout.title_h,
                        w: bw,
                        thumb_h: bh,
                        is_minimized: false,
                        tile_opacity: 1.0,
                        ui_opacity: 0.0,
                    }
                } else if t.is_minimized {
                    TilePose {
                        x: t.x,
                        y0: t.y0 + (30.0 * s).round(),
                        w: t.w,
                        thumb_h: t.thumb_h,
                        is_minimized: true,
                        tile_opacity: 0.0,
                        ui_opacity: 0.0,
                    }
                } else {
                    let scale = 0.90_f32;
                    let nw = t.w * scale;
                    let nh = t.thumb_h * scale;
                    TilePose {
                        x: t.x + (t.w - nw) * 0.5,
                        y0: t.y0 + (t.thumb_h - nh) * 0.5 + (18.0 * s).round(),
                        w: nw,
                        thumb_h: nh,
                        is_minimized: false,
                        tile_opacity: 0.0,
                        ui_opacity: 0.0,
                    }
                };
                from_poses.insert(key, start);
            }

            self.anim = Some(AnimState {
                started: Instant::now(),
                duration_ms: self.config.open_anim_ms,
                backdrop_from: 0.0,
                backdrop_to: 1.0,
                backdrop_zoom_from: 1.035,
                fade_ui: true,
                from_poses,
            });
        } else {
            self.anim = None;
        }

        self.is_open = true;
        set_overlay_open(true);
        self.layout = Some(layout);

        let t_draw = Instant::now();
        if self.anim.is_some() {
            self.step_animation_and_render();
        } else {
            if let Some(ref lay) = self.layout {
                self.renderer.sync_thumbnails(&self.wins, lay);
            }
            self.render_now();
        }
        let draw_ms = t_draw.elapsed().as_secs_f64() * 1000.0;

        let t_show = Instant::now();
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                self.metrics.vx,
                self.metrics.vy,
                self.metrics.vw,
                self.metrics.vh,
                SWP_SHOWWINDOW,
            );
        }
        if self.anim.is_some() {
            self.step_animation_and_render();
        } else {
            self.render_now();
        }
        activate_window(self.hwnd, false);
        let show_ms = t_show.elapsed().as_secs_f64() * 1000.0;

        unsafe {
            SetTimer(self.hwnd, TIMER_STICKY, 100, None);
        }

        if self.debug_timing {
            let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "[WinPose] open: total={total_ms:.2}ms (enum={enum_ms:.2}, layout={layout_ms:.2}, first_frame={draw_ms:.2}, show={show_ms:.2}, wins={})",
                self.wins.len()
            );
        }
    }

    fn rebuild(&mut self) {
        if !self.is_open || self.wins.is_empty() {
            return;
        }
        self.selected_idx = self.selected_idx.min(self.wins.len() - 1);
        self.hover = HoverTarget::None;
        for w in &mut self.wins {
            let t = get_window_title(w.hwnd);
            if !t.is_empty() {
                w.title = t;
            }
        }
        let prev_poses = self.last_poses.clone();
        let layout = compute_layout(
            self.mode,
            &self.wins,
            self.main_count,
            &self.metrics,
            self.config.tile_width,
        );
        self.layout = Some(layout);
        if self.config.animation_enabled && self.config.morph_anim_ms > 0.0 && !prev_poses.is_empty()
        {
            self.anim = Some(AnimState {
                started: Instant::now(),
                duration_ms: self.config.morph_anim_ms,
                backdrop_from: 1.0,
                backdrop_to: 1.0,
                backdrop_zoom_from: 1.0,
                fade_ui: false,
                from_poses: prev_poses,
            });
            self.step_animation_and_render();
        } else {
            self.anim = None;
            if let Some(ref lay) = self.layout {
                self.renderer.sync_thumbnails(&self.wins, lay);
            }
            self.render_now();
        }
        activate_window(self.hwnd, false);
    }

    fn is_animating(&self) -> bool {
        self.is_open && self.anim.is_some()
    }

    fn step_animation_and_render(&mut self) {
        let Some(ref lay) = self.layout else { return };
        let Some(ref anim) = self.anim else {
            self.render_now();
            return;
        };

        let elapsed_ms = anim.started.elapsed().as_secs_f32() * 1000.0;
        let raw_t = (elapsed_ms / anim.duration_ms).clamp(0.0, 1.0);
        let pos_t = ease_out_quart(raw_t);
        let bg_t = ease_out_cubic(raw_t);
        let ui_t = if anim.fade_ui {
            ease_out_cubic(((raw_t - 0.14) / 0.86).clamp(0.0, 1.0))
        } else {
            1.0
        };

        let mut poses = Vec::with_capacity(self.wins.len());
        self.last_poses.clear();
        for (w, target) in self.wins.iter().zip(lay.tiles.iter()) {
            let key = w.hwnd.0 as isize;
            let pose = if let Some(from) = anim.from_poses.get(&key) {
                TilePose {
                    x: lerp(from.x, target.x, pos_t),
                    y0: lerp(from.y0, target.y0, pos_t),
                    w: lerp(from.w, target.w, pos_t),
                    thumb_h: lerp(from.thumb_h, target.thumb_h, pos_t),
                    is_minimized: target.is_minimized,
                    tile_opacity: lerp(from.tile_opacity, 1.0, bg_t),
                    ui_opacity: lerp(from.ui_opacity, 1.0, ui_t),
                }
            } else {
                TilePose {
                    x: target.x,
                    y0: target.y0,
                    w: target.w,
                    thumb_h: target.thumb_h,
                    is_minimized: target.is_minimized,
                    tile_opacity: bg_t,
                    ui_opacity: ui_t,
                }
            };
            self.last_poses.insert(key, pose);
            poses.push(pose);
        }

        let visual = FrameVisual {
            backdrop_factor: lerp(anim.backdrop_from, anim.backdrop_to, bg_t),
            backdrop_zoom: lerp(anim.backdrop_zoom_from, 1.0, pos_t),
            selection_opacity: ui_t,
        };

        self.renderer
            .sync_thumbnails_poses(&self.wins, &poses, lay.title_h);
        self.renderer.render_poses(
            &self.wins,
            &poses,
            lay,
            self.selected_idx,
            self.hover,
            self.config.backdrop_alpha,
            self.metrics.dpi_scale,
            visual,
        );

        if raw_t >= 1.0 {
            self.anim = None;
        }
    }

    fn render_now(&mut self) {
        if self.anim.is_some() {
            self.step_animation_and_render();
            return;
        }
        if let Some(ref lay) = self.layout {
            self.last_poses.clear();
            for (w, t) in self.wins.iter().zip(lay.tiles.iter()) {
                self.last_poses.insert(
                    w.hwnd.0 as isize,
                    TilePose {
                        x: t.x,
                        y0: t.y0,
                        w: t.w,
                        thumb_h: t.thumb_h,
                        is_minimized: t.is_minimized,
                        tile_opacity: 1.0,
                        ui_opacity: 1.0,
                    },
                );
            }
            self.renderer.render(
                &self.wins,
                lay,
                self.selected_idx,
                self.hover,
                self.config.backdrop_alpha,
                self.metrics.dpi_scale,
            );
        }
    }

    fn select(&mut self, idx: usize) {
        if idx >= self.wins.len() {
            return;
        }
        let target = self.wins[idx].hwnd;
        let minimized = idx >= self.main_count;
        self.cancel(false);
        activate_window(target, minimized);
    }

    fn cancel(&mut self, reactivate: bool) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_STICKY);
        }
        let was_fg = unsafe { GetForegroundWindow() == self.hwnd };
        self.renderer.clear_thumbnails();
        if self.is_open {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.is_open = false;
        self.anim = None;
        self.last_poses.clear();
        set_overlay_open(false);
        self.hover = HoverTarget::None;
        self.layout = None;

        if !reactivate || !was_fg {
            return;
        }

        let back = if !self.prev_active.0.is_null()
            && self.wins.iter().any(|w| w.hwnd == self.prev_active)
            && is_window_alive(self.prev_active)
            && !is_window_minimized(self.prev_active)
        {
            Some(self.prev_active)
        } else if self.main_count > 0 && is_window_alive(self.wins[0].hwnd) {
            Some(self.wins[0].hwnd)
        } else {
            None
        };
        if let Some(h) = back {
            activate_window(h, false);
        }
    }

    fn handle_key(&mut self, action: KeyAction) {
        if !self.is_open || self.wins.is_empty() {
            return;
        }
        match action {
            KeyAction::CycleNext => {
                self.selected_idx = (self.selected_idx + 1) % self.wins.len();
                self.render_now();
            }
            KeyAction::CyclePrev => {
                self.selected_idx = (self.selected_idx + self.wins.len() - 1) % self.wins.len();
                self.render_now();
            }
            KeyAction::Left => self.move_selection(-1.0, 0.0),
            KeyAction::Right => self.move_selection(1.0, 0.0),
            KeyAction::Up => self.move_selection(0.0, -1.0),
            KeyAction::Down => self.move_selection(0.0, 1.0),
            KeyAction::Enter => self.select(self.selected_idx),
            KeyAction::Esc => self.cancel(true),
            KeyAction::Minimize => {
                let hwnd = self.wins[self.selected_idx].hwnd;
                self.minimize_win(hwnd);
            }
            KeyAction::ToggleLayout => {
                self.mode = self.mode.toggle();
                self.rebuild();
            }
        }
    }

    fn move_selection(&mut self, dx: f32, dy: f32) {
        let Some(ref lay) = self.layout else { return };
        if let Some(next) = move_dir(&lay.tiles, lay.title_h, self.selected_idx, dx, dy) {
            self.selected_idx = next;
            self.render_now();
        }
    }

    fn minimize_win(&mut self, hwnd: HWND) {
        if !self.is_open {
            return;
        }
        let Some(i) = self.wins.iter().position(|w| w.hwnd == hwnd) else {
            return;
        };
        if i >= self.main_count {
            return;
        }
        let sel_hwnd = self.wins[self.selected_idx].hwnd;
        minimize_window(hwnd);
        let mut w = self.wins.remove(i);
        w.is_minimized = true;
        self.main_count -= 1;
        self.wins.insert(self.main_count, w);

        self.selected_idx = if sel_hwnd != hwnd {
            self.wins
                .iter()
                .position(|x| x.hwnd == sel_hwnd)
                .unwrap_or(0)
        } else if self.main_count > 0 {
            i.min(self.main_count - 1)
        } else {
            0
        };
        self.rebuild();
    }

    fn close_win(&mut self, hwnd: HWND) {
        if !self.is_open {
            return;
        }
        let Some(i) = self.wins.iter().position(|w| w.hwnd == hwnd) else {
            return;
        };
        let sel_hwnd = self.wins[self.selected_idx].hwnd;
        close_window(hwnd);
        self.wins.remove(i);
        if i < self.main_count {
            self.main_count -= 1;
        }
        let now = Instant::now();
        self.closing.insert(
            hwnd.0 as isize,
            ClosingEntry {
                started: now,
                deadline: now + Duration::from_millis(5000),
            },
        );
        unsafe {
            SetTimer(self.hwnd, TIMER_CHECK_CLOSED, 200, None);
        }
        if self.wins.is_empty() {
            self.cancel(true);
            return;
        }
        self.selected_idx = if sel_hwnd != hwnd {
            self.wins
                .iter()
                .position(|x| x.hwnd == sel_hwnd)
                .unwrap_or(0)
        } else {
            i.min(self.wins.len() - 1)
        };
        self.rebuild();
    }

    fn closing_in_progress(&mut self) -> bool {
        let now = Instant::now();
        self.closing.retain(|_, e| now <= e.deadline);
        !self.closing.is_empty()
    }

    fn is_closing_dialog(&self, fg: HWND) -> bool {
        if fg.0.is_null() {
            return false;
        }
        let fg_key = fg.0 as isize;
        let owner_key = get_owner_window(fg).0 as isize;
        self.closing.contains_key(&fg_key) || self.closing.contains_key(&owner_key)
    }

    fn on_watch_sticky(&mut self) {
        if !self.is_open {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_STICKY);
            }
            return;
        }
        if self.menu_active {
            return;
        }
        let fg = unsafe { GetForegroundWindow() };
        if fg == self.hwnd {
            self.was_active = true;
            return;
        }
        if !self.was_active {
            return;
        }
        if self.closing_in_progress() {
            if !self.is_closing_dialog(fg) {
                activate_window(self.hwnd, false);
            }
            return;
        }
        self.cancel(false);
    }

    fn on_check_closed(&mut self) {
        let now = Instant::now();
        let keys: Vec<isize> = self.closing.keys().copied().collect();
        let fg = unsafe { GetForegroundWindow() };

        for key in keys {
            let hwnd = HWND(key as *mut core::ffi::c_void);
            if !is_window_alive_and_visible(hwnd) {
                if let Some(entry) = self.closing.get_mut(&key) {
                    let short = now + Duration::from_millis(600);
                    if entry.deadline > short {
                        entry.deadline = short;
                    }
                }
                continue;
            }
            let started = match self.closing.get(&key) {
                Some(e) => e.started,
                None => continue,
            };
            let asking = !is_window_enabled(hwnd) || self.is_closing_dialog(fg);
            if asking || now.duration_since(started) > Duration::from_millis(3000) {
                self.closing.remove(&key);
                if self.is_open || asking {
                    if self.is_open {
                        self.cancel(false);
                    }
                    activate_window(hwnd, false);
                }
            }
        }

        self.closing.retain(|_, e| now <= e.deadline);
        if self.closing.is_empty() {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_CHECK_CLOSED);
            }
        }
    }

    fn hit_test_button(&self, px: f32, py: f32) -> HoverTarget {
        let Some(ref lay) = self.layout else {
            return HoverTarget::None;
        };
        for (i, t) in lay.tiles.iter().enumerate() {
            let cr = t.close_btn_rect(lay.title_h, lay.gap, lay.btn_size);
            if px >= cr[0] && px < cr[2] && py >= cr[1] && py < cr[3] {
                return HoverTarget::Close(i);
            }
            if !t.is_minimized {
                let mr = t.min_btn_rect(lay.title_h, lay.gap, lay.btn_size);
                if px >= mr[0] && px < mr[2] && py >= mr[1] && py < mr[3] {
                    return HoverTarget::Minimize(i);
                }
            }
        }
        HoverTarget::None
    }

    fn on_mouse_move(&mut self, px: f32, py: f32) {
        if !self.is_open {
            return;
        }
        let target = self.hit_test_button(px, py);
        if target != self.hover {
            self.hover = target;
            self.render_now();
        }
    }

    fn on_lbutton_down(&mut self, px: f32, py: f32) {
        if !self.is_open {
            return;
        }
        self.swallow_up = false;
        match self.hit_test_button(px, py) {
            HoverTarget::Close(i) => {
                if let Some(w) = self.wins.get(i) {
                    let hwnd = w.hwnd;
                    self.swallow_up = true;
                    self.close_win(hwnd);
                }
            }
            HoverTarget::Minimize(i) => {
                if let Some(w) = self.wins.get(i) {
                    let hwnd = w.hwnd;
                    self.swallow_up = true;
                    self.minimize_win(hwnd);
                }
            }
            HoverTarget::None => {}
        }
    }

    fn on_lbutton_up(&mut self, px: f32, py: f32) {
        if self.swallow_up {
            self.swallow_up = false;
            return;
        }
        if !self.is_open {
            return;
        }
        let hit = self.layout.as_ref().and_then(|lay| {
            lay.tiles
                .iter()
                .position(|t| t.contains(px, py, lay.title_h))
        });
        if let Some(i) = hit {
            self.select(i);
        } else {
            self.cancel(true);
        }
    }

    fn exclude_process_from_list(&mut self, exe_name: &str) {
        if !self.config.add_excluded_process(exe_name) {
            return;
        }
        if !self.is_open {
            return;
        }
        let sel_hwnd = self.wins.get(self.selected_idx).map(|w| w.hwnd);
        let mut new_main = Vec::with_capacity(self.main_count);
        let mut new_mins = Vec::new();
        for (i, w) in self.wins.drain(..).enumerate() {
            let excluded = get_process_name(w.hwnd)
                .map(|n| self.config.exclude.matches_process(&n))
                .unwrap_or(false);
            if excluded {
                continue;
            }
            if i < self.main_count {
                new_main.push(w);
            } else {
                new_mins.push(w);
            }
        }
        self.main_count = new_main.len();
        new_main.extend(new_mins);
        self.wins = new_main;
        if self.wins.is_empty() {
            self.cancel(true);
            return;
        }
        self.selected_idx = sel_hwnd
            .and_then(|sh| self.wins.iter().position(|w| w.hwnd == sh))
            .unwrap_or(0)
            .min(self.wins.len() - 1);
        self.rebuild();
    }

    fn set_backdrop(&mut self, image: String, alpha: u8) {
        self.config.save_backdrop(image.clone(), alpha);
        self.renderer.set_backdrop_image(&image);
        if self.is_open {
            self.render_now();
        }
    }
}

fn mouse_xy(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let tcm = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if tcm != 0 && msg == tcm {
        with_app(|app| {
            if let Some(ref t) = app.tray {
                t.add_tray_icon();
            }
        });
        return LRESULT(0);
    }

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_DISPLAYCHANGE => {
            with_app(|app| app.on_display_change());
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            with_app(|app| {
                if app.is_open {
                    app.render_now();
                }
            });
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_APP_TOGGLE => {
            if wparam.0 == 1 {
                send_menu_mask_key();
            }
            with_app(|app| app.toggle());
            return LRESULT(0);
        }
        WM_APP_KEY => {
            if let Some(act) = KeyAction::from_usize(wparam.0) {
                with_app(|app| app.handle_key(act));
            }
            return LRESULT(0);
        }
        WM_APP_QUIT => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_APP_TRAY => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP {
                let (alpha, excluded) = with_app(|app| {
                    if app.config.reload_if_modified() {
                        app.apply_config_to_runtime();
                    }
                    (
                        app.config.backdrop_alpha,
                        app.config.exclude.processes.clone(),
                    )
                })
                .unwrap_or((170, Vec::new()));
                let cmd = TrayAndTaskbar::show_context_menu(hwnd, alpha, &excluded);
                if cmd != 0 {
                    let _ = PostMessageW(hwnd, WM_COMMAND, WPARAM(cmd), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                CMD_PICK_IMAGE => {
                    let cur = with_app(|app| app.config.backdrop_image.clone()).unwrap_or_default();
                    if let Some(path) = pick_backdrop_image(hwnd, &cur) {
                        with_app(|app| {
                            let alpha = app.config.backdrop_alpha;
                            app.set_backdrop(path, alpha);
                        });
                    }
                }
                CMD_CLEAR_IMAGE => {
                    with_app(|app| {
                        let alpha = app.config.backdrop_alpha;
                        app.set_backdrop(String::new(), alpha);
                    });
                }
                CMD_ALPHA_120 | CMD_ALPHA_170 | CMD_ALPHA_220 | CMD_ALPHA_255 => {
                    let alpha = match cmd {
                        CMD_ALPHA_120 => 120,
                        CMD_ALPHA_170 => 170,
                        CMD_ALPHA_220 => 220,
                        _ => 255,
                    };
                    with_app(|app| {
                        let img = app.config.backdrop_image.clone();
                        app.set_backdrop(img, alpha);
                    });
                }
                CMD_OPEN_INI => {
                    if let Some(path) = with_app(|app| app.config.ini_path.clone()) {
                        open_ini_file(&path);
                    }
                }
                CMD_EXIT => {
                    let _ = DestroyWindow(hwnd);
                }
                c if c >= CMD_REMOVE_EXCLUDE_BASE => {
                    let idx = c - CMD_REMOVE_EXCLUDE_BASE;
                    with_app(|app| {
                        app.config.remove_excluded_process(idx);
                    });
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let (px, py) = mouse_xy(lparam);
            let hit_exe = with_app(|app| {
                if !app.is_open {
                    return None;
                }
                let title_h = app.layout.as_ref()?.title_h;
                let idx = app
                    .layout
                    .as_ref()?
                    .tiles
                    .iter()
                    .position(|t| t.contains(px, py, title_h))?;
                let target_hwnd = app.wins.get(idx)?.hwnd;
                let exe = get_process_name(target_hwnd)?;
                app.menu_active = true;
                Some(exe)
            })
            .flatten();
            if let Some(exe) = hit_exe {
                let confirmed = TrayAndTaskbar::show_tile_context_menu(hwnd, &exe);
                with_app(|app| {
                    app.menu_active = false;
                    if confirmed {
                        app.exclude_process_from_list(&exe);
                    }
                });
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let (px, py) = mouse_xy(lparam);
            with_app(|app| app.on_mouse_move(px, py));
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let (px, py) = mouse_xy(lparam);
            with_app(|app| app.on_lbutton_down(px, py));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let (px, py) = mouse_xy(lparam);
            with_app(|app| app.on_lbutton_up(px, py));
            return LRESULT(0);
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_STICKY => {
                    with_app(|app| app.on_watch_sticky());
                }
                TIMER_CHECK_CLOSED => {
                    with_app(|app| app.on_check_closed());
                }
                TIMER_PREWARM => {
                    let _ = KillTimer(hwnd, TIMER_PREWARM);
                    with_app(|app| app.prewarm());
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn bench_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn run_benchmark(config: Config, hinstance: HINSTANCE) {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    let class_w = to_wide("WinPose_Bench");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(bench_wnd_proc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_w.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }
    let metrics = get_screen_metrics();
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(class_w.as_ptr()),
            WS_POPUP,
            metrics.vx,
            metrics.vy,
            metrics.vw,
            metrics.vh,
            None,
            None,
            hinstance,
            None,
        )
        .expect("CreateWindowExW failed")
    };

    let t_init = Instant::now();
    let mut renderer =
        Renderer::new(hwnd, metrics.vw as u32, metrics.vh as u32).expect("Renderer::new failed");
    let init_ms = t_init.elapsed().as_secs_f64() * 1000.0;

    let t_bg = Instant::now();
    if !config.backdrop_image.is_empty() {
        renderer.set_backdrop_image(&config.backdrop_image);
    }
    let bg_ms = t_bg.elapsed().as_secs_f64() * 1000.0;

    let (main, mins) = enumerate_windows(&[hwnd], &config.exclude);
    let main_count = main.len();
    let mut pre_wins = main;
    pre_wins.extend(mins);
    let t_pre = Instant::now();
    renderer.prewarm_icons(&pre_wins, metrics.dpi_scale);
    if !pre_wins.is_empty() {
        let lay = compute_layout(
            LayoutMode::Expose,
            &pre_wins,
            main_count,
            &metrics,
            config.tile_width,
        );
        renderer.render(
            &pre_wins,
            &lay,
            0,
            HoverTarget::None,
            config.backdrop_alpha,
            metrics.dpi_scale,
        );
    }
    let pre_ms = t_pre.elapsed().as_secs_f64() * 1000.0;

    println!(
        "Init: {init_ms:.2}ms | Backdrop load ({}): {bg_ms:.2}ms | Prewarm (icons+d2d, {} wins): {pre_ms:.2}ms",
        if config.backdrop_image.is_empty() { "none" } else { "image" },
        pre_wins.len()
    );

    for run in 1..=5 {
        let t0 = Instant::now();
        let (main, mins) = enumerate_windows(&[hwnd], &config.exclude);
        let t1 = Instant::now();
        let main_count = main.len();
        let mut wins = main;
        wins.extend(mins);
        let lay = compute_layout(
            LayoutMode::Expose,
            &wins,
            main_count,
            &metrics,
            config.tile_width,
        );
        let t2 = Instant::now();
        renderer.render(
            &wins,
            &lay,
            0,
            HoverTarget::None,
            config.backdrop_alpha,
            metrics.dpi_scale,
        );
        let t3 = Instant::now();
        renderer.sync_thumbnails(&wins, &lay);
        let t4 = Instant::now();
        renderer.clear_thumbnails();
        println!(
            "Run #{run}: total={:.2}ms (enum={:.2}ms, layout={:.3}ms, d2d_render={:.2}ms, dwm_thumbs={:.2}ms, wins={})",
            (t4 - t0).as_secs_f64() * 1000.0,
            (t1 - t0).as_secs_f64() * 1000.0,
            (t2 - t1).as_secs_f64() * 1000.0,
            (t3 - t2).as_secs_f64() * 1000.0,
            (t4 - t3).as_secs_f64() * 1000.0,
            wins.len()
        );
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_show = args.iter().any(|a| a.eq_ignore_ascii_case("show"));
    let is_bench = args.iter().any(|a| a == "--bench");
    let debug_timing =
        args.iter().any(|a| a == "--debug-timing") || std::env::var_os("WINPOSE_TIMING").is_some();

    if debug_timing {
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
    let config = Config::load();

    if is_bench {
        run_benchmark(config, hinstance);
        unsafe { CoUninitialize() };
        return;
    }

    let class_w = to_wide(OVERLAY_CLASS);
    if let Ok(existing) = unsafe { FindWindowW(PCWSTR(class_w.as_ptr()), PCWSTR::null()) } {
        if !existing.0.is_null() {
            if is_show {
                unsafe {
                    let _ = PostMessageW(existing, WM_APP_TOGGLE, WPARAM(0), LPARAM(0));
                }
                unsafe { CoUninitialize() };
                return;
            } else {
                unsafe {
                    let _ = PostMessageW(existing, WM_APP_QUIT, WPARAM(0), LPARAM(0));
                }
                for _ in 0..20 {
                    std::thread::sleep(Duration::from_millis(25));
                    if !is_window_alive(existing) {
                        break;
                    }
                }
            }
        }
    }

    let wc = WNDCLASSW {
        lpfnWndProc: Some(overlay_wnd_proc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: PCWSTR(class_w.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let metrics = get_screen_metrics();
    let title_w = to_wide("WinPose");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_POPUP,
            metrics.vx,
            metrics.vy,
            metrics.vw,
            metrics.vh,
            None,
            None,
            hinstance,
            None,
        )
        .expect("CreateWindowExW failed")
    };

    let renderer =
        Renderer::new(hwnd, metrics.vw as u32, metrics.vh as u32).expect("Renderer::new failed");
    let tray = TrayAndTaskbar::create(
        hinstance,
        hwnd,
        config.ico_path.as_deref(),
        config.show_taskbar_button,
    )
    .ok();
    if let Some(ref t) = tray {
        TASKBAR_CREATED_MSG.store(t.taskbar_created_msg, Ordering::SeqCst);
    }

    update_mouse_back_config(config.mouse_back_button, config.mouse_back_exclude.clone());
    let default_layout = config.default_layout;

    let state = AppState {
        hwnd,
        config,
        renderer,
        tray,
        mode: default_layout,
        is_open: false,
        was_active: false,
        prev_active: HWND::default(),
        wins: Vec::new(),
        main_count: 0,
        selected_idx: 0,
        layout: None,
        last_poses: HashMap::new(),
        anim: None,
        metrics,
        hover: HoverTarget::None,
        swallow_up: false,
        closing: HashMap::new(),
        busy: false,
        menu_active: false,
        debug_timing,
    };

    APP.with(|cell| {
        *cell.borrow_mut() = Some(state);
    });

    let _hooks = Hooks::install(hinstance, hwnd).expect("Failed to install global hooks");

    unsafe {
        if is_show {
            let _ = PostMessageW(hwnd, WM_APP_TOGGLE, WPARAM(0), LPARAM(0));
        } else {
            SetTimer(hwnd, TIMER_PREWARM, 300, None);
        }

        let mut msg = MSG::default();
        loop {
            let animating = with_app(|app| app.is_animating()).unwrap_or(false);
            if animating {
                let mut quit = false;
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        quit = true;
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if quit {
                    break;
                }
                let still = with_app(|app| {
                    if app.is_animating() {
                        app.step_animation_and_render();
                    }
                    app.is_animating()
                })
                .unwrap_or(false);
                if still {
                    let _ = DwmFlush();
                }
            } else {
                if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    APP.with(|cell| {
        *cell.borrow_mut() = None;
    });
    unsafe { CoUninitialize() };
}
