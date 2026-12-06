//! 现实天气：优先使用前端定位到的坐标，其次按配置城市，最后按公网 IP 定位。
//! 再用 Open-Meteo 取当前天气，映射成启动器背景。
//!
//! 背景只有晴 / 雨两套图，所以规则是「雨、雪、雷、冰雹 → rainy，其余 → sunny」。
//! 结果缓存 60 秒，与前端每分钟刷新背景保持一致。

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

/// 实际降水也会覆盖天气代码：部分站点代码滞后，但降水量已经大于 0。
fn current_kind(code: i32, precipitation: f64) -> &'static str {
    if precipitation > 0.05 {
        "rainy"
    } else {
        code_to_kind(code)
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

/// 缓存键包含坐标/城市，避免切换城市后仍返回上一个地点的旧天气。
fn cache() -> &'static Mutex<Option<(Instant, String, WeatherNow)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, String, WeatherNow)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn cached(key: &str) -> Option<WeatherNow> {
    let guard = cache().lock().ok()?;
    let (at, cached_key, value) = guard.as_ref()?;
    if cached_key == key && at.elapsed() < Duration::from_secs(60) {
        Some(value.clone())
    } else {
        None
    }
}

fn store(key: &str, value: &WeatherNow) {
    if let Ok(mut guard) = cache().lock() {
        *guard = Some((Instant::now(), key.to_string(), value.clone()));
    }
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

/// 用 Open-Meteo 的地理编码把城市名转成坐标。
async fn geocode(client: &reqwest::Client, city: &str) -> Result<(f64, f64, String), String> {
    let resp = client
        .get("https://geocoding-api.open-meteo.com/v1/search")
        .query(&[
            ("name", city.to_string()),
            ("count", "1".to_string()),
            ("language", "zh".to_string()),
            ("format", "json".to_string()),
        ])
        .send()
        .await
        .map_err(|e| format!("城市定位失败：{e}"))?;
    let v: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("城市定位数据解析失败：{e}"))?;
    let item = v
        .get("results")
        .and_then(|r| r.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| format!("找不到城市：{city}"))?;
    let lat = item
        .get("latitude")
        .and_then(|x| x.as_f64())
        .ok_or_else(|| "城市定位缺少纬度".to_string())?;
    let lon = item
        .get("longitude")
        .and_then(|x| x.as_f64())
        .ok_or_else(|| "城市定位缺少经度".to_string())?;
    let name = item
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or(city)
        .to_string();
    Ok((lat, lon, name))
}

/// 请求 Open-Meteo 当前天气。
async fn fetch_weather(
    client: &reqwest::Client,
    lat: f64,
    lon: f64,
    place: String,
    key: &str,
) -> Result<WeatherNow, String> {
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
    let current = v.get("current");
    let code = current
        .and_then(|c| c.get("weather_code"))
        .and_then(|c| c.as_i64())
        .unwrap_or(0) as i32;
    let precipitation = current
        .and_then(|c| c.get("precipitation"))
        .and_then(|c| c.as_f64())
        .unwrap_or(0.0);

    let now = WeatherNow {
        kind: current_kind(code, precipitation).to_string(),
        code,
        label: code_label(code).to_string(),
        place,
    };
    store(key, &now);
    Ok(now)
}

/// 取当前现实天气；失败时返回可读错误，由前端回落。
#[tauri::command]
pub async fn current_weather() -> Result<WeatherNow, String> {
    let cfg = crate::config::load();
    let city = cfg.weather_city.trim().to_string();
    let key = if city.is_empty() {
        "ip".to_string()
    } else {
        format!("city:{city}")
    };
    if let Some(value) = cached(&key) {
        return Ok(value);
    }

    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.2.0")
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let (lat, lon, place) = if city.is_empty() {
        locate(&client).await?
    } else {
        geocode(&client, &city).await?
    };
    fetch_weather(&client, lat, lon, place, &key).await
}

/// 前端通过浏览器定位拿到坐标时使用，优先于 IP / 城市配置。
#[tauri::command]
pub async fn current_weather_at(latitude: f64, longitude: f64) -> Result<WeatherNow, String> {
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return Err("定位坐标无效".into());
    }
    let key = format!("geo:{latitude:.4},{longitude:.4}");
    if let Some(value) = cached(&key) {
        return Ok(value);
    }
    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.2.0")
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    fetch_weather(&client, latitude, longitude, "当前位置".into(), &key).await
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

    #[test]
    fn precipitation_overrides_clear_code() {
        assert_eq!(current_kind(1, 0.0), "sunny");
        assert_eq!(current_kind(1, 0.2), "rainy");
        assert_eq!(current_kind(73, 0.0), "rainy");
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
