//! 界面文本国际化：支持简体中文、繁體中文、English。
//! 当前采用轻量词条表；未收录文本回退原文。

use rune::El;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;

// 0 = zh_cn, 1 = zh_tw, 2 = en_us。用原子变量避免每个文本节点都加读锁/分配字符串。
static LANG_CODE: AtomicU8 = AtomicU8::new(0);
static UI_REV: AtomicU64 = AtomicU64::new(1);

pub fn bump_ui_revision() {
    UI_REV.fetch_add(1, Ordering::Relaxed);
}

/// 每个窗口轮询调用，界面语言/主题全局变化时返回 true 触发重绘。
///
/// `seen` 由调用窗口自己持有（`State.seen_ui_rev`），因此同一类型的多个窗口
/// （例如两个实例设置窗口、多个整合包窗口）各自独立检测变化；此前所有同类窗口
/// 共用一个全局槽位，导致语言/主题变化时只有一个窗口会刷新。
pub fn poll_window(seen: &mut u64) -> bool {
    let cur = UI_REV.load(Ordering::Relaxed);
    if *seen != cur {
        *seen = cur;
        true
    } else {
        false
    }
}

pub fn set_language(code: &str) {
    let code_n = match code {
        "zh_tw" => 1,
        "en_us" => 2,
        _ => 0,
    };
    LANG_CODE.store(code_n, Ordering::Relaxed);
    bump_ui_revision();
}

#[allow(dead_code)]
pub fn current() -> String {
    match LANG_CODE.load(Ordering::Relaxed) {
        1 => "zh_tw".to_string(),
        2 => "en_us".to_string(),
        _ => "zh_cn".to_string(),
    }
}

pub fn tr(input: &str) -> String {
    match LANG_CODE.load(Ordering::Relaxed) {
        1 => to_traditional(input),
        2 => translate_en(input).unwrap_or_else(|| input.to_string()),
        _ => input.to_string(),
    }
}

pub fn text(content: impl Into<String>) -> El {
    rune::text(tr(&content.into()))
}

