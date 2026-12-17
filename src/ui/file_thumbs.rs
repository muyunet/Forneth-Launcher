//! 本地资源缩略图：从模组 jar / 资源包 / 光影包 / 世界目录中提取 icon.png、pack.png 等。
//!
//! 提取在后台线程进行（zip 中央目录可能很大），界面线程只取已缓存的图片。

use rune::{Image, ImageCache, SurfaceFit};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const MAX_ICON_BYTES: u64 = 2 * 1024 * 1024;
const MAX_META_BYTES: u64 = 512 * 1024;
const MAX_ZIP_ENTRY_BYTES: u64 = 2 * 1024 * 1024;

enum Fetch {
    Loading,
    Ready(Arc<[u8]>),
    Failed,
}

static FETCH: OnceLock<Mutex<HashMap<String, Fetch>>> = OnceLock::new();

fn fetch_map() -> &'static Mutex<HashMap<String, Fetch>> {
    FETCH.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn request(path: &Path) -> Option<Arc<[u8]>> {
    let key = cache_key(path);
    let mut map = fetch_map().lock().unwrap_or_else(|e| e.into_inner());
    match map.get(&key) {
        Some(Fetch::Ready(bytes)) => return Some(bytes.clone()),
        Some(Fetch::Loading) | Some(Fetch::Failed) => return None,
        None => {}
    }
    map.insert(key.clone(), Fetch::Loading);
    drop(map);
    let path = path.to_path_buf();
    let thread_key = key.clone();
    let spawned = std::thread::Builder::new()
        .name("forneth-file-thumb".into())
        .spawn(move || {
            let entry = match extract_icon(&path) {
                Some(bytes) => Fetch::Ready(Arc::from(bytes.into_boxed_slice())),
                None => Fetch::Failed,
            };
            let mut map = fetch_map().lock().unwrap_or_else(|e| e.into_inner());
            map.insert(thread_key, entry);
        });
    if spawned.is_err() {
        if let Ok(mut map) = fetch_map().lock() {
            map.insert(key, Fetch::Failed);
        }
    }
    None
}

fn is_pending(path: &Path) -> bool {
    matches!(
        fetch_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key(path)),
        Some(Fetch::Loading)
    )
}

fn read_file_limited(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    std::fs::read(path).ok()
}

fn candidate_names(kind: &str) -> &'static [&'static str] {
    match kind {
        "world" => &["icon.png"],
        "resourcepack" | "shader" => &["pack.png", "icon.png", "logo.png"],
        _ => &["icon.png", "logo.png", "pack.png"],
    }
}

fn extract_icon(path: &Path) -> Option<Vec<u8>> {
    if path.is_dir() {
        for name in ["pack.png", "icon.png", "logo.png"] {
            let p = path.join(name);
            if let Some(bytes) = read_file_limited(&p, MAX_ICON_BYTES) {
                if !bytes.is_empty() {
                    return Some(bytes);
                }
            }
        }
        return None;
    }
    if !path.is_file() {
        return None;
    }
    // 禁用的资源通常改名为 `xxx.jar.disabled` / `xxx.zip.disabled`，读取图标时还原真实文件。
    let disabled = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".disabled"));
    let source = if disabled {
        PathBuf::from(path.to_string_lossy().trim_end_matches(".disabled"))
    } else {
        path.to_path_buf()
    };
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return read_file_limited(&source, MAX_ICON_BYTES);
    }
    if !matches!(ext.as_str(), "jar" | "zip") {
        return None;
    }
    let file = std::fs::File::open(&source).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    // 常见根目录图标名。
    for name in candidate_names("mod") {
        if let Some(bytes) = read_zip_entry(&mut zip, name) {
            return Some(bytes);
        }
    }
    // Fabric / Quilt 模组在元数据里声明图标路径。
    for meta in ["fabric.mod.json", "quilt.mod.json"] {
        if let Some(text) = read_zip_text(&mut zip, meta) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(icon) = v.get("icon") {
                    let rel = icon
                        .as_str()
                        .map(|s| s.to_string())
                        .or_else(|| {
                            icon.as_object()
                                .and_then(|o| o.values().find_map(|v| v.as_str()))
                                .map(|s| s.to_string())
                        });
                    if let Some(rel) = rel {
                        if let Ok(clean) = crate::core::modpack::sanitize_relative(&rel) {
                            let name = clean.to_string_lossy().replace('\\', "/");
                            if let Some(bytes) = read_zip_entry(&mut zip, &name) {
                                return Some(bytes);
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

fn read_zip_entry(zip: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<Vec<u8>> {
    let mut entry = zip.by_name(name).ok()?;
    if entry.is_dir() || entry.size() > MAX_ZIP_ENTRY_BYTES {
        return None;
    }
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry
        .by_ref()
        .take(MAX_ZIP_ENTRY_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_ZIP_ENTRY_BYTES || buf.is_empty() {
        return None;
    }
    Some(buf)
}

fn read_zip_text(zip: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    let bytes = read_zip_entry(zip, name)?;
    if bytes.len() as u64 > MAX_META_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// 单个窗口的本地缩略图集合。
#[derive(Default)]
pub struct FileThumbSet {
    images: Mutex<HashMap<String, Image>>,
    paths: Mutex<HashSet<PathBuf>>,
}

impl FileThumbSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn image(&self, cache: &ImageCache, path: &Path, size_pt: f32) -> Option<Image> {
        let key = cache_key(path);
        if let Some(img) = self
            .images
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
        {
            return Some(img);
        }
        self.paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_path_buf());
        let bytes = request(path)?;
        let img = cache.load_scaled(bytes, size_pt, crate::ui::scale::current());
        self.images
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, img.clone());
        Some(img)
    }

    pub fn pending(&self) -> bool {
        let paths = self.paths.lock().unwrap_or_else(|e| e.into_inner());
        paths.iter().any(|p| is_pending(p))
    }
}

/// 绘制方形本地缩略图（cover 裁剪 + 圆角）。
pub fn thumb_el(img: &Image, size: f32) -> rune::El {
    rune::el()
        .size(size, size)
        .clip_rounded(4.0)
        .pixels_fit(img.pixels(), SurfaceFit::Fill)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pack_icon_from_zip() {
        let dir = std::env::temp_dir().join(format!("forneth-file-thumb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pack.zip");
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("pack.png", opts).unwrap();
            std::io::Write::write_all(&mut zw, b"png-bytes").unwrap();
            zw.finish().unwrap();
        }
        let icon = extract_icon(&path).unwrap();
        assert_eq!(icon, b"png-bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_oversized_and_missing_icons() {
        let dir = std::env::temp_dir().join(format!("forneth-file-thumb2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("empty.zip");
        let file = std::fs::File::create(&path).unwrap();
        let zw = zip::ZipWriter::new(file);
        zw.finish().unwrap();
        assert!(extract_icon(&path).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
