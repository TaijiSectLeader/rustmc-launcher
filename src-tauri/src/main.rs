//! MC 天气启动器 —— Tauri 2 入口。
//!
//! 模块划分：
//! - `paths`：数据目录解析
//! - `model`：前后端交换的数据结构
//! - `config`：全局配置读写
//! - `accounts`：账号管理
//! - `versions`：版本清单 / 本地实例 / 下载
//! - `launch`：游戏启动
//! - `java`：Java 运行时检测
//! - `loaders`：模组加载器
//! - `content`：模组 / 光影 / 资源包 / 世界 / 整合包
//! - `ai`：AI 助手对话

mod accounts;
mod authlib;
mod ai;
mod config;
mod content;
mod import;
mod java;
mod launch;
mod options;
mod download;
mod loaders;
mod model;
mod paths;
mod provision;
mod versions;
mod weather;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            // 配置
            config::get_config,
            config::save_config,
            // 现实天气（背景自动切换）
            weather::current_weather,
            // 账号
            accounts::list_accounts,
            accounts::add_offline_account,
            accounts::third_party_login,
            accounts::ms_login_start,
            accounts::ms_login_poll,
            accounts::select_account,
            accounts::remove_account,
            // 版本
            versions::get_manifest,
            versions::list_local_versions,
            versions::download_version,
            // 其他启动器游戏接入
            import::scan_other_launchers,
            import::import_external_game,
            // 启动
            launch::launch_version,
            // 实例选项（语言 / 跳过开场提示）
            options::get_instance_options,
            options::save_instance_options,
            // Java
            java::detect_java,
            java::download_jre,
            // 加载器
            loaders::list_loader,
            loaders::install_loader,
            // 内容
            content::search_content,
            content::fetch_icon,
            content::project_versions,
            content::list_installed,
            content::delete_installed,
            content::import_local,
            // AI
            ai::ai_chat,
            ai::ai_config_status,
        ])
        .run(tauri::generate_context!())
        .expect("启动器运行失败");
}

fn main() {
    run()
}
