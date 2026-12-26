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

fn ai_chat_url(cfg: &AppConfig) -> String {
    if cfg.ai_endpoint.ends_with("/chat/completions") {
        cfg.ai_endpoint.clone()
    } else {
        format!("{}/chat/completions", cfg.ai_endpoint.trim_end_matches('/'))
    }
}

/// 用已保存的接口配置发送对话（支持可选 system prompt 与多轮历史）。
///
/// 启动器 AI 助手与服务器 AI 修复共用这份实现，统一读取「启动器 AI 设置」里的
/// 接口地址、模型名与加密保存的 API Key。
pub(crate) async fn chat_completion(
    system: Option<&str>,
    messages: Vec<serde_json::Value>,
) -> Result<String, String> {
    let cfg = crate::config::load();
    if cfg.ai_endpoint.trim().is_empty() || cfg.ai_model.trim().is_empty() {
        return Err("请先在「启动器 AI 设置」中填写接口地址与模型名".into());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| format!("初始化 AI 网络客户端失败：{e}"))?;
    let mut all_messages = Vec::new();
    if let Some(system) = system.map(str::trim).filter(|s| !s.is_empty()) {
        all_messages.push(json!({"role": "system", "content": system}));
    }
    all_messages.extend(messages);

    let mut req = client.post(ai_chat_url(&cfg)).json(&json!({
        "model": cfg.ai_model,
        "messages": all_messages
    }));
    if !cfg.ai_key.is_empty() {
        req = req.bearer_auth(&cfg.ai_key);
    }

    let resp = req.send().await.map_err(|e| format!("AI 请求失败：{e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("AI 响应读取失败：{e}"))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        return Err(format!(
            "AI 接口返回错误（HTTP {}）：{}",
            status.as_u16(),
            snippet.trim()
        ));
    }
    let body: ChatResponse = serde_json::from_str(&text)
        .map_err(|e| format!("AI 响应解析失败：{e}"))?;
    body.choices
        .into_iter()
        .next()
        .map(|c| c.message.content)
        .ok_or_else(|| "AI 返回为空".into())
}

/// 用已保存的接口配置发送一条对话。
#[tauri::command]
pub async fn ai_chat(message: String) -> Result<String, String> {
    chat_completion(None, vec![json!({"role": "user", "content": message})]).await
}

/// 校验当前配置是否完整（供前端提示）。
#[tauri::command]
pub fn ai_config_status() -> AppConfig {
    let mut cfg = crate::config::load();
    cfg.ai_key.clear();
    cfg.ai_key_enc.clear();
    cfg
}
