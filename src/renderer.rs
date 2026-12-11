use std::collections::{HashMap, HashSet};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{GENERIC_READ, HWND, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail,
    DwmSetWindowAttribute, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWMWA_TRANSITIONS_FORCEDISABLED, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Controls::MARGINS;

use crate::config::to_wide;
use crate::i18n::tr;
use crate::icons::IconCache;
use crate::layout::LayoutResult;
use crate::windows_enum::WindowInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverTarget {
    None,
    Close(usize),
    Minimize(usize),
}

#[derive(Debug, Clone, Copy)]
pub struct TilePose {
    pub x: f32,
    pub y0: f32,
    pub w: f32,
    pub thumb_h: f32,
    pub is_minimized: bool,
    pub tile_opacity: f32,
    pub ui_opacity: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameVisual {
    pub backdrop_factor: f32,
    pub backdrop_zoom: f32,
    pub selection_opacity: f32,
}

impl Default for FrameVisual {
    fn default() -> Self {
        Self {
            backdrop_factor: 1.0,
            backdrop_zoom: 1.0,
            selection_opacity: 1.0,
        }
    }
}

struct Brushes {
    accent: ID2D1SolidColorBrush,
    card: ID2D1SolidColorBrush,
    shade: ID2D1SolidColorBrush,
    hover: ID2D1SolidColorBrush,
    close_hover: ID2D1SolidColorBrush,
    text_white: ID2D1SolidColorBrush,
    text_muted: ID2D1SolidColorBrush,
    icon_btn: ID2D1SolidColorBrush,
    black_dim: ID2D1SolidColorBrush,
}

struct ThumbEntry {
    id: isize,
    src_w: i32,
    src_h: i32,
}

pub struct Renderer {
    hwnd: HWND,
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    wic: IWICImagingFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    brushes: Option<Brushes>,
    title_format: Option<IDWriteTextFormat>,
    title_format_scale: f32,
    icons: IconCache,
    backdrop_bmp: Option<ID2D1Bitmap>,
    backdrop_path: String,
    width: u32,
    height: u32,
    thumbs: HashMap<isize, ThumbEntry>,
}

fn color_rgb(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

impl Renderer {
    pub fn new(hwnd: HWND, width: u32, height: u32) -> windows::core::Result<Self> {
        unsafe {
            let disable: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &disable as *const i32 as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let icons = IconCache::new(wic.clone());

            let mut renderer = Self {
                hwnd,
                d2d_factory,
                dwrite_factory,
                wic,
                rt: None,
                brushes: None,
                title_format: None,
                title_format_scale: 0.0,
                icons,
                backdrop_bmp: None,
                backdrop_path: String::new(),
                width: width.max(1),
                height: height.max(1),
                thumbs: HashMap::with_capacity(24),
            };
            renderer.ensure_target()?;
            Ok(renderer)
        }
    }

    fn ensure_target(&mut self) -> windows::core::Result<()> {
        if self.rt.is_some() {
            return Ok(());
        }
        unsafe {
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U {
                    width: self.width,
                    height: self.height,
                },
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
            };
            let rt = self
                .d2d_factory
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            let rt_base: ID2D1RenderTarget = rt.cast()?;

            let brushes = Brushes {
                accent: rt_base.CreateSolidColorBrush(&color_rgb(0x00, 0x78, 0xD4, 1.0), None)?,
                card: rt_base.CreateSolidColorBrush(&color_rgb(0x2B, 0x2B, 0x2B, 1.0), None)?,
                shade: rt_base.CreateSolidColorBrush(&color_rgb(0x1C, 0x1C, 0x1C, 1.0), None)?,
                hover: rt_base.CreateSolidColorBrush(&color_rgb(0x45, 0x45, 0x45, 1.0), None)?,
                close_hover: rt_base.CreateSolidColorBrush(&color_rgb(0xC4, 0x2B, 0x1C, 1.0), None)?,
                text_white: rt_base.CreateSolidColorBrush(&color_rgb(0xFF, 0xFF, 0xFF, 1.0), None)?,
                text_muted: rt_base.CreateSolidColorBrush(&color_rgb(0xA0, 0xA0, 0xA0, 1.0), None)?,
                icon_btn: rt_base.CreateSolidColorBrush(&color_rgb(0xC8, 0xC8, 0xC8, 1.0), None)?,
                black_dim: rt_base.CreateSolidColorBrush(&color_rgb(0x00, 0x00, 0x00, 1.0), None)?,
            };

            self.rt = Some(rt);
            self.brushes = Some(brushes);
            self.icons.clear();

            if !self.backdrop_path.is_empty() {
                let p = self.backdrop_path.clone();
                self.load_backdrop_internal(&p);
            }
        }
        Ok(())
    }

    fn discard_device_resources(&mut self) {
        self.rt = None;
        self.brushes = None;
        self.backdrop_bmp = None;
        self.icons.clear();
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.width == w && self.height == h {
            return;
        }
        self.width = w;
        self.height = h;
        if let Some(ref rt) = self.rt {
            let _ = unsafe {
                rt.Resize(&D2D_SIZE_U {
                    width: w,
                    height: h,
                })
            };
        }
        if !self.backdrop_path.is_empty() {
            let p = self.backdrop_path.clone();
            self.load_backdrop_internal(&p);
        }
    }

    pub fn set_backdrop_image(&mut self, path: &str) {
        if self.backdrop_path == path && (path.is_empty() || self.backdrop_bmp.is_some()) {
            return;
        }
        self.backdrop_path = path.to_string();
        self.backdrop_bmp = None;
        if !path.is_empty() {
            let _ = self.ensure_target();
            self.load_backdrop_internal(path);
        }
    }

    fn load_backdrop_internal(&mut self, path: &str) {
        self.backdrop_bmp = None;
        let Some(ref rt) = self.rt else { return };
        let wide = to_wide(path);
        unsafe {
            let Ok(decoder) = self.wic.CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            ) else {
                return;
            };
            let Ok(frame) = decoder.GetFrame(0) else {
                return;
            };
            let mut iw = 0u32;
            let mut ih = 0u32;
            if frame.GetSize(&mut iw, &mut ih).is_err() || iw == 0 || ih == 0 {
                return;
            }
            let vw = self.width as f64;
            let vh = self.height as f64;
            let scale = (vw / iw as f64).max(vh / ih as f64);
            let pw = (iw as f64 * scale).ceil().max(vw) as u32;
            let ph = (ih as f64 * scale).ceil().max(vh) as u32;

            let Ok(scaler) = self.wic.CreateBitmapScaler() else {
                return;
            };
            if scaler
                .Initialize(&frame, pw, ph, WICBitmapInterpolationModeFant)
                .is_err()
            {
                return;
            }
            let Ok(clipper) = self.wic.CreateBitmapClipper() else {
                return;
            };
            let clip_rect = windows::Win32::Graphics::Imaging::WICRect {
                X: ((pw.saturating_sub(self.width)) / 2) as i32,
                Y: ((ph.saturating_sub(self.height)) / 2) as i32,
                Width: self.width as i32,
                Height: self.height as i32,
            };
            if clipper.Initialize(&scaler, &clip_rect).is_err() {
                return;
            }
            let Ok(converter) = self.wic.CreateFormatConverter() else {
                return;
            };
            if converter
                .Initialize(
                    &clipper,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeMedianCut,
                )
                .is_err()
            {
                return;
            }
            let rt_base: ID2D1RenderTarget = rt.cast().unwrap();
            if let Ok(bmp) = rt_base.CreateBitmapFromWicBitmap(&converter, None) {
                self.backdrop_bmp = Some(bmp);
            }
        }
    }

    fn ensure_title_format(&mut self, dpi_scale: f32) {
        if self.title_format.is_some() && (self.title_format_scale - dpi_scale).abs() < 0.01 {
            return;
        }
        unsafe {
            let s = tr();
            let font_name = to_wide(s.title_font);
            let locale = to_wide(s.font_locale);
            let font_size = (10.0 * 96.0 / 72.0) * dpi_scale;
            if let Ok(fmt) = self.dwrite_factory.CreateTextFormat(
                PCWSTR(font_name.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                PCWSTR(locale.as_ptr()),
            ) {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if let Ok(ellipsis) = self.dwrite_factory.CreateEllipsisTrimmingSign(&fmt) {
                    let trimming = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    let _ = fmt.SetTrimming(&trimming, &ellipsis);
                }
                self.title_format = Some(fmt);
                self.title_format_scale = dpi_scale;
            }
        }
    }

    pub fn prewarm_icons(&mut self, wins: &[WindowInfo], dpi_scale: f32) {
        if self.ensure_target().is_err() {
            return;
        }
        let Some(ref rt) = self.rt else { return };
        let rt_base: ID2D1RenderTarget = rt.cast().unwrap();
        let icon_s = (16.0 * dpi_scale).round().max(16.0) as u32;
        let big_s = (48.0 * dpi_scale).round().max(48.0) as u32;
        for w in wins {
            let _ = self.icons.get_or_load(&rt_base, w.hwnd, false, icon_s);
            if w.is_minimized {
                let _ = self.icons.get_or_load(&rt_base, w.hwnd, true, big_s);
            }
        }
    }

    pub fn prune_icons(&mut self, wins: &[WindowInfo]) {
        let alive: HashSet<isize> = wins.iter().map(|w| w.hwnd.0 as isize).collect();
        self.icons.prune(&alive);
    }

    pub fn sync_thumbnails(&mut self, wins: &[WindowInfo], layout: &LayoutResult) {
        let poses: Vec<TilePose> = layout
            .tiles
            .iter()
            .map(|t| TilePose {
                x: t.x,
                y0: t.y0,
                w: t.w,
                thumb_h: t.thumb_h,
                is_minimized: t.is_minimized,
                tile_opacity: 1.0,
                ui_opacity: 1.0,
            })
            .collect();
        self.sync_thumbnails_poses(wins, &poses, layout.title_h);
    }

    pub fn sync_thumbnails_poses(&mut self, wins: &[WindowInfo], poses: &[TilePose], title_h: f32) {
        let mut needed: HashSet<isize> = HashSet::with_capacity(wins.len());
        for (w, p) in wins.iter().zip(poses.iter()) {
            if !p.is_minimized {
                needed.insert(w.hwnd.0 as isize);
            }
        }

        // Register back-to-front so foreground windows stay on top during transitions
        for (w, p) in wins.iter().zip(poses.iter()).rev() {
            if p.is_minimized {
                continue;
            }
            let key = w.hwnd.0 as isize;
            let entry = if let Some(existing) = self.thumbs.get(&key) {
                (existing.id, existing.src_w, existing.src_h)
            } else {
                match unsafe { DwmRegisterThumbnail(self.hwnd, w.hwnd) } {
                    Ok(id) if id != 0 => {
                        let (sw, sh) = match unsafe { DwmQueryThumbnailSourceSize(id) } {
                            Ok(SIZE { cx, cy }) => (cx, cy),
                            Err(_) => (0, 0),
                        };
                        self.thumbs.insert(
                            key,
                            ThumbEntry {
                                id,
                                src_w: sw,
                                src_h: sh,
                            },
                        );
                        (id, sw, sh)
                    }
                    _ => continue,
                }
            };

            let (thumb_id, sw, sh) = entry;
            let x = p.x;
            let y = p.y0 + title_h;
            let tile_w = p.w.max(1.0);
            let thumb_h = p.thumb_h.max(1.0);
            let (mut fx, mut fy, mut fw, mut fh) = (x, y, tile_w, thumb_h);

            if sw > 0 && sh > 0 {
                let k = (tile_w / sw as f32).min(thumb_h / sh as f32);
                fw = (sw as f32 * k).round().max(1.0);
                fh = (sh as f32 * k).round().max(1.0);
                fx = x + ((tile_w - fw) * 0.5).floor();
                fy = y + ((thumb_h - fh) * 0.5).floor();
            }

            let op = (p.tile_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                rcDestination: RECT {
                    left: fx.round() as i32,
                    top: fy.round() as i32,
                    right: (fx + fw).round() as i32,
                    bottom: (fy + fh).round() as i32,
                },
                opacity: op,
                fVisible: (op > 0).into(),
                ..Default::default()
            };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(thumb_id, &props);
            }
        }

        let to_remove: Vec<(isize, isize)> = self
            .thumbs
            .iter()
            .filter(|(k, _)| !needed.contains(k))
            .map(|(&k, v)| (k, v.id))
            .collect();
        for (k, id) in to_remove {
            unsafe {
                let _ = DwmUnregisterThumbnail(id);
            }
            self.thumbs.remove(&k);
        }
    }

    pub fn clear_thumbnails(&mut self) {
        for (_, entry) in self.thumbs.drain() {
            unsafe {
                let _ = DwmUnregisterThumbnail(entry.id);
            }
        }
    }

    pub fn render(
        &mut self,
        wins: &[WindowInfo],
        layout: &LayoutResult,
        selected_idx: usize,
        hover: HoverTarget,
        backdrop_alpha: u8,
        dpi_scale: f32,
    ) {
        let poses: Vec<TilePose> = layout
            .tiles
            .iter()
            .map(|t| TilePose {
                x: t.x,
                y0: t.y0,
                w: t.w,
                thumb_h: t.thumb_h,
                is_minimized: t.is_minimized,
                tile_opacity: 1.0,
                ui_opacity: 1.0,
            })
            .collect();
        self.render_poses(
            wins,
            &poses,
            layout,
            selected_idx,
            hover,
            backdrop_alpha,
            dpi_scale,
            FrameVisual::default(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_poses(
        &mut self,
        wins: &[WindowInfo],
        poses: &[TilePose],
        layout: &LayoutResult,
        selected_idx: usize,
        hover: HoverTarget,
        backdrop_alpha: u8,
        dpi_scale: f32,
        visual: FrameVisual,
    ) {
        if self.ensure_target().is_err() {
            return;
        }
        self.ensure_title_format(dpi_scale);

        {
            let Some(ref rt) = self.rt else { return };
            let rt_base: ID2D1RenderTarget = rt.cast().unwrap();
            let icon_px = layout.icon_size.round().max(16.0) as u32;
            let big_px = (48.0 * dpi_scale).round().max(32.0) as u32;
            for (w, p) in wins.iter().zip(poses.iter()) {
                let _ = self.icons.get_or_load(&rt_base, w.hwnd, false, icon_px);
                if p.is_minimized {
                    let _ = self.icons.get_or_load(&rt_base, w.hwnd, true, big_px);
                }
            }
        }

        let Some(ref rt_hwnd) = self.rt else { return };
        let Some(ref brushes) = self.brushes else { return };
        let rt: ID2D1RenderTarget = rt_hwnd.cast().unwrap();

        let alpha_f = ((backdrop_alpha as f32) / 255.0) * visual.backdrop_factor.clamp(0.0, 1.0);
        let vw = self.width as f32;
        let vh = self.height as f32;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            if alpha_f > 0.001 {
                let full_rect = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: vw,
                    bottom: vh,
                };
                if let Some(ref bmp) = self.backdrop_bmp {
                    let zoom = visual.backdrop_zoom.max(1.0);
                    let src_w = vw / zoom;
                    let src_h = vh / zoom;
                    let src_x = (vw - src_w) * 0.5;
                    let src_y = (vh - src_h) * 0.5;
                    let src_rect = D2D_RECT_F {
                        left: src_x,
                        top: src_y,
                        right: src_x + src_w,
                        bottom: src_y + src_h,
                    };
                    rt.DrawBitmap(
                        bmp,
                        Some(&full_rect),
                        alpha_f,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        Some(&src_rect),
                    );
                } else {
                    brushes.black_dim.SetOpacity(alpha_f);
                    rt.FillRectangle(&full_rect, &brushes.black_dim);
                }
            }

            let title_h = layout.title_h;
            let gap = layout.gap;
            let row_h = title_h - gap;
            let btn = layout.btn_size;
            let icon_s = layout.icon_size;
            let b = layout.border;
            let rt_base = rt.clone();

            for (i, (w, p)) in wins.iter().zip(poses.iter()).enumerate().rev() {
                let tile_op = p.tile_opacity.clamp(0.0, 1.0);
                let ui_op = p.ui_opacity.clamp(0.0, 1.0);
                if tile_op <= 0.001 && ui_op <= 0.001 {
                    continue;
                }

                let x = p.x;
                let y0 = p.y0;
                let tile_w = p.w.max(1.0);
                let y = y0 + title_h;
                let thumb_h = p.thumb_h.max(1.0);

                if tile_op > 0.001 {
                    brushes.shade.SetOpacity(tile_op);
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: x,
                            top: y,
                            right: x + tile_w,
                            bottom: y + thumb_h,
                        },
                        &brushes.shade,
                    );
                }

                if ui_op > 0.001 {
                    brushes.card.SetOpacity(ui_op);
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: x,
                            top: y0,
                            right: x + tile_w,
                            bottom: y0 + row_h,
                        },
                        &brushes.card,
                    );

                    if tile_w >= icon_s + gap * 2.0 {
                        if let Some(bmp) =
                            self.icons.get_or_load(&rt_base, w.hwnd, false, icon_s as u32)
                        {
                            let ix = x + gap;
                            let iy = y0 + ((row_h - icon_s) * 0.5).floor();
                            rt.DrawBitmap(
                                bmp,
                                Some(&D2D_RECT_F {
                                    left: ix,
                                    top: iy,
                                    right: ix + icon_s,
                                    bottom: iy + icon_s,
                                }),
                                ui_op,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        }
                    }

                    let tx = x + gap + icon_s + gap;
                    let btn_count = if p.is_minimized { 1.0 } else { 2.0 };
                    let tw = (tile_w - (tx - x) - btn_count * btn - gap).max(1.0);
                    if let Some(ref fmt) = self.title_format {
                        let wide: Vec<u16> = w.title.encode_utf16().collect();
                        let brush = if p.is_minimized {
                            brushes.text_muted.SetOpacity(ui_op);
                            &brushes.text_muted
                        } else {
                            brushes.text_white.SetOpacity(ui_op);
                            &brushes.text_white
                        };
                        rt.DrawText(
                            &wide,
                            fmt,
                            &D2D_RECT_F {
                                left: tx,
                                top: y0,
                                right: tx + tw,
                                bottom: y0 + row_h,
                            },
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }

                    let close_x = x + tile_w - btn;
                    let btn_y = y0 + ((row_h - btn) * 0.5).floor();
                    let close_hovered = hover == HoverTarget::Close(i);
                    if close_hovered {
                        brushes.close_hover.SetOpacity(ui_op);
                        rt.FillRectangle(
                            &D2D_RECT_F {
                                left: close_x,
                                top: btn_y,
                                right: close_x + btn,
                                bottom: btn_y + btn,
                            },
                            &brushes.close_hover,
                        );
                    }
                    let close_brush = if close_hovered {
                        brushes.text_white.SetOpacity(ui_op);
                        &brushes.text_white
                    } else {
                        brushes.icon_btn.SetOpacity(ui_op);
                        &brushes.icon_btn
                    };
                    let cx = close_x + btn * 0.5;
                    let cy = btn_y + btn * 0.5;
                    let arm = (4.5 * dpi_scale).round();
                    let stroke = (1.25 * dpi_scale).max(1.0);
                    rt.DrawLine(
                        D2D_POINT_2F { x: cx - arm, y: cy - arm },
                        D2D_POINT_2F { x: cx + arm, y: cy + arm },
                        close_brush,
                        stroke,
                        None,
                    );
                    rt.DrawLine(
                        D2D_POINT_2F { x: cx + arm, y: cy - arm },
                        D2D_POINT_2F { x: cx - arm, y: cy + arm },
                        close_brush,
                        stroke,
                        None,
                    );

                    if !p.is_minimized {
                        let min_x = close_x - btn;
                        let min_hovered = hover == HoverTarget::Minimize(i);
                        if min_hovered {
                            brushes.hover.SetOpacity(ui_op);
                            rt.FillRectangle(
                                &D2D_RECT_F {
                                    left: min_x,
                                    top: btn_y,
                                    right: min_x + btn,
                                    bottom: btn_y + btn,
                                },
                                &brushes.hover,
                            );
                        }
                        let min_brush = if min_hovered {
                            brushes.text_white.SetOpacity(ui_op);
                            &brushes.text_white
                        } else {
                            brushes.icon_btn.SetOpacity(ui_op);
                            &brushes.icon_btn
                        };
                        let mx = min_x + btn * 0.5;
                        let my = (btn_y + btn * 0.5).floor() + 0.5;
                        let half_w = (5.0 * dpi_scale).round();
                        rt.DrawLine(
                            D2D_POINT_2F { x: mx - half_w, y: my },
                            D2D_POINT_2F { x: mx + half_w, y: my },
                            min_brush,
                            stroke,
                            None,
                        );
                    }
                }

                if p.is_minimized && tile_op > 0.001 {
                    let big_s = (48.0 * dpi_scale).round().min(thumb_h - 2.0 * b).max(16.0);
                    if let Some(bmp) = self.icons.get_or_load(&rt_base, w.hwnd, true, big_s as u32)
                    {
                        let bx = x + ((tile_w - big_s) * 0.5).floor();
                        let by = y + ((thumb_h - big_s) * 0.5).floor();
                        rt.DrawBitmap(
                            bmp,
                            Some(&D2D_RECT_F {
                                left: bx,
                                top: by,
                                right: bx + big_s,
                                bottom: by + big_s,
                            }),
                            tile_op,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                }
            }

            let sel_op = visual.selection_opacity.clamp(0.0, 1.0);
            if sel_op > 0.001 {
                if let Some(p) = poses.get(selected_idx) {
                    let x = p.x;
                    let y = p.y0 + title_h;
                    let w = p.w.max(1.0);
                    let h = p.thumb_h.max(1.0);
                    brushes.accent.SetOpacity(sel_op);
                    let rects = [
                        D2D_RECT_F { left: x - b, top: y - b, right: x + w + b, bottom: y },
                        D2D_RECT_F { left: x - b, top: y + h, right: x + w + b, bottom: y + h + b },
                        D2D_RECT_F { left: x - b, top: y, right: x, bottom: y + h },
                        D2D_RECT_F { left: x + w, top: y, right: x + w + b, bottom: y + h },
                    ];
                    for r in &rects {
                        rt.FillRectangle(r, &brushes.accent);
                    }
                }
            }

            if rt.EndDraw(None, None).is_err() {
                self.discard_device_resources();
            }
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.clear_thumbnails();
    }
}
