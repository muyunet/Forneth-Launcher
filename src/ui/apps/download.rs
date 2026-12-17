//! 资源下载独立窗口：左侧分类导航 + 右侧内容 + 顶部下载源。

use crate::core::config::{ConfigStore, InstanceConfig};
use crate::core::events::{bump, Domain};
use crate::core::providers::{self, GameVersion as CoreGameVersion};
use crate::core::tasks::TaskState;
use crate::ui::art::{self, grid8};
use crate::ui::theme::{self, c, ca, rgba};
use rune::{App, AppSpec, Color, Cx, El, Image, ImageCache, ImageFilter, LineCap, ScrollSpec, Shape, TextEdit, Titlebar, Tx, Waker, WindowSpec, canvas, col, el, row, text_input};
use crate::ui::i18n::text;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

const WIN_W: f32 = 640.0;
const WIN_H: f32 = 700.0;
const TITLE_H: f32 = 40.0;
const MAX_WORLD_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_WORLD_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
static MODRINTH_NOTICE: Mutex<Option<String>> = Mutex::new(None);

const FONT12_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-12px-sc.ttf");
const FONT8_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-8px-sc.ttf");
const NETHERRACK_PNG: &[u8] = include_bytes!("../../../assets/netherrack.png");

/* ============================================================
   数据
   ============================================================ */

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cat {
    Games,
    Packs,
    Mods,
    ResourcePacks,
    Shaders,
    Worlds,
}

impl Cat {
    fn nav_icon(self) -> &'static str {
        match self {
            Cat::Games => "game",
            Cat::Packs => "pack",
            Cat::Mods => "mod",
            Cat::ResourcePacks => "resource",
            Cat::Shaders => "shader",
            Cat::Worlds => "world",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Cat::Games => "games",
            Cat::Packs => "packs",
            Cat::Mods => "mods",
            Cat::ResourcePacks => "resourcepacks",
            Cat::Shaders => "shaders",
            Cat::Worlds => "worlds",
        }
    }
    fn catalog_index(self) -> Option<usize> {
        match self {
            Cat::Games => None,
            Cat::Packs => Some(0),
            Cat::Mods => Some(1),
            Cat::ResourcePacks => Some(2),
            Cat::Shaders => Some(3),
            Cat::Worlds => Some(4),
        }
    }
}

const NAV_ITEMS: [(Cat, &str); 6] = [
    (Cat::Games, "游戏"),
    (Cat::Packs, "整合包"),
    (Cat::Mods, "模组"),
    (Cat::ResourcePacks, "资源包"),
    (Cat::Shaders, "光影包"),
    (Cat::Worlds, "世界"),
];

const SOURCE_OPTIONS: [&str; 5] = [
    "自动选择",
    "官方（Mojang）",
    "BMCLAPI 镜像",
    "BangBangAPI 镜像",
    "自定义镜像",
];

const GAME_TYPE_LABELS: [&str; 4] = ["正式版", "快照", "远古版本", "全部"];
const SOURCE_FILTERS: [&str; 3] = ["全部", "CurseForge", "Modrinth"];
const LOADER_NAMES: [&str; 6] = ["原版", "Fabric", "Forge", "NeoForge", "Quilt", "OptiFine"];
const MOD_LOADERS: [&str; 4] = ["Fabric", "Forge", "NeoForge", "Quilt"];
/// 读取「实例管理」左侧的实例文件夹列表；为空时退回官方 .minecraft 目录。
fn manager_folders() -> Vec<String> {
    let cfg = crate::core::services::services()
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut list = cfg.instance_manager.folders.clone();
    if list.is_empty() {
        list.push(crate::core::config::official_minecraft_dir().to_string_lossy().to_string());
    }
    list
}

fn folder_base(folder: &str) -> String {
    let trimmed = folder.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|v| !v.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

fn instance_list() -> Vec<(String, String)> {
    let cfg = crate::core::services::services()
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cfg.instances
        .iter()
        .filter(|i| !i.id.trim().is_empty())
        .map(|i| {
            let label = if i.name.trim().is_empty() {
                i.id.clone()
            } else {
                i.name.clone()
            };
            (i.id.clone(), label)
        })
        .collect()
}

fn instance_by_id(id: &str) -> Option<InstanceConfig> {
    if id.trim().is_empty() {
        return None;
    }
    let cfg = crate::core::services::services()
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cfg.instances.iter().find(|i| i.id == id).cloned()
}

fn instance_label(id: &str) -> String {
    if id.trim().is_empty() {
        return "选择实例".to_string();
    }
    instance_by_id(id)
        .map(|i| if i.name.trim().is_empty() { i.id } else { i.name })
        .unwrap_or_else(|| id.to_string())
}

/// 实例实际游戏目录（统一使用核心层 effective_game_dir，考虑版本隔离）。
fn instance_game_dir(cfg: &ConfigStore, inst: &InstanceConfig) -> PathBuf {
    crate::core::instances::effective_game_dir(cfg, inst)
}

fn normalized_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string()
}

fn path_within_folder(child: &Path, folder: &Path) -> bool {
    let c = normalized_path(child).to_ascii_lowercase();
    let f = normalized_path(folder).to_ascii_lowercase();
    if f.is_empty() {
        return false;
    }
    if c == f {
        return true;
    }
    let prefix = format!("{f}/");
    c.starts_with(&prefix)
}

fn same_pack_source(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    normalized_path(Path::new(a)).eq_ignore_ascii_case(&normalized_path(Path::new(b)))
}

fn is_instances_container(cfg: &ConfigStore, folder: &Path) -> bool {
    if normalized_path(folder) == normalized_path(&cfg.root.join("instances")) {
        return true;
    }
    if folder.join("instance.toml").is_file() {
        return false;
    }
    if let Ok(rd) = fs::read_dir(folder) {
        for entry in rd.flatten() {
            if entry.path().is_dir() && entry.path().join("instance.toml").is_file() {
                return true;
            }
        }
    }
    false
}

fn safe_segment(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push('-');
        }
    }
    let out = out.trim_matches(['-', '.']).chars().take(64).collect::<String>();
    if out.is_empty() {
        fallback.to_string()
    } else {
        out
    }
}

fn unique_dir(base: PathBuf) -> PathBuf {
    if !base.exists() {
        return base;
    }
    let parent = base.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let stem = base
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "instance".into());
    for n in 2..1000u32 {
        let cand = parent.join(format!("{stem}-{n}"));
        if !cand.exists() {
            return cand;
        }
    }
    base
}

fn unique_instance_id(cfg: &ConfigStore, base: &str) -> String {
    let base = safe_segment(base, "instance").to_ascii_lowercase();
    let mut id = base.clone();
    let mut n = 2;
    while cfg.instances.iter().any(|i| i.id == id) || cfg.root.join("instances").join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// 游戏安装目标目录：
/// - 文件夹自身是 Forneth 实例（含 instance.toml）→ 直接使用；
/// - Forneth 实例容器（root/instances 或含子实例）→ `<folder>/<inst_id>`；
/// - 否则视为 Minecraft 根目录 → 直接使用 `<folder>`（版本写入 `<folder>/versions/`）。
fn game_install_dir(cfg: &ConfigStore, chosen: &Path, inst_id: &str) -> PathBuf {
    if chosen.join("instance.toml").is_file() {
        return chosen.to_path_buf();
    }
    if is_instances_container(cfg, chosen) {
        return chosen.join(safe_segment(inst_id, "instance"));
    }
    chosen.to_path_buf()
}

/// 整合包新实例目录：实例文件夹直接用；实例容器用 `<folder>/<safe-name>`；
/// Minecraft 根目录隔离到 `<folder>/versions/<safe-name>`。
fn allocate_pack_target(
    cfg: &ConfigStore,
    chosen: &Path,
    desired: &str,
    source_label: &str,
) -> (PathBuf, String, bool) {
    let safe = safe_segment(desired, "modpack");
    if chosen.join("instance.toml").is_file() {
        if let Some(existing) =
            crate::core::config::load_toml_opt::<InstanceConfig>(&chosen.join("instance.toml"))
        {
            if crate::core::config::is_safe_instance_id(&existing.id) {
                return (chosen.to_path_buf(), existing.id, true);
            }
        }
    }
    // 同一文件夹内重复安装同一整合包时复用已有实例，避免产生 -2 之类的重复条目。
    let mut matches: Vec<&InstanceConfig> = cfg
        .instances
        .iter()
        .filter(|i| {
            same_pack_source(&i.modpack_source, source_label)
                && !i.game_dir.trim().is_empty()
                && path_within_folder(Path::new(i.game_dir.trim()), chosen)
        })
        .collect();
    if !matches.is_empty() {
        matches.sort_by_key(|i| {
            let dir_exists = Path::new(i.game_dir.trim()).is_dir();
            let launch_missing = i.launch_version.trim().is_empty();
            (!dir_exists, launch_missing)
        });
        let existing = matches[0];
        return (
            PathBuf::from(existing.game_dir.trim()),
            existing.id.clone(),
            true,
        );
    }
    let base_dir = if is_instances_container(cfg, chosen) {
        chosen.join(&safe)
    } else {
        chosen.join("versions").join(&safe)
    };
    let dir = unique_dir(base_dir);
    let dir_name = dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| safe.clone());
    let id = unique_instance_id(cfg, &dir_name);
    (dir, id, false)
}

fn normalize_loader_code(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fabric" => Some("fabric"),
        "forge" => Some("forge"),
        "neoforge" | "neo" => Some("neoforge"),
        "quilt" => Some("quilt"),
        "optifine" => Some("optifine"),
        "vanilla" | "原版" => Some("vanilla"),
        _ => None,
    }
}

fn normalize_loader_label(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fabric" => Some("Fabric"),
        "forge" => Some("Forge"),
        "neoforge" | "neo" => Some("NeoForge"),
        "quilt" => Some("Quilt"),
        "optifine" => Some("OptiFine"),
        _ => None,
    }
}

fn cache_downloads_dir() -> PathBuf {
    let svc = crate::core::services::services();
    let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    crate::core::config::cache_root(&cfg).join("downloads")
}



struct CatalogItem {
    id: &'static str,
    name: &'static str,
    glyph: &'static str,
    tone: &'static str,
    source: &'static str,
    author: &'static str,
    mc: &'static str,
    ver: &'static str,
    downloads: u32,
    size: &'static str,
    tags: &'static [&'static str],
    loaders: &'static [&'static str],
}

#[allow(dead_code)]
const PACKS: &[CatalogItem] = &[
    CatalogItem {
        id: "p-bettermc", name: "Better MC [FORGE]", glyph: "B", tone: "orange",
        source: "CurseForge", author: "LunaPixel", mc: "1.20.1", ver: "v26.1",
        downloads: 4_820_000, size: "1.8 GB", tags: &["冒险", "大型", "Forge"], loaders: &[],
    },
    CatalogItem {
        id: "p-fabulously", name: "Fabulously Optimized", glyph: "F", tone: "gold",
        source: "Modrinth", author: "robotkoer", mc: "1.21.1", ver: "6.4.0",
        downloads: 5_120_000, size: "86 MB", tags: &["优化", "原版", "Fabric"], loaders: &[],
    },
    CatalogItem {
        id: "p-rlcraft", name: "RLCraft", glyph: "R", tone: "red",
        source: "CurseForge", author: "Shivaxi", mc: "1.12.2", ver: "2.9.3",
        downloads: 3_980_000, size: "620 MB", tags: &["硬核", "生存", "RPG"], loaders: &[],
    },
    CatalogItem {
        id: "p-atm10", name: "All the Mods 10", glyph: "A", tone: "purple",
        source: "CurseForge", author: "ATMTeam", mc: "1.21.1", ver: "1.0.3",
        downloads: 2_450_000, size: "1.4 GB", tags: &["科技", "魔法", "NeoForge"], loaders: &[],
    },
    CatalogItem {
        id: "p-simplyopt", name: "Simply Optimized", glyph: "S", tone: "teal",
        source: "Modrinth", author: "HyperSoop", mc: "1.21.1", ver: "1.0.4",
        downloads: 1_130_000, size: "24 MB", tags: &["优化", "轻量", "Fabric"], loaders: &[],
    },
    CatalogItem {
        id: "p-prominence", name: "Prominence II RPG", glyph: "P", tone: "green",
        source: "CurseForge", author: "LunaPixel", mc: "1.20.1", ver: "2.8.1",
        downloads: 1_680_000, size: "1.6 GB", tags: &["RPG", "任务", "Boss"], loaders: &[],
    },
    CatalogItem {
        id: "p-cobblemon", name: "Cobblemon Official", glyph: "C", tone: "gold",
        source: "Modrinth", author: "Cobblemon", mc: "1.21.1", ver: "1.6.1",
        downloads: 980_000, size: "210 MB", tags: &["宝可梦", "收集", "休闲"], loaders: &[],
    },
    CatalogItem {
        id: "p-vanillaperf", name: "Vanilla Perfected", glyph: "V", tone: "teal",
        source: "Modrinth", author: "VanillaTeam", mc: "1.20.6", ver: "2.1.0",
        downloads: 640_000, size: "18 MB", tags: &["原版", "轻量", "优化"], loaders: &[],
    },
    CatalogItem {
        id: "p-skyfactory", name: "SkyFactory 5", glyph: "5", tone: "blue",
        source: "CurseForge", author: "FTB", mc: "1.20.1", ver: "5.0.4",
        downloads: 720_000, size: "420 MB", tags: &["空岛", "科技", "自动化"], loaders: &[],
    },
];

#[allow(dead_code)]
const MODS: &[CatalogItem] = &[
    CatalogItem {
        id: "m-sodium", name: "Sodium（钠）", glyph: "Na", tone: "gold",
        source: "Modrinth", author: "jellysquid3", mc: "1.21.1", ver: "0.6.5",
        downloads: 18_500_000, size: "1.2 MB", tags: &["优化", "渲染", "Fabric"],
        loaders: &["Fabric", "Quilt", "NeoForge"],
    },
    CatalogItem {
        id: "m-iris", name: "Iris Shaders", glyph: "Ir", tone: "purple",
        source: "Modrinth", author: "IrisShaders", mc: "1.21.1", ver: "1.8.0",
        downloads: 8_600_000, size: "3.4 MB", tags: &["光影", "渲染", "Fabric"],
        loaders: &["Fabric", "Quilt", "NeoForge"],
    },
    CatalogItem {
        id: "m-create", name: "Create（机械动力）", glyph: "Cr", tone: "orange",
        source: "CurseForge", author: "simibubi", mc: "1.20.1", ver: "0.5.1.j",
        downloads: 12_300_000, size: "18.6 MB", tags: &["科技", "自动化", "机械"],
        loaders: &["Forge", "NeoForge", "Fabric"],
    },
    CatalogItem {
        id: "m-jei", name: "JEI 物品管理器", glyph: "JE", tone: "teal",
        source: "CurseForge", author: "mezz", mc: "1.20.1", ver: "15.20.0.106",
        downloads: 15_200_000, size: "2.8 MB", tags: &["界面", "配方", "必备"],
        loaders: &["Forge", "NeoForge", "Fabric"],
    },
    CatalogItem {
        id: "m-lithium", name: "Lithium", glyph: "Li", tone: "green",
        source: "Modrinth", author: "CaffeineMC", mc: "1.21.1", ver: "0.14.0",
        downloads: 7_200_000, size: "680 KB", tags: &["优化", "性能", "Fabric"],
        loaders: &["Fabric", "Quilt", "NeoForge"],
    },
    CatalogItem {
        id: "m-appleskin", name: "AppleSkin", glyph: "Ap", tone: "red",
        source: "Modrinth", author: "squeek502", mc: "1.21.1", ver: "3.0.6",
        downloads: 9_400_000, size: "120 KB", tags: &["界面", "生存", "提示"],
        loaders: &["Fabric", "Forge", "NeoForge", "Quilt"],
    },
    CatalogItem {
        id: "m-curios", name: "Curios API", glyph: "Cu", tone: "purple",
        source: "CurseForge", author: "TheIllusiveC4", mc: "1.20.1", ver: "5.9.1",
        downloads: 4_800_000, size: "210 KB", tags: &["前置", "API", "饰品"],
        loaders: &["Forge", "NeoForge"],
    },
    CatalogItem {
        id: "m-twilight", name: "暮色森林", glyph: "TF", tone: "green",
        source: "CurseForge", author: "Benimatic", mc: "1.20.1", ver: "4.3.2508",
        downloads: 3_600_000, size: "42 MB", tags: &["冒险", "维度", "Boss"],
        loaders: &["Forge", "NeoForge"],
    },
    CatalogItem {
        id: "m-disthorizons", name: "Distant Horizons", glyph: "DH", tone: "blue",
        source: "Modrinth", author: "James Seibel", mc: "1.20.6", ver: "2.2.1",
        downloads: 2_900_000, size: "8.7 MB", tags: &["优化", "远景", "LOD"],
        loaders: &["Fabric", "Forge", "NeoForge", "Quilt"],
    },
    CatalogItem {
        id: "m-jade", name: "Jade（玉）", glyph: "Ja", tone: "gold",
        source: "CurseForge", author: "Snownee", mc: "1.21.1", ver: "15.2.0",
        downloads: 4_100_000, size: "1.1 MB", tags: &["界面", "信息", "提示"],
        loaders: &["Fabric", "Forge", "NeoForge", "Quilt"],
    },
    CatalogItem {
        id: "m-xaero", name: "Xaero's Minimap", glyph: "Xm", tone: "blue",
        source: "CurseForge", author: "xaero96", mc: "1.21.1", ver: "24.4.0",
        downloads: 8_100_000, size: "1.6 MB", tags: &["地图", "导航", "界面"],
        loaders: &["Fabric", "Forge", "NeoForge", "Quilt"],
    },
];

