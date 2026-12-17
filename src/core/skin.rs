//! Minecraft 皮肤头像：从 Mojang / 外置登录 / 统一通行证档案读取皮肤，裁剪头部正面。
//!
//! 只在后台线程发起网络请求；界面线程只取全局缓存中的结果，避免阻塞。

use serde_json::Value;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Mutex, OnceLock};

/// 8×8 的头部正面 RGBA（已合成帽子/外层）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadPixels {
    pub rgba: Vec<u8>,
}

enum Entry {
    Loading,
    Ready(HeadPixels),
    Failed,
}

static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, Entry>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 账户对应的缓存键；离线账户没有可查询的皮肤，返回 None。
pub fn cache_key(kind: &str, uuid: &str, server: &str) -> Option<String> {
    let kind = kind.trim().to_ascii_lowercase();
    if kind == "offline" || kind.is_empty() {
        return None;
    }
    let uuid = uuid.trim();
    if uuid.is_empty() {
        return None;
    }
    let server = server.trim().trim_end_matches('/');
    Some(format!("{kind}|{}|{}", uuid.to_ascii_lowercase(), server))
}

/// 请求账户头像。返回 Some 表示已就绪；None 表示离线/加载中/失败（界面应使用默认头像）。
pub fn head_image(kind: &str, uuid: &str, server: &str) -> Option<HeadPixels> {
    let key = cache_key(kind, uuid, server)?;
    let mut map = cache().lock().unwrap_or_else(|e| e.into_inner());
    match map.get(&key) {
        Some(Entry::Ready(head)) => return Some(head.clone()),
        Some(Entry::Loading) | Some(Entry::Failed) => return None,
        None => {}
    }
    map.insert(key.clone(), Entry::Loading);
    drop(map);
    let kind = kind.trim().to_ascii_lowercase();
    let uuid = uuid.trim().to_string();
    let server = server.trim().to_string();
    let thread_key = key.clone();
    let spawned = std::thread::Builder::new()
        .name("forneth-skin".into())
        .spawn(move || {
            let result = fetch_head(&kind, &uuid, &server);
            if let Err(e) = &result {
                crate::core::logger::warn(format!("skin fetch failed kind={kind} uuid={uuid}: {e}"));
            }
            let entry = match result {
                Ok(head) => Entry::Ready(head),
                Err(_) => Entry::Failed,
            };
            let mut map = cache().lock().unwrap_or_else(|e| e.into_inner());
            map.insert(thread_key, entry);
        });
    if spawned.is_err() {
        let mut map = cache().lock().unwrap_or_else(|e| e.into_inner());
        map.insert(key, Entry::Failed);
    }
    None
}

/// 该账户头像是否仍在后台加载（用于界面轮询唤醒）。
pub fn is_loading(kind: &str, uuid: &str, server: &str) -> bool {
    let Some(key) = cache_key(kind, uuid, server) else {
        return false;
    };
    matches!(
        cache().lock().unwrap_or_else(|e| e.into_inner()).get(&key),
        Some(Entry::Loading)
    )
}

fn fetch_head(kind: &str, uuid: &str, server: &str) -> Result<HeadPixels, String> {
    let profile = fetch_profile(kind, uuid, server)?;
    let texture = texture_url(&profile)?;
    let bytes = crate::core::http::get_bytes(&texture)
        .map_err(|e| format!("下载皮肤失败: {e}"))?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("皮肤文件过大".into());
    }
    decode_png_head(&bytes)
}

fn fetch_profile(kind: &str, uuid: &str, server: &str) -> Result<Value, String> {
    let uuid_clean = uuid.replace('-', "");
    let mut urls: Vec<String> = Vec::new();
    if kind == "microsoft" {
        urls.push(format!(
            "https://sessionserver.mojang.com/session/minecraft/profile/{uuid_clean}"
        ));
    } else {
        let base = server.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err("账户缺少外置登录服务器地址".into());
        }
        let encoded = crate::core::http::encode_url_component(uuid.trim());
        urls.push(format!(
            "{base}/sessionserver/session/minecraft/profile/{encoded}?unsigned=false"
        ));
        urls.push(format!("{base}/sessionserver/session/minecraft/profile/{encoded}"));
    }
    let mut last = String::from("无法获取皮肤档案");
    for url in urls {
        match crate::core::http::get_text(&url) {
            Ok(text) => {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    if v.get("properties").is_some() {
                        return Ok(v);
                    }
                }
                last = "皮肤档案格式错误".into();
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn texture_url(profile: &Value) -> Result<String, String> {
    let props = profile
        .get("properties")
        .and_then(|p| p.as_array())
        .ok_or_else(|| "皮肤档案缺少 properties".to_string())?;
    for prop in props {
        if prop.get("name").and_then(|n| n.as_str()) != Some("textures") {
            continue;
        }
        let value = prop
            .get("value")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "皮肤档案缺少 textures 值".to_string())?;
        let decoded = crate::core::secret_store::b64_decode(value.trim())
            .map_err(|e| format!("皮肤档案 base64 无效: {e}"))?;
        let text = String::from_utf8(decoded).map_err(|_| "皮肤档案不是 UTF-8".to_string())?;
        let v: Value = serde_json::from_str(&text).map_err(|_| "皮肤档案 JSON 无效".to_string())?;
        let url = v
            .get("textures")
            .and_then(|t| t.get("SKIN"))
            .and_then(|s| s.get("url"))
            .and_then(|u| u.as_str())
            .ok_or_else(|| "皮肤档案缺少 SKIN 地址".to_string())?;
        let url = url.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err("皮肤地址协议无效".into());
        }
        return Ok(url.to_string());
    }
    Err("皮肤档案缺少 textures 属性".into())
}