fn translate_en(s: &str) -> Option<String> {
    let direct = match s {
        "熔铸启动器" => "Forneth Launcher",
        "启动器设置" => "Launcher Settings",
        "用户管理" => "Accounts",
        "实例管理" => "Instances",
        "实例设置" => "Instance Settings",
        "资源下载" => "Downloads",
        "整合包安装" => "Modpack Install",
        "全局游戏设置" => "Global Game Settings",
        "Java 列表" => "Java List",
        "通用" => "General",
        "外观" => "Appearance",
        "下载" => "Downloads",
        "游戏设置" => "Game Settings",
        "自动安装" => "Auto Install",
        "模组管理" => "Mods",
        "资源包管理" => "Resource Packs",
        "世界管理" => "Worlds",
        "原理图管理" => "Schematics",
        "游戏" => "Games",
        "整合包" => "Modpacks",
        "模组" => "Mods",
        "资源包" => "Resource Packs",
        "光影包" => "Shaders",
        "世界" => "Worlds",
        "基础" => "Basic",
        "更新" => "Updates",
        "配置" => "Configuration",
        "网络" => "Network",
        "缓存" => "Cache",
        "基本设置" => "Basic Settings",
        "Java 虚拟机设置" => "JVM Settings",
        "自定义命令" => "Custom Commands",
        "图形设置" => "Graphics",
        "本地库设置" => "Local Libraries",
        "主题包" => "Theme Packs",
        "界面缩放" => "UI Scale",
        "语言" => "Language",
        "自动更新" => "Auto Update",
        "更新通道" => "Update Channel",
        "检查更新" => "Check for Updates",
        "导出配置" => "Export Config",
        "导入配置" => "Import Config",
        "隔离模组实例" => "Isolated Modded",
        "始终隔离" => "Always Isolated",
        "不隔离" => "Never Isolated",
        "预设 1" => "Preset 1",
        "预设 2" => "Preset 2",
        "自动选择合适 Java" => "Auto Select Java",
        "跟随启动器默认" => "Use Launcher Default",
        "手动选择" => "Manual",
        "自动分配" => "Auto Allocate",
        "自定义窗口尺寸" => "Custom Window Size",
        "查看" => "View",
        "收起" => "Hide",
        "已就绪" => "Ready",
        "重置" => "Reset",
        "重新登录" => "Sign in again",
        "登录" => "Sign in",
        "退出登录" => "Sign out",
        "确定删除？" => "Confirm delete?",
        "确认删除？" => "Confirm delete?",
        "版本名称" => "Version Name",
        "游戏版本" => "Game Version",
        "版本隔离" => "Version Isolation",
        "全局" => "Global",
        "开启" => "On",
        "关闭" => "Off",
        "安装" => "Install",
        "安装中" => "Installing",
        "已安装" => "Installed",
        "未安装" => "Not Installed",
        "不可用" => "Unavailable",
        "加载器" => "Loader",
        "版本与加载器" => "Versions & Loaders",
        "自动安装加载器" => "Auto Install Loader",
        "刷新" => "Refresh",
        "卸载" => "Uninstall",
        "本地文件安装/升级" => "Install/Upgrade from Local File",
        "从本地文件安装/升级" => "+ Install/Upgrade from Local File",
        "已开始安装" => "Installation started",
        "已加入安装任务" => "Added to install queue",
        "没有世界" => "No Worlds",
        "添加世界" => "Add World",
        "显示全部" => "Show All",
        "没有原理图" => "No Schematics",
        "添加原理图" => "Add Schematic",
        "创建文件夹" => "New Folder",
        "打开文件夹" => "Open Folder",
        "安装投影模组" => "Install Litematica",
        "刷新列表" => "Refresh",
        "全部启用" => "Enable All",
        "全部禁用" => "Disable All",
        "信息" => "Info",
        "文件夹" => "Folder",
        "删除" => "Delete",
        "启用" => "Enabled",
        "禁用" => "Disabled",
        "标准" => "Standard",
        "缺少 level.dat" => "Missing level.dat",
        "恢复实例" => "Restore Instance",
        "实例已删除" => "Instance Deleted",
        "复制" => "Copy",
        "导出" => "Export",
        "保存" => "Save",
        "取消" => "Cancel",
        "删除实例" => "Delete Instance",
        "复制实例" => "Copy Instance",
        "导出实例" => "Export Instance",
        "选择目录" => "Choose Folder",
        "目录列表" => "Directory List",
        "游戏目录" => "Game Directory",
        "实例操作" => "Instance Actions",
        "占用空间" => "Disk Usage",
        "上次启动" => "Last Launched",
        "概况" => "Overview",
        "基本信息" => "Basic Information",
        "内存" => "Memory",
        "自动分配内存" => "Auto Allocate Memory",
        "最小" => "Min",
        "最大" => "Max",
        "参数：自动" => "Args: Auto",
        "参数：自定义" => "Args: Custom",
        "示例" => "Example",
        "清空" => "Clear",
        "窗口" => "Window",
        "窗口尺寸" => "Window Mode",
        "默认" => "Default",
        "全屏" => "Fullscreen",
        "服务器" => "Server",
        "自动加入" => "Auto Join",
        "地址" => "Address",
        "启动" => "Launch",
        "文件校验" => "File Check",
        "游戏日志" => "Game Log",
        "结束后" => "After Game",
        "无" => "None",
        "日志" => "Log",
        "最小化" => "Minimize",
        "命令" => "Commands",
        "启动前" => "Pre-Launch",
        "启动后" => "Post-Launch",
        "图形" => "Graphics",
        "本地库" => "Libraries",
        "自定义本地库" => "Custom Libraries",
        "本地库路径" => "Libraries Path",
        "选择文件夹" => "Choose Folder",
        "选择状态" => "Select",
        "规则" => "Rules",
        "名称" => "Name",
        "输入实例名称" => "Enter instance name",
        "输入副本名称" => "Enter copy name",
        "格式" => "Format",
        "ZIP 整合包" => "ZIP Modpack",
        "仅配置" => "Config Only",
        "关闭窗口" => "Close Window",
        "添加账户" => "Add Account",
        "账户" => "Accounts",
        "皮肤" => "Skin",
        "经典" => "Classic",
        "纤细" => "Slim",
        "重命名" => "Rename",
        "新的离线用户名" => "New offline username",
        "至少保留一个账户" => "Keep at least one account",
        "尚未检查" => "Not checked",
        "已是最新版本" => "Up to date",
        "发现开发版" => "Beta available",
        "错误" => "Error",
        "警告" => "Warning",
        "调试" => "Debug",
        "稳定版" => "Stable",
        "开发版" => "Beta",
        "已选择" => "Selected",
        "请选择实例文件夹" => "Please select an instance folder",
        "请选择实例" => "Please select an instance",
        "已加入任务" => "Added to queue",
        "下载队列" => "Download Queue",
        "已下载" => "Downloaded",
        "下载完成" => "Download complete",
        "正在下载" => "Downloading",
        "正在安装" => "Installing",
        "实例名称" => "Instance Name",
        "实例文件夹" => "Instance Folder",
        "安装整合包" => "Install Modpack",
        "模组数量" => "Mods",
        "浏览" => "Browse",
        "管理" => "Manage",
        "更新整合包" => "Update Modpack",
        "测试游戏" => "Test Game",
        "已启动" => "Started",
        "启动失败" => "Launch Failed",
        "游戏异常退出" => "Game Crashed",
        "游戏启动失败" => "Game Launch Failed",
        "没有安装 Java" => "Java Not Installed",
        "当前没有安装 Java，无法启动游戏。" => "Java is not installed; cannot launch the game.",
        "游戏已在运行" => "Game Already Running",
        "请先停止当前正在运行的游戏。" => "Please stop the running game first.",
        "打开 log 文件夹" => "Open Log Folder",
        "打开日志目录" => "Open Log Folder",
        "选择 Java" => "Choose Java",
        "设为默认" => "Set Default",
        "添加" => "Add",
        "已选择 Java" => "Java selected",
        "正在探测系统 Java…" => "Scanning system Java…",
        "计算中…" => "Calculating…",
        "正在统计缓存…" => "Calculating cache…",
        "正在清理缓存…" => "Clearing cache…",
        "未检测到 Java" => "No Java detected",
        "恢复默认" => "Reset Defaults",
        "恢复默认配置" => "Reset All Settings",
        "完成" => "Done",
        "默认版本隔离" => "Default Isolation",
        "预设" => "Preset",
        "游戏 Java" => "Game Java",
        "游戏内存" => "Game Memory",
        "最大内存" => "Max Memory",
        "游戏窗口类型" => "Window Mode",
        "窗口大小" => "Window Size",
        "快速游玩" => "Quick Play",
        "服务器地址" => "Server Address",
        "启动后行为" => "After Launch",
        "显示" => "Show",
        "退出" => "Exit",
        "隐藏" => "Hide",
        "允许修改游戏" => "Allow Game Modifications",
        "不检查游戏完整性" => "Skip Integrity Check",
        "查看日志" => "View Log",
        "输出调试日志" => "Debug Log",
        "保留日志" => "Keep Logs",
        "日志级别" => "Log Level",
        "不添加默认 JVM 参数" => "Omit Default JVM Args",
        "自动添加 JVM 优化参数" => "Auto JVM Optimization",
        "不检查 Java 兼容性" => "Skip Java Compatibility Check",
        "JVM 参数" => "JVM Arguments",
        "启动前命令" => "Pre-Launch Command",
        "包装命令" => "Wrapper Command",
        "启动后命令" => "Post-Launch Command",
        "图形 API" => "Graphics API",
        "OpenGL 渲染器" => "OpenGL Renderer",
        "使用高性能 GPU 启动游戏" => "Use High-Performance GPU",
        "使用自定义本地库" => "Use Custom Libraries",
        "使用系统 GLFW" => "Use System GLFW",
        "使用系统 OpenAL" => "Use System OpenAL",
        "下载源" => "Download Source",
        "镜像地址" => "Mirror URL",
        "线程数" => "Threads",
        "并发下载" => "Concurrent Downloads",
        "断点续传" => "Resume Downloads",
        "安装依赖" => "Install Dependencies",
        "自动选择" => "Auto",
        "官方（Mojang）" => "Official (Mojang)",
        "官方" => "Official",
        "镜像" => "Mirror",
        "不使用" => "None",
        "手动" => "Manual",
        "系统" => "System",
        "代理模式" => "Proxy Mode",
        "手动代理" => "Manual Proxy",
        "连通性" => "Connectivity",
        "测试" => "Test",
        "缓存目录" => "Cache Directory",
        "缓存占用" => "Cache Usage",
        "清理" => "Clear",
        "添加主题包" => "Add Theme Pack",
        "删除主题包" => "Delete Theme Pack",
        "导入主题包" => "Import Theme Pack",
        "导出主题包" => "Export Theme Pack",
        "当前" => "Current",
        "简体中文" => "简体中文",
        "繁體中文" => "繁體中文",
        "English" => "English",
        "全部" => "All",
        "搜索" => "Search",
        "确定" => "OK",
        "选择实例" => "Select Instance",
        "选择实例文件夹" => "Select Instance Folder",
        "下载世界" => "Download World",
        "开始安装" => "Install",
        "安装中…" => "Installing…",
        "已加入" => "Queued",
        "加载中…" => "Loading…",
        "加载失败" => "Failed to load",
        "最新" => "Latest",
        "全启用" => "Enable All",
        "全禁用" => "Disable All",
        "未登录" => "Not signed in",
        "已登录" => "Signed in",
        "登录中" => "Signing in",
        "登录失败" => "Sign-in failed",
        "获取代码" => "Get Code",
        "开始登录" => "Sign In",
        "等待验证" => "Waiting for authorization",
        "代码已过期" => "Code expired",
        "重新获取" => "Get new code",
        "设备代码" => "Device Code",
        "浏览器" => "Browser",
        "微软账户" => "Microsoft Account",
        "离线账户" => "Offline Account",
        "外置登录" => "Authlib-Injector",
        "统一通行证" => "Unified Pass",
        "验证" => "Verify",
        "验证中" => "Verifying",
        "未验证" => "Not verified",
        "账号" => "Account",
        "密码" => "Password",
        "角色名" => "Character Name",
        "节点" => "Node",
        "自动" => "Auto",
        "结束后的行为" => "After Game",
        "启动器" => "Launcher",
        "尚未启动" => "Never",
        "自定义" => "Custom",
        "游戏参数" => "Game Arguments",
        "分辨率" => "Resolution",
        "模组管理系统" => "Mod Management",
        "未命名实例" => "Unnamed Instance",
        "实例运行文件夹" => "Instance Folder",
        "配置文件夹" => "Config Folder",
        "模组文件夹" => "Mods Folder",
        "资源包文件夹" => "Resource Packs Folder",
        "世界文件夹" => "Worlds Folder",
        "原理图文件夹" => "Schematics Folder",
        "光影包文件夹" => "Shaders Folder",
        "截图文件夹" => "Screenshots Folder",
        "日志文件夹" => "Logs Folder",
        "崩溃报告文件夹" => "Crash Reports Folder",
        "生成启动脚本" => "Generate Launch Script",
        "重命名该实例" => "Rename Instance",
        "复制游戏实例" => "Copy Instance",
        "删除该实例" => "Delete Instance",
        "导出整合包" => "Export Modpack",
        "截图管理" => "Screenshots",
        "服务器管理" => "Servers",
        "更新游戏资源文件" => "Update Game Assets",
        "删除所有游戏资源文件" => "Delete Game Assets",
        "删除所有库文件" => "Delete Libraries",
        "清理游戏文件夹" => "Clean Game Folder",
        "添加文件夹" => "Add Folder",
        "设置" => "Settings",
        "暂无文件夹" => "No folders",
        "请添加实例文件夹" => "Add an instance folder",
        "该文件夹下没有 Minecraft 实例" => "No Minecraft instances in this folder",
        "未选择文件夹" => "No folder selected",
        "个实例" => "instances",
        "原版" => "Vanilla",
        "实例" => "Instance",
        "任务" => "Tasks",
        "清理缓存" => "Clear Cache",
        "连接正常" => "Connected",
        "未测试" => "Not tested",
        "配置不完整" => "Incomplete configuration",
        "已保存" => "Saved",
        "已打开目录" => "Opened folder",
        "已复制" => "Copied",
        "已删除" => "Deleted",
        "已添加" => "Added",
        "已刷新" => "Refreshed",
        "已切换目录" => "Directory switched",
        "已导出配置" => "Configuration exported",
        "已导入配置" => "Configuration imported",
        "已恢复默认" => "Defaults restored",
        "发现新版本" => "Update available",
        "请先导出配置" => "Export first",
        "名称不能为空" => "Name required",
        "名称已存在" => "Name already exists",
        "名称重复" => "Duplicate name",
        "名称已更新" => "Name updated",
        "目录不能为空" => "Directory required",
        "目录已更新" => "Directory updated",
        "地址不能为空" => "Address required",
        "地址格式无效" => "Invalid address",
        "地址已保存" => "Address saved",
        "端口无效" => "Invalid port",
        "主机不能为空" => "Host required",
        "尺寸超出范围" => "Size out of range",
        "已清空" => "Cleared",
        "已调整尺寸" => "Size adjusted",
        "已卸载" => "Uninstalled",
        _ => return None,    };
    Some(direct.to_string())
}