#[allow(dead_code)]
const RESOURCEPACKS: &[CatalogItem] = &[
    CatalogItem {
        id: "r-faithful", name: "Faithful 32x", glyph: "32", tone: "orange",
        source: "Modrinth", author: "Faithful Team", mc: "1.21.1", ver: "2024-10",
        downloads: 6_100_000, size: "12 MB", tags: &["原版", "高清", "32x"], loaders: &[],
    },
    CatalogItem {
        id: "r-fresh", name: "Fresh Animations", glyph: "FA", tone: "green",
        source: "Modrinth", author: "FreshLX", mc: "1.21.1", ver: "1.9.1",
        downloads: 7_300_000, size: "8.4 MB", tags: &["动画", "生物", "原版"], loaders: &[],
    },
    CatalogItem {
        id: "r-staytrue", name: "Stay True", glyph: "ST", tone: "teal",
        source: "CurseForge", author: "Yuruze", mc: "1.20.1", ver: "1.20.1-1.0",
        downloads: 2_200_000, size: "6.2 MB", tags: &["原版", "细腻", "16x"], loaders: &[],
    },
    CatalogItem {
        id: "r-purebd", name: "PureBDcraft", glyph: "PB", tone: "red",
        source: "CurseForge", author: "Sphax", mc: "1.21", ver: "1.21-r1",
        downloads: 1_800_000, size: "38 MB", tags: &["卡通", "漫画", "高清"], loaders: &[],
    },
    CatalogItem {
        id: "r-excalibur", name: "Excalibur", glyph: "Ex", tone: "purple",
        source: "Modrinth", author: "Maffhew", mc: "1.20.6", ver: "2.1",
        downloads: 1_400_000, size: "22 MB", tags: &["中世纪", "奇幻", "建筑"], loaders: &[],
    },
    CatalogItem {
        id: "r-barebones", name: "Bare Bones", glyph: "BB", tone: "gold",
        source: "Modrinth", author: "Rift", mc: "1.21.1", ver: "1.4.2",
        downloads: 3_100_000, size: "3.8 MB", tags: &["极简", "扁平", "宣传片"], loaders: &[],
    },
    CatalogItem {
        id: "r-netherui", name: "下界合金风格 UI", glyph: "下", tone: "red",
        source: "CurseForge", author: "Nether Studio", mc: "1.21.1", ver: "1.2.0",
        downloads: 360_000, size: "2.1 MB", tags: &["界面", "下界", "暗红"], loaders: &[],
    },
    CatalogItem {
        id: "r-enchanted", name: "xali's Enchanted Books", glyph: "xB", tone: "orange",
        source: "Modrinth", author: "xalixilax", mc: "1.20.1", ver: "1.6",
        downloads: 520_000, size: "480 KB", tags: &["附魔", "贴图", "细节"], loaders: &[],
    },
];

#[allow(dead_code)]
const SHADERS: &[CatalogItem] = &[
    CatalogItem {
        id: "s-complementary", name: "Complementary Reimagined", glyph: "CR", tone: "gold",
        source: "Modrinth", author: "EminGT", mc: "1.21.1", ver: "r5.2.2",
        downloads: 8_900_000, size: "6.5 MB", tags: &["自然", "平衡", "水面"], loaders: &[],
    },
    CatalogItem {
        id: "s-bsl", name: "BSL Shaders", glyph: "BS", tone: "orange",
        source: "Modrinth", author: "CaptTatsu", mc: "1.21.1", ver: "8.2.04",
        downloads: 7_600_000, size: "5.1 MB", tags: &["柔和", "体积云", "经典"], loaders: &[],
    },
    CatalogItem {
        id: "s-photon", name: "Photon Shader", glyph: "Ph", tone: "purple",
        source: "Modrinth", author: "SixthSurge", mc: "1.20.6", ver: "1.1a",
        downloads: 2_300_000, size: "4.8 MB", tags: &["写实", "昼夜", "天气"], loaders: &[],
    },
    CatalogItem {
        id: "s-seus", name: "SEUS PTGI", glyph: "S", tone: "teal",
        source: "CurseForge", author: "Sonic Ether", mc: "1.20.1", ver: "E12",
        downloads: 3_100_000, size: "3.9 MB", tags: &["路径追踪", "反射", "写实"], loaders: &[],
    },
    CatalogItem {
        id: "s-sildurs", name: "Sildurs Vibrant", glyph: "SV", tone: "green",
        source: "CurseForge", author: "Sildur", mc: "1.19.4", ver: "1.51",
        downloads: 2_700_000, size: "2.7 MB", tags: &["鲜艳", "截图", "光晕"], loaders: &[],
    },
    CatalogItem {
        id: "s-voxels", name: "Rethinking Voxels", glyph: "RV", tone: "red",
        source: "Modrinth", author: "gri573", mc: "1.21.1", ver: "r0.2",
        downloads: 1_200_000, size: "7.2 MB", tags: &["体素", "实验", "光照"], loaders: &[],
    },
    CatalogItem {
        id: "s-makeup", name: "MakeUp Ultra Fast", glyph: "MU", tone: "gold",
        source: "CurseForge", author: "XT_xiaotang", mc: "1.20.1", ver: "v8.50",
        downloads: 950_000, size: "1.4 MB", tags: &["低配", "轻量", "流畅"], loaders: &[],
    },
];

#[allow(dead_code)]
const WORLDS: &[CatalogItem] = &[
    CatalogItem {
        id: "w-skyblock", name: "Skyblock 空岛生存", glyph: "空", tone: "gold",
        source: "CurseForge", author: "NetherCraft", mc: "1.21.1", ver: "1.4",
        downloads: 420_000, size: "6.8 MB", tags: &["空岛", "生存", "挑战"], loaders: &[],
    },
    CatalogItem {
        id: "w-herobrine", name: "Herobrine's Mansion", glyph: "H", tone: "red",
        source: "CurseForge", author: "Hypixel", mc: "1.20.1", ver: "2.0",
        downloads: 1_250_000, size: "28 MB", tags: &["冒险", "解谜", "Boss"], loaders: &[],
    },
    CatalogItem {
        id: "w-parkour", name: "Parkour Paradise", glyph: "PP", tone: "teal",
        source: "CurseForge", author: "Hielke", mc: "1.20.6", ver: "3.2",
        downloads: 860_000, size: "14 MB", tags: &["跑酷", "闯关", "多人"], loaders: &[],
    },
    CatalogItem {
        id: "w-skyvillage", name: "SkyVillage 天空村庄", glyph: "SV", tone: "green",
        source: "Modrinth", author: "BlockWorks", mc: "1.21.1", ver: "1.1.2",
        downloads: 530_000, size: "9.2 MB", tags: &["空岛", "村庄", "任务"], loaders: &[],
    },
    CatalogItem {
        id: "w-survivalisland", name: "The Survival Island", glyph: "SI", tone: "orange",
        source: "CurseForge", author: "NetherCraft", mc: "1.20.1", ver: "1.8",
        downloads: 310_000, size: "11 MB", tags: &["孤岛", "硬核", "生存"], loaders: &[],
    },
    CatalogItem {
        id: "w-labyrinth", name: "Labyrinth 迷宫探险", glyph: "L", tone: "purple",
        source: "Modrinth", author: "PuzzleLab", mc: "1.21.1", ver: "0.9.4",
        downloads: 240_000, size: "5.4 MB", tags: &["迷宫", "解谜", "合作"], loaders: &[],
    },
    CatalogItem {
        id: "w-nether", name: "Nether Survival 下界求生", glyph: "下", tone: "red",
        source: "Modrinth", author: "Nether Studio", mc: "1.20.6", ver: "1.3",
        downloads: 190_000, size: "4.1 MB", tags: &["下界", "求生", "挑战"], loaders: &[],
    },
];

#[allow(dead_code)]
fn catalog_items(ci: usize) -> &'static [CatalogItem] {
    match ci {
        0 => PACKS,
        1 => MODS,
        2 => RESOURCEPACKS,
        3 => SHADERS,
        _ => WORLDS,
    }
}

fn catalog_meta(ci: usize) -> (&'static str, &'static str, bool, bool) {
    // (标题, 按钮文案, 需要实例文件夹, 是否模组)
    match ci {
        0 => ("整合包", "安装", true, false),
        1 => ("模组", "下载", true, true),
        2 => ("资源包", "下载", true, false),
        3 => ("光影包", "下载", true, false),
        _ => ("世界", "下载", true, false),
    }
}

fn catalog_key(ci: usize) -> &'static str {
    match ci {
        0 => "packs",
        1 => "mods",
        2 => "resourcepacks",
        3 => "shaders",
        _ => "worlds",
    }
}

/* ============================================================
   模块级持久状态（关闭重开保留）
   ============================================================ */

#[derive(Clone)]
#[allow(dead_code)]
struct CatalogHit {
    source: &'static str,
    project_id: String,
    cf_id: Option<u32>,
    cf_latest_file: Option<u32>,
    title: String,
    description: String,
    author: String,
    downloads: u64,
    versions: Vec<String>,
    latest_version: String,
    project_type: String,
    icon_url: String,
}

struct SearchState {
    hits: Option<Vec<CatalogHit>>,
    loading: bool,
    req_id: u64,
    key: Option<String>,
    debounce_pending: bool,
    due: Option<f64>,
}

impl Default for SearchState {
    fn default() -> Self {
        Self { hits: None, loading: false, req_id: 0, key: None, debounce_pending: false, due: None }
    }
}

struct CatalogState {
    q: String,
    source: u8,
    folder: String,
    instance: String,
    loaders: [bool; 4],
    search: SearchState,
}

impl Default for CatalogState {
    fn default() -> Self {
        Self {
            q: String::new(),
            source: 0,
            folder: String::new(),
            instance: String::new(),
            loaders: [false; 4],
            search: SearchState::default(),
        }
    }
}

struct PendingTask {
    done_key: String,
    task_id: u64,
    label: String,
    /// 若任务创建了新实例，失败/取消时清理该实例配置，避免留下损坏实例。
    new_instance: Option<crate::core::instance_ops::CreatedInstance>,
}

fn cleanup_new_instance(created: Option<crate::core::instance_ops::CreatedInstance>) {
    let Some(created) = created else { return };
    let svc = crate::core::services::services();
    let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    crate::core::instance_ops::discard_created_instance(
        &mut cfg,
        &created.id,
        created.owned_dir.as_deref(),
    );
}

struct Persist {
    cat: Cat,
    source: usize,
    game_filter: usize,
    selected_game: Option<usize>,
    games_folder: String,
    install_loader: usize,
    install_loader_ver: String,
    ping_ms: Option<u32>,
    game_versions: Option<Vec<CoreGameVersion>>,
    game_loading: bool,
    game_req_id: u64,
    game_key: Option<String>,
    fabric_versions: Option<Vec<String>>,
    fabric_loading: bool,
    fabric_req_id: u64,
    fabric_key: Option<String>,
    loader_extra_versions: Option<Vec<String>>,
    loader_extra_loading: bool,
    loader_extra_req: u64,
    loader_extra_key: Option<(usize, String)>,
    catalogs: [CatalogState; 5],
    done: HashSet<String>,
    pending: Vec<PendingTask>,
    ping_req_id: u64,
    ping_loading: bool,
    tasks: Vec<String>,
    open_menu: Option<(&'static str, u8)>,
    toast: Option<String>,
    toast_t: f32,
    invalid: bool,
    invalid_t: f32,
}

impl Default for Persist {
    fn default() -> Self {
        Self {
            cat: Cat::Games,
            source: 0,
            game_filter: 0,
            selected_game: None,
            games_folder: String::new(),
            install_loader: 0,
            install_loader_ver: String::new(),
            ping_ms: None,
            game_versions: None,
            game_loading: false,
            game_req_id: 0,
            game_key: None,
            fabric_versions: None,
            fabric_loading: false,
            fabric_req_id: 0,
            fabric_key: None,
            loader_extra_versions: None,
            loader_extra_loading: false,
            loader_extra_req: 0,
            loader_extra_key: None,
            catalogs: std::array::from_fn(|_| CatalogState::default()),
            done: HashSet::new(),
            pending: Vec::new(),
            ping_req_id: 0,
            ping_loading: false,
            tasks: Vec::new(),
            open_menu: None,
            toast: None,
            toast_t: 0.0,
            invalid: false,
            invalid_t: 0.0,
        }
    }
}

fn persist() -> MutexGuard<'static, Persist> {
    static STORE: OnceLock<Mutex<Persist>> = OnceLock::new();
    STORE
        .get_or_init(|| Mutex::new(Persist::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/* ---------- 后台网络请求结果槽位 ---------- */

struct GameFetchResult {
    id: u64,
    result: Result<Vec<CoreGameVersion>, String>,
}

struct FabricFetchResult {
    id: u64,
    mc: String,
    result: Result<Vec<providers::FabricLoader>, String>,
}

struct LoaderFetchResult {
    id: u64,
    loader: usize,
    mc: String,
    result: Result<Vec<String>, String>,
}

struct SearchOutcome {
    hits: Vec<CatalogHit>,
    warning: Option<String>,
}

struct SearchFetchResult {
    id: u64,
    ci: usize,
    key: String,
    result: Result<SearchOutcome, String>,
}

struct PingFetchResult {
    id: u64,
    result: Result<u128, String>,
}

static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);

fn next_req_id() -> u64 {
    NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed)
}

fn game_slot() -> &'static Mutex<Vec<GameFetchResult>> {
    static SLOT: OnceLock<Mutex<Vec<GameFetchResult>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(Vec::new()))
}

fn fabric_slot() -> &'static Mutex<Vec<FabricFetchResult>> {
    static SLOT: OnceLock<Mutex<Vec<FabricFetchResult>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(Vec::new()))
}

fn search_slot() -> &'static Mutex<Vec<SearchFetchResult>> {
    static SLOT: OnceLock<Mutex<Vec<SearchFetchResult>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(Vec::new()))
}

fn loader_slot() -> &'static Mutex<Vec<LoaderFetchResult>> {
    static SLOT: OnceLock<Mutex<Vec<LoaderFetchResult>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(Vec::new()))
}

fn ping_slot() -> &'static Mutex<Vec<PingFetchResult>> {
    static SLOT: OnceLock<Mutex<Vec<PingFetchResult>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(Vec::new()))
}

fn take_ping_results() -> Vec<PingFetchResult> {
    match ping_slot().lock() {
        Ok(mut g) => std::mem::take(&mut *g),
        Err(e) => std::mem::take(&mut *e.into_inner()),
    }
}

fn take_loader_results() -> Vec<LoaderFetchResult> {
    match loader_slot().lock() {
        Ok(mut g) => std::mem::take(&mut *g),
        Err(e) => std::mem::take(&mut *e.into_inner()),
    }
}

fn take_game_results() -> Vec<GameFetchResult> {
    match game_slot().lock() {
        Ok(mut g) => std::mem::take(&mut *g),
        Err(e) => std::mem::take(&mut *e.into_inner()),
    }
}

fn take_fabric_results() -> Vec<FabricFetchResult> {
    match fabric_slot().lock() {
        Ok(mut g) => std::mem::take(&mut *g),
        Err(e) => std::mem::take(&mut *e.into_inner()),
    }
}

fn take_search_results() -> Vec<SearchFetchResult> {
    match search_slot().lock() {
        Ok(mut g) => std::mem::take(&mut *g),
        Err(e) => std::mem::take(&mut *e.into_inner()),
    }
}

fn spawn_game_versions_fetch(key: String) -> u64 {
    let id = next_req_id();
    std::thread::spawn(move || {
        let result = providers::fetch_game_versions(&key);
        if let Ok(mut q) = game_slot().lock() {
            q.push(GameFetchResult { id, result });
        }
    });
    id
}

fn spawn_fabric_fetch(mc: String) -> u64 {
    let id = next_req_id();
    std::thread::spawn(move || {
        let result = providers::fetch_fabric_loaders(&mc);
        if let Ok(mut q) = fabric_slot().lock() {
            q.push(FabricFetchResult { id, mc, result });
        }
    });
    id
}

fn spawn_loader_fetch(loader: usize, mc: String) -> u64 {
    let id = next_req_id();
    std::thread::spawn(move || {
        let result: Result<Vec<String>, String> = match loader {
            2 => providers::fetch_forge_versions(&mc),
            3 => providers::fetch_neoforge_versions(&mc),
            4 => providers::fetch_quilt_loaders(&mc)
                .map(|list| list.into_iter().map(|l| l.version).collect()),
            _ => Ok(Vec::new()),
        };
        if let Ok(mut q) = loader_slot().lock() {
            q.push(LoaderFetchResult { id, loader, mc, result });
        }
    });
    id
}

