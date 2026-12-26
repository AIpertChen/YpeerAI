//! Runtime CJK font loading: use system fonts so the single exe stays
//! small and no font file is bundled. Regular face for body text, bold
//! face (when available) for headings / big numbers. Falls back to egui's
//! default font (Latin only) with a log line when nothing is found.

use egui::{FontData, FontDefinitions, FontFamily, FontId};
use std::path::PathBuf;
use std::sync::Arc;

/// Custom family for headings: bold CJK when the system provides one,
/// otherwise the regular CJK face, otherwise egui's default.
pub fn heading_family() -> FontFamily {
    FontFamily::Name(Arc::from("heading"))
}

pub fn heading_font(size: f32) -> FontId {
    FontId::new(size, heading_family())
}

/// Candidate system CJK regular fonts, most preferred first.
fn regular_candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("ROUTEFORGERS_FONT") {
        v.push(PathBuf::from(p));
    }
    // Windows (primary target): Microsoft YaHei, then SimHei / SimSun.
    for p in [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
    ] {
        v.push(PathBuf::from(p));
    }
    // Linux: Noto Sans CJK / WenQuanYi / Droid fallback.
    for p in [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    ] {
        v.push(PathBuf::from(p));
    }
    // macOS, for completeness.
    for p in [
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Medium.ttc",
    ] {
        v.push(PathBuf::from(p));
    }
    v
}

/// Candidate system CJK bold fonts for headings.
fn bold_candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("ROUTEFORGERS_FONT_BOLD") {
        v.push(PathBuf::from(p));
    }
    for p in [
        r"C:\Windows\Fonts\msyhbd.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    ] {
        v.push(PathBuf::from(p));
    }
    v
}

/// Face index inside a .ttc collection. Noto CJK collections order faces
/// JP/KR/SC/TC/HK, so SC is index 2; single fonts and YaHei use 0.
fn face_index(path: &std::path::Path) -> u32 {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name.contains("notosanscjk") || name.contains("notoserifcjk") {
        2
    } else {
        0
    }
}

fn load_first(candidates: Vec<PathBuf>) -> Option<(PathBuf, FontData)> {
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            let mut data = FontData::from_owned(bytes);
            data.index = face_index(&path);
            return Some((path, data));
        }
    }
    None
}

/// Install CJK fonts into egui. Returns the regular face path, if any.
pub fn install_cjk_font(ctx: &egui::Context) -> Option<PathBuf> {
    let (regular_path, regular_data) = match load_first(regular_candidates()) {
        Some(found) => found,
        None => {
            eprintln!(
                "[routeforgers] WARNING: no system CJK font found; Chinese text may not render. \
                 Set ROUTEFORGERS_FONT to a .ttf/.ttc path."
            );
            return None;
        }
    };
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("cjk".to_owned(), Arc::new(regular_data));
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "cjk".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push("cjk".to_owned());

    // Heading family: bold first (if present), regular as fallback.
    let mut heading_faces: Vec<String> = Vec::new();
    if let Some((bold_path, bold_data)) = load_first(bold_candidates()) {
        fonts
            .font_data
            .insert("cjk-bold".to_owned(), Arc::new(bold_data));
        heading_faces.push("cjk-bold".to_owned());
        eprintln!(
            "[routeforgers] CJK bold font loaded: {}",
            bold_path.display()
        );
    }
    heading_faces.push("cjk".to_owned());
    fonts.families.insert(heading_family(), heading_faces);

    ctx.set_fonts(fonts);
    eprintln!("[routeforgers] CJK font loaded: {}", regular_path.display());
    Some(regular_path)
}
