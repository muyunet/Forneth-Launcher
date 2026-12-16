//! Rune 原生界面入口与模块。

pub mod apps;
pub mod art;
pub mod i18n;
pub mod main_window;
pub mod scale;
pub mod theme;

pub fn run() {
    main_window::run();
}