fn spawn_search_fetch(
    ci: usize,
    key: String,
    query: String,
    project_type: &'static str,
    loaders: Vec<String>,
    mc_version: String,
    source: u8,
) -> u64 {
    let id = next_req_id();
    std::thread::spawn(move || {
        let mut hits: Vec<CatalogHit> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut warning: Option<String> = None;

        // 0 = 全部（Modrinth + CurseForge），1 = CurseForge，2 = Modrinth
        let want_mr = source != 1 && ci != 4;
        let want_cf = source != 2;

        if source == 2 && ci == 4 {
            warning = Some("Modrinth 不支持世界分类，请切换到 CurseForge".to_string());
        }

        if want_mr {
            match providers::search_modrinth_filtered(&query, project_type, &loaders, &mc_version) {
                Ok(list) => {
                    for h in list {
                        hits.push(CatalogHit {
                            source: "Modrinth",
                            project_id: h.project_id,
                            cf_id: None,
                            cf_latest_file: None,
                            title: h.title,
                            description: h.description,
                            author: h.author,
                            downloads: h.downloads,
                            versions: h.versions,
                            latest_version: String::new(),
                            project_type: h.project_type,
                            icon_url: h.icon_url,
                        });
                    }
                }
                Err(e) => errors.push(format!("Modrinth: {e}")),
            }
        }

        if want_cf {
            if providers::curseforge_available() {
                let cf_class = match ci {
                    0 => 4471, // Modpacks
                    1 => 6,    // Mods
                    2 => 12,   // Resource Packs
                    3 => 6552, // Shaders
                    _ => 17,   // Worlds / Maps
                };
                let loader_type = if loaders.len() == 1 {
                    match loaders[0].to_ascii_lowercase().as_str() {
                        "forge" => Some(1),
                        "fabric" => Some(3),
                        "quilt" => Some(4),
                        "neoforge" => Some(5),
                        _ => None,
                    }
                } else {
                    None
                };
                let gv = if mc_version.trim().is_empty() {
                    None
                } else {
                    Some(mc_version.as_str())
                };
                match providers::search_curseforge(&query, Some(cf_class), gv, loader_type, 0, 20) {
                    Ok(list) => {
                        for h in list {
                            let cf_id = h.id;
                            hits.push(CatalogHit {
                                source: "CurseForge",
                                project_id: cf_id.to_string(),
                                cf_id: Some(cf_id),
                                cf_latest_file: h.latest_files.first().copied(),
                                title: h.name,
                                description: h.summary,
                                author: h.author,
                                downloads: h.download_count,
                                versions: Vec::new(),
                                latest_version: String::new(),
                                project_type: String::new(),
                                icon_url: h.logo_url,
                            });
                        }
                    }
                    Err(e) => errors.push(format!("CurseForge: {e}")),
                }
            } else if source == 1 || !want_mr {
                errors.push("未配置 CurseForge API Key".to_string());
            } else {
                warning = Some("未配置 CurseForge API Key，仅显示 Modrinth".to_string());
            }
        }

        let result = if hits.is_empty() && !errors.is_empty() {
            Err(errors.join("; "))
        } else {
            if !errors.is_empty() {
                let joined = errors.join("; ");
                crate::core::logger::warn(format!("catalog search partial failure (cat={ci}): {joined}"));
                if warning.is_none() {
                    warning = Some(joined);
                }
            }
            Ok(SearchOutcome { hits, warning })
        };
        if let Ok(mut q) = search_slot().lock() {
            q.push(SearchFetchResult { id, ci, key, result });
        }
    });
    id
}

fn source_index_from_config() -> usize {
    let src = crate::core::http::source_name();
    match src.trim().to_ascii_lowercase().as_str() {
        "official" => 1,
        "bmclapi" => 2,
        "bangbang" => 3,
        "custom" => 4,
        _ => 0,
    }
}

fn spawn_ping(source: usize) -> u64 {
    let id = next_req_id();
    let key = source_key(source);
    let url = match key {
        "bmclapi" | "bangbang" => providers::BMCLAPI_MANIFEST_URL.to_string(),
        "custom" => {
            let mirror = crate::core::http::custom_mirror();
            if mirror.starts_with("http://") || mirror.starts_with("https://") {
                format!("{}/mc/game/version_manifest_v2.json", mirror.trim_end_matches('/'))
            } else {
                providers::MOJANG_MANIFEST_URL.to_string()
            }
        }
        _ => providers::MOJANG_MANIFEST_URL.to_string(),
    };
    std::thread::spawn(move || {
        let result = crate::core::http::test_connection(&url);
        if let Ok(mut q) = ping_slot().lock() {
            q.push(PingFetchResult { id, result });
        }
    });
    id
}

struct State {
    cache: Option<ImageCache>,
    bg: Option<Image>,
    edits: [TextEdit; 5],
    last_t: f64,
    seen_scale: f32,
    seen_ui_rev: u64,
    thumbs: crate::ui::thumbs::ThumbSet,
}

impl State {
    fn new() -> Self {
        let mut p = persist();
        p.toast = None;
        p.toast_t = 0.0;
        p.invalid = false;
        p.invalid_t = 0.0;
        p.open_menu = None;
        p.source = source_index_from_config();
        let edits = std::array::from_fn(|i| TextEdit::new(p.catalogs[i].q.clone()));
        drop(p);
        Self {
            cache: None,
            bg: None,
            edits,
            last_t: 0.0,
            seen_scale: crate::ui::scale::current(),
            seen_ui_rev: 0,
            thumbs: crate::ui::thumbs::ThumbSet::new(),
        }
    }

    fn setup(s: &mut State, waker: Waker) {
        crate::ui::scale::detect_os_scale();
        let cache = ImageCache::new(waker);
        let bg = cache.load_scaled(NETHERRACK_PNG, 64.0, 2.0);
        let _ = bg.wait();
        s.bg = Some(bg);
        s.cache = Some(cache);
    }
}

fn source_key(src: usize) -> &'static str {
    match src {
        0 => "auto",
        1 => "official",
        2 => "bmclapi",
        3 => "bangbang",
        4 => "custom",
        _ => "auto",
    }
}

fn search_project_type(ci: usize) -> &'static str {
    match ci {
        0 => "modpack",
        1 => "mod",
        2 => "resourcepack",
        3 => "shader",
        _ => "mod",
    }
}

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let dt = (t - s.last_t).clamp(0.0, 0.25) as f32;
    s.last_t = t;

    let game_results = take_game_results();
    let fabric_results = take_fabric_results();
    let loader_results = take_loader_results();
    let search_results = take_search_results();
    let ping_results = take_ping_results();

    let mut p = persist();
    let mut changed = crate::ui::scale::sync_resize(&mut s.seen_scale, (WIN_W, WIN_H), tx)
        || crate::ui::i18n::poll_window(&mut s.seen_ui_rev);
    if p.toast.is_some() {
        p.toast_t -= dt;
        if p.toast_t <= 0.0 {
            p.toast = None;
            p.toast_t = 0.0;
            changed = true;
        }
    }
    if p.invalid {
        p.invalid_t -= dt;
        if p.invalid_t <= 0.0 {
            p.invalid = false;
            p.invalid_t = 0.0;
            changed = true;
        }
    }

    if let Some(note) = MODRINTH_NOTICE.lock().ok().and_then(|mut g| g.take()) {
        add_toast(&mut p, &format!("注意：{note}"));
        changed = true;
    }
    for res in game_results {
        if p.game_req_id == res.id {
            p.game_req_id = 0;
            p.game_loading = false;
            match res.result {
                Ok(list) => {
                    p.game_versions = Some(list);
                    changed = true;
                }
                Err(e) => {
                    crate::core::logger::error(format!("game versions fetch failed: {e}"));
                    p.game_versions = None;
                    let short: String = e.chars().take(48).collect();
                    add_toast(&mut p, &format!("加载 Minecraft 版本失败：{short}"));
                    changed = true;
                }
            }
        }
    }

    for res in fabric_results {
        if p.fabric_req_id == res.id {
            p.fabric_req_id = 0;
            p.fabric_loading = false;
            if p.fabric_key.as_deref() == Some(res.mc.as_str()) {
                match res.result {
                    Ok(list) if !list.is_empty() => {
                        let versions: Vec<String> = list.into_iter().map(|l| l.version).collect();
                        if p.install_loader == 1 && !versions.contains(&p.install_loader_ver) {
                            p.install_loader_ver = versions[0].clone();
                        }
                        p.fabric_versions = Some(versions);
                        changed = true;
                    }
                    Err(e) => {
                        let short: String = e.chars().take(48).collect();
                        add_toast(&mut p, &format!("加载 Fabric 版本失败：{short}"));
                        p.fabric_versions = None;
                        changed = true;
                    }
                    _ => {
                        p.fabric_versions = None;
                        changed = true;
                    }
                }
            }
        }
    }

    for res in loader_results {
        if p.loader_extra_req == res.id {
            p.loader_extra_req = 0;
            p.loader_extra_loading = false;
            if p.loader_extra_key.as_ref() == Some(&(res.loader, res.mc.clone())) {
                match res.result {
                    Ok(list) if !list.is_empty() => {
                        if p.install_loader == res.loader && !list.contains(&p.install_loader_ver) {
                            p.install_loader_ver = list[0].clone();
                        }
                        p.loader_extra_versions = Some(list);
                        changed = true;
                    }
                    Err(e) => {
                        let short: String = e.chars().take(48).collect();
                        add_toast(&mut p, &format!("加载加载器版本失败：{short}"));
                        p.loader_extra_versions = None;
                        changed = true;
                    }
                    _ => {
                        p.loader_extra_versions = None;
                        changed = true;
                    }
                }
            }
        }
    }

    for res in ping_results {
        if p.ping_req_id == res.id {
            p.ping_req_id = 0;
            p.ping_loading = false;
            match res.result {
                Ok(ms) => {
                    p.ping_ms = Some(ms.min(u32::MAX as u128) as u32);
                    add_toast(&mut p, "测速完成");
                }
                Err(e) => {
                    crate::core::logger::error(format!("download source ping failed: {e}"));
                    p.ping_ms = None;
                    let msg: String = e.chars().take(60).collect();
                    add_toast(&mut p, &format!("测速失败: {msg}"));
                }
            }
            changed = true;
        }
    }

    for res in search_results {
        let matched = res.ci < p.catalogs.len()
            && p.catalogs[res.ci].search.req_id == res.id
            && p.catalogs[res.ci].search.key.as_deref() == Some(res.key.as_str());
        if matched {
            let mut toast_msg: Option<String> = None;
            {
                let cs = &mut p.catalogs[res.ci];
                cs.search.req_id = 0;
                cs.search.loading = false;
                match res.result {
                    Ok(outcome) => {
                        if let Some(warn) = outcome.warning {
                            toast_msg = Some(warn);
                        }
                        cs.search.hits = Some(outcome.hits);
                        changed = true;
                    }
                    Err(e) => {
                        crate::core::logger::error(format!("catalog search failed (cat={}): {e}", res.ci));
                        cs.search.hits = Some(Vec::new());
                        let short: String = e.chars().take(48).collect();
                        toast_msg = Some(format!("搜索失败: {short}"));
                        changed = true;
                    }
                }
            }
            if let Some(msg) = toast_msg {
                add_toast(&mut p, &msg);
            }
        }
    }

    // 处理已提交的下载/安装任务完成状态
    if !p.pending.is_empty() {
        let tasks = &crate::core::services::services().tasks;
        let pending_items = std::mem::take(&mut p.pending);
        let mut keep = Vec::new();
        for pt in pending_items {
            match tasks.lookup(pt.task_id) {
                Some(snap) => match snap.state {
                    TaskState::Succeeded => {
                        p.done.remove(&pt.done_key);
                        let msg = format!("完成: {}", pt.label);
                        add_toast(&mut p, &msg);
                        bump(Domain::Instances);
                        bump(Domain::Config);
                        changed = true;
                    }
                    TaskState::Failed | TaskState::Cancelled => {
                        p.done.remove(&pt.done_key);
                        cleanup_new_instance(pt.new_instance);
                        let detail = snap
                            .message
                            .as_deref()
                            .unwrap_or(if snap.state == TaskState::Cancelled { "已取消" } else { "失败" });
                        let short: String = detail.chars().take(50).collect();
                        add_toast(&mut p, &format!("失败: {} · {short}", pt.label));
                        bump(Domain::Instances);
                        bump(Domain::Config);
                        changed = true;
                    }
                    TaskState::Queued | TaskState::Running => keep.push(pt),
                },
                None => {
                    p.done.remove(&pt.done_key);
                    cleanup_new_instance(pt.new_instance);
                    add_toast(&mut p, &format!("失败: {} · 任务已取消或被移除", pt.label));
                    bump(Domain::Instances);
                    bump(Domain::Config);
                    changed = true;
                }
            }
        }
        p.pending = keep;
    }

    if p.cat == Cat::Games {
        let key = source_key(p.source).to_string();
        if p.game_key.as_deref() != Some(key.as_str()) {
            let id = spawn_game_versions_fetch(key.clone());
            p.game_key = Some(key);
            p.game_req_id = id;
            p.game_loading = true;
            p.game_versions = None;
            changed = true;
        }

        if p.install_loader == 1 {
            let mc_opt = {
                let rows = game_rows(&p);
                p.selected_game.and_then(|gi| rows.get(gi).map(|r| r.id.clone()))
            };
            if let Some(mc) = mc_opt {
                if p.fabric_key.as_deref() != Some(mc.as_str()) {
                    let id = spawn_fabric_fetch(mc.clone());
                    p.fabric_key = Some(mc);
                    p.fabric_req_id = id;
                    p.fabric_loading = true;
                    p.fabric_versions = None;
                    changed = true;
                }
            }
        } else if matches!(p.install_loader, 2 | 3 | 4) {
            let loader = p.install_loader;
            let mc_opt = {
                let rows = game_rows(&p);
                p.selected_game.and_then(|gi| rows.get(gi).map(|r| r.id.clone()))
            };
            if let Some(mc) = mc_opt {
                let want = (loader, mc.clone());
                if p.loader_extra_key.as_ref() != Some(&want) {
                    let id = spawn_loader_fetch(loader, mc.clone());
                    p.loader_extra_key = Some(want);
                    p.loader_extra_req = id;
                    p.loader_extra_loading = true;
                    p.loader_extra_versions = None;
                    changed = true;
                }
            }
        }
    }

    if let Some(ci) = p.cat.catalog_index() {
        let cs = &mut p.catalogs[ci];
        let query = cs.q.trim().to_string();
        let instance_id = if ci == 0 { String::new() } else { cs.instance.clone() };
        let selected_inst = if instance_id.trim().is_empty() {
            None
        } else {
            let cfg = crate::core::services::services()
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            cfg.instances.iter().find(|i| i.id == instance_id).cloned()
        };
        let mc_version = if ci == 0 {
            String::new()
        } else {
            selected_inst
                .as_ref()
                .map(|i| i.game_version.trim().to_string())
                .unwrap_or_default()
        };
        let mut loaders = Vec::new();
        if ci == 1 {
            for i in 0..4 {
                if cs.loaders[i] {
                    loaders.push(MOD_LOADERS[i].to_string());
                }
            }
            if loaders.is_empty() {
                if let Some(label) = selected_inst
                    .as_ref()
                    .and_then(|i| normalize_loader_label(&i.loader))
                {
                    if matches!(label, "Fabric" | "Forge" | "NeoForge" | "Quilt") {
                        loaders.push(label.to_string());
                    }
                }
            }
        }
        let key = format!(
            "{}|{}|{}|{}|{}|{}",
            ci,
            cs.source,
            query,
            loaders.join(","),
            mc_version,
            cs.instance
        );
        if cs.search.debounce_pending {
            cs.search.debounce_pending = false;
            cs.search.due = Some(t + 0.35);
            changed = true;
        }
        let mut should_start = false;
        if let Some(due) = cs.search.due {
            if t >= due {
                cs.search.due = None;
                if cs.search.key.as_deref() != Some(key.as_str()) {
                    should_start = true;
                }
            }
        } else if cs.search.key.as_deref() != Some(key.as_str()) {
            should_start = true;
        }
        if should_start {
            let id = spawn_search_fetch(
                ci,
                key.clone(),
                query,
                search_project_type(ci),
                loaders,
                mc_version,
                cs.source,
            );
            cs.search.key = Some(key);
            cs.search.req_id = id;
            cs.search.loading = true;
            cs.search.hits = None;
            changed = true;
        }
    }

    let active = p.toast.is_some() || p.invalid || !p.pending.is_empty() || p.ping_loading;
    let pending = p.game_loading
        || p.fabric_loading
        || !p.pending.is_empty()
        || p.ping_loading
        || p.catalogs
            .iter()
            .any(|c| c.search.loading || c.search.debounce_pending || c.search.due.is_some());
    drop(p);
    if active || pending {
        tx.wake_after(Duration::from_millis(80));
    }
    if s.thumbs.pending() {
        tx.wake_after(Duration::from_millis(140));
    }
    changed
}

/* ============================================================
   数据转换 / 请求辅助
   ============================================================ */

struct GameRow {
    id: String,
    kind: u8,
    date: String,
    size: String,
}

fn iso_date(raw: &str) -> String {
    if raw.is_empty() {
        return "--".to_string();
    }
    let short: String = raw.chars().take(10).collect();
    if short.len() >= 10 { short } else { raw.to_string() }
}

fn game_rows(p: &Persist) -> Vec<GameRow> {
    // 只展示真实从 Mojang/镜像清单拉取到的版本；加载失败或加载中返回空列表，不再用硬编码假数据兜底。
    let Some(list) = &p.game_versions else {
        return Vec::new();
    };
    list.iter()
        .map(|v| {
            let kind = match v.kind.as_str() {
                "release" => 0,
                "snapshot" => 1,
                _ => 2,
            };
            let raw_date = if !v.release_time.is_empty() { &v.release_time } else { &v.time };
            GameRow {
                id: v.id.clone(),
                kind,
                date: iso_date(raw_date),
                size: "--".to_string(),
            }
        })
        .collect()
}

