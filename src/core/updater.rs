//! 启动器更新检查（GitHub Releases）。

use serde::Deserialize;
use std::cmp::Ordering;

const RELEASES_URL: &str = "https://api.github.com/repos/muyunet/Forneth-Launcher/releases?per_page=20";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub url: String,
    pub notes: String,
    pub prerelease: bool,
}

#[derive(Debug, Deserialize)]
struct Release {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
}

fn version_parts(version: &str) -> Vec<u64> {
    let trimmed = version.trim().trim_start_matches(['v', 'V']);
    trimmed
        .split(|c: char| c == '.' || c == '-' || c == '+' || c == '_' || c == ' ')
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u64>().unwrap_or(0)
        })
        .collect()
}

/// 简单的数字点版本比较：`1.2.10` > `1.2.3`。忽略前缀 `v` 和非数字后缀。
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let pa = version_parts(a);
    let pb = version_parts(b);
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

/// 检查 GitHub Releases。
///
/// `channel` 为 `"beta"` 时允许预发布版本；稳定版只挑选 `prerelease == false` 的发布。
/// 返回筛选后版本号最大的发布，并去掉 tag 的 `v` 前缀。
pub fn check_for_updates(channel: &str) -> Result<UpdateInfo, String> {
    let include_prerelease = channel.trim().eq_ignore_ascii_case("beta");
    let body = crate::core::http::get_text(RELEASES_URL)
        .map_err(|e| format!("获取发布信息失败: {e}"))?;
    let releases: Vec<Release> =
        serde_json::from_str(&body).map_err(|e| format!("解析发布信息失败: {e}"))?;

    let mut best: Option<UpdateInfo> = None;
    for release in releases {
        if release.draft {
            continue;
        }
        if release.prerelease && !include_prerelease {
            continue;
        }
        let tag = release.tag_name.trim().to_string();
        if tag.is_empty() {
            continue;
        }
        let version = tag.trim_start_matches(['v', 'V']).to_string();
        if version.is_empty() {
            continue;
        }
        let info = UpdateInfo {
            version,
            tag: tag.clone(),
            url: release.html_url.unwrap_or_else(|| {
                format!("https://github.com/muyunet/Forneth-Launcher/releases/tag/{tag}")
            }),
            notes: release.body.unwrap_or_default(),
            prerelease: release.prerelease,
        };
        match &best {
            Some(current) if compare_versions(&info.version, &current.version) != Ordering::Greater => {}
            _ => best = Some(info),
        }
    }

    best.ok_or_else(|| {
        if include_prerelease {
            "未找到可用的发布版本".to_string()
        } else {
            "未找到可用的稳定版发布".to_string()
        }
    })
}
