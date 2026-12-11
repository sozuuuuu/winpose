use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows::core::PCWSTR;
use windows::Win32::System::WindowsProgramming::{
    GetPrivateProfileStringW, WritePrivateProfileStringW,
};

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
        self.show_taskbar_button =
            parse_bool(&read_ini_string(&self.ini_path, "General", "ShowTaskbarButton", "true"), true);

        self.backdrop_image = read_ini_string(&self.ini_path, "Backdrop", "Image", "");
        let alpha_str = read_ini_string(&self.ini_path, "Backdrop", "Alpha", "170");
        self.backdrop_alpha = alpha_str
            .trim()
            .parse::<i32>()
            .unwrap_or(170)
            .clamp(0, 255) as u8;

        let layout_str = read_ini_string(&self.ini_path, "Layout", "Default", "expose");
        self.default_layout = if layout_str.trim().eq_ignore_ascii_case("grid") {
            LayoutMode::Grid
        } else {
            LayoutMode::Expose
        };
        let tile_w_str = read_ini_string(&self.ini_path, "Layout", "TileWidth", "360");
        self.tile_width = tile_w_str
            .trim()
            .parse::<f32>()
            .unwrap_or(360.0)
            .clamp(160.0, 800.0);

        self.mouse_back_button = parse_bool(
            &read_ini_string(&self.ini_path, "Hotkeys", "MouseBackButton", "true"),
            true,
        );
        self.mouse_back_exclude = parse_csv_lower(&read_ini_string(
            &self.ini_path,
            "Hotkeys",
            "MouseBackExclude",
            "",
        ));

        self.animation_enabled = parse_bool(
            &read_ini_string(&self.ini_path, "Animation", "Enabled", "true"),
            true,
        );
        self.open_anim_ms = read_ini_string(&self.ini_path, "Animation", "OpenMs", "165")
            .trim()
            .parse::<f32>()
            .unwrap_or(165.0)
            .clamp(0.0, 1000.0);
        self.morph_anim_ms = read_ini_string(&self.ini_path, "Animation", "MorphMs", "140")
            .trim()
            .parse::<f32>()
            .unwrap_or(140.0)
            .clamp(0.0, 1000.0);

        let proc_raw = read_ini_string(&self.ini_path, "Exclude", "Processes", "");
        let title_raw = read_ini_string(&self.ini_path, "Exclude", "Titles", "");
        let class_raw = read_ini_string(&self.ini_path, "Exclude", "Classes", "");
        self.exclude = ExcludeConfig {
            processes: parse_csv_lower(&proc_raw),
            titles: parse_csv_lower(&title_raw),
            classes: parse_csv_lower(&class_raw),
        };
        self.ini_mtime = file_mtime(&self.ini_path);
    }

    pub fn save_backdrop(&mut self, image: String, alpha: u8) {
        self.backdrop_image = image;
        self.backdrop_alpha = alpha;
        write_ini_string(&self.ini_path, "Backdrop", "Image", &self.backdrop_image);
        write_ini_string(
            &self.ini_path,
            "Backdrop",
            "Alpha",
            &self.backdrop_alpha.to_string(),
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
        write_ini_string(&self.ini_path, "Exclude", "Processes", &joined);
        self.ini_mtime = file_mtime(&self.ini_path);
    }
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

fn read_ini_string(path: &Path, section: &str, key: &str, default: &str) -> String {
    let section_w = to_wide(section);
    let key_w = to_wide(key);
    let default_w = to_wide(default);
    let path_w = path_to_wide(path);
    let mut buf = vec![0u16; 2048];
    let len = unsafe {
        GetPrivateProfileStringW(
            PCWSTR(section_w.as_ptr()),
            PCWSTR(key_w.as_ptr()),
            PCWSTR(default_w.as_ptr()),
            Some(&mut buf),
            PCWSTR(path_w.as_ptr()),
        )
    };
    String::from_utf16_lossy(&buf[..len as usize])
}

fn write_ini_string(path: &Path, section: &str, key: &str, value: &str) {
    let section_w = to_wide(section);
    let key_w = to_wide(key);
    let value_w = to_wide(value);
    let path_w = path_to_wide(path);
    unsafe {
        let _ = WritePrivateProfileStringW(
            PCWSTR(section_w.as_ptr()),
            PCWSTR(key_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
        );
    }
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
}