fn fabric_versions_for<'a>(p: &'a Persist, mc: &str) -> Option<&'a Vec<String>> {
    if p.fabric_key.as_deref() == Some(mc) {
        if let Some(versions) = &p.fabric_versions {
            if !versions.is_empty() {
                return Some(versions);
            }
        }
    }
    None
}

fn loader_versions_for(p: &Persist, loader: usize, mc: &str) -> Vec<String> {
    if loader == 1 {
        if let Some(versions) = fabric_versions_for(p, mc) {
            return versions.clone();
        }
    }
    if matches!(loader, 2 | 3 | 4) {
        if p.loader_extra_key.as_ref() == Some(&(loader, mc.to_string())) {
            if let Some(versions) = &p.loader_extra_versions {
                if !versions.is_empty() {
                    return versions.clone();
                }
            }
        }
    }
    // 加载器版本必须从线上元数据获取；未加载/加载失败时返回空，不展示硬编码假版本。
    let _ = (loader, mc);
    Vec::new()
}

#[derive(Clone)]
struct ItemView {
    id: String,
    project_id: Option<String>,
    cf_id: Option<u32>,
    cf_latest_file: Option<u32>,
    name: String,
    glyph: String,
    tone: &'static str,
    source: &'static str,
    author: String,
    mc: String,
    ver: String,
    downloads: u32,
    size: String,
    icon_url: String,
}

#[allow(dead_code)]
fn demo_view(it: &CatalogItem) -> ItemView {
    ItemView {
        id: it.id.to_string(),
        project_id: None,
        cf_id: None,
        cf_latest_file: None,
        name: it.name.to_string(),
        glyph: it.glyph.to_string(),
        tone: it.tone,
        source: it.source,
        author: it.author.to_string(),
        mc: it.mc.to_string(),
        ver: it.ver.to_string(),
        downloads: it.downloads,
        size: it.size.to_string(),
        icon_url: String::new(),
    }
}

fn hit_view(hit: &CatalogHit, mc: &str) -> ItemView {
    let id = if hit.source == "CurseForge" {
        hit.cf_id.map(|v| v.to_string()).unwrap_or_else(|| hit.project_id.clone())
    } else {
        hit.project_id.clone()
    };
    let name = if hit.title.trim().is_empty() { id.clone() } else { hit.title.clone() };
    let mut chars = name.chars().filter(|c| !c.is_whitespace());
    let first = chars.next().unwrap_or('?');
    let glyph = match chars.next() {
        Some(second) if first.is_ascii() => {
            format!("{}{}", first.to_ascii_uppercase(), second.to_ascii_uppercase())
        }
        _ => first.to_uppercase().collect(),
    };
    let tone = match id.bytes().fold(0u32, |a, b| a.wrapping_add(b as u32)) % 6 {
        0 => "gold",
        1 => "orange",
        2 => "red",
        3 => "teal",
        4 => "green",
        _ => "purple",
    };
    let mc_text = if !mc.trim().is_empty() {
        mc.trim().to_string()
    } else if let Some(v) = hit.versions.first() {
        v.clone()
    } else {
        "--".to_string()
    };
    ItemView {
        id: id.clone(),
        project_id: if hit.project_id.trim().is_empty() {
            None
        } else {
            Some(hit.project_id.clone())
        },
        cf_id: hit.cf_id,
        cf_latest_file: hit.cf_latest_file,
        name,
        glyph,
        tone,
        source: hit.source,
        author: hit.author.clone(),
        mc: mc_text,
        ver: if hit.latest_version.trim().is_empty() {
            "最新".to_string()
        } else {
            hit.latest_version.clone()
        },
        downloads: hit.downloads.min(u32::MAX as u64) as u32,
        size: "--".to_string(),
        icon_url: hit.icon_url.clone(),
    }
}

fn safe_filename(name: &str) -> String {
    crate::core::config::sanitize_download_file_name(name, "download.bin")
}


/* ============================================================
   小工具 / 图标 / 控件
   ============================================================ */

fn add_toast(p: &mut Persist, msg: &str) {
    p.toast = Some(msg.to_string());
    p.toast_t = 1.9;
}

fn fmt_downloads(n: u32) -> String {
    if n >= 1_000_000 {
        let s = format!("{:.1}", n as f32 / 1_000_000.0);
        format!("{}M", s.strip_suffix(".0").unwrap_or(&s))
    } else if n >= 1_000 {
        let s = if n >= 100_000 {
            format!("{}", n / 1_000)
        } else {
            format!("{:.1}", n as f32 / 1_000.0)
        };
        format!("{}K", s.strip_suffix(".0").unwrap_or(&s))
    } else {
        format!("{n}")
    }
}

fn resolved_source_text(src: usize) -> &'static str {
    match src {
        1 => "Mojang",
        2 => "BMCLAPI",
        3 => "BangBangAPI",
        4 => "自定义",
        _ => "自动·BMCLAPI",
    }
}

fn stroke_icon(d: &str, vb: f32, size: f32, width: f32, color: Color) -> El {
    canvas(
        Shape::new()
            .view_box(vb, vb)
            .stroke_svg(d, width, LineCap::Round, color),
    )
    .size(size, size)
}

fn nav_icon(kind: &str, color: Color) -> El {
    let d = match kind {
        "game" => "M7 1.4l5.2 2.8v5.6L7 12.6 1.8 9.8V4.2zM1.8 4.2L7 7l5.2-2.8M7 7v5.5",
        "pack" => "M2 4.6l1.6-2.4h6.8L12 4.6v6.2a1 1 0 01-1 1H3a1 1 0 01-1-1zM2 4.6h10M5.4 7.4h3.2",
        "mod" => "M2 2h4v4H2zM8 2h4v4H8zM2 8h4v4H2zM10 8v4M8 10h4",
        "resource" => "M1.8 2.2h10.4v9.6H1.8zM4.9 4.4a1 1 0 100 2 1 1 0 100-2zM2.2 10.3l3-2.9 2.2 2.1 1.7-1.6 2.7 2.6",
        "shader" => "M9.3 7a2.3 2.3 0 11-4.6 0a2.3 2.3 0 114.6 0zM7 1.2v1.6M7 11.2v1.6M1.2 7h1.6M11.2 7h1.6M2.9 2.9l1.1 1.1M10 10l1.1 1.1M11.1 2.9L10 4M4 10l-1.1 1.1",
        _ => "M12.1 7a5.1 5.1 0 11-10.2 0a5.1 5.1 0 1110.2 0zM1.9 7h10.2M7 1.9c1.8 1.5 2.4 3.1 2.4 5.1S8.8 10.6 7 12.1M7 1.9C5.2 3.4 4.6 5 4.6 7s.6 3.6 2.4 5.1",
    };
    stroke_icon(d, 14.0, 14.0, 1.2, color)
}

fn icon_min() -> El {
    el().size(10.0, 1.0).fill(c("#f4e6da"))
}

fn icon_max() -> El {
    el().size(9.0, 9.0).border(1.0, c("#f4e6da"))
}

fn icon_close() -> El {
    canvas(
        Shape::new()
            .view_box(10.0, 10.0)
            .stroke_svg("M1 1L9 9M9 1L1 9", 1.2, LineCap::Butt, c("#f4e6da")),
    )
    .size(10.0, 10.0)
}

fn chevron(color: Color) -> El {
    canvas(
        Shape::new()
            .view_box(8.0, 4.0)
            .fill_svg("M0 0h8v1H7v1H6v1H5v1H3V3H2V2H1V1H0V0z", color),
    )
    .size(8.0, 4.0)
}

fn check_icon(color: Color) -> El {
    canvas(
        Shape::new()
            .view_box(11.0, 9.0)
            .stroke_svg("M1 4.5l3 3L10 1", 1.8, LineCap::Round, color),
    )
    .size(11.0, 9.0)
}

fn tone_colors(tone: &str) -> (&'static str, &'static str, &'static str) {
    match tone {
        "orange" => ("#ffb066", "#d9561f", "#2a1004"),
        "red" => ("#e9694a", "#8f2218", "#ffe6dc"),
        "teal" => ("#6bc7b2", "#1f776f", "#06221f"),
        "green" => ("#9bdc72", "#3f8b3a", "#0d2410"),
        "blue" => ("#7cb6ff", "#2f5cb8", "#081a33"),
        "purple" => ("#c59bff", "#6b3cb8", "#1d0b33"),
        _ => ("#ffd27a", "#d9902a", "#2a1004"),
    }
}

fn icon_box(glyph: Option<&str>, tone: &str) -> El {
    let (top, bottom, fg) = tone_colors(tone);
    let mut face = el().size(34.0, 34.0);
    match glyph {
        Some(g) => {
            let size = if g.chars().count() <= 1 { 15.0 } else { 12.0 };
            face = face.child(
                text(g)
                    .font(theme::title_size(size))
                    .color(c(fg))
                    .nowrap(),
            );
        }
        None => {
            face = face.child(stroke_icon(
                "M8 1.8l5.5 3v6.4L8 14.2l-5.5-3V4.8zM2.5 4.8L8 7.9l5.5-3.1M8 7.9v6.3",
                16.0,
                16.0,
                1.4,
                c(fg),
            ));
        }
    }
    face.center()
        .radius(5.0)
        .linear_gradient(2.79, [(0.0, c(top)), (1.0, c(bottom))])
        .shadow(2.0, 2.0, rgba(0.0, 0.0, 0.0, 0.3))
}

fn item_thumb(it: &ItemView, image: Option<&Image>) -> El {
    if let Some(img) = image {
        // 图片仍在解码时 size() 为 None，先显示 glyph，解码完成后自动替换。
        if img.size().is_some() {
            return crate::ui::thumbs::thumb_el(img, 34.0);
        }
    }
    icon_box(Some(it.glyph.as_str()), it.tone)
}

#[derive(Clone, Copy)]
enum BadgeKind {
    Normal,
    Dim,
    Accent,
    Cf,
    Mr,
}

fn badge_(label: impl Into<String>, kind: BadgeKind) -> El {
    let color = match kind {
        BadgeKind::Normal => c("#ffe1c2"),
        BadgeKind::Dim => c("#cdb09d"),
        BadgeKind::Accent => c("#2a1004"),
        BadgeKind::Cf => c("#ffd9b8"),
        BadgeKind::Mr => c("#c9f4d2"),
    };
    let label = label.into();
    let mut b = row()
        .items_center()
        .px(6.0)
        .py(1.0)
        .radius(3.0)
        .child(text(label).font(theme::body()).color(color).nowrap());
    match kind {
        BadgeKind::Normal => b = b.fill(ca("#ff963c", 0.15)).border(1.0, ca("#ffb46e", 0.22)),
        BadgeKind::Dim => b = b.fill(ca("#ffdcbe", 0.07)).border(1.0, ca("#ffdcbe", 0.12)),
        BadgeKind::Accent => {
            b = b.linear_gradient(std::f32::consts::PI, [(0.0, c("#ffb347")), (1.0, c("#e5761f"))])
        }
        BadgeKind::Cf => b = b.fill(ca("#ff6e1e", 0.18)).border(1.0, ca("#ff965a", 0.30)),
        BadgeKind::Mr => b = b.fill(ca("#32be78", 0.16)).border(1.0, ca("#6edca0", 0.30)),
    }
    b
}

fn source_badge(src: &str) -> El {
    let kind = if src == "CurseForge" { BadgeKind::Cf } else { BadgeKind::Mr };
    badge_(src, kind)
}

fn titlebar_btn(icon: El, key: &'static str, label: &'static str) -> El {
    el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(46.0, TITLE_H)
        .center()
        .hover_fill(rgba(1.0, 1.0, 1.0, 0.13))
        .press_fill(rgba(1.0, 1.0, 1.0, 0.21))
        .child(icon)
}

fn titlebar() -> El {
    row()
        .key("titlebar")
        .w_full()
        .h(TITLE_H)
        .items_center()
        .window_drag()
        .linear_gradient(
            std::f32::consts::PI,
            [
                (0.0, rgba(38.0 / 255.0, 19.0 / 255.0, 16.0 / 255.0, 0.46)),
                (1.0, rgba(20.0 / 255.0, 10.0 / 255.0, 9.0 / 255.0, 0.34)),
            ],
        )
        .border_sides([0.0, 0.0, 1.0, 0.0], ca("#ffaa64", 0.16))
        .child(
            el()
                .key("title-logo")
                .ml(14.0)
                .w_fit()
                .h_fit()
                .child(grid8(art::HAMMER, 2.25)),
        )
        .child(
            text("资源下载")
                .font(theme::title())
                .color(theme::title_text())
                .ml(9.0)
                .grow(1.0),
        )
        .child(
            titlebar_btn(icon_min(), "win-min", "最小化")
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.minimize()),
        )
        .child(
            titlebar_btn(icon_max(), "win-max", "最大化")
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.toggle_maximized()),
        )
        .child(
            titlebar_btn(icon_close(), "win-close", "关闭")
                .hover_fill(ca("#d92a1e", 0.95))
                .press_fill(ca("#b31f16", 0.95))
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.close_window()),
        )
}

fn segmented(
    prefix: &'static str,
    labels: &[&'static str],
    selected: usize,
    kind: SegKind,
) -> El {
    let mut seg = row()
        .w_fit()
        .h_fit()
        .gap(2.0)
        .padding(2.0)
        .radius(5.0)
        .fill(ca("#0c0504", 0.55))
        .border(1.0, theme::line());
    for (i, label) in labels.iter().enumerate() {
        let on = i == selected;
        let mut item = row()
            .key(format!("{prefix}-{i}"))
            .role("button")
            .label(*label)
            .focusable(true)
            .h(24.0)
            .px(10.0)
            .center_y()
            .radius(3.0)
            .child(
                text(*label)
                    .font(theme::body())
                    .color(if on { c("#2a1004") } else { c("#cfae98") })
                    .nowrap(),
            )
            .on_press(move |_s: &mut State| {
                let mut p = persist();
                match kind {
                    SegKind::GameType => p.game_filter = i,
                    SegKind::Source(ci) => {
                        let new_src = i as u8;
                        let cs = &mut p.catalogs[ci];
                        if cs.source != new_src {
                            cs.source = new_src;
                            cs.search.debounce_pending = false;
                            cs.search.due = None;
                            cs.search.key = None;
                            cs.search.loading = false;
                            cs.search.req_id = 0;
                            cs.search.hits = None;
                        }
                    }
                }
                p.open_menu = None;
            });
        if on {
            item = item.linear_gradient(
                std::f32::consts::PI,
                [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))],
            );
        } else {
            item = item.hover_fill(rgba(1.0, 0.63, 0.31, 0.10));
        }
        seg = seg.child(item);
    }
    seg
}

#[derive(Clone, Copy)]
enum SegKind {
    GameType,
    Source(usize),
}

fn select_trigger(key: &'static str, label: &str, width: f32, menu: (&'static str, u8), full: bool) -> El {
    let mut t = row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .items_center()
        .justify_between()
        .gap(8.0)
        .radius(4.0)
        .fill(c("#2c1510"))
        .border(1.0, ca("#ffbe8c", 0.20))
        .hover_fill(c("#3a1b13"))
        .child(
            text(label.to_string())
                .font(theme::body())
                .color(c("#f4e7dc"))
                .nowrap()
                .truncate()
                .grow(1.0),
        )
        .child(chevron(theme::accent()))
        .on_press(move |_s: &mut State| {
            let mut p = persist();
            if p.open_menu == Some(menu) {
                p.open_menu = None;
            } else {
                p.open_menu = Some(menu);
            }
        });
    if full {
        t = t.w_full();
    } else {
        t = t.w(width);
    }
    t
}

/* ============================================================
   菜单浮层
   ============================================================ */

fn menu_h(n: usize) -> f32 {
    6.0 + 30.0 * n as f32
}

fn menu_pos(cx: &Cx<State>, trigger: &str, w: f32, h: f32, fallback: (f32, f32)) -> (f32, f32) {
    let rect = cx.window_layout(trigger).or_else(|| cx.layout(trigger));
    let (rx, ry, rh) = match rect {
        Some(r) => (r[0], r[1], r[3]),
        None => {
            let fx = fallback.0.min(WIN_W - w - 8.0).max(8.0);
            let fy = fallback.1.min(WIN_H - h - 8.0).max(TITLE_H + 4.0);
            return (fx, fy);
        }
    };
    let x = rx.min(WIN_W - w - 8.0).max(8.0);
    let below = ry + rh + 4.0;
    let above = ry - h - 4.0;
    let y = if below + h <= WIN_H - 8.0 || above < TITLE_H + 4.0 {
        below
    } else {
        above
    };
    let y = y.max(TITLE_H + 4.0).min(WIN_H - h - 8.0);
    (x, y)
}

fn menu_shell(key: &'static str, x: f32, y: f32, w: f32, items: Vec<El>) -> El {
    let mut m = col()
        .key(key)
        .absolute(x, y)
        .w(w)
        .padding(4.0)
        .gap(2.0)
        .radius(5.0)
        .fill(rgba(24.0 / 255.0, 11.0 / 255.0, 9.0 / 255.0, 0.96))
        .border(1.0, ca("#ffbe8c", 0.24))
        .shadow(8.0, 24.0, rgba(0.0, 0.0, 0.0, 0.5))
        .paint_order(250);
    for it in items {
        m = m.child(it);
    }
    m
}

