use std::sync::OnceLock;
use windows::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Ja,
    En,
}

static LANG: OnceLock<Lang> = OnceLock::new();

pub fn current_lang() -> Lang {
    *LANG.get_or_init(|| {
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        // PRIMARYLANGID(lang_id) == LANG_JAPANESE (0x11)
        if (lang_id & 0x03FF) == 0x0011 {
            Lang::Ja
        } else {
            Lang::En
        }
    })
}

pub fn is_ja() -> bool {
    current_lang() == Lang::Ja
}

pub struct Strings {
    pub pick_backdrop: &'static str,
    pub clear_backdrop: &'static str,
    pub backdrop_opacity: &'static str,
    pub opacity_light: &'static str,
    pub opacity_medium: &'static str,
    pub opacity_dark: &'static str,
    pub opacity_opaque: &'static str,
    pub excluded_apps: &'static str,
    pub none: &'static str,
    pub open_ini: &'static str,
    pub exit: &'static str,
    pub dialog_title: &'static str,
    pub dialog_filter_images: &'static str,
    pub dialog_filter_all: &'static str,
    pub title_font: &'static str,
    pub font_locale: &'static str,
}

const JA: Strings = Strings {
    pick_backdrop: "背景画像を選ぶ…",
    clear_backdrop: "背景画像をなしにする",
    backdrop_opacity: "背景の濃さ",
    opacity_light: "薄い",
    opacity_medium: "ふつう",
    opacity_dark: "濃い",
    opacity_opaque: "不透明",
    excluded_apps: "除外リスト",
    none: "（なし）",
    open_ini: "設定ファイル (WinPose.ini) を開く…",
    exit: "終了",
    dialog_title: "背景画像を選ぶ",
    dialog_filter_images: "画像 (*.jpg; *.jpeg; *.png; *.bmp; *.gif; *.webp)",
    dialog_filter_all: "すべてのファイル (*.*)",
    title_font: "Yu Gothic UI",
    font_locale: "ja-JP",
};

const EN: Strings = Strings {
    pick_backdrop: "Choose Backdrop Image...",
    clear_backdrop: "Clear Backdrop Image",
    backdrop_opacity: "Backdrop Opacity",
    opacity_light: "Light",
    opacity_medium: "Medium",
    opacity_dark: "Dark",
    opacity_opaque: "Opaque",
    excluded_apps: "Excluded Apps",
    none: "(None)",
    open_ini: "Open Config (WinPose.ini)...",
    exit: "Exit",
    dialog_title: "Choose Backdrop Image",
    dialog_filter_images: "Images (*.jpg; *.jpeg; *.png; *.bmp; *.gif; *.webp)",
    dialog_filter_all: "All Files (*.*)",
    title_font: "Segoe UI",
    font_locale: "en-US",
};

pub fn tr() -> &'static Strings {
    if is_ja() {
        &JA
    } else {
        &EN
    }
}

pub fn fmt_remove_exclude(proc_name: &str) -> String {
    if is_ja() {
        format!("{proc_name} を解除")
    } else {
        format!("Remove {proc_name}")
    }
}

pub fn fmt_tile_exclude(exe_name: &str) -> String {
    if is_ja() {
        format!("{exe_name} を一覧から除外")
    } else {
        format!("Exclude {exe_name} from switcher")
    }
}
