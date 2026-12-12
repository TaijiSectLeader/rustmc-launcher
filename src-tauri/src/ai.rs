//! AI 助手：OpenAI 兼容的 Chat Completions 调用。

use serde::Deserialize;
use serde_json::json;

use crate::config::AppConfig;

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: Message,
}

#[derive(Debug, Deserialize)]
struct Message {
    content: String,
}

/// 用已保存的接口配置发送一条对话。
#[tauri::command]
pub async fn ai_chat(message: String) -> Result<String, String> {
    let cfg = crate::config::load();
    if cfg.ai_endpoint.is_empty() || cfg.ai_model.is_empty() {
        return Err("请先在「启动器 AI 设置」中填写接口地址与模型名".into());
    }

    let client = reqwest::Client::new();
    let url = if cfg.ai_endpoint.ends_with("/chat/completions") {
        cfg.ai_endpoint.clone()
    } else {
        format!("{}/chat/completions", cfg.ai_endpoint.trim_end_matches('/'))
    };

    let mut req = client.post(&url).json(&json!({
        "model": cfg.ai_model,
        "messages": [{"role": "user", "content": message}]
    }));
    if !cfg.ai_key.is_empty() {
        req = req.bearer_auth(&cfg.ai_key);
    }

    let resp = req.send().await.map_err(|e| format!("AI 请求失败：{e}"))?;
    let body: ChatResponse = resp
        .json()
        .await
        .map_err(|e| format!("AI 响应解析失败：{e}"))?;
    body.choices
        .into_iter()
        .next()
        .map(|c| c.message.content)
        .ok_or_else(|| "AI 返回为空".into())
}

/// 校验当前配置是否完整（供前端提示）。
#[tauri::command]
pub fn ai_config_status() -> AppConfig {
    let mut cfg = crate::config::load();
    cfg.ai_key.clear();
    cfg.ai_key_enc.clear();
    cfg
}