fn option_row(
    key: String,
    label: String,
    selected: bool,
    on: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w_full()
        .h(28.0)
        .px(8.0)
        .items_center()
        .justify_between()
        .gap(8.0)
        .radius(3.0)
        .fill(if selected { ca("#ff781e", 0.24) } else { Color::TRANSPARENT })
        .hover_fill(ca("#ff8c32", 0.16))
        .on_press(on)
        .child(
            text(label)
                .font(theme::body())
                .color(if selected { c("#fff8ee") } else { c("#e6ccb9") })
                .nowrap()
                .truncate()
                .grow(1.0),
        )
        .child(if selected {
            check_icon(theme::accent2())
        } else {
            el().size(11.0, 9.0)
        })
}

fn checkbox_box(checked: bool) -> El {
    let mut box_el = el().size(12.0, 12.0).radius(3.0);
    if checked {
        box_el = box_el
            .center()
            .linear_gradient(std::f32::consts::PI, [(0.0, c("#ffb347")), (1.0, c("#e5761f"))])
            .border(1.0, ca("#ffdcbe", 0.4))
            .child(
                canvas(
                    Shape::new()
                        .view_box(8.0, 6.0)
                        .stroke_svg("M1 3l2 2 4-4", 1.5, LineCap::Round, c("#2a1004")),
                )
                .size(8.0, 6.0),
            );
    } else {
        box_el = box_el.fill(ca("#120807", 0.70)).border(1.5, ca("#ffbe8c", 0.35));
    }
    box_el
}

fn multi_row(
    key: String,
    label: &'static str,
    checked: bool,
    ci: usize,
    li: usize,
) -> El {
    row()
        .key(key)
        .role("checkbox")
        .label(label)
        .checked(checked)
        .focusable(true)
        .w_full()
        .h(28.0)
        .px(8.0)
        .items_center()
        .gap(8.0)
        .radius(3.0)
        .fill(Color::TRANSPARENT)
        .hover_fill(ca("#ff8c32", 0.16))
        .on_press(move |_s: &mut State| {
            let mut p = persist();
            let cs = &mut p.catalogs[ci];
            cs.loaders[li] = !cs.loaders[li];
            cs.search.debounce_pending = false;
            cs.search.due = None;
            p.open_menu = None;
        })
        .child(checkbox_box(checked))
        .child(
            text(label)
                .font(theme::body())
                .color(if checked { c("#fff8ee") } else { c("#e6ccb9") })
                .nowrap(),
        )
}

fn build_menu(p: &Persist, cx: &Cx<State>) -> Option<El> {
    let (kind, arg) = p.open_menu?;
    match kind {
        "source" => {
            let n = SOURCE_OPTIONS.len();
            let (x, y) = menu_pos(cx, "source-select", 142.0, menu_h(n), (224.0, 52.0));
            let mut items = Vec::new();
            for i in 0..n {
                let label = SOURCE_OPTIONS[i].to_string();
                let selected = p.source == i;
                items.push(option_row(
                    format!("source-opt-{i}"),
                    label.clone(),
                    selected,
                    move |_s: &mut State| {
                        crate::core::logger::info(format!("download source -> {label}"));
                        let src_key = source_key(i);
                        {
                            let svc = crate::core::services::services();
                            let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
                            cfg.launcher.download.source = src_key.to_string();
                            if let Err(e) = cfg.save_launcher() {
                                crate::core::logger::error(format!("save download source failed: {e}"));
                            }
                        }
                        bump(Domain::Config);
                        let mut p = persist();
                        p.source = i;
                        p.game_key = None;
                        p.game_versions = None;
                        p.fabric_key = None;
                        p.fabric_versions = None;
                        p.loader_extra_key = None;
                        p.loader_extra_versions = None;
                        p.ping_ms = None;
                        p.open_menu = None;
                        add_toast(&mut p, "已切换下载源");
                    },
                ));
            }
            Some(menu_shell("menu-source", x, y, 142.0, items))
        }
        "game_loader" => {
            let gi = p.selected_game?;
            let mc = game_rows(p).get(gi).map(|r| r.id.clone()).unwrap_or_default();
            let n = LOADER_NAMES.len();
            let (x, y) = menu_pos(cx, "game-loader-select", 176.0, menu_h(n), (172.0, 300.0));
            let mut items = Vec::new();
            for i in 0..n {
                let selected = p.install_loader == i;
                let mc_sel = mc.clone();
                items.push(option_row(
                    format!("game-loader-opt-{i}"),
                    LOADER_NAMES[i].to_string(),
                    selected,
                    move |_s: &mut State| {
                        let mut p = persist();
                        p.install_loader = i;
                        if i == 0 {
                            p.install_loader_ver.clear();
                        } else {
                            let vs = loader_versions_for(&p, i, &mc_sel);
                            p.install_loader_ver = vs.first().cloned().unwrap_or_default();
                        }
                        p.open_menu = None;
                    },
                ));
            }
            Some(menu_shell("menu-game-loader", x, y, 176.0, items))
        }
        "game_ver" => {
            let gi = p.selected_game?;
            let mc = game_rows(p).get(gi).map(|r| r.id.clone()).unwrap_or_default();
            let loader = p.install_loader;
            let vs = loader_versions_for(p, loader, &mc);
            let fabric_loading = loader == 1 && p.fabric_loading && fabric_versions_for(p, &mc).is_none();
            let h = if vs.is_empty() {
                menu_h(1)
            } else {
                menu_h(vs.len())
            };
            let (x, y) = menu_pos(cx, "game-ver-select", 176.0, h, (390.0, 300.0));
            let mut items = Vec::new();
            if vs.is_empty() {
                items.push(option_row(
                    "game-ver-opt-none".to_string(),
                    if fabric_loading { "加载中…" } else { "不支持" }.to_string(),
                    true,
                    move |_s: &mut State| {
                        persist().open_menu = None;
                    },
                ));
            } else {
                for (i, v) in vs.iter().enumerate() {
                    let selected = p.install_loader_ver == *v;
                    let ver_sel = v.clone();
                    items.push(option_row(
                        format!("game-ver-opt-{i}"),
                        v.clone(),
                        selected,
                        move |_s: &mut State| {
                            let mut p = persist();
                            p.install_loader_ver = ver_sel.clone();
                            p.open_menu = None;
                        },
                    ));
                }
            }
            Some(menu_shell("menu-game-ver", x, y, 176.0, items))
        }
        "instance" => {
            let ci = arg as usize;
            let entries = instance_list();
            let n = entries.len() + 1;
            let (x, y) = menu_pos(cx, "catalog-instance-select", 220.0, menu_h(n), (390.0, 120.0));
            let mut items = Vec::new();
            let current = p.catalogs.get(ci).map(|c| c.instance.clone()).unwrap_or_default();
            let empty = current.trim().is_empty();
            items.push(option_row(
                "instance-opt-0".to_string(),
                "选择实例".to_string(),
                empty,
                move |_s: &mut State| {
                    let mut p = persist();
                    if let Some(cs) = p.catalogs.get_mut(ci) {
                        cs.instance.clear();
                        cs.search.key = None;
                        cs.search.req_id = 0;
                        cs.search.loading = false;
                        cs.search.hits = None;
                        cs.search.debounce_pending = true;
                        cs.search.due = None;
                    }
                    p.invalid = false;
                    p.invalid_t = 0.0;
                    p.open_menu = None;
                },
            ));
            for (i, (id, name)) in entries.iter().enumerate() {
                let selected = current == *id;
                let id_sel = id.clone();
                let name_sel = name.clone();
                items.push(option_row(
                    format!("instance-opt-{}", i + 1),
                    name.clone(),
                    selected,
                    move |_s: &mut State| {
                        crate::core::logger::info(format!(
                            "download instance selected: cat={ci} id={id_sel} name={name_sel}"
                        ));
                        let mut p = persist();
                        if let Some(cs) = p.catalogs.get_mut(ci) {
                            cs.instance = id_sel.clone();
                            cs.search.key = None;
                            cs.search.req_id = 0;
                            cs.search.loading = false;
                            cs.search.hits = None;
                            cs.search.debounce_pending = true;
                            cs.search.due = None;
                        }
                        p.invalid = false;
                        p.invalid_t = 0.0;
                        p.open_menu = None;
                    },
                ));
            }
            Some(menu_shell("menu-instance", x, y, 220.0, items))
        }
        "folder" => {
            let is_games = arg == 5;
            let ci = arg as usize;
            let entries = manager_folders();
            let n = entries.len() + 1;
            let trigger_key = if is_games { "games-folder-select" } else { "catalog-folder-select" };
            let (x, y) = menu_pos(cx, trigger_key, 220.0, menu_h(n), (390.0, 120.0));
            let mut items = Vec::new();
            let current = if is_games {
                p.games_folder.clone()
            } else {
                p.catalogs[ci].folder.clone()
            };
            let empty = current.is_empty();
            items.push(option_row(
                "folder-opt-0".to_string(),
                "选择实例文件夹".to_string(),
                empty,
                move |_s: &mut State| {
                    let mut p = persist();
                    if is_games {
                        p.games_folder.clear();
                    } else {
                        p.catalogs[ci].folder.clear();
                    }
                    p.invalid = false;
                    p.invalid_t = 0.0;
                    p.open_menu = None;
                },
            ));
            for (i, folder) in entries.iter().enumerate() {
                let selected = current == *folder;
                let folder_sel = folder.clone();
                items.push(option_row(
                    format!("folder-opt-{}", i + 1),
                    folder.clone(),
                    selected,
                    move |_s: &mut State| {
                        crate::core::logger::info(format!(
                            "download folder selected: kind={} folder={}",
                            if is_games { "games" } else { "catalog" },
                            folder_sel
                        ));
                        let mut p = persist();
                        if is_games {
                            p.games_folder = folder_sel.clone();
                        } else {
                            p.catalogs[ci].folder = folder_sel.clone();
                        }
                        p.invalid = false;
                        p.invalid_t = 0.0;
                        p.open_menu = None;
                    },
                ));
            }
            Some(menu_shell("menu-folder", x, y, 220.0, items))
        }
        "mod_loaders" => {
            let ci = arg as usize;
            let n = MOD_LOADERS.len();
            let (x, y) = menu_pos(cx, "mod-loader-select", 156.0, menu_h(n), (380.0, 232.0));
            let mut items = Vec::new();
            for i in 0..n {
                items.push(multi_row(
                    format!("mod-loader-opt-{i}"),
                    MOD_LOADERS[i],
                    p.catalogs[ci].loaders[i],
                    ci,
                    i,
                ));
            }
            Some(menu_shell("menu-mod-loaders", x, y, 156.0, items))
        }
        _ => None,
    }
}

/* ============================================================
   页面：游戏
   ============================================================ */

/// 游戏版本缩略图：正式版草方块 / 快照书架 / 远古圆石。
fn game_block_icon(kind: u8) -> El {
    let (rows, top, bottom) = match kind {
        1 => (art::BOOKSHELF, "#b07c46", "#6b4325"),
        2 => (art::COBBLESTONE, "#a6a6a6", "#565656"),
        _ => (art::GRASS_BLOCK, "#8ed45a", "#7c4e2c"),
    };
    el().size(34.0, 34.0)
        .center()
        .radius(5.0)
        .linear_gradient(2.79, [(0.0, c(top)), (1.0, c(bottom))])
        .border(1.0, ca("#fff5dc", 0.18))
        .shadow(2.0, 2.0, rgba(0.0, 0.0, 0.0, 0.3))
        .child(grid8(rows, 3.75))
}

fn game_type_label(kind: u8) -> (&'static str, BadgeKind, &'static str) {
    match kind {
        1 => ("快照", BadgeKind::Normal, "teal"),
        2 => ("远古版本", BadgeKind::Dim, "purple"),
        _ => ("正式版", BadgeKind::Accent, "gold"),
    }
}

fn toggle_game(idx: usize) {
    let mut p = persist();
    if p.selected_game == Some(idx) {
        p.selected_game = None;
    } else {
        p.selected_game = Some(idx);
        p.install_loader = 0;
        p.install_loader_ver.clear();
    }
    p.open_menu = None;
}

fn folder_trigger(key: &'static str, arg: u8, current: &str, invalid: bool) -> El {
    let label = if current.trim().is_empty() {
        "选择实例文件夹".to_string()
    } else {
        current.to_string()
    };
    let unset = current.trim().is_empty();
    let mut trigger = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w(220.0)
        .h(28.0)
        .px(10.0)
        .items_center()
        .justify_between()
        .gap(8.0)
        .radius(4.0)
        .fill(c("#2c1510"))
        .border(
            if invalid { 1.5 } else { 1.0 },
            if invalid { c("#ff6e50") } else { ca("#ffbe8c", 0.20) },
        )
        .hover_fill(c("#3a1b13"))
        .on_press(move |_s: &mut State| {
            let mut p = persist();
            let menu = ("folder", arg);
            if p.open_menu == Some(menu) {
                p.open_menu = None;
            } else {
                p.open_menu = Some(menu);
            }
        })
        .child(
            text(label)
                .font(theme::body())
                .color(if unset { c("#8f6e5c") } else { c("#f4e7dc") })
                .nowrap()
                .truncate()
                .grow(1.0),
        )
        .child(chevron(theme::accent()));
    if invalid {
        trigger = trigger.outline(2.0, 0.0, ca("#ff5a32", 0.18));
    }
    trigger
}

fn instance_trigger(key: &'static str, ci: usize, current_id: &str, invalid: bool) -> El {
    let label = instance_label(current_id);
    let unset = current_id.trim().is_empty();
    let mut trigger = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w(220.0)
        .h(28.0)
        .px(10.0)
        .items_center()
        .justify_between()
        .gap(8.0)
        .radius(4.0)
        .fill(c("#2c1510"))
        .border(
            if invalid { 1.5 } else { 1.0 },
            if invalid { c("#ff6e50") } else { ca("#ffbe8c", 0.20) },
        )
        .hover_fill(c("#3a1b13"))
        .on_press(move |_s: &mut State| {
            let mut p = persist();
            let menu = ("instance", ci as u8);
            if p.open_menu == Some(menu) {
                p.open_menu = None;
            } else {
                p.open_menu = Some(menu);
            }
        })
        .child(
            text(label)
                .font(theme::body())
                .color(if unset { c("#8f6e5c") } else { c("#f4e7dc") })
                .nowrap()
                .truncate()
                .grow(1.0),
        )
        .child(chevron(theme::accent()));
    if invalid {
        trigger = trigger.outline(2.0, 0.0, ca("#ff5a32", 0.18));
    }
    trigger
}

