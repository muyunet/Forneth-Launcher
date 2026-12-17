//! 网络缩略图：后台下载 bytes，界面按需解码为 `Image`。
//!
//! Rune 原生端不会自己下载 http(s) 图片，所以这里统一用启动器的 HTTP 客户端（带代理配置）。
//! 下载按 URL 全局去重；每个窗口维护自己的解码结果，避免跨窗口共享 `ImageCache` 句柄。

use rune::{Image, ImageCache, SurfaceFit};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};

const MAX_THUMB_BYTES: u64 = 8 * 1024 * 1024;

enum Fetch {
    Loading,
    Ready(Arc<[u8]>),
    Failed,
}

static FETCH: OnceLock<Mutex<HashMap<String, Fetch>>> = OnceLock::new();

fn fetch_map() -> &'static Mutex<HashMap<String, Fetch>> {
    FETCH.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 请求缩略图 bytes；就绪返回 Some，加载中/失败返回 None。
pub fn request(url: &str) -> Option<Arc<[u8]>> {
    let url = url.trim();
    if !crate::core::http::is_public_https_url(url) {
        return None;
    }
    let mut map = fetch_map().lock().unwrap_or_else(|e| e.into_inner());
    match map.get(url) {
        Some(Fetch::Ready(bytes)) => return Some(bytes.clone()),
        Some(Fetch::Loading) | Some(Fetch::Failed) => return None,
        None => {}
    }
    map.insert(url.to_string(), Fetch::Loading);
    drop(map);
    let url_owned = url.to_string();
    let thread_url = url_owned.clone();
    let spawned = std::thread::Builder::new()
        .name("forneth-thumb".into())
        .spawn(move || {
            let entry = match fetch_bytes(&thread_url) {
                Ok(bytes) => Fetch::Ready(Arc::from(bytes.into_boxed_slice())),
                Err(e) => {
                    crate::core::logger::warn(format!("thumbnail fetch failed: {e}"));
                    Fetch::Failed
                }
            };
            let mut map = fetch_map().lock().unwrap_or_else(|e| e.into_inner());
            map.insert(thread_url, entry);
        });
    if spawned.is_err() {
        if let Ok(mut map) = fetch_map().lock() {
            map.insert(url_owned, Fetch::Failed);
        }
    }
    None
}

fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let resp = crate::core::http::agent()
        .get(url)
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    let mut buf = Vec::new();
    resp.into_reader()
        .take(MAX_THUMB_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{url}: {e}"))?;
    if buf.len() as u64 > MAX_THUMB_BYTES {
        return Err(format!("{url}: 图片过大"));
    }
    if buf.is_empty() {
        return Err(format!("{url}: 空响应"));
    }
    Ok(buf)
}

fn is_pending(url: &str) -> bool {
    matches!(
        fetch_map().lock().unwrap_or_else(|e| e.into_inner()).get(url),
        Some(Fetch::Loading)
    )
}

/// 单个窗口的缩略图集合（内容按 URL 缓存，解码结果保存在窗口内）。
#[derive(Default)]
pub struct ThumbSet {
    images: Mutex<HashMap<String, Image>>,
    urls: Mutex<HashSet<String>>,
}

impl ThumbSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// 取指定 URL 的缩略图；尚未就绪/失败时返回 None，调用方展示占位 glyph。
    pub fn image(&self, cache: &ImageCache, url: &str, size_pt: f32) -> Option<Image> {
        let url = url.trim();
        if url.is_empty() {
            return None;
        }
        if let Some(img) = self
            .images
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(url)
            .cloned()
        {
            return Some(img);
        }
        self.urls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(url.to_string());
        let bytes = request(url)?;
        let img = cache.load_scaled(bytes, size_pt, crate::ui::scale::current());
        self.images
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(url.to_string(), img.clone());
        Some(img)
    }

    /// 是否仍有缩略图在后台下载；窗口 poll 据此继续唤醒重绘。
    pub fn pending(&self) -> bool {
        let urls = self.urls.lock().unwrap_or_else(|e| e.into_inner());
        urls.iter().any(|u| is_pending(u))
    }
}

/// 绘制一张方形缩略图（cover 裁剪 + 圆角）；调用方负责失败时回退 glyph。
pub fn thumb_el(img: &Image, size: f32) -> rune::El {
    rune::el()
        .size(size, size)
        .clip_rounded(5.0)
        .pixels_fit(img.pixels(), SurfaceFit::Fill)
}
