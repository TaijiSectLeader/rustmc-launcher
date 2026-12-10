//! 下载任务取消：用 task-local 保存当前异步任务的取消标记。
//!
//! 队列同一时间只跑一个内容 / 整合包安装，但游戏下载可能并发。把标记放在
//! `tokio::task_local!` 而不是全局静态里，`fetch_to_file` 只会在当前任务作用域
//! 内看到取消信号，不会误伤同时进行的其它下载。

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const CANCELED: &str = "任务已取消";

tokio::task_local! {
    static CURRENT: Arc<AtomicBool>;
}

fn registry() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register(task_id: &str) -> Arc<AtomicBool> {
    let token = Arc::new(AtomicBool::new(false));
    if let Ok(mut map) = registry().lock() {
        map.insert(task_id.to_string(), token.clone());
    }
    token
}

fn finish(task_id: &str) {
    if let Ok(mut map) = registry().lock() {
        map.remove(task_id);
    }
}

/// 请求取消一个正在运行的任务。返回 false 表示任务已经结束或不存在。
pub fn cancel(task_id: &str) -> bool {
    let token = registry()
        .lock()
        .ok()
        .and_then(|map| map.get(task_id).cloned());
    match token {
        Some(token) => {
            token.store(true, Ordering::SeqCst);
            true
        }
        None => false,
    }
}

/// 当前异步任务是否已被取消；没有进入取消作用域时恒为 false。
pub fn cancelled() -> bool {
    CURRENT
        .try_with(|token| token.load(Ordering::SeqCst))
        .unwrap_or(false)
}

pub fn check() -> Result<(), String> {
    if cancelled() {
        Err(CANCELED.to_string())
    } else {
        Ok(())
    }
}

pub fn is_cancel_error(message: &str) -> bool {
    message == CANCELED || message.contains(CANCELED)
}

/// 在可选 task id 的取消作用域内执行一个安装 / 下载流程。
pub async fn with_task<F, T>(task_id: Option<String>, future: F) -> T
where
    F: Future<Output = T>,
{
    let Some(task_id) = task_id else {
        return future.await;
    };
    let token = register(&task_id);
    let result = CURRENT.scope(token, future).await;
    finish(&task_id);
    result
}

#[tauri::command]
pub fn cancel_task(task_id: String) -> bool {
    cancel(&task_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancel_is_scoped_to_current_task() {
        let token = register("t1");
        let out = CURRENT
            .scope(token.clone(), async {
                assert!(!cancelled());
                assert!(cancel("t1"));
                assert!(cancelled());
                check().unwrap_err()
            })
            .await;
        assert_eq!(out, CANCELED);
        finish("t1");
        assert!(!cancelled(), "作用域结束后不应再看到取消信号");
        assert!(!cancel("t1"), "已结束的任务不能再次取消");
    }
}