fn games_page(p: &Persist) -> El {
    let rows_all = game_rows(p);
    let total_count = rows_all.len();
    let filtered: Vec<(usize, &GameRow)> = rows_all
        .iter()
        .enumerate()
        .filter(|(_, v)| p.game_filter == 3 || v.kind as usize == p.game_filter)
        .collect();
    let count_label = if p.game_loading {
        "加载中…".to_string()
    } else {
        format!("{} / {}", filtered.len(), total_count)
    };

    let filter_card = row()
        .w_full()
        .mt(0.0)
        .mb(10.0)
        .px(12.0)
        .py(8.0)
        .items_center()
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(segmented(
            "game-type",
            &GAME_TYPE_LABELS,
            p.game_filter,
            SegKind::GameType,
        ))
        .child(el().grow(1.0))
        .child(
            text(count_label)
                .font(theme::body())
                .color(theme::dim())
                .nowrap(),
        );

    let mut list = col().key("game-list").w_full().gap(6.0);
    for (idx, v) in filtered {
        let selected = p.selected_game == Some(idx);
        let (type_label, type_badge, _tone) = game_type_label(v.kind);
        let mut row_el = row()
            .key(format!("game-row-{}", v.id))
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(10.0)
            .items_center()
            .radius(5.0)
            .fill(if selected { ca("#ff781e", 0.12) } else { ca("#1e0f0c", 0.50) })
            .border(
                1.0,
                if selected { ca("#ffb46e", 0.45) } else { ca("#ffbe8c", 0.10) },
            )
            .hover_fill(ca("#2a1510", 0.66))
            .on_press(move |_s: &mut State| toggle_game(idx))
            .child(game_block_icon(v.kind))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(4.0)
                    .child(
                        row()
                            .w_full()
                            .items_center()
                            .gap(6.0)
                            .child(
                                text(format!("Minecraft {}", v.id))
                                    .font(theme::title())
                                    .color(c("#fff1e2"))
                                    .nowrap(),
                            )
                            .child(badge_(type_label, type_badge)),
                    )
                    .child(
                        row()
                            .items_center()
                            .gap(6.0)
                            .child(badge_(v.date.clone(), BadgeKind::Dim))
                            .child(badge_(v.size.clone(), BadgeKind::Dim)),
                    ),
            )
            .child(
                el()
                    .key(format!("game-pick-{}", v.id))
                    .role("button")
                    .label("选择版本")
                    .focusable(true)
                    .size(26.0, 26.0)
                    .center()
                    .radius(4.0)
                    .fill(ca("#ffdcbe", 0.06))
                    .border(1.0, theme::line())
                    .hover_fill(ca("#ff963c", 0.16))
                    .on_press(move |_s: &mut State| toggle_game(idx))
                    .child(
                        chevron(c("#e3c8b5"))
                            .rotate(if selected { std::f32::consts::PI } else { 0.0 }),
                    ),
            );

        if selected {
            let is_vanilla = p.install_loader == 0;
            let vers = if is_vanilla {
                Vec::new()
            } else {
                loader_versions_for(p, p.install_loader, &v.id)
            };
            let supported = is_vanilla || !vers.is_empty();
            let cur_ver = if is_vanilla || vers.is_empty() {
                String::new()
            } else if vers.contains(&p.install_loader_ver) {
                p.install_loader_ver.clone()
            } else {
                vers[0].clone()
            };
            let done_key = format!(
                "games:{}:{}:{}:{}",
                v.id,
                p.install_loader,
                if is_vanilla { "-" } else { cur_ver.as_str() },
                p.games_folder
            );
            let is_done = p.done.contains(&done_key);

            let mut detail = col()
                .key(format!("game-detail-{}", v.id))
                .w_full()
                .px(10.0)
                .py(9.0)
                .gap(8.0)
                .radius(5.0)
                .fill(ca("#ff781e", 0.07))
                .border(1.0, ca("#ffb46e", 0.26));

            let mut fields = row().w_full().gap(10.0).items_start();
            fields = fields.child(
                col().grow(1.0).min_w(0.0).gap(5.0)
                    .child(
                        text("加载器")
                            .font(theme::body())
                            .color(c("#e6ccb9"))
                            .nowrap(),
                    )
                    .child(select_trigger(
                        "game-loader-select",
                        LOADER_NAMES[p.install_loader],
                        176.0,
                        ("game_loader", 0),
                        true,
                    )),
            );
            if !is_vanilla {
                let fabric_loading = p.install_loader == 1
                    && p.fabric_loading
                    && fabric_versions_for(p, &v.id).is_none();
                let ver_label = if vers.is_empty() {
                    if fabric_loading { "加载中…" } else { "不支持" }
                } else {
                    cur_ver.as_str()
                };
                fields = fields.child(
                    col().grow(1.0).min_w(0.0).gap(5.0)
                        .child(
                            text("版本")
                                .font(theme::body())
                                .color(c("#e6ccb9"))
                                .nowrap(),
                        )
                        .child(select_trigger(
                            "game-ver-select",
                            ver_label,
                            176.0,
                            ("game_ver", 0),
                            true,
                        )),
                );
            }
            detail = detail.child(fields);

            let btn_key = "game-install";
            let mut btn = el()
                .key(btn_key)
                .role("button")
                .label(if !supported {
                    "不支持"
                } else if is_done {
                    "已加入"
                } else {
                    "开始安装"
                })
                .focusable(!(!supported || is_done))
                .w_full()
                .h(30.0)
                .center()
                .radius(4.0);
            if !supported {
                btn = btn
                    .disabled(true)
                    .fill(c("#3a1b13"))
                    .opacity(0.45)
                    .child(text("不支持").font(theme::body()).color(c("#f4e7dc")).nowrap());
            } else if is_done {
                btn = btn
                    .disabled(true)
                    .fill(ca("#64b446", 0.20))
                    .border(1.0, ca("#8cdc6e", 0.36))
                    .child(text("已加入").font(theme::body()).color(c("#d6ffc4")).nowrap());
            } else {
                let gid = v.id.clone();
                btn = btn
                    .linear_gradient(
                        std::f32::consts::PI,
                        [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))],
                    )
                    .hover(rgba(1.0, 1.0, 1.0, 0.10))
                    .press_fill(c("#d96a18"))
                    .on_press(move |_s: &mut State| {
                        let mut p = persist();
                        if p.games_folder.trim().is_empty() {
                            p.invalid = true;
                            p.invalid_t = 1.6;
                            add_toast(&mut p, "请选择实例文件夹");
                            p.open_menu = None;
                            return;
                        }
                        let loader = p.install_loader;
                        let is_vanilla = loader == 0;
                        let vers = if is_vanilla {
                            Vec::new()
                        } else {
                            loader_versions_for(&p, loader, &gid)
                        };
                        if !is_vanilla && vers.is_empty() {
                            let msg = if loader == 1 && p.fabric_loading
                                || matches!(loader, 2 | 3 | 4) && p.loader_extra_loading
                            {
                                "加载器版本仍在加载，请稍候"
                            } else {
                                "没有可用的加载器版本（请检查网络或切换下载源）"
                            };
                            add_toast(&mut p, msg);
                            p.open_menu = None;
                            return;
                        }
                        let cur = if is_vanilla {
                            "-".to_string()
                        } else {
                            let vv = if vers.contains(&p.install_loader_ver) {
                                p.install_loader_ver.clone()
                            } else {
                                vers[0].clone()
                            };
                            p.install_loader_ver = vv.clone();
                            vv
                        };
                        let chosen_folder = p.games_folder.clone();
                        crate::core::logger::info(format!(
                            "download install game click: mc={gid} loader={} loader_ver={cur} folder={chosen_folder}",
                            LOADER_NAMES[loader]
                        ));
                        let key = format!("games:{gid}:{loader}:{cur}:{chosen_folder}");
                        if p.done.contains(&key) {
                            p.open_menu = None;
                            return;
                        }
                        if loader == 5 {
                            add_toast(&mut p, "暂不支持自动安装 OptiFine");
                            p.open_menu = None;
                            return;
                        }
                        let loader_code = match loader {
                            1 => "fabric",
                            2 => "forge",
                            3 => "neoforge",
                            4 => "quilt",
                            _ => "vanilla",
                        };
                        let lver = if is_vanilla {
                            String::new()
                        } else {
                            p.install_loader_ver.clone()
                        };
                        let base_inst_id = if is_vanilla {
                            gid.clone()
                        } else {
                            format!("{gid}-{loader_code}")
                        };
                        let instance_name_text = if is_vanilla {
                            format!("{gid} · 原版")
                        } else {
                            format!("{gid} · {}", LOADER_NAMES[loader])
                        };
                        let task = if is_vanilla {
                            format!("安装 Minecraft {gid} · {}", folder_base(&chosen_folder))
                        } else {
                            format!("安装 {gid} · {} {} · {}", LOADER_NAMES[loader], lver, folder_base(&chosen_folder))
                        };
                        p.done.insert(key.clone());
                        let source = source_key(p.source).to_string();
                        let (game_dir, inst_id, existed, created_dir) = {
                            let svc = crate::core::services::services();
                            let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
                            let chosen = std::path::PathBuf::from(&chosen_folder);
                            let mut inst_id = base_inst_id.clone();
                            // 不复用指向其它文件夹的同名实例
                            if let Some(existing) = cfg.instances.iter().find(|i| i.id == base_inst_id) {
                                let expected = game_install_dir(&cfg, &chosen, &base_inst_id);
                                let gd = existing.game_dir.trim();
                                let same_folder = gd.is_empty()
                                    || normalized_path(Path::new(gd))
                                        .eq_ignore_ascii_case(&normalized_path(&expected));
                                if !same_folder {
                                    inst_id = unique_instance_id(&cfg, &base_inst_id);
                                }
                            }
                            let game_dir = game_install_dir(&cfg, &chosen, &inst_id);
                            let created_dir = !game_dir.exists();
                            if let Err(e) = std::fs::create_dir_all(&game_dir) {
                                if created_dir && game_dir.exists() {
                                    let _ = std::fs::remove_dir_all(&game_dir);
                                }
                                crate::core::logger::error(format!(
                                    "create game dir failed {}: {e}",
                                    game_dir.display()
                                ));
                                add_toast(&mut p, &format!("创建实例目录失败: {e}"));
                                p.done.remove(&key);
                                p.open_menu = None;
                                return;
                            }
                            let dir_str = game_dir.to_string_lossy().to_string();
                            let existed = cfg.instances.iter().any(|i| i.id == inst_id);
                            if !existed {
                                let global = cfg.global_instance.clone();
                                let mut inst = InstanceConfig::default();
                                inst.id = inst_id.clone();
                                inst.name = instance_name_text;
                                inst.game_version = gid.clone();
                                inst.launch_version = if is_vanilla { gid.clone() } else { String::new() };
                                inst.loader = loader_code.to_string();
                                inst.loader_version = lver.clone();
                                inst.game_dir = dir_str;
                                crate::core::config::copy_shared_settings(&global, &mut inst);
                                cfg.instances.push(inst.clone());
                                if let Err(e) = cfg.save_instance(&inst) {
                                    crate::core::instance_ops::discard_created_instance(
                                        &mut cfg,
                                        &inst.id,
                                        if created_dir { Some(game_dir.as_path()) } else { None },
                                    );
                                    crate::core::logger::error(format!("save instance failed: {e}"));
                                    add_toast(&mut p, &format!("保存实例配置失败: {e}"));
                                    p.done.remove(&key);
                                    p.open_menu = None;
                                    return;
                                }
                            }
                            drop(cfg);
                            bump(Domain::Instances);
                            bump(Domain::Config);
                            (game_dir, inst_id, existed, created_dir)
                        };
                        let task_id = crate::core::services::services().spawn_install_game(
                            inst_id.clone(),
                            gid.clone(),
                            loader_code,
                            lver,
                            game_dir.clone(),
                            source,
                        );
                        p.pending.push(PendingTask {
                            done_key: key,
                            task_id,
                            label: task.clone(),
                            new_instance: if existed {
                                None
                            } else {
                                Some(crate::core::instance_ops::CreatedInstance {
                                    id: inst_id,
                                    owned_dir: if created_dir {
                                        Some(game_dir.clone())
                                    } else {
                                        None
                                    },
                                })
                            },
                        });
                        p.tasks.push(task);
                        add_toast(&mut p, "已加入任务");
                        p.open_menu = None;
                    })
                    .child(
                        text("开始安装")
                            .font(theme::body())
                            .color(c("#2a1004"))
                            .nowrap(),
                    );
            }
            detail = detail.child(btn);
            row_el = col()
                .key(format!("game-item-{}", v.id))
                .w_full()
                .gap(6.0)
                .child(row_el)
                .child(detail);
            list = list.child(row_el);
        } else {
            list = list.child(row_el);
        }
    }

    col()
        .key("games-page")
        .w_full()
        .child(
            row()
                .w_full()
                .items_end()
                .justify_between()
                .mb(10.0)
                .child(
                    text("游戏")
                        .font(theme::title())
                        .color(c("#ffe0bc"))
                        .nowrap(),
                )
                .child(folder_trigger("games-folder-select", 5, &p.games_folder, p.invalid)),
        )
        .child(filter_card)
        .child(list)
}

/* ============================================================
   页面：整合包 / 模组 / 资源包 / 光影包 / 世界
   ============================================================ */

fn search_box(edit: &TextEdit, idx: usize) -> El {
    row()
        .w_full()
        .h(30.0)
        .items_center()
        .radius(4.0)
        .fill(c("#26120e"))
        .border(1.0, ca("#ffbe8c", 0.20))
        .child(
            stroke_icon(
                "M5 1.8a3.2 3.2 0 100 6.4 3.2 3.2 0 000-6.4zM7.4 7.4L10.5 10.5",
                12.0,
                12.0,
                1.4,
                c("#b58e76"),
            )
            .absolute(9.0, 9.0),
        )
        .child(
            text_input(edit, theme::body_lh(20.0))
                .key(format!("search-{idx}"))
                .label("搜索")
                .single_line()
                .w_full()
                .h(28.0)
                .pl(28.0)
                .pr(8.0)
                .fill(Color::TRANSPARENT)
                .color(c("#f6e8dc"))
                .placeholder("搜索", c("#8f6e5c"))
                .caret(theme::accent(), ca("#ff9a2e", 0.25))
                .on_edit(rune::edit_access(move |s: &mut State| &mut s.edits[idx]))
                .on_input_change(move |s: &mut State, _tx: &mut Tx| {
                    let q = s.edits[idx].text.clone();
                    let mut p = persist();
                    p.catalogs[idx].q = q;
                    let st = &mut p.catalogs[idx].search;
                    st.debounce_pending = true;
                    st.req_id = 0;
                    st.loading = false;
                    st.key = None;
                }),
        )
}

#[allow(dead_code)]
fn item_matches(
    it: &CatalogItem,
    q: &str,
    source: u8,
    is_mods: bool,
    loaders: &[bool; 4],
) -> bool {
    if source == 1 && it.source != "CurseForge" {
        return false;
    }
    if source == 2 && it.source != "Modrinth" {
        return false;
    }
    if is_mods && loaders.iter().any(|x| *x) {
        let ok = it.loaders.iter().enumerate().any(|(li, name)| {
            loaders.get(li).copied().unwrap_or(false) && MOD_LOADERS.get(li) == Some(name)
        });
        if !ok {
            return false;
        }
    }
    if q.is_empty() {
        return true;
    }
    let hay = format!(
        "{} {} {} {} {} {} {} {} {}",
        it.name,
        it.author,
        it.ver,
        it.mc,
        it.source,
        it.glyph,
        it.tags.join(" "),
        it.loaders.join(" "),
        it.id
    )
    .to_lowercase();
    q.split_whitespace().all(|tok| hay.contains(tok))
}

fn cf_pick_file(
    project: u32,
    hint: Option<u32>,
    mc: &str,
) -> Result<(String, String, Option<String>), String> {
    let files = providers::curseforge_mod_files(project)?;
    let mc = mc.trim();
    let compatible = |f: &providers::CurseForgeFile| {
        mc.is_empty()
            || f.game_versions.is_empty()
            || f.game_versions.iter().any(|v| v.eq_ignore_ascii_case(mc))
    };
    let mut chosen: Option<&providers::CurseForgeFile> = None;
    if let Some(h) = hint {
        chosen = files.iter().find(|f| f.id == h && compatible(f));
        if chosen.is_none() && files.iter().all(|f| !compatible(f)) {
            chosen = files.iter().find(|f| f.id == h);
        }
    }
    if chosen.is_none() {
        chosen = files.iter().filter(|f| compatible(f)).max_by_key(|f| f.id);
    }
    if chosen.is_none() {
        chosen = files.iter().max_by_key(|f| f.id);
    }
    if let Some(f) = chosen {
        return providers::curseforge_file_url(project, f.id, Some(&f.file_name));
    }
    if let Some(h) = hint {
        return providers::curseforge_file_url(project, h, None);
    }
    Err("CurseForge 项目没有可用文件".to_string())
}

fn collect_modrinth_with_deps(
    ctx: &crate::core::tasks::TaskContext,
    project_id: &str,
    mc: &str,
    loader: &str,
    mods_dir: &Path,
    auto_deps: bool,
    visited: &mut HashSet<String>,
    depth: usize,
    items: &mut Vec<crate::core::download::DownloadItem>,
    seen_dest: &mut HashSet<PathBuf>,
) -> Result<(), String> {
    if depth > 8 || ctx.cancelled() {
        if ctx.cancelled() {
            return Err("已取消".into());
        }
        return Ok(());
    }
    if !visited.insert(format!("project:{project_id}")) {
        return Ok(());
    }
    ctx.set_message(format!("解析 Modrinth 项目 {project_id}"));
    let (file, deps, fallback_note) = providers::pick_modrinth_file(project_id, mc, loader)?;
    if let Some(note) = fallback_note {
        crate::core::logger::warn(format!("modrinth version fallback ({project_id}): {note}"));
        ctx.set_message(format!("注意：{note}"));
        if let Ok(mut slot) = MODRINTH_NOTICE.lock() {
            *slot = Some(note);
        }
    }
    if file.url.trim().is_empty() {
        return Err("没有可用下载地址".into());
    }
    let target = mods_dir.join(safe_filename(&file.filename));
    if seen_dest.insert(target.clone()) {
        items.push(crate::core::download::DownloadItem::new(
            file.url.clone(),
            target,
            file.sha1.clone(),
        ));
    }
    if auto_deps {
        for dep in deps {
            if !dep.dependency_type.eq_ignore_ascii_case("required") {
                continue;
            }
            if ctx.cancelled() {
                return Err("已取消".into());
            }
            if let Some(pid) = dep.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                collect_modrinth_with_deps(
                    ctx, pid, mc, loader, mods_dir, auto_deps, visited, depth + 1, items, seen_dest,
                )?;
            } else if let Some(vid) = dep.version_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if !visited.insert(format!("version:{vid}")) {
                    continue;
                }
                match providers::fetch_modrinth_version(vid) {
                    Ok(ver) => {
                        if let Some(f) = ver.files.iter().find(|f| !f.url.trim().is_empty()) {
                            let target = mods_dir.join(safe_filename(&f.filename));
                            if seen_dest.insert(target.clone()) {
                                items.push(crate::core::download::DownloadItem::new(
                                    f.url.clone(),
                                    target,
                                    f.sha1.clone(),
                                ));
                            }
                        }
                        for d2 in ver.dependencies {
                            if d2.dependency_type.eq_ignore_ascii_case("required") {
                                if let Some(pid) = d2.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                                    collect_modrinth_with_deps(
                                        ctx, pid, mc, loader, mods_dir, auto_deps, visited, depth + 1,
                                        items, seen_dest,
                                    )?;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        crate::core::logger::warn(format!("resolve modrinth dep version {vid} failed: {e}"));
                    }
                }
            }
        }
    }
    Ok(())
}

fn unique_world_path(saves_dir: &Path, stem: &str) -> PathBuf {
    let stem = if stem.trim().is_empty() { "world" } else { stem.trim() };
    let mut path = saves_dir.join(stem);
    let mut n = 2u32;
    while path.exists() {
        path = saves_dir.join(format!("{stem} ({n})"));
        n += 1;
    }
    path
}

