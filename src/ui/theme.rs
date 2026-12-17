//! Forneth 下界主题配色与字体样式（对应网页试验版 CSS 变量）。

use rune::color::hex;
use rune::{Color, Family, TextStyle};

pub const FONT12: &str = "Fusion Pixel 12px Proportional zh_hans";
pub const FONT8: &str = "Fusion Pixel 8px Proportional zh_hans";

pub fn c(value: &str) -> Color {
    hex(value).unwrap_or(Color::BLACK)
}

pub fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color { r, g, b, a }
}

/// 半透明覆盖色（用 sRGB 十六进制 + alpha，Rune 内部会转到线性空间）
pub fn ca(value: &str, alpha: f32) -> Color {
    c(value).alpha(alpha)
}

use std::sync::RwLock;

static ACCENT: RwLock<Option<(Color, Color, Color)>> = RwLock::new(None);

pub fn set_accent(accent: Color, accent2: Color, deep: Color) {
    if let Ok(mut guard) = ACCENT.write() {
        *guard = Some((accent, accent2, deep));
    }
    crate::ui::i18n::bump_ui_revision();
}

pub fn accent() -> Color {
    ACCENT.read().ok().and_then(|g| g.map(|(a, _, _)| a)).unwrap_or_else(|| c("#ff9a2e"))
}
pub fn accent2() -> Color {
    ACCENT.read().ok().and_then(|g| g.map(|(_, a, _)| a)).unwrap_or_else(|| c("#ffc46b"))
}
pub fn accent_deep() -> Color {
    ACCENT.read().ok().and_then(|g| g.map(|(_, _, d)| d)).unwrap_or_else(|| c("#e5761f"))
}
/// 内置主题包颜色表：(id, 显示名, 强调色, 亮强调色, 深强调色)。
/// 启动时 `apply_from_config` 与设置界面的 `builtin_packs`/`accent_of` 共用此表，
/// 避免内置主题（crimson/soul/sculk）在重启后被错误地回退成默认熔岩配色。
pub const BUILTIN_THEMES: [(&str, &str, &str, &str, &str); 4] = [
    ("nether", "下界熔岩", "#ff9a2e", "#ffc46b", "#e5761f"),
    ("crimson", "绯红森林", "#ff5470", "#ffa0b2", "#d93655"),
    ("soul", "灵魂沙谷", "#4fb3ff", "#9ed4ff", "#2b8de0"),
    ("sculk", "幽匿深暗", "#27d3b0", "#8cf0dc", "#16a98b"),
];

/// 按主题包 id 返回内置主题颜色；未知 id 返回 None。
pub fn builtin_colors(id: &str) -> Option<(Color, Color, Color)> {
    BUILTIN_THEMES
        .iter()
        .find(|(tid, ..)| *tid == id)
        .map(|(_, _, accent, accent2, deep)| (c(accent), c(accent2), c(deep)))
}

/// 解析自定义主题包颜色；任一颜色非法（例如旧配置/手改配置缺少字段导致空串）时返回 None。
/// 调用方应回退到内置默认主题，避免把整个界面强调色设成黑色。
pub fn pack_colors(accent: &str, accent2: &str, deep: &str) -> Option<(Color, Color, Color)> {
    let a = hex(accent.trim())?;
    let b = hex(accent2.trim())?;
    let d = hex(deep.trim())?;
    Some((a, b, d))
}

pub fn title_text() -> Color { c("#f7eadf") }
pub fn muted() -> Color { c("#c29e87") }
pub fn dim() -> Color { c("#9b7762") }
pub fn panel() -> Color { ca("#1e0f0c", 0.64) }
pub fn line() -> Color { ca("#ffbe8c", 0.16) }
pub fn line_strong() -> Color { ca("#ffbe8c", 0.32) }

/// 正文：Fusion Pixel 12（12px）
pub fn body() -> TextStyle {
    TextStyle::new(12.0, 400.0).family(Family::Named(FONT12)).lh(16.0)
}

/// 标题 / 名字 / 数字：Fusion Pixel 8（16px，2x 像素）
pub fn title() -> TextStyle {
    TextStyle::new(16.0, 400.0).family(Family::Named(FONT8)).lh(16.0)
}

pub fn title_size(size: f32) -> TextStyle {
    TextStyle::new(size, 400.0).family(Family::Named(FONT8)).lh(size)
}

pub fn body_lh(line_height: f32) -> TextStyle {
    TextStyle::new(12.0, 400.0).family(Family::Named(FONT12)).lh(line_height)
}


/// 从 launcher 配置应用当前主题包到全局强调色。
pub fn apply_from_config(cfg: &crate::core::config::LauncherConfig) {
    let id = cfg.appearance.theme_pack.trim();
    if let Some(p) = cfg.appearance.custom_packs.iter().find(|p| p.id == id) {
        if let Some((accent, accent2, deep)) = pack_colors(&p.accent, &p.accent2, &p.deep) {
            set_accent(accent, accent2, deep);
            return;
        }
        // 颜色非法（例如旧配置缺少字段）时回退到内置主题，避免界面强调色变黑。
        crate::core::logger::warn(format!(
            "主题包 {} 颜色无效，已回退到默认主题",
            p.id
        ));
    }
    // 内置主题（含非默认的 crimson/soul/sculk）必须按其真实配色应用；
    // 未知 id 才回退到默认熔岩配色。
    let (accent, accent2, deep) = builtin_colors(id).unwrap_or_else(|| {
        builtin_colors(BUILTIN_THEMES[0].0).expect("默认内置主题必须存在")
    });
    set_accent(accent, accent2, deep);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_theme_colors_are_distinct_and_complete() {
        // 每个内置主题都能取到颜色，且与默认熔岩不同（此前 crimson/soul/sculk
        // 在重启后会被错误地当作未知主题回退成熔岩配色）。
        let nether = builtin_colors("nether").expect("nether");
        assert_eq!(nether.0, c("#ff9a2e"));
        let crimson = builtin_colors("crimson").expect("crimson");
        assert_eq!(crimson.0, c("#ff5470"));
        assert_ne!(crimson.0, nether.0);
        assert!(builtin_colors("soul").is_some());
        assert!(builtin_colors("sculk").is_some());
        assert!(builtin_colors("does-not-exist").is_none());
        // 内置主题 id 必须唯一。
        let mut ids: Vec<&str> = BUILTIN_THEMES.iter().map(|t| t.0).collect();
        ids.sort_unstable();
        let len = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), len);
    }

    #[test]
    fn invalid_custom_pack_colors_are_rejected() {
        // 合法颜色可以解析（含 #rgb 简写）。
        assert!(pack_colors("#ff9a2e", "#ffc46b", "#e5761f").is_some());
        assert!(pack_colors("#fff", "#ffc46b", "#e5761f").is_some());
        // 旧配置/手改配置可能缺少字段导致空串：必须拒绝，避免界面强调色变黑。
        assert!(pack_colors("", "", "").is_none());
        assert!(pack_colors("#ff9a2e", "", "#e5761f").is_none());
        assert!(pack_colors("#zzzzzz", "#ffc46b", "#e5761f").is_none());
        // 回退目标（默认内置主题）必须存在。
        assert!(builtin_colors(BUILTIN_THEMES[0].0).is_some());
    }
}
