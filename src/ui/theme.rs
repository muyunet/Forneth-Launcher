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
    let active = cfg
        .appearance
        .custom_packs
        .iter()
        .chain(std::iter::once(&crate::core::config::ThemePack {
            id: "nether".into(),
            name: "下界熔岩".into(),
            builtin: true,
            accent: "#ff9a2e".into(),
            accent2: "#ffc46b".into(),
            deep: "#e5761f".into(),
        }))
        .find(|p| p.id == cfg.appearance.theme_pack)
        .cloned();
    let (accent_hex, accent2_hex, deep_hex) = active
        .map(|p| (p.accent, p.accent2, p.deep))
        .unwrap_or_else(|| ("#ff9a2e".into(), "#ffc46b".into(), "#e5761f".into()));
    set_accent(c(&accent_hex), c(&accent2_hex), c(&deep_hex));
}
