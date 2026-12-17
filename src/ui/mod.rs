//! Rune 原生界面入口与模块。

pub mod apps;
pub mod art;
pub mod i18n;
pub mod main_window;
pub mod scale;
pub mod file_thumbs;
pub mod theme;
pub mod thumbs;

use rune::WindowHandle;
use std::sync::Mutex;

/// 记录一个逻辑窗口的最近句柄，供重复打开时把已有窗口带到前台。
///
/// Rune 会静默丢弃与已打开窗口重复 key 的窗口（见其 `open_window` 文档），
/// 因此对固定 key 的窗口再次调用 `open()` 不会有任何反应。这里保存首次打开
/// 返回的句柄，再次打开时先尝试聚焦它。
pub struct WindowSlot(Mutex<Option<WindowHandle>>);

impl WindowSlot {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// 若该窗口仍处于打开状态则聚焦并返回 true；否则返回 false，调用方应打开新窗口。
    pub fn focus_if_open(&self) -> bool {
        let guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.as_ref() {
            // `scale()` 在窗口关闭后返回 None，可据此判断句柄是否仍然有效。
            if existing.scale().is_some() {
                existing.focus();
                return true;
            }
        }
        false
    }

    /// 记录新打开窗口的句柄。
    pub fn store(&self, handle: WindowHandle) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }
}

pub fn run() {
    main_window::run();
}
