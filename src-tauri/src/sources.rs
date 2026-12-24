//! Where the launcher downloads from: the official addresses, their mirror, and
//! which addresses a request or a redirect may go to.
use futures_util::StreamExt;
use crate::storage::validate_id;
use serde_json::Value;
use std::time::Instant;

pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

pub(crate) const BMCLAPI_HOST: &str = "bmclapi2.bangbang93.com";
pub(crate) const BMCLAPI_ORIGIN: &str = "https://bmclapi2.bangbang93.com";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UrlCandidate {
    pub(crate) url: String,
    pub(crate) mirror: bool,
}

pub(crate) fn loader_mirror_path(host: &str, path: &str) -> Option<String> {
    if matches!(host, "maven.minecraftforge.net" | "files.minecraftforge.net" | "maven.neoforged.net")
        && path.ends_with("-installer.jar.sha1")
    {
        return None;
    }
    let (prefix, tail) = match host {
        "maven.minecraftforge.net" | "maven.fabricmc.net" => ("/maven", path),
        "files.minecraftforge.net" => ("/maven", path.strip_prefix("/maven")?),
        "maven.neoforged.net" => ("/maven", path.strip_prefix("/releases")?),
        "meta.fabricmc.net" => ("/fabric-meta", path),
        "authlib-injector.yushi.moe" => ("/mirrors/authlib-injector", path),
        _ => return None,
    };
    (tail.starts_with('/') && tail.len() > 1).then(|| format!("{prefix}{tail}"))
}

pub(crate) fn mapped_bmclapi_url(url: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "下载地址格式错误")?;
    if parsed.scheme() != "https"
        || parsed.port_or_known_default() != Some(443)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("镜像映射只接受无凭证的 HTTPS/443 地址".into());
    }
    let host = parsed.host_str().ok_or("下载地址缺少主机")?;
    let path = match host {
        "piston-meta.mojang.com"
        | "piston-data.mojang.com"
        | "launchermeta.mojang.com"
        | "launcher.mojang.com" => parsed.path().to_owned(),
        "resources.download.minecraft.net" => {
            let segments: Vec<_> = parsed.path_segments().ok_or("资源地址路径无效")?.collect();
            let [prefix, hash] = segments.as_slice() else {
                return Err("资源地址必须符合 /{prefix}/{hash}".into());
            };
            if prefix.len() != 2
                || !prefix.bytes().all(|byte| byte.is_ascii_hexdigit())
                || !valid_sha1(hash)
                || !hash[..2].eq_ignore_ascii_case(prefix)
            {
                return Err("资源地址哈希或前缀无效".into());
            }
            format!("/assets/{prefix}/{hash}")
        }
        "libraries.minecraft.net" => {
            if parsed.path() == "/" || parsed.path().is_empty() {
                return Err("依赖库地址缺少路径".into());
            }
            format!("/libraries{}", parsed.path())
        }
        _ => loader_mirror_path(host, parsed.path())
            .ok_or("此主机或路径没有受支持的 BMCLAPI 映射")?,
    };
    let query = parsed
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let mapped = format!("{BMCLAPI_ORIGIN}{path}{query}");
    trusted_url(&mapped)?;
    Ok(mapped)
}

pub(crate) fn download_url_candidates(url: &str, source: &str) -> Result<Vec<UrlCandidate>, String> {
    trusted_url(url)?;
    if !["official", "auto", "bmclapi"].contains(&source) {
        return Err("下载源无效".into());
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| "下载地址格式错误")?;
    if parsed.host_str() == Some(BMCLAPI_HOST) {
        return Err("下载定义必须保留原始官方 URL，不能直接替换为镜像 URL".into());
    }
    let official = UrlCandidate {
        url: url.to_owned(),
        mirror: false,
    };
    if source == "official" {
        return Ok(vec![official]);
    }
    let supports_mirror = matches!(
        parsed.host_str(),
        Some(
            "piston-meta.mojang.com"
                | "piston-data.mojang.com"
                | "launchermeta.mojang.com"
                | "launcher.mojang.com"
                | "resources.download.minecraft.net"
                | "libraries.minecraft.net"
        )
    );
    if !supports_mirror && loader_mirror_path(parsed.host_str().unwrap_or_default(), parsed.path()).is_none() {
        return Ok(vec![official]);
    }
    let mirror = UrlCandidate {
        url: mapped_bmclapi_url(url)?,
        mirror: true,
    };
    Ok(if source == "auto" {
        vec![official, mirror]
    } else {
        vec![mirror, official]
    })
}

pub(crate) fn identity_url(url: &str) -> String {
    url.to_owned()
}

