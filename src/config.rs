use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::layout::LayoutMode;

const DEFAULT_INI_TEMPLATE: &str = r#"; WinPose configuration file
; Changes saved to this file are automatically reloaded on next open.

[General]
; Show a minimized taskbar launcher button (clicking it toggles the switcher)
ShowTaskbarButton=true

[Backdrop]
; Optional custom wallpaper image path (or pick from the tray menu)
Image=
; Backdrop opacity (0-255, default: 170)
Alpha=170

[Layout]
; Default layout mode: expose or grid
Default=expose
; Tile width in logical px (at 100% DPI) for grid layout
TileWidth=360

[Hotkeys]
; Also toggle the switcher with mouse side back button (XButton1)
MouseBackButton=true
; Comma-separated exe names where XButton1 is passed through (e.g. games)
MouseBackExclude=

[Animation]
Enabled=true
OpenMs=165
MorphMs=140

[Exclude]
; Comma-separated rules to hide windows from the switcher
Processes=
Titles=
Classes=
"#;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExcludeConfig {
    /// Executable names (lowercased, e.g. "desk-hud.exe")
    pub processes: Vec<String>,
    /// Case-insensitive title substrings
    pub titles: Vec<String>,
    /// Case-insensitive exact window class names
    pub classes: Vec<String>,
}

impl ExcludeConfig {
    pub fn matches_process(&self, exe_name: &str) -> bool {
        matches_exe_list(&self.processes, exe_name)
    }

    pub fn matches_title(&self, title: &str) -> bool {
        if self.titles.is_empty() {
            return false;
        }
        let lower = title.to_lowercase();
        self.titles.iter().any(|t| lower.contains(t))
    }

    pub fn matches_class(&self, cls: &str) -> bool {
        if self.classes.is_empty() {
            return false;
        }
        let lower = cls.to_ascii_lowercase();
        self.classes.iter().any(|c| c == &lower)
    }
}

pub fn matches_exe_list(list: &[String], exe_name: &str) -> bool {
    if list.is_empty() {
        return false;
    }
    let lower = exe_name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    list.iter().any(|p| {
        let p_stem = p.strip_suffix(".exe").unwrap_or(p);
        p == &lower || p_stem == stem
    })
}

#[derive(Debug, Clone)]
pub struct Config {
    pub ini_path: PathBuf,
    pub ico_path: Option<PathBuf>,
    pub show_taskbar_button: bool,
    pub backdrop_image: String,
    pub backdrop_alpha: u8,
    pub default_layout: LayoutMode,
    pub tile_width: f32,
    pub mouse_back_button: bool,
    pub mouse_back_exclude: Vec<String>,
    pub animation_enabled: bool,
    pub open_anim_ms: f32,
    pub morph_anim_ms: f32,
    pub exclude: ExcludeConfig,
    ini_mtime: Option<SystemTime>,
}

