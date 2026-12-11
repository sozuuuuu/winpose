use crate::windows_enum::WindowInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    Expose,
    Grid,
}

impl LayoutMode {
    pub fn toggle(self) -> Self {
        match self {
            LayoutMode::Expose => LayoutMode::Grid,
            LayoutMode::Grid => LayoutMode::Expose,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ScreenMetrics {
    pub vx: i32,
    pub vy: i32,
    pub vw: i32,
    pub vh: i32,
    pub work_l: i32,
    pub work_t: i32,
    pub work_r: i32,
    pub work_b: i32,
    pub dpi_scale: f32,
}

/// Tile placement in overlay client coordinates (origin = virtual screen top-left `(vx, vy)`).
#[derive(Debug, Clone, Copy)]
pub struct TileLayout {
    pub x: f32,
    pub y0: f32,
    pub w: f32,
    pub thumb_h: f32,
    pub is_minimized: bool,
}

impl TileLayout {
    pub fn contains(&self, px: f32, py: f32, title_h: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y0 && py < self.y0 + title_h + self.thumb_h
    }

    pub fn center(&self, title_h: f32) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y0 + (title_h + self.thumb_h) * 0.5)
    }

    pub fn close_btn_rect(&self, title_h: f32, gap: f32, btn: f32) -> [f32; 4] {
        let row_h = title_h - gap;
        let bx = self.x + self.w - btn;
        let by = self.y0 + ((row_h - btn) * 0.5).floor();
        [bx, by, bx + btn, by + btn]
    }

    pub fn min_btn_rect(&self, title_h: f32, gap: f32, btn: f32) -> [f32; 4] {
        let row_h = title_h - gap;
        let bx = self.x + self.w - btn * 2.0;
        let by = self.y0 + ((row_h - btn) * 0.5).floor();
        [bx, by, bx + btn, by + btn]
    }
}

#[derive(Debug, Clone)]
pub struct LayoutResult {
    pub title_h: f32,
    pub btn_size: f32,
    pub border: f32,
    pub gap: f32,
    pub icon_size: f32,
    pub tiles: Vec<TileLayout>,
}

#[derive(Debug, Clone, Copy)]
struct RectF {
    cx: f64,
    cy: f64,
    w: f64,
    h: f64,
}

pub fn compute_layout(
    mode: LayoutMode,
    wins: &[WindowInfo],
    main_count: usize,
    m: &ScreenMetrics,
    grid_tile_w: f32,
) -> LayoutResult {
    let s = m.dpi_scale;
    let title_h = (30.0 * s).round();
    let btn_size = (24.0 * s).round();
    let border = (3.0 * s).round();
    let gap = (6.0 * s).round();
    let icon_size = (16.0 * s).round();
    let n_min = wins.len().saturating_sub(main_count);

    let tiles = match mode {
        LayoutMode::Expose => expose_layout(wins, main_count, n_min, title_h, m),
        LayoutMode::Grid => grid_layout(main_count, n_min, title_h, m, grid_tile_w),
    };

    LayoutResult {
        title_h,
        btn_size,
        border,
        gap,
        icon_size,
        tiles,
    }
}

fn grid_layout(
    main_count: usize,
    n_min: usize,
    title_h: f32,
    m: &ScreenMetrics,
    grid_tile_w: f32,
) -> Vec<TileLayout> {
    let s = m.dpi_scale;
    let tile_w = (grid_tile_w * s).round();
    let thumb_h = (grid_tile_w * 5.0 / 8.0 * s).round();
    let pad = (16.0 * s).round();

    let work_w = (m.work_r - m.work_l) as f32;
    let work_h = (m.work_b - m.work_t) as f32;
    let max_n = main_count.max(n_min).max(1) as f32;
    let max_cols = ((work_w * 0.9 - pad) / (tile_w + pad)).floor().max(1.0);
    let cols = max_n.min(max_cols).max(1.0) as usize;

    let rows_main = main_count.div_ceil(cols);
    let rows_min = n_min.div_ceil(cols);
    let row_h = title_h + thumb_h + pad;
    let min_top = pad
        + (rows_main as f32) * row_h
        + if main_count > 0 && n_min > 0 { pad } else { 0.0 };

    let total_w = pad + (cols as f32) * (tile_w + pad);
    let total_h = min_top + (rows_min as f32) * row_h;

    let base_x = (m.work_l - m.vx) as f32 + ((work_w - total_w) * 0.5).floor();
    let base_y = (m.work_t - m.vy) as f32 + ((work_h - total_h) * 0.5).floor();

    let mut tiles = Vec::with_capacity(main_count + n_min);
    for i in 0..main_count {
        let col = (i % cols) as f32;
        let row = (i / cols) as f32;
        tiles.push(TileLayout {
            x: base_x + pad + col * (tile_w + pad),
            y0: base_y + pad + row * row_h,
            w: tile_w,
            thumb_h,
            is_minimized: false,
        });
    }
    for i in 0..n_min {
        let col = (i % cols) as f32;
        let row = (i / cols) as f32;
        tiles.push(TileLayout {
            x: base_x + pad + col * (tile_w + pad),
            y0: base_y + min_top + row * row_h,
            w: tile_w,
            thumb_h,
            is_minimized: true,
        });
    }
    tiles
}

fn expose_layout(
    wins: &[WindowInfo],
    main_count: usize,
    n_min: usize,
    title_h: f32,
    m: &ScreenMetrics,
) -> Vec<TileLayout> {
    let s = m.dpi_scale as f64;
    let vw = m.vw as f64;
    let vh = m.vh as f64;
    let title_h_f = title_h as f64;
    let margin = (48.0 * s).round();
    let pad = (24.0 * s).round();
    let min_tile_w = (200.0 * s).round();
    let min_thumb_h = (110.0 * s).round();
    let strip_h = if n_min > 0 {
        title_h_f + min_thumb_h + pad
    } else {
        0.0
    };
    let area_w = (vw - 2.0 * margin).max(1.0);
    let area_h = (vh - 2.0 * margin - strip_h).max(1.0);

    let mut tiles = Vec::with_capacity(wins.len());

    if main_count > 0 {
        let mut rs: Vec<RectF> = wins[..main_count]
            .iter()
            .map(|w| {
                let [l, t, r, b] = w.bounds;
                RectF {
                    cx: (l as f64 + r as f64) * 0.5,
                    cy: (t as f64 + b as f64) * 0.5,
                    w: ((r - l) as f64).max(1.0),
                    h: ((b - t) as f64).max(1.0),
                }
            })
            .collect();

        let mut k = 0.8_f64;
        let mut bb = [0.0_f64; 4];
        let aspect = area_w / area_h;
        for _ in 0..4 {
            let p = pad / k;
            let t = title_h_f / k;
            separate(&mut rs, p, t, aspect);
            bb = box_bounds(&rs, p, t);
            let bw = (bb[2] - bb[0]).max(1.0);
            let bh = (bb[3] - bb[1]).max(1.0);
            k = (area_w / bw).min(area_h / bh).min(0.8);
        }

        let ox = margin + (area_w - (bb[2] - bb[0]) * k) * 0.5;
        let oy = margin + (area_h - (bb[3] - bb[1]) * k) * 0.5;
        for r in &rs {
            let x = (ox + (r.cx - r.w * 0.5 - bb[0]) * k).round();
            let thumb_top = (oy + (r.cy - r.h * 0.5 - bb[1]) * k).round();
            tiles.push(TileLayout {
                x: x as f32,
                y0: (thumb_top - title_h_f) as f32,
                w: (r.w * k).round().max(1.0) as f32,
                thumb_h: (r.h * k).round().max(1.0) as f32,
                is_minimized: false,
            });
        }
    }

    if n_min > 0 {
        let n_min_f = n_min as f64;
        let mw = min_tile_w
            .min(((area_w - pad * (n_min_f - 1.0)) / n_min_f).floor())
            .max(1.0);
        let mh = (mw * min_thumb_h / min_tile_w).round().max(1.0);
        let total_w = n_min_f * mw + (n_min_f - 1.0) * pad;
        let x0 = margin + ((area_w - total_w) * 0.5).floor();
        let y0 = margin + area_h + (pad * 0.5).floor();
        for i in 0..n_min {
            tiles.push(TileLayout {
                x: (x0 + (i as f64) * (mw + pad)) as f32,
                y0: y0 as f32,
                w: mw as f32,
                thumb_h: mh as f32,
                is_minimized: true,
            });
        }
    }

    tiles
}

fn separate(rs: &mut [RectF], p: f64, t: f64, aspect: f64) {
    let n = rs.len();
    if n < 2 {
        return;
    }
    for _ in 0..300 {
        let mut moved = false;
        for i in 0..(n - 1) {
            for j in (i + 1)..n {
                let dx = rs[j].cx - rs[i].cx;
                let dy = rs[j].cy - rs[i].cy;
                let ox = (rs[i].w + rs[j].w) * 0.5 + p - dx.abs();
                let oy = (rs[i].h + rs[j].h) * 0.5 + t + p - dy.abs();
                if ox <= 0.0 || oy <= 0.0 {
                    continue;
                }
                moved = true;
                if ox / aspect < oy {
                    let d = ox * 0.5 + 0.5;
                    let sg = if dx >= 0.0 { 1.0 } else { -1.0 };
                    rs[i].cx -= d * sg;
                    rs[j].cx += d * sg;
                } else {
                    let d = oy * 0.5 + 0.5;
                    let sg = if dy >= 0.0 { 1.0 } else { -1.0 };
                    rs[i].cy -= d * sg;
                    rs[j].cy += d * sg;
                }
            }
        }
        if !moved {
            break;
        }
    }
}

fn box_bounds(rs: &[RectF], p: f64, t: f64) -> [f64; 4] {
    let mut l = f64::INFINITY;
    let mut r = f64::NEG_INFINITY;
    let mut top = f64::INFINITY;
    let mut b = f64::NEG_INFINITY;
    for w in rs {
        l = l.min(w.cx - w.w * 0.5 - p * 0.5);
        r = r.max(w.cx + w.w * 0.5 + p * 0.5);
        top = top.min(w.cy - w.h * 0.5 - t - p * 0.5);
        b = b.max(w.cy + w.h * 0.5 + p * 0.5);
    }
    [l, top, r, b]
}

/// Finds the nearest tile in direction `(dx, dy)` using `along + 2 * perp` distance.
pub fn move_dir(tiles: &[TileLayout], title_h: f32, current: usize, dx: f32, dy: f32) -> Option<usize> {
    if tiles.is_empty() || current >= tiles.len() {
        return None;
    }
    let (cx, cy) = tiles[current].center(title_h);
    let mut best: Option<usize> = None;
    let mut best_score = f32::INFINITY;
    for (i, t) in tiles.iter().enumerate() {
        if i == current {
            continue;
        }
        let (tx, ty) = t.center(title_h);
        let ex = tx - cx;
        let ey = ty - cy;
        let along = ex * dx + ey * dy;
        if along <= 0.0 {
            continue;
        }
        let score = along + 2.0 * (ex * dy - ey * dx).abs();
        if score < best_score {
            best = Some(i);
            best_score = score;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HWND;

    fn dummy_win(l: i32, t: i32, r: i32, b: i32, min: bool) -> WindowInfo {
        WindowInfo {
            hwnd: HWND::default(),
            title: "test".into(),
            is_minimized: min,
            bounds: [l, t, r, b],
        }
    }

    fn test_metrics() -> ScreenMetrics {
        ScreenMetrics {
            vx: 0,
            vy: 0,
            vw: 1920,
            vh: 1080,
            work_l: 0,
            work_t: 0,
            work_r: 1920,
            work_b: 1040,
            dpi_scale: 1.0,
        }
    }

    #[test]
    fn expose_separates_overlapping_windows() {
        let wins = vec![
            dummy_win(0, 0, 1920, 1040, false),
            dummy_win(0, 0, 1920, 1040, false),
            dummy_win(100, 100, 1200, 900, false),
            dummy_win(0, 0, 0, 0, true),
        ];
        let lay = compute_layout(LayoutMode::Expose, &wins, 3, &test_metrics(), 360.0);
        assert_eq!(lay.tiles.len(), 4);
        for i in 0..3 {
            for j in (i + 1)..3 {
                let a = lay.tiles[i];
                let b = lay.tiles[j];
                let overlap_x = a.x < b.x + b.w && b.x < a.x + a.w;
                let overlap_y = a.y0 < b.y0 + lay.title_h + b.thumb_h
                    && b.y0 < a.y0 + lay.title_h + a.thumb_h;
                assert!(!(overlap_x && overlap_y), "tiles {i} and {j} overlap");
            }
        }
        assert!(lay.tiles[3].is_minimized);
    }

    #[test]
    fn grid_and_move_dir_work() {
        let wins = vec![
            dummy_win(0, 0, 100, 100, false),
            dummy_win(0, 0, 100, 100, false),
            dummy_win(0, 0, 0, 0, true),
        ];
        let lay = compute_layout(LayoutMode::Grid, &wins, 2, &test_metrics(), 360.0);
        assert_eq!(lay.tiles.len(), 3);
        assert_eq!(move_dir(&lay.tiles, lay.title_h, 0, 1.0, 0.0), Some(1));
        assert_eq!(move_dir(&lay.tiles, lay.title_h, 1, -1.0, 0.0), Some(0));
        assert_eq!(move_dir(&lay.tiles, lay.title_h, 0, 0.0, 1.0), Some(2));
    }
}