/// 简→繁常用字符映射（覆盖界面常用字；可按需扩展）。
fn trad_pairs() -> &'static [char] {
    static PAIRS: OnceLock<Vec<char>> = OnceLock::new();
    PAIRS.get_or_init(|| {
        const TABLE: &str = "设設启啟动動游遊戏戲实實资資载載户戶账賬号號网網络絡缓緩题題观觀语語检檢导導复復认認开開关關闭閉调調试試级級别別内內机機虚擬参參数數图圖库庫统統镜鏡线線并並发發断斷点點续續传傳装裝赖賴测測连連选選择擇删刪确確败敗请請验驗证證过過获獲码碼浏覽览覽备備软軟离離录錄肤膚经經纤纖细細节節组組间間义義脚腳务務夹夾无無后後这這个個为為与與仅僅从從会會体體优優化化";
        TABLE.chars().collect()
    })
}

fn to_traditional(s: &str) -> String {
    // 以字符对表做简→繁映射（覆盖界面常用字）。
    let chars = trad_pairs();
    s.chars()
        .map(|c| {
            let mut i = 0;
            while i + 1 < chars.len() {
                if chars[i] == c {
                    return chars[i + 1];
                }
                i += 2;
            }
            c
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_window_observes_ui_revision_changes_independently() {
        // 同一类型的多个窗口（两个实例设置窗口、多个整合包窗口）各自持有 seen：
        // 语言/主题变化时两个窗口都必须检测到，而不是只有一个消费掉全局版本号。
        let mut a: u64 = 0;
        let mut b: u64 = 0;
        assert!(poll_window(&mut a), "first poll for window A");
        assert!(poll_window(&mut b), "first poll for window B");
        assert!(!poll_window(&mut a));
        assert!(!poll_window(&mut b));
        bump_ui_revision();
        assert!(poll_window(&mut a));
        assert!(poll_window(&mut b));
        assert!(!poll_window(&mut a));
    }
}