pub(crate) fn resolve_request_url(
    url: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<String, String> {
    let resolved = resolver(url);
    #[cfg(not(test))]
    if resolved != url {
        return Err("生产环境禁止覆盖已校验的下载地址".into());
    }
    Ok(resolved)
}

pub(crate) fn valid_sha1(hash: &str) -> bool {
    hash.len() == 40 && hash.bytes().all(|v| v.is_ascii_hexdigit())
}

pub(crate) fn validate_mirror_file_redirect(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "重定向地址格式错误")?;
    if parsed.scheme() != "https"
        || parsed.port_or_known_default() != Some(443)
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err("镜像文件重定向必须使用无凭证、无片段的 HTTPS/443 地址".into());
    }
    Ok(())
}

pub fn trusted_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "下载地址格式错误")?;
    let host = parsed.host_str().unwrap_or_default();
    if parsed.scheme() != "https"
        || parsed.port_or_known_default() != Some(443)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !(["mojang.com", "minecraft.net", "minecraftservices.com"]
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
            || [
                "meta.fabricmc.net",
                "maven.fabricmc.net",
                "meta.quiltmc.org",
                "maven.quiltmc.org",
                "files.minecraftforge.net",
                "maven.minecraftforge.net",
                "maven.neoforged.net",
                "authlib-injector.yushi.moe",
            ]
            .contains(&host)
            || host == "bmclapi2.bangbang93.com")
    {
        return Err("拒绝不受信任的 HTTPS 下载地址".into());
    }
    Ok(())
}

pub(crate) fn trusted_client_redirect(url: &str, original: &str) -> Result<(), String> {
    trusted_url(url)?;
    let target = reqwest::Url::parse(url).map_err(|_| "下载地址格式错误")?;
    let original = reqwest::Url::parse(original).map_err(|_| "下载地址格式错误")?;
    if target.host_str() == Some("bmclapi2.bangbang93.com")
        && original.host_str() != Some("bmclapi2.bangbang93.com")
    {
        return Err("官方请求不得重定向到镜像".into());
    }
    Ok(())
}

/// `scheme://host[:port]` of a URL.
pub(crate) fn origin(url: &reqwest::Url) -> String {
    url.origin().ascii_serialization()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Verdict {
    pub(crate) mirror_first: bool,
    pub(crate) official_ms: Option<u64>,
    pub(crate) mirror_ms: Option<u64>,
    pub(crate) conclusive: bool,
    pub(crate) at: Instant,
}

pub(crate) const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const METADATA_TOO_LARGE: &str = "元数据超出大小限制";

pub(crate) async fn read_metadata_bytes(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(METADATA_TOO_LARGE.into());
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if bytes.len() + chunk.len() > limit {
            return Err(METADATA_TOO_LARGE.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) fn parse_json(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("版本元数据无效：{e}"))
}

pub(crate) async fn valid_manifest_response(response: reqwest::Response) -> bool {
    read_metadata_bytes(response, MAX_MANIFEST_BYTES).await.and_then(|bytes| parse_manifest(&bytes)).is_ok()
}

pub(crate) fn parse_manifest_json(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(METADATA_TOO_LARGE.into());
    }
    parse_json(bytes)
}

pub(crate) fn parse_manifest(bytes: &[u8]) -> Result<Value, String> {
    let value = parse_manifest_json(bytes)?;
    validate_manifest(&value)?;
    Ok(value)
}

pub(crate) fn validate_manifest(value: &Value) -> Result<(), String> {
    validate_advertised_versions(value)?;
    validate_manifest_entries(value)
}

pub(crate) fn validate_advertised_versions(value: &Value) -> Result<(), String> {
    let versions = value["versions"].as_array().ok_or("官方版本清单格式无效")?;
    for kind in ["release", "snapshot"] {
        let latest = value["latest"][kind].as_str().ok_or("官方版本清单缺少最新版本信息")?;
        // A release can also be the latest snapshot until the next preview.
        let expected = if value["latest"]["release"] == latest { "release" } else { kind };
        if !versions.iter().any(|version| version["id"] == latest && version["type"] == expected) {
            return Err("官方版本清单缺少最新版本信息".into());
        }
    }
    Ok(())
}

pub(crate) fn validate_manifest_entries(value: &Value) -> Result<(), String> {
    let versions = value["versions"].as_array().ok_or("官方版本清单格式无效")?;
    for version in versions {
        let id = version["id"].as_str().ok_or("版本 entry 缺少 ID")?;
        validate_id(id)?;
        let url = version["url"].as_str().ok_or("版本 entry 缺少 URL")?;
        trusted_url(url)?;
        let parsed = reqwest::Url::parse(url).map_err(|_| "版本元数据 URL 无效")?;
        if !matches!(
            parsed.host_str(),
            Some(
                "piston-meta.mojang.com"
                    | "piston-data.mojang.com"
                    | "launchermeta.mojang.com"
                    | "launcher.mojang.com"
            )
        ) {
            return Err("版本 entry 必须保留原始 Mojang 官方 URL".into());
        }
        if !version["sha1"].as_str().is_some_and(valid_sha1) {
            return Err("版本 entry 缺少有效 SHA-1".into());
        }
    }
    Ok(())
}
