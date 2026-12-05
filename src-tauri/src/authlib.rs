//! authlib-injector 支持：第三方（外置登录）账号启动时必须挂上这个 java agent，
//! 否则客户端仍会用 Mojang 官方认证，进不了外置服务器。
//!
//! jar 首次使用时从官方分发站下载并校验 sha256，之后复用缓存。

use std::path::PathBuf;

use sha2::{Digest, Sha256};

const META_URL: &str = "https://authlib-injector.yushi.moe/artifact/latest.json";
/// 低于这个大小基本可以判断不是正常 jar（防止把错误页缓存下来）。
const MIN_JAR_BYTES: usize = 50 * 1024;

fn jar_path() -> PathBuf {
    crate::paths::root_dir().join("authlib-injector.jar")
}

/// 确保 authlib-injector.jar 已就绪，返回其绝对路径。
pub async fn ensure_jar() -> Result<PathBuf, String> {
    let path = jar_path();
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() as usize >= MIN_JAR_BYTES
    {
        return Ok(path);
    }

    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.1")
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;

    let meta: serde_json::Value = client
        .get(META_URL)
        .send()
        .await
        .map_err(|e| format!("获取 authlib-injector 版本信息失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("获取 authlib-injector 版本信息失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("authlib-injector 版本信息解析失败：{e}"))?;

    let url = meta
        .get("download_url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "authlib-injector 版本信息缺少下载地址".to_string())?;
    let expect_sha = meta
        .get("checksums")
        .and_then(|v| v.get("sha256"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let bytes = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("下载 authlib-injector 失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("下载 authlib-injector 失败：{e}"))?
        .bytes()
        .await
        .map_err(|e| format!("读取 authlib-injector 失败：{e}"))?;

    if bytes.len() < MIN_JAR_BYTES {
        return Err("下载到的 authlib-injector 文件异常（体积过小）".into());
    }
    if !expect_sha.is_empty() {
        let actual = hex::encode(Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(expect_sha) {
            return Err("authlib-injector 校验失败（sha256 不一致），请重试".into());
        }
    }

    let tmp = path.with_extension("jar.tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("写入 authlib-injector 失败：{e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("保存 authlib-injector 失败：{e}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jar_path_is_under_data_root() {
        let p = jar_path();
        assert!(p.ends_with("authlib-injector.jar"));
        assert!(p.starts_with(crate::paths::root_dir()));
    }

    /// 真实下载需要联网，默认忽略。
    #[test]
    #[ignore = "需要联网下载 authlib-injector"]
    fn e2e_download_jar() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let p = rt.block_on(ensure_jar()).expect("下载失败");
        assert!(std::fs::metadata(p).unwrap().len() > 50 * 1024);
    }
}