fn extract_world_zip(
    ctx: &crate::core::tasks::TaskContext,
    zip_path: &Path,
    saves_dir: &Path,
    archive_stem: &str,
    range_base: f32,
    span: f32,
) -> Result<(), String> {
    fs::create_dir_all(saves_dir).map_err(|e| format!("创建 saves 目录失败: {e}"))?;
    let file = fs::File::open(zip_path).map_err(|e| format!("打开世界压缩包失败: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "世界文件不是有效的 ZIP".to_string())?;
    let names: Vec<String> = (0..zip.len())
        .filter_map(|i| zip.by_index(i).ok().map(|e| e.name().to_string()))
        .collect();
    let mut first_comps: HashSet<String> = HashSet::new();
    let mut has_top_file = false;
    for n in &names {
        let norm = n.replace('\\', "/");
        if norm.trim().is_empty() || norm.starts_with("__MACOSX/") || norm.ends_with(".DS_Store") {
            continue;
        }
        let p = Path::new(&norm);
        let mut comps = p.components();
        if let Some(std::path::Component::Normal(c)) = comps.next() {
            first_comps.insert(c.to_string_lossy().to_string());
        }
        if !norm.ends_with('/') && p.components().count() <= 1 {
            has_top_file = true;
        }
    }
    let single_top = !has_top_file && first_comps.len() == 1;
    let top_name = if single_top {
        first_comps.iter().next().cloned()
    } else {
        None
    };
    let desired_name = safe_filename(top_name.as_deref().unwrap_or(archive_stem));
    let base = unique_world_path(saves_dir, &desired_name);
    let total = zip.len().max(1);
    let mut total_written = 0u64;
    for i in 0..total {
        if ctx.cancelled() {
            return Err("已取消".into());
        }
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().to_string();
        let norm = name.replace('\\', "/");
        if norm.starts_with("__MACOSX/") || norm.trim().is_empty() || norm.ends_with(".DS_Store") {
            continue;
        }
        let rel_name = if let Some(top) = &top_name {
            let prefix = format!("{top}/");
            match norm.strip_prefix(&prefix) {
                Some(rest) => rest.to_string(),
                None => continue,
            }
        } else {
            norm.clone()
        };
        if rel_name.trim().is_empty() {
            continue;
        }
        let rel = match crate::core::modpack::sanitize_relative(&rel_name) {
            Ok(r) => r,
            Err(e) => {
                crate::core::logger::warn(format!("skip unsafe world entry {name}: {e}"));
                continue;
            }
        };
        let target = base.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("创建世界目录失败: {e}"))?;
        } else {
            if entry.size() > MAX_WORLD_ENTRY_BYTES {
                return Err(format!("世界压缩包条目过大，已拒绝解压: {name}"));
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建世界目录失败: {e}"))?;
            }
            let mut out = fs::File::create(&target).map_err(|e| format!("写入世界文件失败: {e}"))?;
            let mut buf = [0u8; 64 * 1024];
            let mut written = 0u64;
            loop {
                let n = std::io::Read::read(&mut entry, &mut buf).map_err(|e| format!("读取世界文件失败: {e}"))?;
                if n == 0 {
                    break;
                }
                written = written.saturating_add(n as u64);
                if written > MAX_WORLD_ENTRY_BYTES {
                    drop(out);
                    let _ = fs::remove_file(&target);
                    return Err(format!("世界压缩包条目解压后过大，已中止: {name}"));
                }
                std::io::Write::write_all(&mut out, &buf[..n]).map_err(|e| format!("写入世界文件失败: {e}"))?;
            }
            total_written = total_written.saturating_add(written);
            if total_written > MAX_WORLD_TOTAL_BYTES {
                return Err("世界压缩包解压总量超过安全上限，已中止".into());
            }
        }
        let frac = (i + 1) as f32 / total as f32;
        ctx.set_progress(Some((range_base + span * frac).clamp(0.0, 1.0)));
        ctx.set_step_progress(Some(frac));
        if i % 32 == 0 || i + 1 == total {
            ctx.set_message(format!("解压世界 {}/{} · {}", i + 1, total, name));
        }
    }
    Ok(())
}

fn download_catalog_task(
    ctx: &crate::core::tasks::TaskContext,
    ci: usize,
    it: &ItemView,
    mc: &str,
    loader: &str,
    game_dir: &Path,
) -> Result<(), String> {
    let sub = match ci {
        1 => "mods",
        2 => "resourcepacks",
        3 => "shaderpacks",
        4 => "saves",
        _ => return Err("不支持的下载分类".into()),
    };
    let dest_dir = game_dir.join(sub);
    fs::create_dir_all(&dest_dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let auto_deps = {
        let svc = crate::core::services::services();
        let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.launcher.download.auto_deps
    };
    if it.source == "Modrinth" {
        if ci == 4 {
            return Err("Modrinth 不提供世界下载，请切换到 CurseForge 源".into());
        }
        let pid = it.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
            .ok_or_else(|| "缺少 Modrinth 项目 ID".to_string())?;
        if ci == 1 {
            ctx.begin_step("解析 Modrinth 版本与依赖");
            ctx.set_progress(Some(0.0));
            let mut visited = HashSet::new();
            let mut items = Vec::new();
            let mut seen_dest = HashSet::new();
            collect_modrinth_with_deps(
                ctx,
                pid,
                mc,
                loader,
                &dest_dir,
                auto_deps,
                &mut visited,
                0,
                &mut items,
                &mut seen_dest,
            )?;
            ctx.begin_step(format!("下载模组与依赖 ({} 项)", items.len()));
            if items.is_empty() {
                ctx.set_progress(Some(1.0));
                ctx.set_step_progress(Some(1.0));
            } else {
                crate::core::download::download_batch(ctx, &items, true, 0.0, 1.0, "下载模组与依赖")?;
            }
            Ok(())
        } else {
            ctx.begin_step("解析项目文件");
            ctx.set_progress(Some(0.02));
            let (file, _deps, fallback_note) = providers::pick_modrinth_file(pid, mc, "")?;
            if let Some(note) = fallback_note {
                crate::core::logger::warn(format!("modrinth version fallback ({pid}): {note}"));
                ctx.set_message(format!("注意：{note}"));
                if let Ok(mut slot) = MODRINTH_NOTICE.lock() {
                    *slot = Some(note);
                }
            }
            if file.url.trim().is_empty() {
                return Err("没有可用下载地址".into());
            }
            let dest = dest_dir.join(safe_filename(&file.filename));
            ctx.begin_step(format!("下载 {}", file.filename));
            crate::core::download::download_task_range(
                ctx,
                &file.url,
                &dest,
                true,
                file.sha1.as_deref(),
                0.05,
                0.95,
            )
        }
    } else {
        let project = it.cf_id.ok_or_else(|| "缺少 CurseForge 项目 ID".to_string())?;
        ctx.begin_step("解析 CurseForge 文件");
        ctx.set_progress(Some(0.02));
        let (url, fname, sha1) = cf_pick_file(project, it.cf_latest_file, mc)?;
        if ci == 4 {
            ctx.begin_step("下载世界压缩包");
            let cache_dir = cache_downloads_dir();
            fs::create_dir_all(&cache_dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;
            let archive = cache_dir.join(safe_filename(&fname));
            crate::core::download::download_task_range(
                ctx,
                &url,
                &archive,
                true,
                sha1.as_deref(),
                0.05,
                0.70,
            )?;
            let stem = Path::new(&fname)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "world".to_string());
            ctx.begin_step("解压世界");
            extract_world_zip(ctx, &archive, &dest_dir, &stem, 0.75, 0.25)
        } else {
            let dest = dest_dir.join(safe_filename(&fname));
            ctx.begin_step(format!("下载 {}", fname));
            crate::core::download::download_task_range(
                ctx,
                &url,
                &dest,
                true,
                sha1.as_deref(),
                0.05,
                0.95,
            )
        }
    }
}

fn install_pack_task(
    ctx: &crate::core::tasks::TaskContext,
    it: &ItemView,
    target_dir: &Path,
    inst_id: &str,
    source_label: &str,
) -> Result<(), String> {
    let cache_dir = cache_downloads_dir();
    fs::create_dir_all(&cache_dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;
    let archive: PathBuf;
    ctx.begin_step("解析整合包版本");
    ctx.set_progress(Some(0.0));
    if it.source == "Modrinth" {
        let pid = it.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
            .ok_or_else(|| "缺少 Modrinth 项目 ID".to_string())?;
        let (file, _deps, _note) = providers::pick_modrinth_file(pid, "", "")?;
        if file.url.trim().is_empty() {
            return Err("没有可用下载地址".into());
        }
        let dest = cache_dir.join(safe_filename(&file.filename));
        let need = match file.sha1.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(sha) => !(dest.is_file()
                && crate::core::download::file_sha1(&dest)
                    .map(|a| a.eq_ignore_ascii_case(sha.trim()))
                    .unwrap_or(false)),
            None => !dest.is_file(),
        };
        ctx.begin_step("下载整合包文件");
        if need {
            crate::core::download::download_task_range(
                ctx,
                &file.url,
                &dest,
                true,
                file.sha1.as_deref(),
                0.02,
                0.13,
            )?;
        } else {
            ctx.set_progress(Some(0.15));
            ctx.set_step_progress(Some(1.0));
            ctx.set_message("已使用缓存的整合包文件");
        }
        archive = dest;
    } else {
        let project = it.cf_id.ok_or_else(|| "缺少 CurseForge 项目 ID".to_string())?;
        let files = providers::curseforge_mod_files(project)?;
        let chosen = it
            .cf_latest_file
            .and_then(|id| files.iter().find(|f| f.id == id))
            .or_else(|| files.iter().filter(|f| f.release_type == 1).max_by_key(|f| f.id))
            .or_else(|| files.iter().max_by_key(|f| f.id))
            .cloned();
        let (url, fname, sha1) = if let Some(f) = chosen {
            providers::curseforge_file_url(project, f.id, Some(&f.file_name))?
        } else if let Some(fid) = it.cf_latest_file {
            providers::curseforge_file_url(project, fid, None)?
        } else {
            return Err("CurseForge 项目没有可用整合包文件".into());
        };
        let dest = cache_dir.join(safe_filename(&fname));
        ctx.begin_step("下载整合包文件");
        crate::core::download::download_task_range(
            ctx,
            &url,
            &dest,
            true,
            sha1.as_deref(),
            0.02,
            0.13,
        )?;
        archive = dest;
    }

    ctx.begin_step("读取整合包清单");
    ctx.set_progress(Some(0.16));
    let info = crate::core::modpack::inspect_modpack(&archive)?;
    let mc_valid = !info.mc_version.trim().is_empty()
        && info.mc_version.trim() != "未知"
        && info.mc_version.trim() != "—";
    let loader_code = normalize_loader_code(&info.loader);
    let loader_ver = if info.loader_version == "-"
        || info.loader_version == "未知"
        || info.loader_version.trim().is_empty()
    {
        String::new()
    } else {
        info.loader_version.trim().to_string()
    };
    if mc_valid && !crate::core::config::is_safe_component(info.mc_version.trim()) {
        return Err(format!("整合包 Minecraft 版本非法: {}", info.mc_version));
    }
    if !loader_ver.is_empty() && !crate::core::config::is_safe_component(&loader_ver) {
        return Err(format!("整合包加载器版本非法: {loader_ver}"));
    }
    let pack_version = archive
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "latest".to_string());
    let svc = crate::core::services::services();
    let source = crate::core::http::source_name();
    let prev_inst = {
        let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.instances.iter().find(|i| i.id == inst_id).cloned()
    };
    let mut extract_dir = target_dir.to_path_buf();
    if mc_valid {
        ctx.begin_step("安装 Minecraft 与加载器");
        ctx.set_progress(Some(0.20));
        svc.install_game_blocking_range(
            ctx,
            inst_id,
            info.mc_version.trim(),
            loader_code.unwrap_or("vanilla"),
            &loader_ver,
            target_dir,
            &source,
            0.20,
            0.24,
        )?;
    }
    {
        // 使用安装完成后最新配置计算有效游戏目录（版本隔离可能因新加载器版本变化）。
        let cfg_now = svc
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cur) = cfg_now.instances.iter().find(|i| i.id == inst_id) {
            extract_dir = crate::core::instances::effective_game_dir(&cfg_now, cur);
        }
    }
    ctx.begin_step("解压整合包");
    let (extract_base, extract_span) = if mc_valid { (0.44, 0.54) } else { (0.20, 0.78) };
    ctx.set_progress(Some(extract_base));
    if let Err(e) = crate::core::modpack::install_modpack_range(
        ctx,
        &archive,
        &extract_dir,
        extract_base,
        extract_span,
    ) {
        if let Some(prev) = prev_inst {
            let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id) {
                inst.game_version = prev.game_version.clone();
                inst.launch_version = prev.launch_version.clone();
                inst.loader = prev.loader.clone();
                inst.loader_version = prev.loader_version.clone();
                inst.game_dir = prev.game_dir.clone();
                let saved = inst.clone();
                let _ = cfg.save_instance(&saved);
            }
        }
        return Err(e);
    }

    // 安装成功后再写回实例配置与整合包元信息，失败时不会留下半更新的配置。
    {
        let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut updated = None;
        if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id) {
            if let Some(code) = loader_code {
                inst.loader = code.to_string();
            }
            if mc_valid {
                inst.game_version = info.mc_version.trim().to_string();
            }
            if !loader_ver.is_empty() {
                inst.loader_version = loader_ver.clone();
            }
            inst.game_dir = target_dir.to_string_lossy().to_string();
            inst.modpack_name = if info.name.trim().is_empty() {
                it.name.clone()
            } else {
                info.name.clone()
            };
            inst.modpack_version = pack_version;
            inst.modpack_source = source_label.to_string();
            updated = Some(inst.clone());
        }
        if let Some(inst) = updated {
            cfg.save_instance(&inst)?;
        } else {
            return Err("实例配置在安装期间被删除".into());
        }
    }
    ctx.finish_step();
    ctx.set_progress(Some(1.0));
    ctx.set_message("整合包安装完成");
    Ok(())
}

fn trigger_catalog_download(ci: usize, it: ItemView) {
    let mut p = persist();
    let folder = p.catalogs[ci].folder.trim().to_string();
    let instance_id = p.catalogs[ci].instance.trim().to_string();
    if ci == 0 {
        if folder.is_empty() {
            p.invalid = true;
            p.invalid_t = 1.6;
            add_toast(&mut p, "请选择实例文件夹");
            p.open_menu = None;
            return;
        }
    } else if instance_id.is_empty() {
        p.invalid = true;
        p.invalid_t = 1.6;
        add_toast(&mut p, "请选择实例");
        p.open_menu = None;
        return;
    }
    let inst_opt = if ci == 0 { None } else { instance_by_id(&instance_id) };
    if ci != 0 && inst_opt.is_none() {
        p.invalid = true;
        p.invalid_t = 1.6;
        add_toast(&mut p, "所选实例不存在");
        p.open_menu = None;
        return;
    }
    let suffix = if ci == 0 { folder.clone() } else { instance_id.clone() };
    let key = format!("{}:{}:{}", catalog_key(ci), it.id, suffix);
    if p.done.contains(&key) {
        p.open_menu = None;
        return;
    }
    crate::core::logger::info(format!(
        "download click: cat={} item={} source={} project={:?} instance={} folder={}",
        catalog_key(ci),
        it.id,
        it.source,
        it.project_id,
        instance_id,
        folder
    ));
    let svc = crate::core::services::services();
    let task_name = if ci == 0 {
        format!("安装整合包 {} · {}", it.name, folder_base(&folder))
    } else {
        let inst_name = inst_opt
            .as_ref()
            .map(|i| if i.name.trim().is_empty() { i.id.clone() } else { i.name.clone() })
            .unwrap_or_else(|| instance_id.clone());
        format!("下载 {} · {}", it.name, inst_name)
    };
    let task_id: u64;
    let mut created_instance: Option<crate::core::instance_ops::CreatedInstance> = None;
    if ci == 0 {
        let folder_path = PathBuf::from(&folder);
        let source_label = if it.source == "Modrinth" {
            format!(
                "modrinth:{}",
                it.project_id.clone().unwrap_or_else(|| it.id.clone())
            )
        } else {
            format!("curseforge:{}", it.cf_id.unwrap_or(0))
        };
        let (target_dir, inst_id, existed, created_dir) = {
            let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
            let (target, id, reused) =
                allocate_pack_target(&cfg, &folder_path, &it.name, &source_label);
            if reused {
                crate::core::logger::info(format!(
                    "modpack install reusing existing instance: id={} dir={}",
                    id,
                    target.display()
                ));
            }
            let created_dir = !target.exists();
            if let Err(e) = fs::create_dir_all(&target) {
                if created_dir && target.exists() {
                    let _ = fs::remove_dir_all(&target);
                }
                crate::core::logger::error(format!("create modpack target failed {}: {e}", target.display()));
                add_toast(&mut p, &format!("创建实例目录失败: {e}"));
                p.open_menu = None;
                return;
            }
            let dir_str = target.to_string_lossy().to_string();
            let existed = cfg.instances.iter().any(|i| i.id == id);
            if !existed {
                let global = cfg.global_instance.clone();
                let mut inst = InstanceConfig::default();
                inst.id = id.clone();
                inst.name = it.name.clone();
                inst.game_dir = dir_str;
                inst.loader = "vanilla".into();
                inst.modpack_name = it.name.clone();
                inst.modpack_version = "latest".to_string();
                inst.modpack_source = source_label.clone();
                crate::core::config::copy_shared_settings(&global, &mut inst);
                inst.isolation = "off".into();
                cfg.instances.push(inst.clone());
                if let Err(e) = cfg.save_instance(&inst) {
                    crate::core::instance_ops::discard_created_instance(
                        &mut cfg,
                        &inst.id,
                        if created_dir { Some(target.as_path()) } else { None },
                    );
                    crate::core::logger::error(format!("save modpack instance failed: {e}"));
                    add_toast(&mut p, &format!("保存实例配置失败: {e}"));
                    p.open_menu = None;
                    return;
                }
            }
            drop(cfg);
            bump(Domain::Instances);
            bump(Domain::Config);
            (target, id, existed, created_dir)
        };
        let (target_dir, inst_id, existed, created_dir) =
            (target_dir, inst_id, existed, created_dir);
        let it_task = it.clone();
        let target_task = target_dir.clone();
        let id_task = inst_id.clone();
        let source_task = source_label.clone();
        task_id = svc.tasks.spawn(task_name.clone(), move |ctx| {
            install_pack_task(&ctx, &it_task, &target_task, &id_task, &source_task)
        });
        created_instance = if existed {
            None
        } else {
            Some(crate::core::instance_ops::CreatedInstance {
                id: inst_id.clone(),
                owned_dir: if created_dir { Some(target_dir) } else { None },
            })
        };
    } else {
        let inst = inst_opt.clone().unwrap();
        let mc = inst.game_version.trim().to_string();
        let loader = if ci == 1 {
            match normalize_loader_code(&inst.loader) {
                Some("fabric") => "fabric".to_string(),
                Some("forge") => "forge".to_string(),
                Some("neoforge") => "neoforge".to_string(),
                Some("quilt") => "quilt".to_string(),
                _ => String::new(),
            }
        } else {
            String::new()
        };
        let game_dir = {
            let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
            instance_game_dir(&cfg, &inst)
        };
        let it_task = it.clone();
        task_id = svc.tasks.spawn(task_name.clone(), move |ctx| {
            download_catalog_task(&ctx, ci, &it_task, &mc, &loader, &game_dir)
        });
    }
    p.done.insert(key.clone());
    p.pending.push(PendingTask {
        done_key: key,
        task_id,
        label: task_name.clone(),
        new_instance: created_instance,
    });
    p.tasks.push(task_name);
    add_toast(&mut p, "已加入任务");
    p.open_menu = None;
}

