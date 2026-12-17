#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core;
mod secrets;
mod ui;

/// 应用图标：主窗口标题栏同款像素锤子 Logo（与 exe 内嵌图标一致）。
/// Windows 使用 exe 资源 ID，仅其他平台需要这份 PNG。
#[cfg(not(target_os = "windows"))]
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/app-icon.png");

fn main() {
    core::logger::init();
    // 所有窗口（主窗口/子窗口）统一使用 exe 内嵌的同一个图标资源（build.rs 写入 ID 1），
    // Windows 任务栏、Alt+Tab 与标题栏均显示该图标，且与资源管理器中的文件图标完全一致。
    #[cfg(target_os = "windows")]
    {
        rune::set_app_icon_resource(1);
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Err(e) = rune::set_app_icon(APP_ICON_PNG.to_vec()) {
            core::logger::warn(format!("set app icon failed: {e}"));
        }
    }
    rune::set_app_id("dev.forneth.launcher");
    core::platform::start_memory_probe();
    let _ = (core::config::forneth_dir(), secrets::USER_AGENT);
    let launcher_cfg: core::config::LauncherConfig = core::config::load_toml(
        &core::config::forneth_dir().join("config").join("launcher.toml"),
    );
    core::logger::set_level(&launcher_cfg.general.log_level);
    core::logger::info(format!(
        "ui_scale={} language={} after_launch={}",
        launcher_cfg.general.ui_scale,
        launcher_cfg.general.language,
        launcher_cfg.global.after_launch
    ));
    ui::scale::init_from_config(launcher_cfg.general.ui_scale);
    ui::scale::detect_os_scale();
    ui::theme::apply_from_config(&launcher_cfg);
    ui::i18n::set_language(&launcher_cfg.general.language);
    // 开发 / 无头截图辅助：FORNETH_DEV_APP=users|launcher|instance|download 直接启动对应窗口
    match std::env::var("FORNETH_DEV_APP").ok().as_deref() {
        Some("users") => {
            core::logger::info("dev_app=users");
            ui::apps::users::run_standalone();
            return;
        }
        Some("launcher") => {
            core::logger::info("dev_app=launcher");
            ui::apps::launcher::run_standalone();
            return;
        }
        Some("instance") => {
            core::logger::info("dev_app=instance");
            ui::apps::instance::run_standalone();
            return;
        }
        Some("instances") => {
            core::logger::info("dev_app=instances");
            ui::apps::instance_manager::run_standalone();
            return;
        }
        Some("download") => {
            core::logger::info("dev_app=download");
            ui::apps::download::run_standalone();
            return;
        }
        Some("modpack") => {
            core::logger::info("dev_app=modpack");
            ui::apps::modpack::run_standalone();
            return;
        }
        _ => {}
    }
    core::logger::info("starting main window");
    ui::run();
}
