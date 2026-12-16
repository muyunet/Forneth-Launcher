//! 启动器界面缩放：始终以 100% 为基准独立于系统 DPI，用户可在通用设置中调整倍率。

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

static USER_SCALE_BITS: AtomicU32 = AtomicU32::new(0);
static OS_SCALE_BITS: AtomicU32 = AtomicU32::new(0);
static SCALE_VERSION: AtomicU64 = AtomicU64::new(1);

fn clamp_scale(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v.clamp(0.5, 2.5)
    } else {
        1.0
    }
}

pub fn current() -> f32 {
    let bits = USER_SCALE_BITS.load(Ordering::Relaxed);
    if bits == 0 {
        1.0
    } else {
        clamp_scale(f32::from_bits(bits))
    }
}

pub fn init_from_config(scale: f32) {
    USER_SCALE_BITS.store(clamp_scale(scale).to_bits(), Ordering::Relaxed);
}

pub fn set_user(scale: f32) {
    let next = clamp_scale(scale);
    let prev = current();
    if (prev - next).abs() > 1e-4 {
        USER_SCALE_BITS.store(next.to_bits(), Ordering::Relaxed);
        SCALE_VERSION.fetch_add(1, Ordering::Relaxed);
    }
}

fn get_os() -> f32 {
    let bits = OS_SCALE_BITS.load(Ordering::Relaxed);
    if bits == 0 {
        1.0
    } else {
        let v = f32::from_bits(bits);
        if v.is_finite() && v > 0.1 { v } else { 1.0 }
    }
}

/// 读取系统 DPI 缩放倍率并缓存（用于把界面固定换算回 100%）。
pub fn detect_os_scale() -> f32 {
    let detected = rune::primary_display_scale()
        .filter(|s| s.is_finite() && *s > 0.1)
        .unwrap_or_else(get_os);
    OS_SCALE_BITS.store(detected.to_bits(), Ordering::Relaxed);
    detected
}

/// 在每个窗口的 view 开头调用：抵消系统 DPI 缩放并应用用户设置的倍率。
pub fn apply_zoom<S>(cx: &mut rune::Cx<S>) {
    if OS_SCALE_BITS.load(Ordering::Relaxed) == 0 {
        detect_os_scale();
    }
    cx.zoom(current() / get_os());
}

/// 统一的窗口选项：按用户倍率给出固定物理尺寸，避免跟随系统 DPI 变大变小。
pub fn window_options(design: (f32, f32), resizable: bool) -> rune::WindowOptions {
    let u = current();
    rune::WindowOptions {
        transparent: true,
        physical_size: Some((
            (design.0 * u).round().max(1.0) as u32,
            (design.1 * u).round().max(1.0) as u32,
        )),
        min_size: Some((1.0, 1.0)),
        resizable,
        ..Default::default()
    }
}

/// 用户调整倍率后，在窗口 poll 中调用以同步物理尺寸。
pub fn sync_resize(seen: &mut f32, design: (f32, f32), tx: &mut rune::Tx) -> bool {
    let cur = current();
    if (*seen - cur).abs() > 1e-4 {
        *seen = cur;
        let os = get_os();
        tx.resize_window_instant((design.0 * cur / os, design.1 * cur / os));
        tx.instant();
        return true;
    }
    false
}