fn catalog_page(s: &State, p: &Persist, ci: usize) -> El {
    let (title, btn_label, need_instance, is_mods) = catalog_meta(ci);
    let cs = &p.catalogs[ci];
    let selected_inst = if ci == 0 { None } else { instance_by_id(&cs.instance) };
    let inst_mc = selected_inst
        .as_ref()
        .map(|i| i.game_version.trim().to_string())
        .unwrap_or_default();
    let hits = cs.search.hits.as_deref().unwrap_or(&[]);
    let filtered: Vec<ItemView> = hits.iter().map(|h| hit_view(h, &inst_mc)).collect();
    let total_count = hits.len();
    let search_loading = cs.search.loading;
    let count_label = if search_loading {
        "加载中…".to_string()
    } else {
        format!("{} / {}", filtered.len(), total_count)
    };

    let mut controls = col()
        .key("catalog-controls")
        .w_full()
        .px(12.0)
        .py(10.0)
        .mb(10.0)
        .gap(0.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(search_box(&s.edits[ci], ci));

    let mut filter_row = row()
        .w_full()
        .mt(8.0)
        .items_center()
        .gap(8.0)
        .child(segmented(
            if ci == 0 {
                "packs-src"
            } else if ci == 1 {
                "mods-src"
            } else if ci == 2 {
                "rp-src"
            } else if ci == 3 {
                "sh-src"
            } else {
                "wd-src"
            },
            &SOURCE_FILTERS,
            cs.source as usize,
            SegKind::Source(ci),
        ));

    if is_mods {
        let mut labels: Vec<&str> = Vec::new();
        for i in 0..4 {
            if cs.loaders[i] {
                labels.push(MOD_LOADERS[i]);
            }
        }
        let loader_label = if labels.is_empty() {
            "加载器".to_string()
        } else {
            labels.join("/")
        };
        filter_row = filter_row.child(select_trigger(
            "mod-loader-select",
            &loader_label,
            128.0,
            ("mod_loaders", ci as u8),
            false,
        ));
    }

    filter_row = filter_row
        .child(el().grow(1.0))
        .child(
            text(count_label)
                .font(theme::body())
                .color(theme::dim())
                .nowrap(),
        );
    controls = controls.child(filter_row);

    let mut list = col().key("catalog-list").w_full().gap(6.0);
    if filtered.is_empty() {
        let empty_text = if search_loading || cs.search.hits.is_none() {
            "搜索中…"
        } else {
            "无结果"
        };
        list = list.child(
            col()
                .key("catalog-empty")
                .w_full()
                .py(26.0)
                .px(12.0)
                .center()
                .radius(6.0)
                .fill(ca("#100706", 0.25))
                .border(1.0, ca("#ffbe8c", 0.18))
                .border_dash(4.0, 4.0)
                .child(text(empty_text).font(theme::body()).color(theme::dim()).nowrap()),
        );
    } else {
        for it in filtered {
            let suffix = if ci == 0 { cs.folder.as_str() } else { cs.instance.as_str() };
            let key_done = format!("{}:{}:{}", catalog_key(ci), it.id, suffix);
            let is_done = need_instance && p.done.contains(&key_done);

            let mut side_btn = el()
                .key(format!("get-{}-{}", catalog_key(ci), it.id))
                .role("button")
                .label(if is_done { "已加入" } else { btn_label })
                .focusable(!is_done)
                .h(24.0)
                .px(8.0)
                .center()
                .radius(4.0);
            if is_done {
                side_btn = side_btn
                    .disabled(true)
                    .fill(ca("#64b446", 0.20))
                    .border(1.0, ca("#8cdc6e", 0.36))
                    .child(text("已加入").font(theme::body()).color(c("#d6ffc4")).nowrap());
            } else {
                let click_item = it.clone();
                side_btn = side_btn
                    .fill(c("#3a1b13"))
                    .border(1.0, ca("#ffbe8c", 0.12))
                    .hover_fill(c("#4d251a"))
                    .press_fill(c("#2c140f"))
                    .on_press(move |_s: &mut State| {
                        trigger_catalog_download(ci, click_item.clone());
                    })
                    .child(
                        text(btn_label)
                            .font(theme::body())
                            .color(c("#f4e7dc"))
                            .nowrap(),
                    );
            }

            let thumb = s
                .cache
                .as_ref()
                .and_then(|cache| s.thumbs.image(cache, &it.icon_url, 34.0));
            let row_el = row()
                .key(format!("item-{}-{}", catalog_key(ci), it.id))
                .w_full()
                .px(10.0)
                .py(8.0)
                .gap(10.0)
                .items_center()
                .radius(5.0)
                .fill(ca("#1e0f0c", 0.50))
                .border(1.0, ca("#ffbe8c", 0.10))
                .hover_fill(ca("#2a1510", 0.66))
                .child(item_thumb(&it, thumb.as_ref()))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(
                            row()
                                .w_full()
                                .items_center()
                                .gap(6.0)
                                .flex_wrap()
                                .child(
                                    text(it.name.clone())
                                        .font(theme::body())
                                        .color(c("#fff1e2"))
                                        .nowrap(),
                                )
                                .child(badge_(it.ver.clone(), BadgeKind::Accent))
                                .child(badge_(format!("MC {}", it.mc), BadgeKind::Dim)),
                        )
                        .child(
                            row()
                                .w_full()
                                .items_center()
                                .gap(6.0)
                                .flex_wrap()
                                .child(source_badge(it.source))
                                .child(badge_(
                                    format!("↓ {}", fmt_downloads(it.downloads)),
                                    BadgeKind::Dim,
                                ))
                                .child(
                                    text(it.author.clone())
                                        .font(theme::body_lh(16.0))
                                        .color(c("#b8947e"))
                                        .nowrap(),
                                )
                                .child(
                                    text(it.size.clone())
                                        .font(theme::body_lh(16.0))
                                        .color(c("#b8947e"))
                                        .nowrap(),
                                ),
                        ),
                )
                .child(side_btn);
            list = list.child(row_el);
        }
    }

    let selector = if ci == 0 {
        folder_trigger("catalog-folder-select", ci as u8, &cs.folder, p.invalid)
    } else {
        instance_trigger("catalog-instance-select", ci, &cs.instance, p.invalid)
    };
    col()
        .key("catalog-page")
        .w_full()
        .child(
            row()
                .w_full()
                .items_end()
                .justify_between()
                .mb(10.0)
                .child(
                    text(title)
                        .font(theme::title())
                        .color(c("#ffe0bc"))
                        .nowrap(),
                )
                .child(selector),
        )
        .child(controls)
        .child(list)
}

/* ============================================================
   外壳：导航 / 工具条 / 背景
   ============================================================ */

fn nav_item(cat: Cat, label: &'static str, active: bool) -> El {
    let color = if active { c("#fff7ec") } else { c("#dfc4b0") };
    let mut item = row()
        .key(format!("nav-{}", cat.key()))
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .h(32.0)
        .px(10.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .radius(4.0)
        .fill(if active { ca("#ff781e", 0.28) } else { Color::TRANSPARENT })
        .border_sides(
            [0.0, 0.0, 0.0, if active { 2.0 } else { 0.0 }],
            if active { theme::accent() } else { Color::TRANSPARENT },
        )
        .on_press(move |_s: &mut State| {
            crate::core::logger::info(format!("download page -> {label}"));
            let mut p = persist();
            p.cat = cat;
            p.open_menu = None;
        })
        .child(nav_icon(cat.nav_icon(), color))
        .child(text(label).font(theme::body()).color(color).nowrap());
    if !active {
        item = item.hover_fill(ca("#ffaa5a", 0.10));
    }
    item
}

fn nav(p: &Persist) -> El {
    let mut nav = col()
        .key("nav")
        .w(146.0)
        .h_full()
        .min_h(0.0)
        .px(8.0)
        .py(12.0)
        .gap(3.0)
        .fill(ca("#0c0504", 0.36))
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::line());
    for (cat, label) in NAV_ITEMS {
        nav = nav.child(nav_item(cat, label, p.cat == cat));
    }
    nav = nav.child(el().grow(1.0));
    if !p.done.is_empty() {
        nav = nav.child(
            el()
                .key("queue-badge")
                .self_center()
                .mb(4.0)
                .px(6.0)
                .py(1.0)
                .radius(3.0)
                .fill(ca("#ffdcbe", 0.07))
                .border(1.0, ca("#ffdcbe", 0.12))
                .child(
                    text(format!("队列 {}", p.done.len()))
                        .font(theme::body())
                        .color(c("#cdb09d"))
                        .nowrap(),
                ),
        );
    }
    nav
}

fn toolbar(p: &Persist) -> El {
    let left = row()
        .items_center()
        .gap(7.0)
        .child(stroke_icon(
            "M7 1.8v6.4M4.4 5.8L7 8.4l2.6-2.6M2.2 9.4v2.2h9.6V9.4",
            14.0,
            14.0,
            1.2,
            c("#ffbe7a"),
        ))
        .child(
            text("下载源")
                .font(theme::body())
                .color(theme::muted())
                .nowrap(),
        )
        .child(select_trigger(
            "source-select",
            SOURCE_OPTIONS[p.source],
            142.0,
            ("source", 0),
            false,
        ))
        .child(
            el()
                .key("ping-btn")
                .role("button")
                .label("测试下载源延迟")
                .focusable(true)
                .size(24.0, 24.0)
                .center()
                .radius(4.0)
                .fill(ca("#ffdcbe", 0.06))
                .border(1.0, theme::line())
                .hover_fill(ca("#ff963c", 0.16))
                .on_press(|_s: &mut State| {
                    let mut p = persist();
                    if p.ping_loading {
                        p.open_menu = None;
                        return;
                    }
                    let source = p.source;
                    p.ping_loading = true;
                    p.ping_ms = None;
                    p.ping_req_id = spawn_ping(source);
                    p.open_menu = None;
                    add_toast(&mut p, "正在测试下载源延迟…");
                })
                .child(stroke_icon(
                    "M11.8 5.4A5 5 0 003.1 4.2M2.2 8.6a5 5 0 008.7 1.2M3.2 1.8v2.5h2.5M10.8 12.2V9.7H8.3",
                    14.0,
                    13.0,
                    1.3,
                    c("#e3c8b5"),
                )),
        );

    let mut badges = row().items_center().gap(6.0).child(badge_(
        resolved_source_text(p.source),
        BadgeKind::Dim,
    ));
    if let Some(ms) = p.ping_ms {
        badges = badges.child(
            row()
                .items_center()
                .px(6.0)
                .py(1.0)
                .radius(3.0)
                .linear_gradient(
                    std::f32::consts::PI,
                    [(0.0, c("#ffb347")), (1.0, c("#e5761f"))],
                )
                .child(
                    text(format!("{ms} ms"))
                        .font(theme::body())
                        .color(c("#2a1004"))
                        .nowrap(),
                ),
        );
    } else if p.ping_loading {
        badges = badges.child(badge_("测速中…", BadgeKind::Dim));
    }

    row()
        .key("toolbar")
        .w_full()
        .h(46.0)
        .px(14.0)
        .items_center()
        .justify_between()
        .gap(10.0)
        .fill(ca("#0c0504", 0.26))
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .child(left)
        .child(badges)
}

fn background(s: &State) -> El {
    let mut base = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(c("#160a08"));
    if let Some(img) = &s.bg {
        base = base.child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_tile(img.pixels(), [64.0, 64.0])
                .image_filter(ImageFilter::Nearest),
        );
    }
    base.child(
        el()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(
                std::f32::consts::PI,
                [
                    (0.0, ca("#160a08", 0.68)),
                    (1.0, ca("#0a0504", 0.86)),
                ],
            ),
    )
    .child(
        el()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radial_gradient(
                [0.5, 0.0],
                [512.0, 330.0],
                [
                    (0.0, ca("#ff781e", 0.13)),
                    (0.65, Color::TRANSPARENT),
                    (1.0, Color::TRANSPARENT),
                ],
            ),
    )
}

fn right_col(s: &State, p: &Persist, cx: &mut Cx<State>) -> El {
    let page = match p.cat {
        Cat::Games => games_page(p),
        other => catalog_page(s, p, other.catalog_index().unwrap_or(0)),
    };
    let scroll_key = match p.cat {
        Cat::Games => "main-scroll-games",
        Cat::Packs => "main-scroll-packs",
        Cat::Mods => "main-scroll-mods",
        Cat::ResourcePacks => "main-scroll-rp",
        Cat::Shaders => "main-scroll-shaders",
        Cat::Worlds => "main-scroll-worlds",
    };
    let scroll = col()
        .key(scroll_key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .px(16.0)
        .pt(12.0)
        .pb(22.0)
        .scroll(ScrollSpec::default())
        .child(page);
    let _ = cx;
    col()
        .key("right-col")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(toolbar(p))
        .child(scroll)
}

fn dismiss_layer() -> El {
    el()
        .key("menu-dismiss")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::TRANSPARENT)
        .hit()
        .paint_order(200)
        .on_background_press(|_s: &mut State| {
            persist().open_menu = None;
        })
}

fn toast_layer(msg: &str) -> El {
    row()
        .key("toast-layer")
        .pin(Some(0.0), None, Some(0.0), Some(16.0))
        .h(30.0)
        .justify_center()
        .paint_order(300)
        .inert()
        .child(
            row()
                .key("toast")
                .px(14.0)
                .py(6.0)
                .center()
                .radius(4.0)
                .fill(ca("#140907", 0.94))
                .border(1.0, ca("#ffbe8c", 0.28))
                .shadow(8.0, 20.0, rgba(0.0, 0.0, 0.0, 0.45))
                .child(
                    text(msg.to_string())
                        .font(theme::body())
                        .color(c("#fff0df"))
                        .nowrap(),
                ),
        )
}

/* ============================================================
   视图
   ============================================================ */

fn view(s: &State, cx: &mut Cx<State>) -> El {
    crate::ui::scale::apply_zoom(cx);
    let p = persist();

    let shell = row()
        .key("shell")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .child(nav(&p))
        .child(right_col(s, &p, cx));

    let body = col()
        .key("app-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(background(s))
        .child(shell);

    let main_col = col()
        .key("window-root")
        .w_full()
        .h_full()
        .fill(c("#160a08"))
        .clip_rounded(0.0)
        .child(titlebar())
        .child(body);

    let mut root = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(c("#140909"))
        .clip_rounded(10.0)
        .child(main_col);

    if p.open_menu.is_some() {
        root = root.child(dismiss_layer());
        if let Some(menu) = build_menu(&p, cx) {
            root = root.child(menu);
        }
    }
    if let Some(msg) = &p.toast {
        if p.toast_t > 0.0 {
            root = root.child(toast_layer(msg));
        }
    }
    root
}

/* ============================================================
   入口
   ============================================================ */

fn spec() -> AppSpec<State> {
    AppSpec::<State> {
        fonts: &[FONT12_BYTES, FONT8_BYTES],
        families: (theme::FONT12, theme::FONT8),
        setup: Some(State::setup),
        poll: Some(poll),
        ..AppSpec::new("资源下载", (WIN_W, WIN_H), State::new, view)
    }
}

fn build_app() -> App<State> {
    App::new(spec())
        .titlebar(Titlebar::new(TITLE_H).controls(false))
        .window_options(crate::ui::scale::window_options((WIN_W, WIN_H), true))
        .font_smoothing(rune::FontSmoothing::Off)
}

static WINDOW: crate::ui::WindowSlot = crate::ui::WindowSlot::new();

pub fn open() {
    crate::core::logger::info("open window: download");
    if WINDOW.focus_if_open() {
        return;
    }
    let window = WindowSpec::new("download", spec()).map_app(|_| build_app());
    let handle = rune::open_window(window);
    WINDOW.store(handle);
}

pub fn run_standalone() {
    build_app().run();
}