impl Config {
    pub fn load() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));

        let ini_path = exe_dir.join("WinPose.ini");
        if !ini_path.exists() {
            let _ = fs::write(&ini_path, DEFAULT_INI_TEMPLATE);
        }

        let local_ico = exe_dir.join("WinPose.ico");
        let ico_path = local_ico.exists().then_some(local_ico);

        let mut cfg = Self {
            ini_path,
            ico_path,
            show_taskbar_button: true,
            backdrop_image: String::new(),
            backdrop_alpha: 170,
            default_layout: LayoutMode::Expose,
            tile_width: 360.0,
            mouse_back_button: true,
            mouse_back_exclude: Vec::new(),
            animation_enabled: true,
            open_anim_ms: 165.0,
            morph_anim_ms: 140.0,
            exclude: ExcludeConfig::default(),
            ini_mtime: None,
        };
        cfg.reload_from_disk();
        cfg
    }

    /// Reloads the INI file if it has been modified externally. Returns true if reloaded.
    pub fn reload_if_modified(&mut self) -> bool {
        let cur = file_mtime(&self.ini_path);
        if cur != self.ini_mtime {
            self.reload_from_disk();
            return true;
        }
        false
    }

    pub fn reload_from_disk(&mut self) {
        let text = read_text_auto(&self.ini_path).unwrap_or_default();
        let map = parse_ini(&text);

        let get = |section: &str, key: &str, default: &str| -> String {
            map.get(&(section.to_ascii_lowercase(), key.to_ascii_lowercase()))
                .cloned()
                .unwrap_or_else(|| default.to_string())
        };

        self.show_taskbar_button = parse_bool(&get("General", "ShowTaskbarButton", "true"), true);

        self.backdrop_image = get("Backdrop", "Image", "");
        self.backdrop_alpha = get("Backdrop", "Alpha", "170")
            .trim()
            .parse::<i32>()
            .unwrap_or(170)
            .clamp(0, 255) as u8;

        self.default_layout = if get("Layout", "Default", "expose")
            .trim()
            .eq_ignore_ascii_case("grid")
        {
            LayoutMode::Grid
        } else {
            LayoutMode::Expose
        };
        self.tile_width = get("Layout", "TileWidth", "360")
            .trim()
            .parse::<f32>()
            .unwrap_or(360.0)
            .clamp(160.0, 800.0);

        self.mouse_back_button = parse_bool(&get("Hotkeys", "MouseBackButton", "true"), true);
        self.mouse_back_exclude = parse_csv_lower(&get("Hotkeys", "MouseBackExclude", ""));

        self.animation_enabled = parse_bool(&get("Animation", "Enabled", "true"), true);
        self.open_anim_ms = get("Animation", "OpenMs", "165")
            .trim()
            .parse::<f32>()
            .unwrap_or(165.0)
            .clamp(0.0, 1000.0);
        self.morph_anim_ms = get("Animation", "MorphMs", "140")
            .trim()
            .parse::<f32>()
            .unwrap_or(140.0)
            .clamp(0.0, 1000.0);

        self.exclude = ExcludeConfig {
            processes: parse_csv_lower(&get("Exclude", "Processes", "")),
            titles: parse_csv_lower(&get("Exclude", "Titles", "")),
            classes: parse_csv_lower(&get("Exclude", "Classes", "")),
        };
        self.ini_mtime = file_mtime(&self.ini_path);
    }

    pub fn save_backdrop(&mut self, image: String, alpha: u8) {
        self.backdrop_image = image;
        self.backdrop_alpha = alpha;
        let alpha_str = self.backdrop_alpha.to_string();
        update_ini_keys(
            &self.ini_path,
            &[
                ("Backdrop", "Image", &self.backdrop_image),
                ("Backdrop", "Alpha", &alpha_str),
            ],
        );
        self.ini_mtime = file_mtime(&self.ini_path);
    }

    pub fn add_excluded_process(&mut self, exe_name: &str) -> bool {
        let norm = exe_name.trim().to_ascii_lowercase();
        if norm.is_empty() || self.exclude.matches_process(&norm) {
            return false;
        }
        self.exclude.processes.push(norm);
        self.save_excluded_processes();
        true
    }

    pub fn remove_excluded_process(&mut self, index: usize) -> bool {
        if index >= self.exclude.processes.len() {
            return false;
        }
        self.exclude.processes.remove(index);
        self.save_excluded_processes();
        true
    }

    fn save_excluded_processes(&mut self) {
        let joined = self.exclude.processes.join(", ");
        update_ini_keys(&self.ini_path, &[("Exclude", "Processes", &joined)]);
        self.ini_mtime = file_mtime(&self.ini_path);
    }
}

/// Reads UTF-8 (with or without BOM) or UTF-16 LE/BE (with BOM) INI files cleanly.
fn read_text_auto(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        Some(String::from_utf16_lossy(&units))
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_be_bytes(c))
            .collect();
        Some(String::from_utf16_lossy(&units))
    } else {
        let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        Some(String::from_utf8_lossy(slice).into_owned())
    }
}

fn parse_ini(text: &str) -> HashMap<(String, String), String> {
    let mut map = HashMap::new();
    let mut section = String::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if !key.is_empty() {
                map.insert((section.clone(), key), val);
            }
        }
    }
    map
}