fn decode_png_head(bytes: &[u8]) -> Result<HeadPixels, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    // 调色板/低位深/16 位输入统一展开为 8 位 RGB(A)。
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| format!("皮肤 PNG 解析失败: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("皮肤 PNG 解码失败: {e}"))?;
    let data = &buf[..info.buffer_size()];
    crop_head(info.width, info.height, info.color_type, data)
}

fn crop_head(
    width: u32,
    height: u32,
    color: png::ColorType,
    data: &[u8],
) -> Result<HeadPixels, String> {
    if width < 64 || height < 32 || width % 64 != 0 {
        return Err(format!("不支持的皮肤尺寸: {width}x{height}"));
    }
    let scale = width / 64;
    if height < 32 * scale || width < 64 * scale {
        return Err(format!("不支持的皮肤尺寸: {width}x{height}"));
    }
    let channels = match color {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return Err("皮肤 PNG 未展开调色板".into()),
    };
    let stride = width as usize * channels;
    if data.len() < stride * height as usize {
        return Err("皮肤 PNG 数据长度不足".into());
    }
    let pixel = |x: u32, y: u32| -> [u8; 4] {
        let idx = y as usize * stride + x as usize * channels;
        let p = &data[idx..idx + channels];
        match channels {
            4 => [p[0], p[1], p[2], p[3]],
            3 => [p[0], p[1], p[2], 255],
            2 => [p[0], p[0], p[0], p[1]],
            _ => [p[0], p[0], p[0], 255],
        }
    };
    let has_overlay = width >= 48 * scale && height >= 16 * scale;
    let mut out = vec![0u8; 8 * 8 * 4];
    for y in 0..8u32 {
        for x in 0..8u32 {
            let base = pixel(8 * scale + x * scale, 8 * scale + y * scale);
            let over = if has_overlay {
                Some(pixel(40 * scale + x * scale, 8 * scale + y * scale))
            } else {
                None
            };
            let (r, g, b, a) = match over {
                Some(o) if o[3] > 0 => {
                    let oa = o[3] as u32;
                    let ba = base[3] as u32;
                    let out_a = oa + ba * (255 - oa) / 255;
                    if out_a == 0 {
                        (0, 0, 0, 0)
                    } else {
                        let mix = |o: u8, b: u8| -> u8 {
                            ((o as u32 * oa + b as u32 * ba * (255 - oa) / 255) / out_a)
                                .min(255) as u8
                        };
                        (mix(o[0], base[0]), mix(o[1], base[1]), mix(o[2], base[2]), out_a as u8)
                    }
                }
                _ => (base[0], base[1], base[2], base[3]),
            };
            let i = (y as usize * 8 + x as usize) * 4;
            out[i] = r;
            out[i + 1] = g;
            out[i + 2] = b;
            out[i + 3] = a;
        }
    }
    Ok(HeadPixels { rgba: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        rgba.iter()
            .copied()
            .cycle()
            .take(width as usize * height as usize * 4)
            .collect()
    }

    #[test]
    fn crops_front_head_and_composites_overlay() {
        let mut data = solid(64, 64, [10, 20, 30, 255]);
        // 头部正面填充红色。
        for y in 8..16 {
            for x in 8..16 {
                let i = (y * 64 + x) * 4;
                data[i..i + 4].copy_from_slice(&[200, 40, 40, 255]);
            }
        }
        // 帽子层半透明蓝色。
        for y in 8..16 {
            for x in 40..48 {
                let i = (y * 64 + x) * 4;
                data[i..i + 4].copy_from_slice(&[0, 0, 255, 128]);
            }
        }
        let head = crop_head(64, 64, png::ColorType::Rgba, &data).unwrap();
        assert_eq!(head.rgba.len(), 8 * 8 * 4);
        let px = &head.rgba[..4];
        assert!(px[0] > 90 && px[2] > 90, "base+overlay should mix, got {px:?}");
    }

    #[test]
    fn decodes_png_skin_and_crops_head() {
        let mut data = solid(64, 64, [10, 20, 30, 255]);
        for y in 8..16 {
            for x in 8..16 {
                let i = (y * 64 + x) * 4;
                data[i..i + 4].copy_from_slice(&[200, 40, 40, 255]);
            }
        }
        // 头部外层区域应为透明，否则会按叠层规则覆盖正面。
        for y in 8..16 {
            for x in 40..48 {
                let i = (y * 64 + x) * 4;
                data[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
            }
        }
        let mut bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bytes, 64, 64);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&data).unwrap();
        }
        let head = decode_png_head(&bytes).unwrap();
        assert_eq!(head.rgba.len(), 8 * 8 * 4);
        assert_eq!(&head.rgba[..4], &[200, 40, 40, 255]);
    }

    #[test]
    fn rejects_invalid_skin_dimensions() {
        assert!(crop_head(32, 32, png::ColorType::Rgba, &solid(32, 32, [0, 0, 0, 255])).is_err());
        assert!(crop_head(64, 16, png::ColorType::Rgba, &solid(64, 16, [0, 0, 0, 255])).is_err());
    }

    #[test]
    fn offline_accounts_have_no_remote_skin() {
        assert!(cache_key("offline", "uuid", "").is_none());
        assert!(cache_key("microsoft", "ABC", "").is_some());
    }
}
