use std::collections::{HashMap, HashSet};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, ID2D1RenderTarget};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeMedianCut,
};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetClassLongPtrW, PrivateExtractIconsW, SendMessageTimeoutW, GCLP_HICON,
    GCLP_HICONSM, HICON, ICON_BIG, ICON_SMALL, ICON_SMALL2, SMTO_ABORTIFHUNG, WM_GETICON,
};

use crate::config::to_wide;
use crate::windows_enum::get_process_path;

pub struct IconCache {
    wic: IWICImagingFactory,
    /// `(hwnd, big) -> Option<ID2D1Bitmap>`
    cache: HashMap<(isize, bool), Option<ID2D1Bitmap>>,
}

impl IconCache {
    pub fn new(wic: IWICImagingFactory) -> Self {
        Self {
            wic,
            cache: HashMap::with_capacity(64),
        }
    }

    pub fn clear(&mut self) {
        self.cache.clear();
    }

    pub fn prune(&mut self, alive_hwnds: &HashSet<isize>) {
        self.cache.retain(|(h, _), _| alive_hwnds.contains(h));
    }

    pub fn get_or_load(
        &mut self,
        rt: &ID2D1RenderTarget,
        hwnd: HWND,
        big: bool,
        desired_px: u32,
    ) -> Option<&ID2D1Bitmap> {
        let key = (hwnd.0 as isize, big);
        if !self.cache.contains_key(&key) {
            let bmp = self.load_icon_bitmap(rt, hwnd, big, desired_px);
            self.cache.insert(key, bmp);
        }
        self.cache.get(&key).and_then(|o| o.as_ref())
    }

    fn load_icon_bitmap(
        &self,
        rt: &ID2D1RenderTarget,
        hwnd: HWND,
        big: bool,
        desired_px: u32,
    ) -> Option<ID2D1Bitmap> {
        if big {
            if let Some(bmp) = self.load_from_exe(rt, hwnd, desired_px.max(48)) {
                return Some(bmp);
            }
            if let Some(hicon) = get_window_icon(hwnd) {
                if let Some(bmp) = self.hicon_to_d2d_bitmap(rt, hicon) {
                    return Some(bmp);
                }
            }
        } else {
            if let Some(hicon) = get_window_icon(hwnd) {
                if let Some(bmp) = self.hicon_to_d2d_bitmap(rt, hicon) {
                    return Some(bmp);
                }
            }
            if let Some(bmp) = self.load_from_exe(rt, hwnd, desired_px.max(32)) {
                return Some(bmp);
            }
        }
        None
    }

    fn load_from_exe(
        &self,
        rt: &ID2D1RenderTarget,
        hwnd: HWND,
        size: u32,
    ) -> Option<ID2D1Bitmap> {
        let path = get_process_path(hwnd)?;
        let wide = to_wide(&path);
        let mut hicon = HICON::default();

        if wide.len() <= 260 {
            let mut fixed = [0u16; 260];
            fixed[..wide.len()].copy_from_slice(&wide);
            let mut icons = [HICON::default()];
            let mut icon_id = 0u32;
            let count = unsafe {
                PrivateExtractIconsW(
                    &fixed,
                    0,
                    size as i32,
                    size as i32,
                    Some(&mut icons),
                    Some(&mut icon_id),
                    0,
                )
            };
            if count > 0 && count != u32::MAX && !icons[0].is_invalid() {
                hicon = icons[0];
            }
        }

        if hicon.is_invalid() {
            let mut large = HICON::default();
            let count =
                unsafe { ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut large), None, 1) };
            if count > 0 && !large.is_invalid() {
                hicon = large;
            }
        }

        if hicon.is_invalid() {
            return None;
        }
        let bmp = self.hicon_to_d2d_bitmap(rt, hicon);
        unsafe {
            let _ = DestroyIcon(hicon);
        }
        bmp
    }

    fn hicon_to_d2d_bitmap(&self, rt: &ID2D1RenderTarget, hicon: HICON) -> Option<ID2D1Bitmap> {
        unsafe {
            let wic_bmp = self.wic.CreateBitmapFromHICON(hicon).ok()?;
            let converter = self.wic.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &wic_bmp,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeMedianCut,
                )
                .ok()?;
            rt.CreateBitmapFromWicBitmap(&converter, None).ok()
        }
    }
}

fn get_window_icon(hwnd: HWND) -> Option<HICON> {
    unsafe {
        for wp in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            let mut result: usize = 0;
            let ok = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(wp as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                30,
                Some(&mut result),
            );
            if ok.0 != 0 && result != 0 {
                return Some(HICON(result as *mut core::ffi::c_void));
            }
        }
        for idx in [GCLP_HICON, GCLP_HICONSM] {
            let h = GetClassLongPtrW(hwnd, idx);
            if h != 0 {
                return Some(HICON(h as *mut core::ffi::c_void));
            }
        }
    }
    None
}