/// Updates specified `(section, key, value)` pairs in a UTF-8 INI file while preserving comments.
fn update_ini_keys(path: &Path, updates: &[(&str, &str, &str)]) {
    let existing = read_text_auto(path).unwrap_or_else(|| DEFAULT_INI_TEMPLATE.to_string());
    let updated = apply_ini_updates(&existing, updates);
    let _ = fs::write(path, updated);
}

fn apply_ini_updates(text: &str, updates: &[(&str, &str, &str)]) -> String {
    let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();

    for &(target_sec, target_key, new_val) in updates {
        let mut current_sec = String::new();
        let mut found_line = None;
        let mut sec_insert_idx = None;

        for (i, raw) in lines.iter().enumerate() {
            let trimmed = raw.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                current_sec = trimmed[1..trimmed.len() - 1].trim().to_string();
                if current_sec.eq_ignore_ascii_case(target_sec) {
                    sec_insert_idx = Some(i + 1);
                }
                continue;
            }
            if current_sec.eq_ignore_ascii_case(target_sec) {
                if !trimmed.is_empty() && !trimmed.starts_with(';') && !trimmed.starts_with('#') {
                    if let Some((k, _)) = trimmed.split_once('=') {
                        if k.trim().eq_ignore_ascii_case(target_key) {
                            found_line = Some(i);
                            break;
                        }
                    }
                    sec_insert_idx = Some(i + 1);
                } else if trimmed.starts_with(';') || trimmed.starts_with('#') {
                    sec_insert_idx = Some(i + 1);
                }
            }
        }

        let formatted = format!("{target_key}={new_val}");
        if let Some(idx) = found_line {
            lines[idx] = formatted;
        } else if let Some(idx) = sec_insert_idx {
            lines.insert(idx, formatted);
        } else {
            if !lines.is_empty() && !lines.last().unwrap().trim().is_empty() {
                lines.push(String::new());
            }
            lines.push(format!("[{target_sec}]"));
            lines.push(formatted);
        }
    }

    let mut out = lines.join("\r\n");
    if !out.ends_with("\r\n") {
        out.push_str("\r\n");
    }
    out
}

fn parse_bool(raw: &str, default: bool) -> bool {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

fn parse_csv_lower(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split([',', ';']) {
        let s = part.trim().to_lowercase();
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn path_to_wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_matching_works() {
        let ex = ExcludeConfig {
            processes: parse_csv_lower("desk-hud.exe, Rainmeter"),
            titles: parse_csv_lower("Desk HUD, Widget"),
            classes: parse_csv_lower("RainmeterMeterWindow"),
        };
        assert!(ex.matches_process("DESK-HUD.EXE"));
        assert!(ex.matches_process("desk-hud.exe"));
        assert!(ex.matches_process("rainmeter.exe"));
        assert!(!ex.matches_process("chrome.exe"));

        assert!(ex.matches_title("My Desk HUD v2"));
        assert!(!ex.matches_title("Visual Studio Code"));

        assert!(ex.matches_class("rainmetermeterwindow"));
        assert!(!ex.matches_class("Chrome_WidgetWin_1"));
    }

    #[test]
    fn bool_parsing_works() {
        assert!(parse_bool("true", false));
        assert!(parse_bool("1", false));
        assert!(!parse_bool("false", true));
        assert!(!parse_bool("0", true));
        assert!(parse_bool("invalid", true));
    }

    #[test]
    fn utf8_japanese_path_roundtrip_works() {
        let path = r"C:\Users\example\OneDrive\画像\wallpaper.jpg";
        let updated = apply_ini_updates(
            DEFAULT_INI_TEMPLATE,
            &[("Backdrop", "Image", path), ("Backdrop", "Alpha", "220")],
        );
        let parsed = parse_ini(&updated);
        assert_eq!(
            parsed
                .get(&("backdrop".to_string(), "image".to_string()))
                .map(String::as_str),
            Some(path)
        );
        assert_eq!(
            parsed
                .get(&("backdrop".to_string(), "alpha".to_string()))
                .map(String::as_str),
            Some("220")
        );
        // Preserves comments
        assert!(updated.contains("; WinPose configuration file"));
    }
}
