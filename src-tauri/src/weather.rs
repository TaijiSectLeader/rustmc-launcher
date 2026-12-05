//! 现实天气：按公网 IP 粗定位，再用 Open-Meteo 取当前天气，映射成启动器背景。
//!
//! 背景只有晴 / 雨两套图，所以规则是「雨、雪、雷、冰雹 → rainy，其余 → sunny」。
//! 结果缓存 10 分钟，避免设置页的定时刷新频繁打接口。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;

/// 当前天气结果（前端据此切背景并展示文案）。
#[derive(Debug, Clone, Serialize)]
pub struct WeatherNow {
    /// sunny / rainy
    pub kind: String,
    /// WMO 天气代码
    pub code: i32,
    /// 中文描述
    pub label: String,
    /// 定位到的城市（拿不到时为空）
    pub place: String,
}

/// WMO 天气代码 → 背景类型。
fn code_to_kind(code: i32) -> &'static str {
    match code {
        // 毛毛雨、雨、阵雨、雪、阵雪、雷暴（含冰雹）
        51..=67 | 71..=77 | 80..=82 | 85..=86 | 95..=99 => "rainy",
        _ => "sunny",
    }
}

/// WMO 天气代码 → 中文描述。
fn code_label(code: i32) -> &'static str {
    match code {
        0 => "晴",
        1 => "大部晴朗",
        2 => "多云",
        3 => "阴",
        45 | 48 => "雾",
        51 | 53 | 55 => "毛毛雨",
        56 | 57 => "冻毛毛雨",
        61 => "小雨",
        63 => "中雨",
        65 => "大雨",
        66 | 67 => "冻雨",
        71 => "小雪",
        73 => "中雪",
        75 => "大雪",
        77 => "雪粒",
        80..=82 => "阵雨",
        85 | 86 => "阵雪",
        95 => "雷阵雨",
        96 | 99 => "雷暴伴冰雹",
        _ => "未知",
    }
}

fn cache() -> &'static Mutex<Option<(Instant, WeatherNow)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, WeatherNow)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// 按公网 IP 定位；先 ipwho.is，失败再试 ipapi.co。
async fn locate(client: &reqwest::Client) -> Result<(f64, f64, String), String> {
    if let Ok(resp) = client.get("https://ipwho.is/").send().await
        && let Ok(v) = resp.json::<serde_json::Value>().await
        && v.get("success").and_then(|s| s.as_bool()).unwrap_or(false)
        && let (Some(lat), Some(lon)) = (
            v.get("latitude").and_then(|x| x.as_f64()),
            v.get("longitude").and_then(|x| x.as_f64()),
        )
    {
        let city = v
            .get("city")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        return Ok((lat, lon, city));
    }

    if let Ok(resp) = client.get("https://ipapi.co/json/").send().await
        && let Ok(v) = resp.json::<serde_json::Value>().await
        && let (Some(lat), Some(lon)) = (
            v.get("latitude").and_then(|x| x.as_f64()),
            v.get("longitude").and_then(|x| x.as_f64()),
        )
    {
        let city = v
            .get("city")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        return Ok((lat, lon, city));
    }

    Err("无法根据网络定位，已回退为晴天背景".into())
}

/// 取当前现实天气；失败时返回可读错误，由前端回落。
#[tauri::command]
pub async fn current_weather() -> Result<WeatherNow, String> {
    if let Ok(guard) = cache().lock()
        && let Some((at, w)) = guard.as_ref()
        && at.elapsed() < Duration::from_secs(600)
    {
        return Ok(w.clone());
    }

    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.1")
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let (lat, lon, place) = locate(&client).await?;

    let resp = client
        .get("https://api.open-meteo.com/v1/forecast")
        .query(&[
            ("latitude", format!("{lat:.4}")),
            ("longitude", format!("{lon:.4}")),
            ("current", "weather_code,precipitation".to_string()),
            ("timezone", "auto".to_string()),
        ])
        .send()
        .await
        .map_err(|e| format!("获取实时天气失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("获取实时天气失败：HTTP {}", resp.status()));
    }
    let v: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("天气数据解析失败：{e}"))?;
    let code = v
        .get("current")
        .and_then(|c| c.get("weather_code"))
        .and_then(|c| c.as_i64())
        .unwrap_or(0) as i32;

    let now = WeatherNow {
        kind: code_to_kind(code).to_string(),
        code,
        label: code_label(code).to_string(),
        place,
    };
    if let Ok(mut guard) = cache().lock() {
        *guard = Some((Instant::now(), now.clone()));
    }
    Ok(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rain_and_snow_map_to_rainy() {
        for code in [51, 61, 65, 71, 75, 80, 82, 85, 95, 99] {
            assert_eq!(code_to_kind(code), "rainy", "code {code} 应为雨天");
        }
    }

    #[test]
    fn clear_and_cloud_map_to_sunny() {
        for code in [0, 1, 2, 3, 45, 48] {
            assert_eq!(code_to_kind(code), "sunny", "code {code} 应为晴天");
        }
    }

    /// 真实网络请求，CI 不跑。
    #[test]
    #[ignore = "需要联网访问定位与天气接口"]
    fn e2e_current_weather() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let w = rt.block_on(current_weather()).expect("获取天气失败");
        assert!(w.kind == "sunny" || w.kind == "rainy");
        assert!(!w.label.is_empty());
    }

    #[test]
    fn labels_are_readable() {
        assert_eq!(code_label(61), "小雨");
        assert_eq!(code_label(95), "雷阵雨");
        assert_eq!(code_label(123), "未知");
    }
}
